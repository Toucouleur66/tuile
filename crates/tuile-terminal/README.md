<!-- SPDX-License-Identifier: MIT OR Apache-2.0 -->
<!-- Copyright (c) lapoule.dev -->

# tuile-terminal

The globe, drawn interactively in a terminal. **A spike.**

The viewer runs off screen — the same application a window runs
(`tuile_viewer::offscreen`: the host's terrain and imagery, the tile store, the
camera controller and its eased gestures, the renderer, the sky) — and each
frame it finishes is sent to the terminal as pixels where the terminal shows
them, or as half-block cells where it does not.

## Run it

```sh
# The public globe, from a release build (or `cargo install --path
# examples/wgpu-viewer --bin tuile`, then `tuile`):
cargo run --release --bin tuile -- \
  --lon 6.86 --lat 45.83 --altitude 12000 --pitch 40

# Offline: a relief served on this machine, no token.
cargo run --release -p tuile-heightfield-serve &
cargo run --release --bin tuile -- \
  --terrain-url http://127.0.0.1:8092/terrain/layer.json \
  --imagery-template 'http://127.0.0.1:8092/imagery/{z}/{x}/{y}.png' \
  --imagery-scheme geographic --imagery-max-level 15 \
  --lon 10.0 --lat 0.0 --altitude 12000 --pitch 45
```

A scene document opens the same way as in a window: its eye, date and
pace, air, relief, imagery and tilesets, a flag winning over what it says.

```sh
# The example's addresses are example hosts: put your own sources in a copy.
cargo run --release --bin tuile -- --scene my-valley.yaml
```

`--help` lists the terminal's flags, then the viewer's.

## The access token

The public globe needs one. No environment variable is required; the first of
these that holds a token wins:

1. the environment variable (`CESIUM_ION_TOKEN`);
2. `--config <file>`: a `.tuile` configuration file (`[ion]`, then
   `token = "..."`; see `examples/wgpu-viewer/config.example.tuile`). A file
   that cannot be read, or that is malformed, stops the program with a message
   naming the file and the key;
3. `terminal.tuile`, the same format, in the application's support directory
   (macOS: `~/Library/Application Support/Tuile/terminal.tuile`; elsewhere
   `$XDG_CONFIG_HOME/tuile/terminal.tuile`, or `~/.config/tuile/terminal.tuile`).
   Absent is not an error. The window's `config.tuile` is never read here;
4. what the window application stored: its secure storage, or the file `token`
   in the same directory.

A file is read for the session and nothing more: it writes nothing and changes
none of the window application's settings. The token is never logged or
printed. A relief served on this machine (below) needs none.

## Keys

| | |
|---|---|
| left-drag | move the globe |
| right-drag | tilt (up/down), turn (left/right) |
| wheel, `+` `-` | zoom |
| arrows | pan |
| Page Up/Down, Shift+Up/Down | tilt |
| `,` `.`, Shift+Left/Right | turn |
| `n` | north up |
| `?`, `h` | the help: every key and mouse gesture, the output in use (Esc or the key again closes it) |
| `o` | the options: every setting of the viewers' shared menu, a section at a time (below) |
| `i` | next imagery layer (the window's `I`) |
| `a` | the imagery layers panel: Up/Down, Enter or 1-9 choose, `a`/Tab/Esc close |
| `g` | the 3D Tiles panel: Up/Down, Enter or 1-9 switch a tileset on or off (`*` = on), `g`/Tab/Esc close |
| `b` | the budget as text: classes against their targets and limits, the levels, the loads and drawn tiles, the compression; `b` again or 1-4 pick the view, Up/Down scroll, Esc closes |
| `s` | the procedural sea on or off (`--sea <off\|on>` at the start; off by default). The status line says `sea on`, `sea off`, or that the terrain has no water mask. While waves can be seen the picture is sent at the pace `--max-fps` and the link allow, one frame at a time: a frame of waves is not drawn while the one before still waits for a slow link. With no wave in sight nothing is sent |
| `x` | save the engine's frame as a PNG, at the frame's own size (`--captures <dir>`, default `Pictures/Tuile` as the window's snapshots); the path is on the status line for a few seconds |
| Tab | the next panel: layers, 3D Tiles, budget, none; from the options, none |
| `m` | the status line: off, compact, full (every stage's p50 and p95); `--stats` sets it at the start |
| `q`, Esc, Ctrl-C | quit (Esc first goes back, out of a panel or the help) |

This table is the one the program maps its keys by (`input.rs`, `BINDINGS`): the
help and `--help` are written from it, and a test holds the mapping and the help
together.

## Options

`o` opens the menu macOS, a page and the phones have, from the same table: its
sections, then the lines of the one chosen, `*` on a switch that is on. Up, Down
and Enter, or a digit for the first nine lines; Esc goes back to the sections,
then out. Letters, digits, arrows, Enter and Esc are all it takes, and every
entry fits 40 columns, for a session opened over SSH from a telephone. The panel
takes at most half of the rows: what an option changes is in the picture.
Moving the cursor sends the panel's rows and not the picture.

Three entries end in the terminal rather than in the viewer:

- **Copy Link to This View** goes to the clipboard of the terminal, not of the
  machine that draws, by the terminal's own sequence (OSC 52), when the terminal
  says it takes it (device attribute 52) or is known to (kitty, Ghostty, WezTerm,
  foot). On any other the link is printed in the panel, to select.
- **Go to Copied Link** asks for one: paste it, or type it, then Enter. Enter
  alone goes to the last link copied in the session.
- **Budget Window** is the text of `b`; **Budget Line** takes the status line.

Left out, with the reason held by a test (`parity.rs`): *Centre on Current
Location* (over a remote shell the machine is not where the person is), and the
four views of the drawn budget window (*Cumulative*, *Levels With an Issue*,
*Preload Reservoir*, *Sum From Now*).

**Record Session** writes the camera, the sky, the progress and the notes, without
the pictures a window's recording has.

What is chosen lasts for the session: the terminal reads the choices the window
keeps and writes none.

## 3D Tiles

The tilesets the host offers are listed by the `g` panel, each switched through
the shared `tileset?asset=<n>&show=on|off` link (so a link on the command line
does the same). The ones on at the start are those the settings or
`TUILE_TILESETS` ask for, else those the person left on in the window; the
terminal reads that choice and never writes it. A tileset's credits join the
credits rows once its tiles are drawn. In the graphics budget, 3D Tiles share
the ground's pool: they hold nothing until used, may take up to 35 % of the
ground's share, and the terrain and imagery floors hold only when the pool is
contested (`tuile-budget`, `Config::interactive`).

## Budget

`b` shows the graphics budget as text rows under the picture, from the same
published signals as the window's budget board (`tuile_core::metrics::budget()`;
the numbers and the judgements, ok / watch / ALERT, are the board's own
functions in `tuile_ui::budget_text`). The rows are redrawn alone, in one
synchronized update, when the signals moved and at most every half second: the
picture is not sent again for them. The legends are in the help (`?`). On exit,
stderr gets one budget summary line after the stats.

## Links

Any argument that is a `tuile://` link (the one the window's `view url` gives) is
an action carried out once the session is up, as the window carries out a link it
opens; it wins over `--lon` and the other flags it overlaps. A link the terminal
cannot do is refused by name. On quit the link to the last view is printed, to
start again from it.

## Output modes

Detected by asking the terminal (an APC graphics query, the text-area and
cell sizes, XTVERSION, the device attributes — `probe.rs`), in this order;
`--output` forces one:

| `--output` | mechanism | terminals |
|---|---|---|
| `apc` | APC graphics protocol, RGBA zlib base64, two image numbers swapped new-before-old | kitty, Ghostty, WezTerm, Konsole |
| `osc` | OSC 1337 inline image, a PNG | iTerm2, WezTerm |
| `sixel` | sixel, 256 registers quantised per frame | foot, xterm (`-ti vt340`), mlterm, Windows Terminal |
| `cells` | `▀` cells, 24-bit (or 256 colours: `--colours 256`) | any |

A terminal that answers nothing gets half-block cells. Each frame is one
synchronized update (mode 2026) written over the last: the screen is never
cleared, and a frame is sent only once the engine has finished it (nothing
while the session warms up). The terminal is given back — raw mode off, main
screen, cursor, mouse reporting off, images deleted — on quit, on error and on
panic.

`--adapter software` draws on the platform's software rasterizer (lavapipe,
llvmpipe, WARP; macOS has none); `auto` takes the GPU and falls back to a
software adapter when there is no GPU. The status line names the adapter.

Defaults are measured, not set: the frame is the terminal's text area in
pixels (cells × 2 rows for half-blocks), frames go as fast as the terminal
takes them, colours are 24-bit when `COLORTERM` says so. `--max-size`,
`--max-fps` and `--colours` cap them.

## What was verified, and how

The software-adapter path, under a pseudo-terminal on the Linux builder:
`capture.sh` builds the binary, serves an offline relief, and runs
`examples/pty_session.rs` once per output mode. That example drives the binary,
answers its probe, zooms, pans, tilts and quits, and `replay.rs` rebuilds the
picture a terminal would show from the bytes written. For each phase it saves
the engine frame and the reconstructed picture side by side. `mutations.sh`
reverts each tested behaviour and checks that its test then fails.
`examples/encode_bench.rs` measures the encoders against ratatui-image.

Results, on the Linux builder (lavapipe, no GPU, no real terminal), 1 Dec. 2026:

- fmt, clippy `-D warnings` (tuile-terminal; tuile-wgpu, tuile-viewer and
  the viewer example; tuile-viewer with only `offscreen`), rustdoc
  `-D warnings`, and the wasm check of tuile-core are clean. The tests of
  tuile-terminal, tuile-wgpu and tuile-viewer (`--features offscreen`) pass.
- `mutations.sh`: 4 of 4 reverted behaviours make their test fail.
- Eight sessions (cells, APC, OSC, sixel at 80×24 and 200×60) quit with
  exit 0. Each one gives the terminal back, and its replay reports no
  problem. Engine frame and reconstructed picture agree in every phase, and
  no frame is black.

Measured over the whole session, on the software adapter (the frame interval
is the engine on lavapipe, not the encoder):

| output | terminal | frame interval p50 | encode p50 / p95 | write p50 / p95 | bytes/frame p50 |
|---|---|---|---|---|---|
| cells | 80×24 | 252 ms | 0.05 / 0.09 ms | 0.16 / 0.66 ms | 26 kB |
| APC | 80×24 | 641 ms | 5.6 / 7.5 ms | 3.5 / 56 ms | 481 kB |
| OSC | 80×24 | 607 ms | 1.9 / 2.6 ms | 2.1 / 35 ms | 318 kB |
| sixel | 80×24 | 634 ms | 18.6 / 23.8 ms | 1.1 / 13.5 ms | 166 kB |
| cells | 200×60 | 282 ms | 0.56 / 1.0 ms | 2.4 / 50 ms | 364 kB |
| APC | 200×60 | 1619 ms | 26 / 31 ms | 13 / 110 ms | 2.0 MB |
| OSC | 200×60 | 1482 ms | 6.0 / 7.7 ms | 3.2 / 14 ms | 493 kB |
| sixel | 200×60 | 1575 ms | 109 / 117 ms | 1.5 / 7.6 ms | 237 kB |

`encode_bench` (10×20 cells, the second frame): our encoders and
ratatui-image cost the same for OSC (5.0 against 4.9 ms at 200×60) and sixel
(167 against 173 ms), both on icy_sixel. Its APC path sends uncompressed RGBA
(12.7 MB against our 1.0 MB zlib at 200×60). Its half blocks rewrite only the
cells that changed.

Never verified: any real terminal's protocol support, the feel of the
interaction, a GPU adapter, macOS.

## Crates

Surveyed on crates.io and in the sources, 30 Nov. 2026. Copyleft, non-commercial
and bindings to C libraries are not shipped.

| crate | version | licence | used for / set aside because |
|---|---|---|---|
| crossterm | 0.29.0 | MIT | **used**: raw mode, alternate screen, key/mouse/resize events, window size |
| rustix | 1.1.4 | Apache-2.0 / MIT | **used**: polled read of the probe answers, stderr diverted while drawing |
| vte | 0.15.0 | Apache-2.0 / MIT | **used**: parsing the terminal's answers to the probe |
| icy_sixel | 0.7.0 | Apache-2.0 / MIT | **used**: sixel encoding (quantette quantiser inside) |
| anstyle-lossy | 1.1.5 | Apache-2.0 / MIT | **used**: RGB to the xterm 256 palette |
| base64, flate2, png | 0.22.1, workspace, 0.18.1 | MIT / Apache-2.0 | **used**: payloads of the APC and OSC images |
| vt100 | 0.18.1 | MIT | **used** (verification): replays the emitted bytes into a screen |
| portable-pty | 0.9.0 | MIT | **used** (dev): drives the binary under a pseudo-terminal |
| ratatui + ratatui-image | 0.30.2 + 11.1.0 | MIT | measured against (dev, `encode_bench`); set aside: a widget redrawn into a cell buffer each frame, its cell path links LGPL libchafa by default, no frame pacing of its own |
| viuer | 0.11.0 | MIT | set aside: prints to stdout once, no image numbers or deletion (APC images pile up when streaming), blocking queries, two crossterm versions |
| termwiz | 0.23.3 | MIT | set aside: a whole terminal stack (terminfo, pest, wezterm crates) for what crossterm does |
| termion | 4.0.6 | MIT | set aside: unix only |
| termina | 0.4.0 | MIT / MPL-2.0 | set aside: young, crossterm already covers it |
| sixel-rs / sixel-sys | 0.5 | MIT | set aside: binding to libsixel, a C build |
| sixel-image | 0.2.1 | MIT | set aside: a decoder (icy_sixel decodes too) |
| kitty-image | 0.2.0 | LGPL-3.0 | set aside: licence |
| kitty-graphics-protocol | 0.1.3 | MIT | set aside: tiny and barely used; the APC header is ten keys, written in `encode/apc.rs` |
| chafa / chafa-sys | 0.1 | binding to LGPL libchafa | set aside: licence, C library; the only shape-matching (quadrants, sextants) encoder found |
| notcurses / libnotcurses-sys | 3.6.0 | Apache-2.0, C library | set aside: C build |
| artem | 3.0.0 | MPL-2.0 | set aside: copyleft (file-level), a one-shot converter |
| rascii_art, img_to_ascii, asciify, blockish, termimage | various | MIT / non-standard | set aside: one-shot converters, stale or CLI-only |
| drawille, braille | 0.3.0, 1.0.3 | MIT | set aside: braille dots, unmaintained since 2021 |
| imagequant | 4.4.1 | GPL-3.0 | set aside: licence |
| color_quant, exoquant, palette | 2.0.0, 0.2, 0.7.7 | MIT / Apache | not needed: icy_sixel quantises, anstyle-lossy maps to 256 |
| ansi_colours | 1.2.3 | LGPL-3.0 | set aside: licence (replaced by anstyle-lossy) |

Written by hand, each a few dozen lines: the half-block cell encoder (no
maintained crate writes `▀` with fg/bg runs for a streamed frame without a
widget around it), the APC graphics header and chunking, the OSC 1337 header.
Measured: see the report and `examples/encode_bench.rs`.
