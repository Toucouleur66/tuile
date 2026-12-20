<!-- SPDX-License-Identifier: MIT OR Apache-2.0 -->
<!-- Copyright (c) lapoule.dev -->

# The terminal viewer and the window viewer: an inventory and a plan

A plan. Nothing here is built by this document. It lists what the window
application (`crates/tuile-viewer`: `native/`, `app/`, `control/`, `menu.rs`,
`steer.rs`, the scripting dictionary `macos/Tuile.sdef`) lets a person do,
says for each function whether the terminal program (`tuile`, library
`crates/tuile-terminal`, over `tuile_viewer::offscreen`) does it, and orders
the gaps in small pull requests.

The rule that orders everything: **a function belongs in the shared layer**
(`tuile_viewer::steer::Command`, reached by a `tuile://` link, by the menu's
key table `menu::KEYS`, or by a `control::Action`), **so that every front end
gets it; the terminal only maps keys to actions.** Nothing below adds a
terminal-only behaviour except drawing (panels, pickers) and key mapping.

## What a link is, verified in the code

- `control::Action::Url(String)` exists (`control/series.rs`): "a steering URL,
  read as any other program's is". `Headless` plays it by queueing
  `Request::Url` (`series::carry_out`).
- The window's own URL handler (`desktop.rs`), the clipboard paste and the
  scripts all send the same `Request::Url`; `app::take_the_commands` reads it
  with `steer::parse_url_among(url, host layers)` and applies each `Command`
  (`app/command.rs`). **One reader, one table** (`steer.rs`).
- The actions a link can carry today: `goto` (lon, lat, altitude, heading,
  pitch, seconds for a glide, time, timeOffset, timeRate), `north`, `here`,
  `snapshot`, `imagery?name=<layer>|next`, `tileset?asset=<n>&show=on|off`,
  `compression?mode=…`, `fallback?…`, `telemetry?metrics=&profiling=`,
  `budget?…` (specification, margin, horizon, in-flight limits, prediction,
  line, window and its tables/graph/reservoir views), `view?freeze=&wireframe=
  &labels=&lighting=&diagnostic=`, and `import` (fetches a configuration
  file; refused off screen). `CopyLink`, `PasteLink`, the clock keys, the
  recording toggle and the diagnostic cycle are `Command`s reached by keys
  (`menu::KEYS`) but **not by a link**: the "no action yet" gaps below.
- The off-screen session reads the same queue: `OffscreenViewer::apply_link`
  (added with the `tuile://` argument of the help-and-stats pull request)
  sends the same `Request::Url`, after checking it with the same reader and
  refusing by name what needs a window (`here`, `snapshot`).
- `OffscreenViewer::key(c)` goes to `App::typed`, i.e. `menu::KEYS`: the
  window's 18 letter keys are one mapping away in the terminal (see the
  table's "key" column). Today the terminal maps only `n`.

## The inventory

Columns: **Window** = how a person reaches it. **Terminal today** = yes /
partial / no (as of the pull requests #669, #670 and the help-and-stats
pull request; the terminal has the keys and gestures of its README). **In a
terminal** = how it would be reached. **Needs** = the shared action that
carries it (A = already a `Command` reachable by link; K = a `Command`
reachable only by a key in `menu::KEYS` (needs a link form for headless and
for a palette); N = needs a new action; T = needs text input; P = needs a
panel).

| # | Function | Window | Terminal today | In a terminal | Needs |
|---|---|---|---|---|---|
| 1 | Orbit / move the globe | left-drag | yes | left-drag | none |
| 2 | Tilt and turn | right-drag | yes | right-drag, PgUp/PgDn, `,` `.` | none |
| 3 | Zoom about the pointer | wheel, pinch | yes | wheel, `+` `-` | none |
| 4 | Eased motion, coasting after a drag | camera controller | yes (shared) | same | none |
| 5 | Keyboard pan | none | yes (terminal's own) | arrows | none |
| 6 | North up | `N`, click on the compass ring | yes | `n` | A (`north`) |
| 7 | On-screen controls (compass, zoom buttons) | drawn in the frame | no (`OffscreenStart::controls` exists, off) | `--controls`; clicks already reach `press` | none (flag) |
| 8 | Go to a place and moment | flags, `tuile://goto`, script `go to` | partial: flags yes; links at start and on quit yes (new) | link argument; `:` palette line at run time | A; T for the palette |
| 9 | Glide to a view (flight) | `goto?seconds=` | partial (by link at start) | palette | A |
| 10 | Current location | `L`, `here` | no | `l`; there is no position service in a terminal: refuse by name, or `--here` fed by a coordinate the person types | K/A (`here`) |
| 11 | Copy the view's link | `C` | partial: printed on quit | `c` prints it in the status area; OSC 52 copy as an opt-in (below) | K; N for a link form |
| 12 | Go to the copied link | `V` | no | bracketed paste into the palette | K, T |
| 13 | Imagery layer: next / choose | `I`, Imagery menu, `imagery?name=` | no | `i`, a picker (number keys, arrows), palette | A |
| 14 | Imagery attribution / credits | bar drawn in the frame (`app/credits.rs`, `frame.rs`); script `imagery attribution` | partial, see below | status area line after a change, always visible | N (a read of the current credit line) |
| 15 | Compress imagery | menu item | no | palette | A (`compression`) |
| 16 | Terrain source, imagery sources | host, config file, flags | yes at start (flags and `terminal.tuile` are the viewer's) | same | none |
| 17 | 3D Tiles tilesets: choose, on/off | menu items per tileset, `tileset?asset=&show=`, `--tileset` | no (see section) | key/panel; flag | A; host contract |
| 18 | 3D Tiles filter (brightness, contrast, pivot) | `--tileset-filter` | yes at start (viewer flag) | palette at run time | N |
| 19 | Lighting (on/off) | menu, `view?lighting=` | at start by flag only | `L` is taken: palette or a key in the panel | A |
| 20 | Time of day: shift ±15 min / ±1 h | `J` `K` `Y` `U` | no | same letters | K; N for a link form |
| 21 | Clock: slower / faster / pause / now | `E` `R` `P` `T` | no | same letters | K; N for a link form |
| 22 | Date and moment by link | `goto?time=`, `--time` | partial (link at start) | palette | A |
| 23 | Atmosphere and look values | configuration file | yes at start | not at run time | out of scope for now |
| 24 | Wireframe | `W`, `view?wireframe=` | no | `w` | A |
| 25 | Freeze selection | `F`, `view?freeze=` | no | `f` | A |
| 26 | Diagnostic views (8) | `D`, `view?diagnostic=` | no | `d` | A |
| 27 | Tile labels | `view?labels=` | no | palette | A |
| 28 | Tape record / replay | `O`, recording toggle, `TUILE_REPLAY` | no | `o`; replay by `--replay` | K; N for a link form |
| 29 | Budget line (over the view) | `budget?line=` | no | text panel | A; P |
| 30 | Budget window (bytes per class against targets, tiers, in-flight, evictions) | `budget?window=…` | no | text panel toggled by a key | A; P; see below |
| 31 | Budget specification, margins, in-flight limits, prediction | `budget?…` menu items | no | palette | A |
| 32 | Fallback | `fallback?…` | no | palette | A |
| 33 | Telemetry: metrics, profiling | `telemetry?…` | no | palette | A |
| 34 | Screenshot | `S`, `snapshot`, script | no | `s`: PNG of the engine frame | A (`snapshot`) but writes a JPEG with EXIF through the shutter; a PNG/size option is N |
| 35 | Configuration import | File > Open, `import?src=` | partial: `--config` at start; import link refused (it fetches) | none (by design) | none |
| 36 | Help: keys and flags | Help menu `ShowKeys` | yes (new: `?`, `h`, `--help`) | same | none |
| 37 | Status messages (toasts: "link copied") | app notice | no (written to the log) | status area | N (a read of the last notice) |
| 38 | Window size, retina scale | window | yes (resize event; pixels from the terminal) | same | none |
| 39 | Quit | `Esc`, `Cmd-Q` | yes | `q`, Esc, Ctrl-C | none |
| 40 | Scripting dictionary: reads (view url, settled, tile count, imagery name…) | AppleScript | no | `--headless`; the socket (`Headless::listen`) | see headless |
| 41 | Status of the session: tile count, settled | script | partial: frame timings only | status area | N |
| 42 | Touch gestures, background, memory pressure | phone | n/a | n/a | none |
| 43 | Telemetry of use | at each launch | n/a to a terminal | follows the shared settings | none |

43 functions. **10 work today** (1-6, 16, 36, 38, 39), **10 partly** (8, 9, 11,
14, 18, 19, 22, 23, 35, 41: at the start by flag or link, not at run time, or
not as text), **21 are gaps** (7, 10, 12, 13, 15, 17, 20, 21, 24-34, 37, 40),
and 2 do not apply to a terminal (42, 43). Of the 21 gaps, 19 are already
links or keys of `menu::KEYS` or a flag: they need a terminal key, a picker or
a palette line, and no shared code; two (37, 40) need a read from the
application.

## What is shared, what is not

Four front ends: the **window** (desktop, `native/`), the **page** (web/wasm,
`web/`), the **handheld shell** (iOS and Android: the same `native/` code with
a bundle, `native/mod.rs` `bundled`, `cfg(target_os)`), and the **terminal**
(off screen, `offscreen.rs`). Facts from the code, `crates/tuile-viewer/src`.

| Concern | Shared implementation | Copies |
|---|---|---|
| The application: frame step, gestures, camera controller, controls, credits bar, steering | `app/` (`App`), `tuile-camera`, `tuile-ui` | none: every front end builds an `App` from a `ViewerConfig` |
| `ViewerConfig` (what the application is told at start) | the struct, `app/mod.rs:76` | **three constructions**: `native/mod.rs:488` (window, handheld), `web/page.rs:189` (page), `offscreen.rs:374` (terminal and the headless runner, through `control/mod.rs`) |
| Settings and their file (lighting, compression, encode level, clock, air) | **after the fix of this series: `native/settings.rs` `scene()`**, used by the window and the terminal | the page resolves the same values itself: `web/options.rs` (`lighting`, `clock`, `imagery_compression`, `imagery_encode_level`), `air` left at the default (`web/page.rs`); the headless runner names its own baseline (`control/mod.rs`, on purpose) |
| What the person last chose (menu lighting, compression) | files in the support directory (`host::lighting_file`, `compression_file`), read by `native::compression_kept`/`lighting_kept` | the page keeps them in its own storage (`keeps_choices`) |
| Defaults of the look (lighting off, clock now, air tuning) | `lighting.rs`, `tuile-atmosphere` | none; but the terminal ignored the kept choice and the settings page before this series |
| The start flags | `start.rs` (`parse`, `usage`), read by the window and, through `offscreen::from_command_line`, the terminal | the page's `Options` (`web/options.rs`) is the same list as JSON, with its own parser |
| Actions, `tuile://` | `steer.rs` (`parse_url_among`, `Command`), applied by `app/command.rs` | none: the window's URL handler (`desktop.rs`), scripts, the control socket and the terminal's `apply_link` all send `Request::Url`; `menu::KEYS` for the keys |
| Imagery layer list | `embed::layers()` (the host's), `steer::layer_named` | none |
| Camera gestures | `app/input.rs` (`press`, `wheel`, `pan`…); the terminal maps cells to pixels (`tuile-terminal/src/session.rs`) | key bindings are per front end: the window's (`app/input.rs`, `menu::KEYS`), the terminal's table (`tuile-terminal/src/input.rs`) |
| Budget configuration | `Profile::budget()` (`profile.rs:310`), the budget crate | the page's profile (`web/page.rs`, `profile`); the headless runner's device (`control` `Device`) |
| Telemetry | `telemetry.rs`, `tuile-telemetry` | started separately: `telemetry::start` in `native/mod.rs:529` (not on a phone), `start_web` in `web/page.rs:180` and `web/worker.rs:68`; **not started by the terminal** |
| Credits / attribution | `app/credits.rs`, `ImageryChoice::attribution` | the bar is drawn in the frame by every front end; the terminal has no text of it |
| Tilesets (3D Tiles) | `app/tilesets.rs` | the window offers the host's list (`native/mod.rs`, `embedder.tilesets()`); the terminal passes `tilesets: Vec::new()` and `switchable: false`; the page passes its `offered` |

The order in which the copies should fold into the shared layer, smallest
first, each its own pull request:

1. **Settings** (done by the `fix` pull request of this series): the window
   and the terminal call one `settings::scene`. Next: the page calls it too
   (`web/options.rs` resolves the same four values with its own functions; the
   page has no files, so `Kept` becomes its storage), and the air's tuning
   stops being `default()` there.
2. **`ViewerConfig` from one function**: the three constructions share a
   builder taking the front end's differences (frame host, window, controls,
   requests, backends, retries) and filling the rest (`controller`, clock,
   air, compression, lighting, tilesets, `keeps_choices`), so that a new
   field cannot be forgotten in one of them (the failure that made the
   terminal's light differ).
3. **Tilesets**: the terminal uses the host's offer as the window does.
4. **Telemetry start** behind one call, with the front end's transport.
5. **Key tables**: `menu::KEYS` exported as the one table of the letter keys,
   the terminal's help written from it (as it is from its own).
6. **The page's options and the flags** from one description (a schema, as
   the scene plan emits one), last: the largest and the most visible.

## Credits and attribution (a licence matter)

The imagery's credit must be visible in the terminal too. **Today it is only
partly:** the window draws a credits bar into the engine's frame
(`app/credits.rs`, `app/frame.rs`), and the terminal shows that frame, so the
bar is in the picture, rasterised, scaled to the terminal's cells and, in
half-block cells, unreadable. There is no text of it anywhere. This is the
first thing to fix, before any new function: **a status-area line** that
carries the current attribution as text, from the same source as the script's
`imagery attribution` (`snapshot.rs`, `ImageryChoice::attribution`), and that
shows even when the status line is off (the credit line is a licence matter,
the stats are not). It needs one read from the application (the credits text
`App` already gathers: `credits`, `surface_credits`), exposed on
`OffscreenViewer`. The tileset's credits (`surface_credits`) go with it.

## The mechanism: a command line, `:`

A line editor under the picture, opened by `:` (as in the editors people
know), closed by Esc, taking either a link (`tuile://imagery?name=next`) or a
short verb that is expanded to a link in the terminal (`goto 6.86 45.83`,
`imagery next`, `time sunset`, `wireframe on`). The verbs are sugar over the
link; **the link is the contract**, so every action a link can carry works in
the terminal with no terminal-specific code, and every new `steer` action
appears in the palette by being a `steer` action. It needs text input in the
terminal (the line editor, bracketed paste) and nothing in the shared layer
beyond the link forms marked N above (clock, recording, copy link, a
screenshot with a size). Keys are the shortcuts of the most used links, taken
from `menu::KEYS` (one table, so a key that means something in the window
means the same here).

## The order

The owner's order first, then the rest. Each is one small pull request, based
on the one before when it builds on it; each through a shared action where
one is missing, each with tests in the pty / `vt100` harness.

0. **The `tuile://` argument, the help, the stats cycle** (done; its own pull
   request): the rename to `tuile`.
1. **Credits as a status line.** Needs: a read of the credits text on
   `OffscreenViewer`. Before anything that changes the layer, since a layer
   change must show its credit.
2. **Captures.** A key (`s`, the window's own) and an action that saves the
   engine's frame (not the terminal's downscaled or quantised picture) as a
   PNG at the frame's size, to a directory given by `--captures <dir>`
   (default: `Tuile` under the system's pictures directory, as the window
   does with `~/Pictures/Tuile`), the path in the status line. The window has
   `tuile://snapshot` (`take_a_snapshot`: arms `shutter`, saves a JPEG with
   EXIF, or a PNG by `[snapshot]` of the configuration). To reuse: the shutter
   and its writer in `app/shutter.rs` / `photo.rs`; the terminal's
   `--dump-frames` writes the *sent* frame through `encode::png_of`, the same
   PNG writer for one frame on demand. Needs: the shutter to run off screen
   (it refuses today, "no shutter here"), or a small `OffscreenViewer`
   capture of the eye's pixels (`eye_pixels(0)`) through `photo`.
3. **Changing the imagery layer.** `i` next; a picker (number keys or arrows)
   of `host.layers`, the current one marked; `tuile://imagery?name=` exists
   and is checked by `parse_url_among` against the host's layers (verified
   above); after the change the layer's name and its attribution appear in the
   status area. Needs: the list of layers and the current one read from the
   application (the `published()` state), no new action.
4. **The budget panels.** The window's board (`budget?window=on`, tables,
   graph, reservoir, cumulative) is, off screen, **a texture of its own**
   (`Headless::budget_window` picture), not text. A text panel must read the
   same signals (`tuile_core::metrics`, the `State` the board reads) and not
   recompute: bytes per class against targets and limits, tiers, in-flight
   loads, evictions, in 80 columns, refreshed at a bounded rate, toggled by a
   key. Needs: **P** (panels, below) and a read of the board's numbers as a
   value (`snapshot`-like), the board's drawing code split from the figures
   it draws. This is the largest of the first four.
5. **Headless mode** (shape below).
6. **The keys of the window** (`w f d i j k y u e r p t o c v l s`):
   one table `menu::KEYS` already carries them; the terminal maps the letters
   (`Gesture::Key`), the help lists them (the table is one source), the keys
   that do something unavailable off screen answer with a message.
7. **The palette `:`** with the verbs.
8. **3D Tiles** (below).
9. **Runtime values**: lighting, filter, time rate, compression, fallback,
   telemetry: palette lines on links that exist.
10. **Tape record / replay** (`o`, `--replay`), and the status of the session
    (tile count, settled).

Nearly free items to take early, on the way: 6 (the letters), 24-26 (wireframe,
freeze, diagnostics), 7 (`--controls`).

## Panels

The budget panels and the layer picker are a small text UI. The choice:

- **On the crate's own cell writer** (`chrome.rs`, which already writes the
  status line, the report panel and the help page as bytes). It costs a few
  hundred lines (boxes, a list with a cursor, a table), adds no dependency,
  and shares the screen with the picture and the synchronized update
  (`CSI ? 2026`) because it is the same byte stream: a panel is drawn in the
  same update as the frame.
- **An established crate (`ratatui`)** is already a dev-dependency (the
  encode bench). MIT, no C build, maintained. Its buffer model (a full
  `Buffer` diffed to the terminal through a `Backend`) writes cells itself
  and expects to own the screen; here the picture is written by the encoder
  (pixels through a protocol, or half-block cells) in the same synchronized
  update, so two writers would have to be coordinated cell by cell. Its
  widgets (table, list, bar chart) are what a budget panel wants, and its
  `Buffer` can render into a plain buffer without a terminal, which then
  could be written by our own writer.

**Proposal: our writer for the first two panels** (the picker is a list; the
budget panel is a table of numbers: `chrome.rs` already does lines of text),
and revisit ratatui's `Buffer` as a render-only tool if a panel needs charts.
The rules for every panel, which the help states: panels sit in rows of their
own under the picture (as the full status does: the pixel protocols paint
above text cells, so text laid over the image is not reliable); the picture
resizes to the rows left; one key closes any open panel; **Esc closes a panel
before it quits the program**; a resize redraws every open panel; closing
erases the rows it used.

## Headless mode: the proposed shape

Reuse `tuile_viewer::control::Headless` (with `Start`, `settle`,
`wait_until`, `act`, `picture`); the command is a thin front. Verified in
`control/mod.rs`: `Headless::start(Start)`, `settle(bound) -> Settled
{frames, seconds, settled}`, `wait_until(bound, holds)`, `act(&Action)` (which
carries `Action::Url`), `picture(eye) -> (rgba, size)`. One headless viewer
per process.

```text
tuile <links…>                          interactive, when stdout is a terminal
tuile --headless <links…> [--capture out.png] [--size WxH] [--settle <seconds>]
tuile --headless --script <file|->      links, one a line, from a file or stdin
```

- Each link is an `Action::Url` played in order. `--settle <s>` (default 60)
  after the last one: `settle(s)`; then `--capture` writes `picture(0)` as a
  PNG at `--size` (default 1280x720; the run is started at that size).
- Exit status: 0 settled and captured; 3 the bound passed without settling
  (the capture is still written, and a line says so); 2 a link refused (by
  name, before anything starts); 1 anything else (no adapter, a write error).
- What "settled" means: `Headless::settle`, i.e. the picture is complete
  (every selected tile resident, no ground left the clear colour) and has held
  still for a few frames (`STILL_FOR`) after half a second of refreshes with
  nothing new to draw (`QUIET_FOR`). It is not "the network is idle": a tile
  that never arrives keeps the picture unsettled and the status is 3.
- Without `--headless`, when stdout is not a terminal, `tuile` **refuses** with
  "stdout is not a terminal; use --headless to draw to a file" and exits 2. It
  never guesses.
- Honest limits: needs a GPU or the software adapter (`--adapter software`
  where the platform has one); a cold tile store means a network fetch and a
  longer settle; the access token is read as the interactive command reads it.

## 3D Tiles

What the off-screen session supports: `OffscreenStart::tilesets_on` (assets
turned on at the start, from the viewer's `--tileset <asset>[,…]` and
`--tileset-filter`), drawn and credited as in the window. What is missing:
`bring_up` is called with `switchable: false` and no tileset list, so the
`tileset?asset=&show=` link answers "not one of this session's"; the window's
tilesets are **the host's list by asset number** (`TilesetOffer`,
`app/tilesets.rs`), **not** an arbitrary URL or a local `tileset.json`: the
desktop has no action for those. So: (a) the toggle by key/panel and by link
needs `switchable: true` and the host's list read from the application (small);
(b) a tileset by URL or local file, e.g. `fixtures/tileset-simple/tileset.json`,
needs a **new shared action** (a source that is not an asset number: the scene
document's "tilesets" lot, S15, is where the plan puts it) and, off screen,
the connector for a local file. Credits: the tileset's credit line
(`surface_credits`) joins the status-area line of the first item above.
Order: after the budget panels, unless (a) is nearly free, which it nearly is
(a flag in `bring_up` and a read), in which case with the picker. Test idea:
the local fixture drawn in the pty harness, no network, once (b) exists; (a)
is tested with a stub host's list.

## Later, a direction only: `tuile <scene file>`

The project's scene language is on hold, on branches and not on `main`:
`docs/scene-dsl-proposal` and `docs/scene-dsl-plan` (a scene as a document and
the camera as an algebra; an order of work whose rule is that a lot lands with
the removal of what it replaces, steering commands and the configuration file
included), `feat/scene-model-atmosphere` and `feat/scene-python` (the
`tuile-scene` crate: model, validation, digest, compile). Their format is not
settled, and **nothing is to be built until that stack is merged.**

What it would mean once it has landed: `tuile <scene file>` is the interactive
viewer playing the document (the same player the window plays); `tuile
--headless <scene file> --capture out.png` is the headless shape above, the
document opened instead of the links, the capture taken when it settles (or at
an instant the document names). What it needs from the scene crate: a
function that reads and validates a file and compiles it to what the shared
application plays, with the errors as readable text, and the player in the
viewer rather than in a front end (the plan's "web equals desktop" rule).
Note the consequence for this plan: the plan's lots S6 and S10 replace the
steering commands that state a scene (goto, imagery layer, tileset on or off,
the clock) by "open this document" and the passages' closed actions. The
`tuile://` mechanism of this document is how the terminal reaches those
functions today; the terminal's keys and palette map to whatever the shared
layer calls them then, which is why they are mapped to actions and never to
code.
