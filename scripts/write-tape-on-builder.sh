#!/usr/bin/env bash
# SPDX-License-Identifier: MIT OR Apache-2.0
# Copyright (c) lapoule.dev
#
# Writes a tape with `tuile-tape` on the remote BuildKit builder, not on this
# machine, and brings the .mcap back here.
#
#   scripts/write-tape-on-builder.sh <out.mcap> <subcommand> [arguments after the path]
#   scripts/write-tape-on-builder.sh travel.mcap travel \
#       1.0,45.0,300 1.01,45.005,200 20 30 ahead:-15
#
# The subcommand and its arguments are tuile-tape's (`tuile-tape help`), the
# tape's path left out: it is written in the builder's tree, and comes back
# as <out.mcap>.
#
# It is scripts/test-on-builder.sh with one command and no step: the command
# runs `cargo run --release -p tuile-tape` from the workspace root, the file
# it writes is a change to the tree, and the tree's changes come back in the
# run's changes.patch, from which the tape alone is taken. What is built is
# the working tree's tracked files, as for the tests.
#
#   TUILE_TEST_RUNNER   the script that runs a build on the builder (default:
#                       scripts/test-on-builder.sh beside this one; a
#                       deployment's own wrapper of it, which sets
#                       TUILE_BUILDER, takes the same environment)
#   and everything scripts/test-on-builder.sh reads (TUILE_BUILDER, the cache).
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
case "${1:-}" in -h|--help|"") sed -n '5,26p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;; esac
if [ "$#" -lt 2 ]; then
    echo "usage: $0 <out.mcap> <subcommand> [arguments after the path]" >&2
    exit 2
fi
OUT_FILE="$1"
SUBCOMMAND="$2"
shift 2
RUNNER="${TUILE_TEST_RUNNER:-${REPO_ROOT}/scripts/test-on-builder.sh}"

# Where the builder writes it: a path of the tree that is not ignored, so
# that it is a change, and that nothing in the tree already holds.
IN_TREE="written-on-builder/tape.mcap"

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
{
    printf 'mkdir -p %q && ' "$(dirname "$IN_TREE")"
    printf 'cargo run --release -p tuile-tape --bin tuile-tape -- %q %q' "$SUBCOMMAND" "$IN_TREE"
    [ "$#" -gt 0 ] && printf ' %q' "$@"
    printf '\n'
} > "${WORK}/commands"

TUILE_TEST_COMMANDS="${WORK}/commands" TUILE_TEST_STEPS="" \
    bash "$RUNNER" 2>&1 | tee "${WORK}/run.log"
LOGS="$(sed -nE 's/^=== exit [0-9]+; logs in (.*)$/\1/p' "${WORK}/run.log" | tail -n1)"
if [ -z "$LOGS" ] || [ ! -s "${LOGS}/changes.patch" ]; then
    echo "write-tape-on-builder: no tape came back${LOGS:+ (logs in ${LOGS})}" >&2
    exit 1
fi

# The tape alone, out of the patch: applied into an empty directory, where
# only a file the patch creates can land.
mkdir "${WORK}/tree"
git -C "${WORK}/tree" init -q
git -C "${WORK}/tree" apply --binary --include="$IN_TREE" "${LOGS}/changes.patch"
if [ ! -s "${WORK}/tree/${IN_TREE}" ]; then
    echo "write-tape-on-builder: the run wrote no ${IN_TREE} (logs in ${LOGS})" >&2
    exit 1
fi
mkdir -p "$(dirname "$OUT_FILE")"
mv "${WORK}/tree/${IN_TREE}" "$OUT_FILE"
echo "write-tape-on-builder: ${OUT_FILE} ($(wc -c < "$OUT_FILE" | tr -d ' ') bytes; logs in ${LOGS})"
