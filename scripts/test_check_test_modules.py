# SPDX-License-Identifier: MIT OR Apache-2.0
# Copyright (c) lapoule.dev
"""Tests of scripts/check-test-modules.py: a test file that no binary
compiles is named, a declared one is not."""

import importlib.util
import os
import tempfile
import unittest

_SPEC = importlib.util.spec_from_file_location(
    "check_test_modules", os.path.join(os.path.dirname(__file__), "check-test-modules.py")
)
check = importlib.util.module_from_spec(_SPEC)
_SPEC.loader.exec_module(check)


def crate(root, manifest, files):
    os.makedirs(os.path.join(root, "tests"), exist_ok=True)
    with open(os.path.join(root, "Cargo.toml"), "w") as f:
        f.write(manifest)
    for path, text in files.items():
        full = os.path.join(root, path)
        os.makedirs(os.path.dirname(full), exist_ok=True)
        with open(full, "w") as f:
            f.write(text)


MANIFEST = """[package]
name = "c"
autotests = false

[[test]]
name = "integration"
path = "tests/main.rs"

[[test]]
name = "alone"
"""


class CheckTestModules(unittest.TestCase):
    def test_a_declared_file_and_a_target_of_its_own_pass(self):
        with tempfile.TemporaryDirectory() as d:
            crate(d, MANIFEST, {
                "tests/main.rs": "mod support;\nmod a;\n",
                "tests/a.rs": "",
                "tests/alone.rs": "",
                "tests/support/mod.rs": "",
            })
            self.assertEqual(check.undeclared(d), [])

    def test_a_file_declared_nowhere_is_named(self):
        with tempfile.TemporaryDirectory() as d:
            crate(d, MANIFEST, {
                "tests/main.rs": "mod a;\n",
                "tests/a.rs": "",
                "tests/alone.rs": "",
                "tests/forgotten.rs": "",
            })
            self.assertEqual(check.undeclared(d), [os.path.join(d, "tests", "forgotten.rs")])

    def test_a_path_attribute_counts(self):
        with tempfile.TemporaryDirectory() as d:
            crate(d, MANIFEST, {
                "tests/main.rs": '#[path = "helpers/x.rs"]\nmod x;\n',
                "tests/helpers/x.rs": "",
                "tests/alone.rs": "",
            })
            self.assertEqual(check.undeclared(d), [])

    def test_a_crate_with_autotests_is_not_read(self):
        with tempfile.TemporaryDirectory() as d:
            crate(d, '[package]\nname = "c"\n', {"tests/anything.rs": ""})
            self.assertEqual(check.undeclared(d), [])

    def test_a_target_turned_off_must_be_gathered(self):
        with tempfile.TemporaryDirectory() as ws:
            c = os.path.join(ws, "crates", "c")
            crate(c, '[package]\nname = "c"\n\n[[test]]\nname = "a"\ntest = false\n', {"tests/a.rs": ""})
            self.assertEqual(check.ungathered(c, check.gathered_roots(ws)), [os.path.join(c, "tests", "a.rs")])
            os.makedirs(os.path.join(ws, check.GATHER))
            with open(os.path.join(ws, check.GATHER, "c.rs"), "w") as f:
                f.write('#[path = "../../c/tests/a.rs"]\nmod a;\n')
            self.assertEqual(check.ungathered(c, check.gathered_roots(ws)), [])

    def test_a_wasm_only_target_turned_off_passes(self):
        with tempfile.TemporaryDirectory() as ws:
            c = os.path.join(ws, "crates", "c")
            crate(c, '[package]\nname = "c"\n\n[[test]]\nname = "w"\ntest = false\n',
                  {"tests/w.rs": '//! x\n#![cfg(target_arch = "wasm32")]\n'})
            self.assertEqual(check.ungathered(c, check.gathered_roots(ws)), [])


if __name__ == "__main__":
    unittest.main()
