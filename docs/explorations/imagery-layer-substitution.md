<!-- SPDX-License-Identifier: MIT OR Apache-2.0 -->
<!-- Copyright (c) lapoule.dev -->

# Imagery layer substitution — a fallback specification by zoom gap

Status: design and implementation, 20 Nov. 2026 (Laurent: *"tuile doit avoir la
capacité de charger une layer à la place d'une autre en fonction de son écart de
zoom"*; precised the same day: the behaviour is **optional**, a fallback
specification a host declares, and everything it does is measured).

## 1. What it is for

Some imagery sets are not one acquisition. Their coarse levels come from another
mosaic, with other colours: the near ground is one picture and the far ground,
drawn from the coarse levels, another. A server can publish a **derived layer**
that rebuilds a coarse level from the finer one below it (a level-`z` tile is the
2×2 linear-light downsample of the four level-`z+1` tiles; absent where a child is
absent). Drawn far away, that layer keeps the near colours.

So a client wants **near tiles from the source layer and far tiles from the
substitute layer**. tuile must be able to draw an imagery layer's tiles from a
substitute layer depending on how far, in levels, a tile is from the finest
imagery drawn near the camera.

Nothing here names a provider or a server. A substitute is *any* imagery source
tuile knows (a URL template, a catalog entry, a repository source); the derived
"+1" layer is one possible substitute.

## 2. Optional, and declared: a fallback specification

**The default is no substitution.** tuile behaves exactly as before — the same
requests, the same decisions, byte-identical goldens — and nothing in tuile
expects a substitute layer to exist. Not everybody has a server offering one.

A host activates it by **declaring a fallback specification**: a value, in the
Specification vocabulary of the eviction/prefetch decider
(`budget-eviction-prefetch-spec.md`, §3): integers only, `Eq + Hash`, validated
once, with a serial query form, recorded as a step input, replaceable while
running. Removing it (the empty specification) returns to the default.

```rust
/// tuile_budget::fallback
pub struct FallbackSpec { pub rules: Vec<FallbackRule> }   // empty = none

/// "Dress layer `layer` from its substitute where the tile is at least `gap`
/// levels coarser than the reference level."
pub struct FallbackRule {
    pub layer: LayerId,       // the layer it applies to (a base layer)
    pub gap: u32,             // G: levels below the reference level, ≥ 1
    pub hysteresis: u32,      // H: levels of hysteresis, on the reference and per tile
    pub failures: u32,        // consecutive failures before backing off
    pub backoff: Micros,      // first back-off; doubles, capped at 64×
}
```

- Serial form: `layer=0&gap=4&hysteresis=1` (one rule; several rules joined by
  `;`), the same grammar style as `tuile://budget?…`. `FallbackSpec::from_query`
  and `to_query` round-trip; `validate()` bounds every number (`1 ≤ gap ≤ 16`,
  `hysteresis < gap`, `≤ 8` rules, back-off ≤ 10 min).
- It is a **composable rule the decider evaluates**: when its spec gains a
  `fallbacks: FallbackSpec` field (once `spec.rs` lands on `main`), the rules move
  there unchanged. Until then the host hands it to the session with
  `ClientMessage::Fallbacks(FallbackSpec)` — a message like `Pressure` or
  `Retarget`, in order with the views, recorded with the step events
  (`BudgetEvent` stream), so a session replays.
- The rule is evaluated by `tuile_budget::fallback::FallbackState::apply`, a pure
  function of the spec, the need, the step time and its own state — no clock, no
  float that is not quantised: the same everywhere (native, wasm).

A **substitute source** is separate from the rule: it is given to the loader that
can fetch it (`GlobeOptions::substitute`). A loader with no substitute source
reports none in `DrapeReach::substitutes`, and a rule over a layer that has no
substitute changes nothing. So a host may ship the rule and the source together
(the usual case) or the source alone, switched on later.

## 3. The model: which resource a tile wants

The choice of layer is **an input to the want computation**, not a mode. A tile's
need lists the imagery layers it wears (`ImageryNeed::layers`, one `LayerReach`
per layer). A rule rewrites a far tile's entry for `layer` into the entry of its
**substitute layer** — `layer.substitute()`, `LayerId(layer.0 | 0x8000)` — before
the budget reads the need. From there on everything is the budget's ordinary
machinery:

- the substitute drape is its **own resource**,
  `ResourceId::Drape { tile, layer: L.substitute(), level }`: its own identity in
  the arena, the ledger, the GPU pool (`ImageryLayer::source` carries the
  substitute bit, so `(source, coord)` differs) and the drape identity (the layer
  is mixed in). It is charged, evicted, refreshed (its own layer epoch) like any
  drape;
- a layer id with the bit set sorts **right after its base layer** (`LayerId`'s
  order is `(base, substitute?)`): the stacking order of overlays is untouched.

### 3.1 The reference level

The **reference level** `R` of a layer is the finest imagery level drawn near the
camera: the maximum, over the tiles **drawn** this step (`Membership::Drawn`) that
wear the layer, of the level the tile needs **at scale 1** —
`imagery::needed_level(None, footprint, clamp)` on the unrelaxed footprint,
clamped to `[pinned_level, terrain_level + imagery_cap] ∩ [0, source max]`.

- The footprint is the one the need already carries: the finest any view gives the
  tile (spec §13.3). So `R` is defined over all the views of the session at once —
  both eyes of a stereo pair, which see the same near ground. A tile near *any*
  eye is near.
- Unrelaxed, so a pressure relaxation (which coarsens every tile together) does not
  move a tile from one layer to the other.
- Integers and comparisons against powers of two only (`needed_level`): no `log2`,
  the same level on every platform.

A tile's **gap** is `R − ℓ(t)`, `ℓ(t)` its own level computed the same way.

### 3.2 The rule, and its hysteresis

`G = gap` (**default 4**): a tile is drawn from the substitute when its gap is at
least `G` — its texels are at least `2^G` (16×) larger than the nearest ground's,
far enough out that it is a band of distant ground, never the ground under the
camera. `G` is a configuration number, not a switch: a larger `G` substitutes less
of the view, `G = 1` everything but the finest level.

Two hystereses, both `H = hysteresis` levels (**default 1**):

- **On `R`.** `R` rises at once when the measured maximum `m` rises, and falls only
  when `m < R − H` (then to `m`). A camera hovering where the nearest tile hesitates
  between two levels keeps one `R`.
- **Per tile.** A tile enters the substitute at `gap ≥ G` and leaves it only at
  `gap < G − H`. A tile at the boundary does not alternate.

**Batch has no hysteresis**: a film's choice is a function of its frame
(`R` = the near level of that frame, entry exactly at `gap ≥ G`), so a frame
baked twice, or out of order, names the same tiles.

Further limits, all in favour of the source:

- **The floor is never substituted** (`level ≤ pinned_level`): the pinned floor is
  the guarantee against black ground and must not depend on an optional server.
- A tile whose level is past the substitute's own `max_level` keeps the source.
- A tile that wears no level (no imagery need) is untouched.

### 3.3 Never black ground

The fallback chain is the budget's and stays whole:

- **A tile waiting for its substitute is dressed by whatever is held**: its own
  source drape, or an ancestor's drape *of either layer of the family*.
  `best_drape_for` ranks the candidates of the base layer and its substitute
  together — the ordinary rank (coarsest at or above the need, else sharpest,
  nearest owner) — and the wanted layer wins a tie. Without a rule no substitute
  drape exists, so every answer is the one it was.
- **New before old.** While a tile switches (source → substitute or back), it
  wears the drape it had until the drape it now wants is drawable — the same
  "stand-in from the family" rule — and the old one is kept from eviction because
  it is drawn. The want for the new drape is made (a stand-in from the other layer
  of the family is always "off" in `tile_wants`), so the switch completes.
- The floor drape under every drape comes from the **source** layer (see §4).

### 3.4 Absent and unreachable substitutes

- **Absent (404, or the provider's "no imagery" picture).** Exactly like an absent
  tile: the loader stands on the substitute's parent, then its parent, up to the
  substitute's minimum level, and the drape is composed from that ancestor. If the
  whole substitute ancestry is absent, the mosaic tile is left out and the
  **source floor** under the drape covers the ground. **The source layer is not
  retried for that tile** — the rule said "substitute here", and a mosaic of two
  acquisitions inside one tile is the patchwork the substitute exists to avoid; the
  floor is the safety net, not a retry. Counted:
  `tuile_layer_ancestor_fallbacks_total{layer_role="substitute"}`.
- **Unreachable (a transport error, not an answer).** The drape load fails, the
  tile keeps what it wears (never black), and the budget's retry back-off applies.
  The fallback state counts consecutive failures of substitute drapes; after
  `failures` (default 3) the rule is **suspended** for `backoff` (default 5 s,
  doubling to 64× while it keeps failing): tiles return to the source, so an
  unreachable substitute never degrades the default path. The first success
  resets the count. Counted: `tuile_layer_backoffs_total`,
  `tuile_layer_fallback_suspended`.

## 4. The loader

`tuile_planetary::GlobeOptions::substitute: Option<SubstituteImagery>` — an
`Arc<dyn ImageryProvider>`, any provider: a URL template, a catalog asset, a
repository source, wrapped in the host's cache like the source. The loader keeps
a second **lane** for it: its own decoded cache, its own in-flight table, its own
provenance entries, its own generation. `load_drape(tile, L.substitute(), level)`
composes from that lane: the mosaic from the substitute, the floor from the source
(the pinned floor is one set of tiles, already held). `holds()` asks the lane's
store for its tiles. `drapes()` reports, beside the layers, the substitute's reach
(`DrapeReach::substitutes`).

No substitute configured: the lane does not exist, `substitutes` is empty, and not
one request goes to any substitute (tested).

## 5. Surfaces

| Host | Where | Shape |
|---|---|---|
| Viewer config file | `[[ion.imagery]]` keys `substitute = "<key of another layer>"`, `substitute_gap`, `substitute_hysteresis` | the substitute is another layer of the list — a catalog asset or a URL template (§5.1) — stored under its own namespace |
| Web options (same code as desktop) | `sources.imagery[i].substitute = { "layer": "<key>", "gap": 4, "hysteresis": 1 }` | the referenced layer may be a catalog asset or a URL template, with its `token` (§5.1) |
| A host's catalog (`ViewerHost::imagery`) | `ImageryChoice::with_substitute(SubstituteChoice { asset, cache, gap, hysteresis })` | — |
| Viewer at runtime | steering `tuile://fallback?gap=4&hysteresis=1`, `tuile://fallback?show=off`; switching layers sends the new layer's specification | a `ClientMessage::Fallbacks` on the stream; web crosses the worker wire (tag 8) |
| Bevy | `GlobeSources::substitute: Option<Substitute { imagery: ImagerySpec, rule }>` | resolved like the imagery; the rule sent before the first view |
| Bake / film | `--substitute <file>` on `tuile-film-produce` and `tuile-bake` (§5.3); in the library `GlobeConfig::with_substitute(SubstituteSource, rule)` — a catalog asset resolved through the host's `Sources`, or a URL template fetched over the bake's own HTTP — and `SessionConfig::fallbacks` | the session sends the rule before the first frame |

The film path names substitute tiles **by reference**: a pack's `ImageryRef` whose
`level` has bit 7 set (`StoreTile::SUBSTITUTE`) is a tile of one of the scene's
**substitute** imagery stores, with its digest from the substitute lane's
provenance. Levels are below 32, so bits 5 to 7 were free: bit 7 says
"substitute", bits 5–6 (`StoreTile::SUBSTITUTE_INDEX`) say **which** — its place
in the header's ordered list `substitute_layers`, which names each substitute's
store layer. Substitute 0 is `0x80 | level`, the encoding this section always
had. The list is written only when it is not empty, so a pack baked without a
substitute is byte-identical; a second substitute (a ladder, Bing+1 then Bing+2)
is index 1 of the same list, with no other change of format. The engine has one
lane today, so a bake names substitute 0 only.

`Pack::imagery_store_of(tile)` says the layer and level a tile is read at;
`tuile_film::by_layer` splits a stretch's tiles by layer, and a render by
reference (`tuile-film-native`) reads, prefetches and lists as absent each
substitute tile in its own layer, on that layer's grid. A tile of a substitute
the pack names no layer for is refused (`FilmError::NoSubstituteLayer`), never
read from the imagery's. `tuile_film::from_store` reads the level without the
bits and stamps the layer as a substitute.


### 5.1 A substitute from a tile server

A substitute is often not in the catalog that serves its source: a derived
layer made by a tile server of one's own, say. Every surface can name it by its
URL template — `{z}/{x}/{y}`, row 0 at the north edge, on the web-mercator grid
unless `geographic` is said — with the deepest level it serves and, when the
server wants one, a credential.

```toml
[[ion.imagery]]
key = "aerial"
name = "Aerial"
asset = 2
substitute = "aerial-far"
substitute_gap = 4

[[ion.imagery]]
key = "aerial-far"
name = "Aerial, far levels"
template = "https://tiles.example/aerial-far/{z}/{x}/{y}.webp"
max_level = 18
attribution = "© the pictures' owner"
token = "…"                        # optional: secure storage, never the settings
token_header = "Authorization"     # optional: the header it is sent in
```

- **The credential** is one request header: `Authorization: Bearer <token>`
  by default, or the token alone under the header the server names
  (`token_header`; `tokenHeader` on a page). On a desktop or a phone the
  file's `token` goes to the system's secure storage like the section's — the
  Keychain on macOS and iOS, the Keystore on Android, the token file elsewhere
  (refused where that file can hold only one token) — under
  `TUILE_IMAGERY_TOKEN_<KEY>`; the settings keep the layer and its
  `token_header`, which says a token is expected, never the value. A page
  holds its `token` in its source, as it holds its collector's: a token that
  reads these tiles and nothing else, limited by the server by origin and
  rate, and allowed in its CORS answer. The value is never printed:
  `tuile_core::fetch::Credential` withholds it from `Debug`, and errors name
  the layer's key.
- **The format** is told from the bytes: PNG, JPEG or WebP, nothing to set.
- **A 404** is an absence, as §3.4 says: the substitute's ancestry, then the
  source floor. A missing token is said by the layer's key when the layer is
  resolved; a refused one (401, 403) is a failed load, not an absence: the
  tile keeps what it wears and repeated failures suspend the rule (§3.4).
- **Its store namespace** is the template's (`imagery-template-<hash>`): a
  server that changes its pictures under the same template says so by
  changing the template (a `?v=2` it ignores is enough).
- Its number is negative, as every address's is (`crate::open`): from −1000
  down in a file, from −1 down on a page.

Tests: `config_file::tests::a_template_layer_*`,
`import::tests::a_layer_s_token_is_kept_apart`,
`native::configured::tests::a_template_layer_is_answered_with_its_token`
(a local server: the token under its header, a WebP tile, a 404 child),
`web::options::tests::a_template_layer_takes_a_token`,
`tuile_native_fetchers::tests::a_credential_goes_with_every_tile_and_is_never_printed`,
`tuile_core::raster::tests::a_webp_tile_decodes`.

### 5.2 A token that runs out, renewed

Some servers hand their visitors a token that lasts a day. A template layer
can name where its token is handed out instead of giving one:

```toml
[[ion.imagery]]
key = "aerial-far"
template = "https://tiles.example/aerial-far/{z}/{x}/{y}.webp"
token_url = "https://tiles.example/"   # its answer carries the token
token_cookie = "Visit"                 # in this cookie (Set-Cookie, Max-Age)…
# token_field = "token"                # …or this field of a JSON object (expires_in)
token_header = "X-Tile-Token"
```

On a page: `tokenUrl` and `tokenField` — JSON only, since a page does not see
the cookies another site sets (`Set-Cookie` is withheld from scripts); the
issuer must answer the page's origin (CORS), and the tile server must allow
the header.

`tuile_planetary::renew::Renewing` (shared by the viewer and the bake) holds the token **in memory only** — never
in the settings, never in secure storage, never printed — and asks the issuer:

- when it holds none, then **ahead of the lifetime the answer stated** (a tenth
  of it, at most ten minutes, before its end);
- when the server **refuses** the one it holds (401 or 403): one renewal, then
  the tile asked once more. Many tiles refused together renew **once**: the
  others wait for that answer.
- A renewal that fails (issuer down, no token in its answer) is not tried
  again for a pause that doubles from 5 s to 5 min; meanwhile every tile fails
  at once, as an unreachable server's do — an error, never an absence — so
  the substitute rule is suspended and the ground drawn from the **source
  layer** (§3.4). Never a hole.

The issuer is asked afresh each time (no cache, no cookie jar). Counted:
`tuile_credential_renewals_total{outcome}`.

Tests: `tuile_planetary::renew::tests::*` (expiry → 401 → renewal → tiles; sixteen concurrent
refusals → one renewal; issuer down → bounded failure, then tiles again; a
stated lifetime renewed ahead),
`native::configured::tests::an_issued_token_is_renewed_when_it_runs_out` (a
local server: cookie issuer, tokens that run out, issuer down),
`config_file::tests::a_template_layer_names_its_token_issuer`,
`web::options::tests::a_template_layer_names_its_token_issuer`,
`tuile_native_fetchers::tests::an_issuer_hands_out_a_credential`,
`tuile_core::fetch::tests::issued_credentials_are_read_from_a_cookie_or_json`.
Not covered: the browser's issuer end to end (it builds for wasm; no headless
browser test).

### 5.3 A film's substitute

A film names its substitute with **the viewer's own file**: `--substitute
<file>` on `tuile-film-produce` (and on `tuile-bake`'s tape mode) reads a
viewer's `[[<section>.imagery]]` layers as they are. The layer of the film's
imagery asset names its `substitute` and the rule (`substitute_gap`,
`substitute_hysteresis`); the layer it names is a catalog `asset` or a
`template` with its scheme, `max_level`, `attribution` and issuer
(`token_url` with `token_cookie` or `token_field`, `token_header`) — the
vocabulary of §5.1 and §5.2, read by the same code
(`tuile_native_fetchers::template::read_template_keys`), its tiles fetched by
the same provider and renewal (`TemplateLayer::provider`,
`tuile_planetary::renew::Renewing`, moved out of the viewer for both). Every
other section and key a viewer's file holds is left alone. The file is a
path, or `store:<key>`, an object of the run store, as the tape is: a film
job's launcher (`tuile-launch-job film --substitute <file>`, see
`docs/22-film-jobs.md`) refuses a file that carries a token, then puts it in
the run beside the tape and passes its key.

```toml
[[ion.imagery]]
key = "aerial"
asset = 2
substitute = "aerial-far"
substitute_gap = 1
substitute_hysteresis = 0

[[ion.imagery]]
key = "aerial-far"
template = "https://tiles.example/aerial-far/{z}/{x}/{y}.webp"
max_level = 18
attribution = "© the pictures' owner"
token_url = "https://tiles.example/"
token_cookie = "Visit"
token_header = "X-Tile-Token"
```

- **No token is read from the file**: a `token` anywhere in it is refused, by
  its key. A film's file travels to the machines that bake; a layer that takes
  a token names its issuer, and the token is issued at run time and held in
  memory by the bake — never printed, never in a pack, a log or a receipt.
- **Fetched at the bake, never at the render.** The bake fetches the
  substitute's tiles over its own patient transport and publishes them in the
  tile store as a layer of their own — a template's namespace,
  `imagery-template-<hash>`, declared with its grid, tile type and credit; a
  catalog asset's, as the store keeps that asset's. The packs name that layer
  in `substitute_layers`, and the scene digest gains a line for the substitute
  (its layer and the rule) — only when there is one. A bake refuses a
  substitute whose layer the store does not keep. The render takes no
  argument: it reads the layers the pack names.
- **Exact or fail.** A 404 is an absence, as in §3.4 and deterministic in a
  bake: the substitute's ancestry, then the source floor. A refused substitute
  (401 or 403 after one renewal, an issuer that hands out nothing) is a failed
  load, and a bake fails the frame on any failed load
  (`SessionConfig::fail_on_tile_errors`): the part fails and is tried again; it
  never quietly bakes the source's picture in the substitute's place. An
  unreachable one is retried by the patient transport until the frame's
  deadline, which fails it the same way. At the render, a tile a pack names and
  the store lacks fails the part for good, listed with its layer
  (`AbsentTiles`).

Tests: `tuile_pack::tests::a_pack_names_its_substitutes_layers_in_order`,
`tuile_film::cursor::tests::a_substitutes_tiles_are_said_under_its_own_layer`,
`tuile_film_native::source::tests::a_substitutes_tile_is_read_from_its_own_layer`,
`tuile_bake::substitute::tests::*` (the file read; a token refused by its key),
`tuile_native_fetchers::template::tests::a_token_is_refused_wherever_it_sits_and_by_its_key`
(the one rule the bake and the launcher apply), `tuile_farm::launch::tuile::film_tests::*`
(the launcher puts the file byte for byte, puts nothing when it is refused, and passes its key),
`tuile_bake::tape::tests::a_substitute_names_its_scene_and_its_store_layer`,
`tests/substitute_film.rs` (a local server behind a cookie issuer: served,
absent, refused, issuer down). Not covered: a film rendered end to end from a
substitute (the render's routing is tested on its own, not through a GPU
render), the look and grade of substitute tiles (out of scope: a film grade measured on the source's tiles is not fitted to them), and
an extract of a substitute's layer for a farm's render (`serve`: it needs one,
and says so when it has none).

## 6. Budget compatibility (eviction/prefetch decider)

The decider being designed in parallel (`budget-eviction-prefetch-spec.md`) values
resources; it never decides *which* resource a place wants — the need does. A
substitute is a different resource of the same place and content (`c` in §1 of
that spec: "one drape per imagery layer" — the family is one content). So:

- the deficit `need_c(i) − worn_c(i)` reads the **level**, whichever layer of the
  family is worn: a tile wearing its source drape while its substitute loads at the
  same level has no level deficit, and the want for the substitute is made by the
  "stand-in is off" rule above (a layer deficit, not a level one);
- eviction, prefetch bands, protection and law 1 apply to substitute drapes as to
  any drape; the floor (law 2) is the source's.

When `Specification` lands, `FallbackSpec` becomes its `fallbacks` field, its
digest is hashed with the specification's, and `ClientMessage::Fallbacks` becomes
part of `FrameInput::with_spec`.

## 7. Telemetry

One label scheme with the decider's (`observe::labels`): `layer_role`, `level`,
`gap`, `outcome`, `reason`. `layer_role` is a closed set of two values, `source`
and `substitute` — the *role* of a layer, never its name — added to
`tuile_telemetry::resource::ALLOWED_LABELS`. Not `layer`: the tile server labels
its series by layer **name** (`tuile_tiles_*{layer=…}`), and allow-listing that
key would send those names out. Bounded: 2 × 25 levels at most, 2 × 17 gaps.

| Series | Type | Labels | What |
|---|---|---|---|
| `tuile_layer_requests_total` | counter | `layer_role` | imagery tiles asked of the provider |
| `tuile_layer_responses_total` | counter | `layer_role`, `outcome` = `hit` \| `absent` \| `error` | their answers |
| `tuile_layer_bytes_total` | counter | `layer_role` | bytes received |
| `tuile_layer_fetch_seconds_{count,sum,peak}` | timer | `layer_role` | latency |
| `tuile_layer_ancestor_fallbacks_total` | counter | `layer_role` | absent tiles stood on an ancestor |
| `tuile_by_level{series="drapes_source"\|"drapes_substitute"}` | gauge | `level` | drapes drawn, by layer and level |
| `tuile_layer_switches_total` | counter | `reason` = `to_substitute` \| `to_source`, `gap` | substitution decisions, with the gap |
| `tuile_layer_backoffs_total` | counter | | suspensions of an unreachable substitute |
| `tuile_layer_fallback_suspended` | gauge | | 1 while suspended |
| `tuile_layer_fallback_active` | gauge | | 1 when a fallback specification is in force |
| `tuile_layer_reference_level` | gauge | | `R` of the first rule |

Native and web publish the same series through `tuile_metrics::publish`, the
registry and the OTLP encoder (tested against a fake receiver).

## 8. Known limits

- The substitute lane's store presence is not followed by the store log
  (`TileLoader::store_events`): a presence answer about a substitute drape can be
  stale, which costs a load from the wrong quota, never a picture.
- The viewer's switch-progress check reads a tile's imagery generation off its
  source tiles only (a substitute drape's floor is the source's), so a layer
  switch is seen to finish whether or not the far tiles wear a substitute.
- `R` is one per session over all views (§3.1); two views of unrelated places in
  one session would share it.

## 9. Tests

Red first (each reverted behaviour fails its test):

- substitute chosen exactly when `gap ≥ G` (and only for a tile with a substitute,
  above the floor, within the substitute's reach);
- hysteresis: a camera oscillating at the boundary does not flip a tile; `R` does
  not fall on a one-level dip;
- absent substitute → ancestor of the substitute, then the source floor; never an
  empty drape;
- swap source ↔ substitute never leaves a step without a drape on the tile
  (budget simulation, both directions);
- the budget charges substitute drapes separately (`ResourceId` with the
  substitute layer in the ledger, distinct from the source drape);
- default spec: no substitute request at all, decisions digest unchanged;
- activating and deactivating at runtime, in-process (native) and across the
  worker wire (web: `ClientMessage::Fallbacks` round-trips);
- Batch: no hysteresis, a function of the frame; the bake names substitute tiles
  in the pack with the substitute bit.
- an unreachable substitute backs off and returns tiles to the source.

Goldens: unchanged with no substitute configured (byte-identical).
