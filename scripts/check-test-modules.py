#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
# Copyright (c) lapoule.dev
"""Fail on an integration-test file that no test binary compiles.

    scripts/check-test-modules.py [workspace root]

A crate with `autotests = false` builds its integration tests as one binary,
`tests/main.rs`, which declares each test file as a module (its header says
why). Cargo then makes no target of a `tests/<name>.rs` on its own: a file
that is neither declared in `tests/main.rs` nor a `[[test]]` of the crate's
Cargo.toml is never compiled, and its tests never run, with nothing to say
so. This lists every such file and exits 1; it exits 0 when there is none.

Most crates' test targets are also built in ONE binary of the workspace,
crates/tuile-tests (its Cargo.toml says why): each such target carries
`test = false` in its crate, and a `tests/<crate>.rs` of tuile-tests declares
its root with `#[path]`. A target with `test = false` that tuile-tests does
not declare would be built by no plain `cargo test` at all; it is named too,
unless it runs on wasm32 only (`#![cfg(target_arch = "wasm32")]`: the wasm job
names it with `--test`).

Standard library only (tomllib: Python 3.11 or later).
"""

import os
import re
import sys
import tomllib

MOD_RE = re.compile(r"^\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+([A-Za-z_][A-Za-z0-9_]*)\s*;", re.M)
PATH_RE = re.compile(r'#\[path\s*=\s*"([^"]+)"\]\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+[A-Za-z_][A-Za-z0-9_]*\s*;')


def declared_files(root_file):
    """The files a test root declares as modules, as normalised paths."""
    base = os.path.dirname(root_file)
    text = open(root_file, encoding="utf-8").read()
    files = set()
    for explicit in PATH_RE.findall(text):
        files.add(os.path.normpath(os.path.join(base, explicit)))
    for name in MOD_RE.findall(text):
        for candidate in (f"{name}.rs", os.path.join(name, "mod.rs")):
            files.add(os.path.normpath(os.path.join(base, candidate)))
    return files


def undeclared(crate_dir):
    """The test files of one crate that no test target compiles."""
    with open(os.path.join(crate_dir, "Cargo.toml"), "rb") as f:
        manifest = tomllib.load(f)
    if manifest.get("package", {}).get("autotests", True):
        return []
    tests = os.path.join(crate_dir, "tests")
    if not os.path.isdir(tests):
        return []
    roots = set()
    for target in manifest.get("test", []):
        path = target.get("path") or os.path.join("tests", f"{target['name']}.rs")
        roots.add(os.path.normpath(os.path.join(crate_dir, path)))
    covered = set(roots)
    for root in roots:
        if os.path.isfile(root):
            covered |= declared_files(root)
    candidates = [os.path.join(tests, f) for f in os.listdir(tests) if f.endswith(".rs")]
    candidates += [
        os.path.join(tests, d, "main.rs")
        for d in os.listdir(tests)
        if os.path.isfile(os.path.join(tests, d, "main.rs"))
    ]
    return sorted(c for c in map(os.path.normpath, candidates) if c not in covered)


GATHER = os.path.join("crates", "tuile-tests", "tests")
WASM_ONLY_RE = re.compile(r'^\s*#!\[cfg\(target_arch\s*=\s*"wasm32"\)\]', re.M)


def gathered_roots(workspace):
    """The test roots tuile-tests compiles, as normalised paths."""
    gather = os.path.join(workspace, GATHER)
    roots = set()
    if not os.path.isdir(gather):
        return roots
    for name in os.listdir(gather):
        if name.endswith(".rs"):
            text = open(os.path.join(gather, name), encoding="utf-8").read()
            for explicit in PATH_RE.findall(text):
                roots.add(os.path.normpath(os.path.join(gather, explicit)))
    return roots


def ungathered(crate_dir, gathered):
    """The `test = false` targets of one crate that no binary compiles."""
    with open(os.path.join(crate_dir, "Cargo.toml"), "rb") as f:
        manifest = tomllib.load(f)
    missing = []
    for target in manifest.get("test", []):
        if target.get("test", True):
            continue
        path = os.path.normpath(os.path.join(
            crate_dir, target.get("path") or os.path.join("tests", f"{target['name']}.rs")))
        if path in gathered:
            continue
        if os.path.isfile(path) and WASM_ONLY_RE.search(open(path, encoding="utf-8").read()):
            continue
        missing.append(path)
    return missing


def main(argv):
    workspace = argv[1] if len(argv) > 1 else os.path.join(os.path.dirname(__file__), "..")
    missing = []
    stray = []
    gathered = gathered_roots(workspace)
    for group in ("crates", "examples", "integrations", "lab"):
        top = os.path.join(workspace, group)
        if not os.path.isdir(top):
            continue
        for name in sorted(os.listdir(top)):
            crate = os.path.join(top, name)
            if os.path.isfile(os.path.join(crate, "Cargo.toml")):
                missing += undeclared(crate)
                stray += ungathered(crate, gathered)
    for path in missing:
        print(
            f"{os.path.relpath(path, workspace)}: compiled by no test binary "
            "(declare it in tests/main.rs, or as a [[test]] of its Cargo.toml)",
            file=sys.stderr,
        )
    for path in stray:
        print(
            f"{os.path.relpath(path, workspace)}: a `test = false` target that "
            f"tuile-tests does not build (declare it with #[path] in {GATHER}/<crate>.rs)",
            file=sys.stderr,
        )
    return 1 if missing or stray else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
