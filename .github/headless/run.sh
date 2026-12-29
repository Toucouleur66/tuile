#!/usr/bin/env bash
# SPDX-License-Identifier: MIT OR Apache-2.0
# Copyright lapoule.dev
#
# Runs wasm-bindgen tests made for a browser (`run_in_browser`) in the
# headless Chromium installed in $1 (see ci.yml): the test runner serves its
# page (NO_HEADLESS=1), drive-browser.cjs opens it and reads its verdict.
#
#   run.sh <dir of drive-browser.cjs and its node_modules> <cargo test args>...
set -euo pipefail
headless="$1"
shift
address=127.0.0.1:8123
log="${RUNNER_TEMP:-/tmp}/wasm-test-server.log"
# Built first, so the page is served as soon as the runner starts.
cargo test --target wasm32-unknown-unknown "$@" --no-run
NO_HEADLESS=1 WASM_BINDGEN_TEST_ADDRESS="$address" \
  cargo test --target wasm32-unknown-unknown "$@" > "$log" 2>&1 &
server=$!
trap 'kill "$server" 2> /dev/null || true; pkill -f wasm-bindgen-test-runner || true' EXIT
for _ in $(seq 60); do
  curl -s -o /dev/null "http://$address" && break
  sleep 1
done
(cd "$headless" && node drive-browser.cjs "http://$address") && status=0 || status=$?
cat "$log"
exit "$status"
