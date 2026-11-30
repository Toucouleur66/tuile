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
# The public globe (the ion token from .env, never printed):
(set -a; . ~/Projects/tuile/.env; set +a
 CESIUM_ION_TOKEN="$TUILE_ION_TOKEN" \
   cargo run --release -p tuile-wgpu-viewer --example terminal -- \
     --lon 6.86 --lat 45.83 --altitude 12000 --pitch 40)

# Offline: a relief served on this machine, no token.
cargo run --release -p tuile-heightfield-serve &
cargo run --release -p tuile-wgpu-viewer --example terminal -- \
  --terrain-url http://127.0.0.1:8092/terrain/layer.json \
  --imagery-template 'http://127.0.0.1:8092/imagery/{z}/{x}/{y}.png' \
  --imagery-scheme geographic --imagery-max-level 15 \
  --lon 10.0 --lat 0.0 --altitude 12000 --pitch 45
```

`--help` lists the terminal's flags, then the viewer's.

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
| `q`, Esc, Ctrl-C | quit |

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

**Status: not run yet.** The code has not compiled green on the builder, and
the captures, the mutations and the bench are still to come. Never verified:
any real terminal's protocol support, the feel of the interaction, macOS.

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
