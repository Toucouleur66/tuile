#!/usr/bin/env bash
# SPDX-License-Identifier: MIT OR Apache-2.0
# Copyright (c) lapoule.dev
#
# Builds the package's Node addon for this machine: `tuile-scene-node` as a
# `cdylib`, copied to `native/tuile_scene.node` beside this script.
#
#   crates/tuile-scene/web/build-native.sh            # release
#   crates/tuile-scene/web/build-native.sh --dev      # unoptimised
#
# Only the platform it runs on: a published package would carry one prebuilt
# addon per platform (see README.md), and falls back to the wasm build where
# it has none.

set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/../../.." && pwd)"
profile=release
if [[ "${1:-}" == "--dev" ]]; then
  profile=dev
fi
dir=$([[ $profile == dev ]] && echo debug || echo release)

cd "$root"
CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}" cargo rustc -p tuile-scene-node --lib \
  --profile "$profile" --crate-type cdylib

case "$(uname -s)" in
  Darwin) library=libtuile_scene_node.dylib ;;
  MINGW* | MSYS* | CYGWIN*) library=tuile_scene_node.dll ;;
  *) library=libtuile_scene_node.so ;;
esac
mkdir -p "$here/native"
cp "${CARGO_TARGET_DIR:-$root/target}/$dir/$library" "$here/native/tuile_scene.node"
echo "built $(du -h "$here/native/tuile_scene.node" | cut -f1) into $here/native"
