#!/usr/bin/env bash
# SPDX-License-Identifier: MIT OR Apache-2.0
# Copyright (c) lapoule.dev
#
# The spike's proof on a machine with no terminal and no GPU (the Linux
# builder: lavapipe): the terminal viewer run under a pseudo-terminal, once
# per output mode, over the relief heightfield-serve draws on this machine
# (no network, no token), on the software adapter. For each mode and each
# phase of the scripted session (start, zoom, pan, tilt), the engine's frame
# and the picture rebuilt from the bytes the viewer wrote; then the encoders
# measured against the TUI framework's image widget.
#
#   bash crates/tuile-terminal/capture.sh [out-dir]   # default: terminal-captures
set -euo pipefail

OUT="${1:-terminal-captures}"
mkdir -p "$OUT"
export CARGO_PROFILE_RELEASE_LTO=off
cargo build --release -p tuile-heightfield-serve -p tuile-wgpu-viewer --example terminal
cargo build --release -p tuile-terminal --example pty_session --example encode_bench
BIN=target/release

"$BIN/tuile-heightfield-serve" > "$OUT/serve.log" 2>&1 &
SERVER=$!
trap 'kill "$SERVER" 2>/dev/null || true' EXIT
for _ in $(seq 150); do
    if (exec 3<>/dev/tcp/127.0.0.1/8092) 2>/dev/null; then break; fi
    sleep 0.2
done

VIEW=(--adapter software
      --terrain-url http://127.0.0.1:8092/terrain/layer.json
      --imagery-template 'http://127.0.0.1:8092/imagery/{z}/{x}/{y}.png'
      --imagery-scheme geographic --imagery-max-level 15
      --lon 10.0 --lat 0.0 --altitude 14000 --pitch 50)

# name:answer — what the pseudo-terminal says it is; each at two sizes.
for size in 80x24 200x60; do
    cols="${size%x*}"
    rows="${size#*x}"
    for run in cells:silent apc:apc sixel:sixel osc:osc; do
        mode="${run%%:*}"
        answer="${run##*:}"
        name="$mode-$size"
        "$BIN/examples/pty_session" --bin "$BIN/examples/terminal" --out "$OUT" \
            --name "$name" --answer "$answer" --cols "$cols" --rows "$rows" --cell 8x16 \
            -- "${VIEW[@]}" || echo "pty_session $name failed: $?"
        rm -rf "$OUT/dump-$name"
    done
done

"$BIN/examples/encode_bench" "$OUT/engine-apc-200x60-start.png" > "$OUT/bench.txt" || true
ls -la "$OUT"
