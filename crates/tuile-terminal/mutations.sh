#!/usr/bin/env bash
# SPDX-License-Identifier: MIT OR Apache-2.0
# Copyright (c) lapoule.dev
#
# Reverts each tested behaviour in turn and checks that its test then fails.
# A reverted tree that does not compile counts as a failure of this script,
# never as a caught mutation. Every file is restored, pass or fail.
set -uo pipefail
cd "$(dirname "$0")/../.."

caught=0
missed=0

# mutate <file> <python replacement: old> <new> <nextest filter args...>
mutate() {
  local file=$1 old=$2 new=$3
  shift 3
  local saved
  saved=$(mktemp)
  cp "$file" "$saved"
  if ! python3 - "$file" "$old" "$new" <<'EOF'
import sys
path, old, new = sys.argv[1:4]
text = open(path).read()
if text.count(old) != 1:
    sys.exit(f"{path}: the reverted line is not there exactly once")
open(path, "w").write(text.replace(old, new))
EOF
  then
    cp "$saved" "$file"; missed=$((missed + 1)); return
  fi
  if ! cargo nextest run --profile ci -p tuile-terminal --no-run "$@"; then
    echo "MUTATION DID NOT COMPILE: $file"
    missed=$((missed + 1))
  elif cargo nextest run --profile ci -p tuile-terminal "$@"; then
    echo "MUTATION MISSED: $file still passes"
    missed=$((missed + 1))
  else
    echo "mutation caught: $file"
    caught=$((caught + 1))
  fi
  cp "$saved" "$file"
  rm -f "$saved"
}

mutate crates/tuile-terminal/src/screen.rs \
  '        self.give_back();' '        // reverted' \
  --lib -E 'test(the_terminal_is_given_back_after_a_panic)'

mutate crates/tuile-terminal/src/probe.rs \
  '        OutputChoice::Detected => cells,' '        OutputChoice::Detected => Output::Sixel,' \
  --lib -E 'test(a_terminal_that_answers_nothing_falls_back_to_cells)'

mutate crates/tuile-terminal/src/encode/cells.rs \
  '            if last.0 != Some(upper) {' '            if true {' \
  --test integration -E 'test(/^encoding::half_block_cells_are_these_bytes$/)'

mutate crates/tuile-terminal/src/encode.rs \
  '                apc::transmit_and_place(frame, span, id, out)?;' \
  '                if let Some(old) = self.shown { apc::delete(old, out); }
                apc::transmit_and_place(frame, span, id, out)?;' \
  --test integration -E 'test(/^encoding::apc_graphics_places_the_new_frame_before_deleting_the_old$/)'

echo "mutations caught: $caught, missed or broken: $missed"
[ "$missed" -eq 0 ]
