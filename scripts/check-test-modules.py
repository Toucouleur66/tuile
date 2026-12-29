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


def main(argv):
    workspace = argv[1] if len(argv) > 1 else os.path.join(os.path.dirname(__file__), "..")
    missing = []
    for group in ("crates", "examples", "integrations", "lab"):
        top = os.path.join(workspace, group)
        if not os.path.isdir(top):
            continue
        for name in sorted(os.listdir(top)):
            crate = os.path.join(top, name)
            if os.path.isfile(os.path.join(crate, "Cargo.toml")):
                missing += undeclared(crate)
    for path in missing:
        print(
            f"{os.path.relpath(path, workspace)}: compiled by no test binary "
            "(declare it in tests/main.rs, or as a [[test]] of its Cargo.toml)",
            file=sys.stderr,
        )
    return 1 if missing else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
