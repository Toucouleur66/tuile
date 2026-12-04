# 12 — `tuile-server` spec

> **Status (v0.14.0): planned, not built.** There is no `tuile-server` crate and no `tuile serve` binary. What exists today on the serving side is listed under *What serves today* below; the rest of this document is the design, kept so that the seams it needs stay possible.

`tuile-server` is the **network middleware** for the core's logical geometry server (see `01-architecture.md`) — the geometry server is not a network server, it is this crate that exposes it on the network — plus a static "Martin of 3D Tiles" mode for interop and CDN. One binary, multiple sources, a removable cache, deployable from the laptop to the Cloudflare Worker.

## The two modes

### Streaming mode (the primary mode)

Streaming mode is NOT defined here: it is defined in the core, as a trait (`GeometryStream`, see `01-architecture.md`). This crate only implements its **network binding**: one session per consumer — the client sends the core's `ClientMessage`s (`ViewerState`, `Ack`, `Discarded`, `Retarget`, `Pressure`, `Thermal`, `ImageryFade`, `ReleaseBeyond`, `Ahead`); the middleware runs one core `GeometryServer` per session and serializes its `ServerMessage`s (`Select`, `Content`, `Cancel`, `Evict`, `Error`, `Priming`).

**Where the geometry server runs** (decided on 2026-10-19, `docs/explorations/graphics-budget-architecture.md` D-A5): the `GeometryServer` owns the graphics budget, and runs where that budget's inputs are.

- **Interactive devices** — desktop, phone, headset, browser — run it locally, in-process or in a worker: memory pressure must act at once, the presence index of the local store is synchronous, and a head-rate rotation cannot wait a round trip. They use the static mode, or this server's sources through their own loaders, not a session.
- **Consumers that declare their budget** — a USD render node, a farm, a simulator cluster whose image-generator channels declare their memory, a consumer that cannot link the core — can run it here, one session each. The session's budget runs on the declared memory (`Retarget { total_bytes }` at the start, and whenever it changes) and on the consumer's `Ack { resource, gen, bytes }`; for a batch or a LAN the latency is tolerable. The consumer's executor still never uploads past its own hard limit: it acks `Discarded` instead.
- **Open:** whether a remote consumer reports what it already holds locally (`ClientMessage::Held { resources }`). It is needed only if such a consumer has local tiers, and optional for a declared-budget consumer; not decided.

- **The serialization format for geometry on the wire is glb**: standard, compact, compressions (Draco/meshopt/KTX2) preserved. No homegrown binary format. The client binding (`WsStream`) decodes with the core's `content::decode()` — decoding always lives on the consumer side.
- The message envelope is minimal and versioned from the first byte (compact header + payload; exact format frozen in M2).
- Transport v1: WebSocket (axum/tokio-tungstenite native; web-sys on wasm clients — stable crates only). WebTransport/Connect = post-v1 tracks.
- **Open decision D-T1: the transport.** Under discussion: QUIC (`quinn`) / WebTransport first — multiplexed streams, so priorities and a cancel per content, no TCP head-of-line blocking behind a 22 MB drape, and connection migration between Wi-Fi and cellular; shared-memory IPC on the same machine (zero-copy glb); WebSocket as the fallback. Workers keep the static mode; whether WebTransport is available on Workers is to verify. The protocol stays transport-agnostic, whatever D-T1 decides.
- Consumers, in order: 1) `tuile-wgpu-viewer --remote ws://…` — end-to-end proof and test tool; 2) a consumer that cannot link the core. (The OpenUSD/Hydra plugin, first imagined here, links the core in-process through `tuile-hydra`'s C ABI instead — see `14-crate-hydra.md`.) The server still does not know USD: it pushes 3D Tiles, the client materializes.
- Sessions: state bounded per session (client-side residency tracked via `Ack`/`Evict`; the session's budget is that state, bounded by the declared memory), inactivity timeout, configurable max number of sessions.
- The server cache remains a source-bytes cache, shared with the static mode (the server decodes nothing in this mode: traversal + byte shuffling — a session costs little, it scales).
- Workers: streaming requires persistent sessions → Durable Objects track, non-blocking. Streaming may be native-only in M2; Workers serve the static mode.

### Static mode

Cacheable HTTP GET: tileset.json + contents. This is interop (any OGC 3D Tiles client, including the existing open-source web viewers) and CDN/edge deployment. From the Tuile consumer's point of view, this mode is just the pull side of the same protocol: the `GeometryServer` runs on the client side over an HTTP `TileFetcher` and pulls the files via GET — which is how every Tuile viewer already reads static sources. Philosophy of THIS mode: **the server does nothing the CDN could do — except when there is no CDN.**

## Internal architecture

```
Router (axum native | worker cloudflare)
   ├── GET /ws/{id} (streaming) ──► Session { GeometryServer (core) + glb serialization }
   ▼
Static service (shared logic, independent of the HTTP framework)
   ├── TilesetRegistry: id → Source (resolution, lazy validation of tileset.json via core)
   ├── ContentStore (core trait): none | memory | memory over disk (tuile-storage-foyer) | edge cache
   └── Storage (trait): LocalFs | ObjectStore (S3/GCS/R2 via the object_store crate)
```

The service logic is written ONCE, framework-agnostic: `async fn get_tileset_json(...)`, `async fn get_content(...)` functions taking `&dyn Storage`, `&dyn ContentStore` and returning a `ServiceResponse { status, headers, body }` type. axum and worker are only adapters. This is what makes the Workers target trivial instead of a fork.

## Routes

| Route | Behavior |
|---|---|
| `GET /healthz` | 200, version, uptime |
| `GET /tilesets` | list of registered tilesets (JSON) |
| `GET /tilesets/{id}/tileset.json` | from Storage; `Cache-Control: max-age=60`; ETag |
| `GET /tilesets/{id}/{path...}` | content (glb/b3dm/subtree); cache→storage; `immutable, max-age=31536000`; sha256 ETag; Range supported; correct Content-Type (`model/gltf-binary`, etc.) |
| `GET /metrics` | `metrics` feature: Prometheus counters (cache hits/miss, bytes served, latencies) |

CORS: permissive by default (`*`) because the consumers are third-party web viewers; restrictable via config.

## Configuration

Minimal CLI + optional TOML file:

```bash
tuile serve ./data                          # fs, NoopCache, :8080
tuile serve s3://bucket/prefix --cache lru --cache-budget 1GiB
tuile serve ./data --cache disk --cache-dir /var/cache/tuile --port 9000
```

```toml
[server]      port = 8080, cors = ["*"]
[cache]       kind = "lru" | "noop" | "disk", budget = "512MiB", dir = "..."
[[tilesets]]  id = "demo", source = "s3://bucket/demo/"
```

Principle: zero mandatory config — `tuile serve <dir>` must work immediately, auto-discovery of the directory's `tileset.json` files (each subfolder containing a tileset.json becomes an id).

## Cloudflare Workers target (`cloudflare` feature)

- `worker` crate, built via `worker-build`. The shared Service is compiled as-is (it is wasm-clean as long as Storage/Cache are).
- Storage: R2 binding. Cache: `NoopCache` by default (the Cloudflare CDN + immutable headers do the work); Cache API as an option.
- No DiskCache nor persistent MemoryLru (ephemeral isolates) — this is exactly the "cache removable depending on the runtime environment" case.
- Ship `examples/cloudflare/`: wrangler.toml, end-to-end instructions (create R2 bucket, upload fixture, deploy, consume from a standard web viewer).

## Explicitly out of scope

The server NEVER depends on `tuile-usd` and exposes no USD route. It serves the 3D Tiles standard, period. USDZ export lives in the `tuile-usd` lib/CLI (see 13-crate-usd.md); if an HTTP export service ever becomes necessary, it will be a separate binary composing the lib — never a feature of the tile server.

## Security and robustness

- Path traversal: the `{path...}` are resolved WITHIN the tileset prefix, rejection of `..`, strict validation. Dedicated test.
- Limits: configurable max response size, storage timeout, simple per-IP 429 as an optional feature (not in v1 core).
- Never panic on network input: everything is `Result`, errors → clean status codes (400/404/413/502).

## Tests

- Streaming: end-to-end session on a fixture (Retarget + ViewerState → reception of Select/Content consistent with the local traversal on the same camera — parity tested programmatically); the session's budget within the declared memory, its ledger exact from the `Ack` bytes; cancellation; session timeout; malformed messages → clean Error, never a panic.
- Integration (native): ephemeral server on the fixtures, assertions on status/headers/ETag/304/Range/CORS/path traversal.
- Consumer conformance: `tests/html/` pages (the main open-source 3D Tiles web viewers, loaded from a CDN) pointing at localhost — documented manual verification, to run before each release.
- Cache: exact LRU budget, hit/miss, Noop passthrough, key includes the tileset's ETag (invalidation if the source changes).

## What serves today (shipped)

None of it is `tuile-server`, and none of it serves 3D Tiles tilesets; each is the serving half of something the workspace needed.

- **`tuile-tile-server`** — the source-tile store: terrain and imagery tiles as their source delivered them, kept once in PMTiles archives per zone and per layer on any object store, written as deltas in memory and compacted in stream; `TileService` fetches upstream once, stores, serves, keeps the hot tiles and the absences in memory. Used by `tuile-bake` and the film renderer. This is the storage-and-cache side `tuile-server` would reuse.
- **`tuile-repository` + `tuile-pack-api`** — the read API over the buckets a film is made from (packs, camera tapes, source tiles, the store's catalog and manifests), written as a function from a request to a reply; `tuile-pack-api` is a native host of a few lines. Objects are served as fixed 8 MiB blocks with validators (`304` on unchanged), many manifests per request. Routes: see the root `README.md`.
- **`examples/heightfield-serve`** — a synthetic relief served as quantized-mesh terrain (`layer.json` + `.terrain`) and XYZ imagery over plain HTTP, with CORS and optional TLS: the reference for a server that makes its own maps, and the token-free source for every viewer.
- **`examples/catalog-proxy`** — holds a connector's token server-side and answers its catalog's endpoints and tiles for a web page or an APK that must not carry it.
- **`tuile-metrics`** — the core's counters on a Prometheus endpoint.
