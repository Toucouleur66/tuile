#!/usr/bin/env bash
# SPDX-License-Identifier: MIT OR Apache-2.0
# Copyright (c) lapoule.dev
#
# Builds the package: `tuile-scene-web` for wasm32, as a `cdylib`, and the
# JavaScript and declarations wasm-bindgen writes from it, under `wasm/`:
# `wasm/web/` for browsers and workers (the module is handed its bytes or its
# address, `init`), `wasm/node/` for Node (an ES module that reads its bytes
# beside itself when imported). The same wasm in both.
#
#   crates/tuile-scene/web/build.sh            # release
#   crates/tuile-scene/web/build.sh --dev      # unoptimised, with debug info
#
# As for the viewer's package: the crate's manifest stays `rlib`, `cargo
# rustc --crate-type cdylib` asks for the cdylib for this one build, and the
# bindings come from `wasm-bindgen` at exactly the version in Cargo.lock.

set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/../../.." && pwd)"
profile=release
if [[ "${1:-}" == "--dev" ]]; then
  profile=dev
fi
dir=$([[ $profile == dev ]] && echo debug || echo release)

wanted="$(awk '/^name = "wasm-bindgen"$/ { getline; gsub(/version = |"/, ""); print; exit }' "$root/Cargo.lock")"
have="$(wasm-bindgen --version 2>/dev/null | awk '{ print $2 }')"
if [[ "$have" != "$wanted" ]]; then
  echo "wasm-bindgen $wanted is needed (found ${have:-none}):" >&2
  echo "  cargo install wasm-bindgen-cli --version $wanted --locked" >&2
  exit 1
fi

cd "$root"
CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}" cargo rustc -p tuile-scene-web --lib \
  --profile "$profile" --target wasm32-unknown-unknown --crate-type cdylib

rm -rf "$here/wasm"
wasm="${CARGO_TARGET_DIR:-$root/target}/wasm32-unknown-unknown/$dir/tuile_scene_web.wasm"
wasm-bindgen --target web --out-dir "$here/wasm/web" --out-name tuile_scene "$wasm"
wasm-bindgen --target experimental-nodejs-module --out-dir "$here/wasm/node" --out-name tuile_scene "$wasm"
echo "built $(du -h "$here/wasm/web/tuile_scene_bg.wasm" | cut -f1) into $here/wasm"
