# A film made in a page

*Exploration, 2026-12-27. Written from the code at `c1398da8`; nothing here has been compiled or measured yet. Figures marked (est.) are computed from sizes in the code, the others are constants of the code.*

A scene document goes in, an MP4 comes out, and no server renders anything:
bake, film renderer, encoder and join all run in the browser. It is the film
engine, not a capture of the viewer: a frozen pack, then a render that is
exact or an error.

**The rule above the others: the bake and the film renderer are written once.**
The same code makes the film on a Mac, on a farm and in a page, and a host moves
between them without touching its film. A shell holds only what truly differs:
files or range requests, tokio or workers, the encoder, the device's creation.
Mac and farm share one shell. No `cfg(target_arch)` in the logic of the bake or
of a frame: it may gate a shell's module, or an async trait's `Send` bound, and
nothing else.

## 1. Shared part and shells, crate by crate

| crate | shared, in wasm and native | native shell (Mac and farm) | page shell | today |
|---|---|---|---|---|
| `tuile-core`, `tuile-planetary`, `tuile-terrain`, `tuile-atmosphere`, `tuile-scene`, `tuile-overlay` | all | — | — | shared already; the viewers use them |
| `tuile-bake` | `engine`, `tile`, `stages`, `watch`, `shed`, `drawer`, `cancel`, and the driver | `session` (runtime, pool, time limit, environment), `globe`'s clients, tiles, files, binary | in `tuile-web` | step 2 cuts the core out; step 3 makes the driver one (section 3) |
| `tuile-pack` | all; where a payload rests is the caller's (`Spill`) | a file | none (`NoPayload`) | done in step 2 |
| `tuile-film` | cut, cursor, stitching, looks, overlays, the job | — | — | shared; in CI's wasm list |
| `tuile-film-gpu` | the passes, **and the frame loop, once moved there** | — | — | passes shared; no page runs them since 2026-10-17 |
| `tuile-film-native` | — | device, encoders, sources over buckets and disk, services | — | **holds the frame loop**: `render::render`, 1 150 lines |
| `tuile-repository` | `Objects`, archived tiles, digests | buckets, disk | ranges and Cache Storage, in `tuile-web` | the seam exists |
| `tuile-mp4` | `Muxer`, sample tables, the join's checks | files | `Blob`s | the join opens files itself |
| `tuile-farm` | — | production, receipts, retries | — | native, and stays |
| `tuile-web` | — | — | fetch, workers, encoder, device | fetch and decode workers exist |

**The largest piece of work is the frame loop.** `render::render` reads the
store, builds and enters tiles, composes drapes, stitches, lights, draws, reads
back and lets go, all in one function of a native crate. Nearly all of it is
logic a page needs as it is. What ties it to a machine is little: the adapter
from the environment, `device.poll` after a batch and in the readback, the
threads of `ahead::Workers`, `Instant`, and `Film`/`Sources`, already over
`Objects`. It moves to `tuile-film-gpu` as `film.rs`, cut into functions, and
is handed:

| handed in | native | page |
|---|---|---|
| a device and a queue | adapter chosen by the environment | the page's adapter |
| `Objects`, the store and the packs | buckets, disk cache | ranges, Cache Storage |
| `Offload`, the reading ahead | threads | `Portable` jobs to workers |
| `Turn`: the GPU's callbacks brought in | `device.poll` | nothing, the browser does it |
| `Sink`, made async | VideoToolbox, NVENC, rav1e | WebCodecs, rav1e |
| `Overlays`, `Observer` | the host's | the host's |

A readback becomes "map, take a turn, await": one path. A sink says which
picture it takes: planes, or the GPU's own texture where the encoder reads it.

### Duplicates, and which copy goes

| what | copies | stays |
|---|---|---|
| the frame loop | `render::render`; the old page's `FilmWorker::next` (removed) | the native one, moved |
| a tile built from the store | `render.rs` (made ahead, and made here); the old `StoreSide::build` (removed) | the native one, moved |
| a drape graded without the GPU | `render.rs` and the old `worker.rs`, texel by texel; `tuile-radiometry` has the field's own | one function in `tuile-radiometry` |
| the sRGB curve | seven or more places in `render`, `meter`, `reference`, `radiometry` | `tuile-radiometry`'s |
| RGBA to I420 | `encode::rgba_to_i420` on the processor, `FilmGpu::encode_i420` on the GPU | the GPU's for a film; the other only for pictures that never were on a GPU, a test holding both equal |
| rav1e set up | `sink::Av1Film`, `live::Av1Live`, the old `soft.rs` (removed) | one configuration, shared by file, live and page |
| the cut | `farm::produce::plan`, `tuile_film::slice` | `tuile_film::parts`: done |
| the join | `film::join_pieces` over files, the old page's `join` through `Muxer` | one table builder; the bytes come from files or blobs |
| cached reads | `source.rs` (`Held`, `Cache`), the old `store.rs` (removed) | two shells of `Objects`, on purpose |
| `GlobeOptions` | four equal literals in `bake/globe.rs` | one function |

## 2. What the bake touches, by function

| where | touches | side |
|---|---|---|
| `Live::frame` (convergence, finishing) | tokio `block_on`, `JoinSet`, `timeout`; rayon; progress clock | **split**: `engine.rs` keeps the convergence, the shell keeps the bound and the pool |
| `Live::from_parts` | a runtime, a server thread, the environment | shell; the engine returns the server as a future |
| `finish_dressed_as`, `dress_for`, `refs_of`, `Frame`, `TextureMemo` | nothing (the memo's size came from the environment) | core, `tile.rs` |
| `Shedding::shed` | rayon, a tokio channel | core, on `Offload` |
| `GroundDrawer` | rayon; one variable of the environment | core but for the variable |
| `bake_frames` | three threads, channels, `Instant`, a spill file | shell; its decisions are core, `stages.rs` |
| `write_in_order` | the pack's file | order and records are core, the file is the shell's |
| `Cancel` | `tokio::sync::Notify`, which needs no runtime | core |
| `settle`, `memory`, `progress`, `local_store`, `tape`, `tiles`, `open`, `substitute`, `packed`, `main` | threads, files, network, clocks | shell |
| `globe` | HTTP clients, tokens, a decode pool, the environment | shell; its source-agnostic half (four copies of the same `GlobeOptions`) becomes core in step 3 |

## 3. The cut, and the executor

No new crate: core and shell are modules of `tuile-bake`, and step 3 puts the
shell's behind `cfg(not(target_arch = "wasm32"))`.

```text
          core: no file, clock, thread, runtime, environment
          engine.rs   frames converged on the server's messages
          tile.rs     one tile finished
          stages.rs   select (in order) -> make ready (any order) -> write (in order)
          watch.rs    says what it is at; the shell stamps it
   native shell                                    page shell
   session.rs, globe, tiles, files                 one worker a part, in tuile-web
```

There is no new executor trait. Four things that exist already cover it:

| need | trait | machine | page |
|---|---|---|---|
| CPU work | `tuile_core::offload::Offload` | the finish pool (rayon) | `Portable` jobs to `tuile-web`'s decode workers, else inline |
| loads | `runtime::Spawn` | `Spawn::Tokio` | `Spawn::Inline`, the browser's fetches |
| the geometry server | a plain future, `GeometryServer::run` | its own thread | `spawn_local`, with `with_breather` and `with_clock` |
| a frame's time limit | the caller's | `tokio::time::timeout` | a timer |

An identity finish (what a page bakes) names a tile and composes nothing: it
runs inline. The decoding is what goes to the workers, as it does in the viewer.

**One driver.** Step 2 leaves `bake_frames` as it is, three threads around the
shared stages, so that the packs can be compared with nothing else changed. A
page cannot run it, and a second driver would break the rule. Step 3 replaces it
with one async driver in the core (`driver.rs`): it converges a frame, submits
its tiles to `Offload`, writes what is ready in order, and never has more than 8
frames waiting. It asks its shell for each frame through one private trait,
`Shots`. The machine blocks on it inside `bake_frames`, whose signature and
`PoseSource` stay as they are: a host's pose source is asked between two frames,
on the thread that has the session, as before. A page polls the same driver
beside the geometry server, in one future (`hosted::bake_over`), with every pose
known before the bake: a scene document gives them (`ResolvedScene::view_at`),
once its ground clearance has been asked (`ground_wanted`, `over_ground`).

## 4. The store seen from a page

- **Read**: HTTP ranges, over the same sources as the viewer, composite
  terrain included, through `tuile_planetary::Sources`.
- **Kept**: Cache Storage, by address and validator, under a Web Lock so that
  the parts fetch each block once. The browser may evict it at any time.
- **Never written**: a page has no tile store to publish into.
- **By reference**: the pack names each tile and the digest of its bytes
  (`Content::References`, `Finish::Identity`) and holds no payload, so it needs
  no spill (`NoPayload` refuses the first byte). The render reads the same
  tiles again and checks the digests. Evicted: fetched again. None: an error
  naming the tile, never a hole. **Other bytes**, the source having renewed the
  tile since the bake: today the native render counts them (`Done::renewed`)
  and draws them all the same. Decided: an error that names the tile, on both
  executors. Whoever drives the parts bakes and renders that part alone again,
  once; only a second failure ends the film. It is a commit of its own, and a
  native film feels it: one that passes today with a count in its log bakes a
  part again, or stops.

## 5. Several parts, one film

**The cut belongs to the film, not to the machine** (decided). A bake remembers what its
frame before chose (`refine_hysteresis`, 0.15), and a pack's first frame has
none before it. Two different cuts can therefore select different tiles near a
cut, and nothing bounds for how many frames. The removed page cut a film by its
number of workers (`tuile_film::slice`): it rendered packs already baked, so
that was harmless. Baking in the page makes it wrong.

The rule is now `tuile_film::parts::lanes(frames, pack_frames, part_frames)`,
moved out of `tuile-farm`, which calls it; `slice` had no caller left and is
gone. The default is the farm's: 450 frames. How many parts run **at once** is
a separate number and changes nothing in the pictures.

- **One look.** Decided once for the film and handed to every part, as the
  farm's engine does: the sun placed at the film's first frame, the night
  lights' plan, the film's grade, the sea's anchor.
- **Encoder**: chosen once, then asked of every part; each part starts on a
  key frame and its groups of pictures are closed.
- **Join**: codec records compared (`Codec::check`), samples copied, nothing
  encoded again.
- **Retry**: a part is a function of the job and its frames. A failed one is
  made again alone, three tries as on the farm; the others are kept.

**How many at once.** The least of: half the cores; four (they share one GPU
and one hardware encoder); and half of `navigator.deviceMemory` over a part's
peak. That property is absent outside Chromium and never says more than 8:
absent, it is taken as 4. No browser says how much GPU memory is free, so the
first part runs alone and its peak is measured before others start. An
allocation refused, a device lost or an encoder that will not open lowers the
number by one and remakes that part; at one, it is the film's error.

**Proof**, on synthetic tiles: the same film with 1, 2 and 3 parts at once
gives the same packs byte for byte and the same pictures before encoding, on
one device; the joined file decodes from every join; a part made to fail is
made again and the others are not. A hardware encoder may give different bytes
for the same pictures, so the MP4s themselves are not compared.

## 6. Memory

| stage | what holds memory | bound |
|---|---|---|
| bake, wasm | decoded terrain and imagery caches, 512 tiles each; imagery at 256² RGBA8 is 128 MiB | about 250 MiB (est.) |
| | frames selected and not written: 8 | tile names only |
| pack | records: 82 128 bytes for the 12 frames of `bake_identity` | a few MiB for 450 frames (est.) |
| render, wasm | meshes entering, 48 tiles built at once | under 100 MiB (est.) |
| render, GPU | 2 048 imagery textures: 512 MiB; drapes and meshes of the selection | 1 GiB (est.) |
| | picture targets at supersample 2, about 25 B a sample | 200 MiB at 1080p, 800 MiB at 4K (est.) |
| encoder | 4 pictures queued | 50 MiB at 4K (est.) |
| part encoded | 15 s at 20 Mb/s | 38 MB, kept as a `Blob` |

**Peak for one part (est.): 0.4 GiB of wasm and 1.2 GiB of GPU at 1080p,
1.8 GiB of GPU at 4K.** The bake is over and dropped before the render starts,
so the two do not add. The wasm peak does not grow with the film's length. The
imagery textures are the lever: 2 048 is the farm's figure, and the page's has
to be derived from what a frame draws. This only costs reading a tile again.

`Muxer::finish` holds a film twice: 3 GB for ten minutes at 20 Mb/s. The page
instead writes the head from the sample tables and makes one `Blob` of the
head and the parts, in order: no copy in wasm.

## 7. One job, here or at a distance

```text
job = scene document + render settings (size, rate, supersample, eyes, codec asked) + layers (section 8)
                 |  cut by tuile_film::parts
     +-----------+-----------+
  the page's workers      a farm       start(job) -> running: progress, cancel, result
```

The job is data in `tuile-film`. The executors share one interface; the caller
picks one, and neither the document nor the job says where. Progress is
frames baked, rendered and encoded, by part; the result is the film and the
digest of each pack. `tuile_farm::produce::Host` (bake a stretch, render a
stretch) is nearly the farm's half.

**For both to give the same film:**

1. The packs are the same, byte for byte. That takes the same engine version;
   the same settings, with no environment variable read (a bake reads
   seven that change what a pack holds, `TUILE_MAX_SSE` first: the job must
   state them and win); the same layer
   names in the pack, derived from the source and not from the store; and
   mathematics with the same bits. The last is **not true yet**: section 9.
2. The sources answer both with the same bytes. A source renewed between two
   bakes gives other digests; that is reported, never hidden.
3. A source only this computer has is refused by the farm, **by its name in
   the document**, before anything starts: a file picked in the page, a `blob:`
   or loopback address, a catalogue entry or credential the farm was not given.
   The reverse holds: a source without cross-origin headers is refused by the
   page, by name.

**What may differ:** the GPU's rounding, and the encoder (a farm may write HEVC
10 bits, a page usually H.264 8 bits). **Starting bound**, on the pictures
before encoding: mean difference at most 1/255 per channel, at least 99.9 % of
pixels within 2/255, the rest only along silhouettes. After encoding, each
film at least 40 dB of PSNR against its own pictures. These are a starting
proposal: the bound a test holds is set from the first measurement on two GPUs,
with its reason beside it.

## 8. A host's fixed layer on each picture

**What exists.**

- `OverlayMesh`: coloured triangles in the world, f64 origin, no texture. Laid
  after the tone and before the output curve, through the supersampling filter.
  A title can be faked with triangles held before the eye
  (`OverlayDepth::Always`); a logo's image cannot.
- `OverlayEyes`: which eye draws a mesh. The pack holds no overlay.
- `Overlays`, asked frame by frame, and `serve::OverlayFactory`, which makes
  them on the farm from the host's own order.
- `tuile_farm::composite`: a still or a clip laid over a *range* of the encoded
  film, which decodes and encodes that range again. Full view, not placed.
- The scene language designs `space: screen` with `text`, `picture`, `card`
  (plan step S13e). Not built.

**Proposed**: one more method on `Overlays`, empty by default.

```rust
/// What is laid flat on `frame`'s picture, back to front.
fn picture(&mut self, frame: u32, size: PictureSize, out: &mut Vec<PictureLayer>);

pub struct PictureLayer {
    pub place: Place,        // fractions of the picture, lines (1/1000 of its height)
    pub opacity: f32,
    pub eyes: OverlayEyes,
    pub shows: Flat,
}
pub enum Flat {
    /// sRGB, premultiplied. The same `id` is the same pixels: sent once.
    Pixels { id: u64, width: u32, height: u32, rgba: Arc<[u8]> },
    /// Triangles in the layer's own square, a colour a vertex.
    Drawing(FlatMesh),
}
```

`tuile-film-gpu` draws them in one pass on the finished picture, after the
output curve and at the output size, before the conversion for the encoder: a
logo's colours come out as given and a clock is as sharp as the picture. In
stereo each eye gets the layer at the same place, at the screen's depth.

- **In a page**, the host gives a function of the frame that returns an
  `ImageBitmap` or pixels. Called once per frame, by frame number, never by the
  time of day: a part made again asks again and must get the same.
- **On a farm** a page's function cannot travel. The job carries the layers as
  data: spans of frames, places, pictures named by digest. A page's function
  can be run beforehand to make those. A farm host with its own Rust code goes
  through `OverlayFactory`, as today.
- **Cost**: a layer is as big as its rectangle. A clock of 400 × 80 redrawn
  each second is 125 KiB a second; a full 4K picture redrawn each frame is
  32 MiB a frame.
- Layers are in the film's key, not the pack's: a corrected title renders again
  and bakes nothing. S13e's `screen` layers would compile to this.

This reverses a decision of 2026-11-14 (`compositing-at-the-join.md`):
pictures are laid at the join, "never in the render". Section 11.

## 9. Risks

| risk | why | answer |
|---|---|---|
| wasm and native packs differ | `hypot`, `log2`, `exp2` come from the platform. What reaches a pack by reference: the traversal's memory (`FootprintKey`), the imagery level of a rectangle (`raster.rs`) and of a tile (`planetary/lib.rs`). What does not, and stays: preloading (`pose.rs`), the sun's map (`sun_map.rs`), a skirt's depth (`mesh.rs`) | `libm` for the first, as `geo` does. It may move the last bit natively: `bake_identity` decides, and a moved digest is reported before going on |
| a tab's memory | 0.4 + 1.2 GiB (est.) for one part at 1080p, and other tabs count | one part at once is always enough; the page's own texture bound |
| Cache Storage evicted mid-film | the browser's right | fetched again, digest checked |
| a tab in the background | timers slowed to one a second or less | work driven by messages, not timers; measure |
| step 2 not compiled | about 2 900 lines moved | first thing to run |
| moving the frame loop | every film made on a Mac or a farm goes through it | a move with no change first, its own pull request, the native GPU tests before and after; then the turn, the sink and the clock |

## 10. What a page cannot do

Write to a tile store; read a source that refuses cross-origin requests; hold a
service's secret; know the free GPU memory; survive its tab being closed (parts
done are lost unless kept in the origin's private files, not proposed here);
make spatial (MV-HEVC) films; promise that a hardware encoder gives the same
bytes twice. Without WebGPU there is no film, and the page says so. Without a
WebCodecs encoder for the size asked, rav1e in wasm (AV1) takes over: much
slower, and said before starting.

**Taken back from the removed page** (`a14cc95f^`, `3c38b82e^`): a worker a
part with its own device, canvas and encoder; the codec list tried through
`isConfigSupported`; `avc` format, `quality` mode, a key frame first then every
2 s, at most 4 pictures queued; the I420 path to rav1e; `createImageBitmap`
straight to textures; cached blocks under Web Locks; the join refusing a codec
record that differs; one grade for all; stop by ending the workers.
**Aged**: it baked nothing; it cut by worker; its
`tuile-film-gpu` calls are of 0.7.1 (no stitching, air, overlays, 3D Tiles); it
held every part and the film in memory; one failed part lost the film; its
server API, projects and interface do not come back, nor does the crate.

## 11. Order of the pull requests, and what is the owner's

1. This note.
2. The bake's core apart from its shell, native, packs unchanged; the cut in one
   place.
3. The core in wasm: the one driver, `libm`, `GlobeOptions` once; the same pack
   natively and under node; CI's wasm list. Apart, each its own commit: one
   implementation of the functions whose result enters a pack, and the error of
   a renewed tile.
4. The frame loop moved to `tuile-film-gpu`, native only, then handed its
   device, turn, sink and offload; native films unchanged. A pure
   move first, proven by the film's tests and the GPU tests; any change after
   it on its own.
5. The film in the page: `tuile-web`'s shell, several parts, join, refusals;
   `examples/film-web` on synthetic tiles.
6. The npm surface: `renderFilm(job, { on })`, typed and documented.

The farm behind the same interface, then the flat layer, come after, each its
own pull request, once agreed. No new crate: the job goes to `tuile-film`.

**Acceptance**: one test, one scene document, each shell. It bakes and renders
the same few frames through the native shell (run on a Mac and on a farm's
Linux) and in a headless browser, and compares the packs' SHA-256, equal, and
the pictures before encoding, within the bound of section 7. CI's runners draw
with a software GPU: a real one needs the on-demand GPU workflow, and CI has no
Mac GPU run that this note could find. The packs' half needs no GPU and runs on
every pull request.

**Decided:** the cut is part of the film (section 5); a tile renewed since the
bake is an error, the part made again once (section 4); the bound between two
GPUs is set from a first measurement (section 7).

**For the owner to decide:** the layer in the render, against the decision of
2026-11-14. Recommended: yes for fixed layers (nothing is encoded twice, and a
page has no uncompressed film to work on), keeping the join for clips over a
range. Nothing is built on it before the answer.
