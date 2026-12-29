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


if __name__ == "__main__":
    unittest.main()
