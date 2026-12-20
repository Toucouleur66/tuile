# SPDX-License-Identifier: MIT OR Apache-2.0
# Copyright (c) lapoule.dev
"""The shared documents (crates/tuile-scene/tests/shared/), built with this
package's builders, validated and digested by the Rust model: each must
reach the digest the Rust and TypeScript surfaces reach."""

import json
import unittest
from datetime import datetime, timedelta, timezone
from pathlib import Path

from tuile_scene import (
    SceneRefusal,
    at,
    check,
    direction,
    from_json,
    from_yaml,
    keys,
    module,
    physical,
    scene,
)

SHARED = Path(__file__).resolve().parents[2] / "tests" / "shared"
DIGESTS = json.loads((SHARED / "digests.json").read_text())

BUILT = {
    "empty": scene(),
    "evening": scene(
        time={"at": at("2026-06-21T18:30:00+02:00")},
        sky={"sun": "real", "moon": "real", "stars": "on"},
        atmosphere={
            "use": "clear",
            "clarity": keys((0, 0.4), (3600, 0.85)),
            "refraction": "off",
            "aerial_perspective": "on",
        },
        look={
            "exposure_ev": keys((0, 0.5), (20, 1)),
            "contrast": 1.05,
            "saturation": 0.95,
            "white_balance": "daylight",
            "ground": "lit",
        },
    ),
    "physical": scene(
        atmosphere={
            "physical": physical(
                medium={
                    "rayleigh": {
                        "scattering_per_m": [5.802e-6, 13.558e-6, 33.1e-6],
                        "scale_height_m": 8000,
                    },
                    "aerosol": {
                        "aod_550": 0.06,
                        "scale_height_m": 1200,
                        "single_scattering_albedo": 0.9,
                        "anisotropy": 0.8,
                    },
                    "ozone": {
                        "absorption_per_m": [0.65e-6, 1.881e-6, 0.085e-6],
                        "centre_m": 25000,
                        "half_width_m": 15000,
                    },
                },
                planet={"thickness_m": 100000, "ground_albedo": 0.3},
            )
        }
    ),
    "diagram": scene(
        time={"at": at("now")},
        sky={
            "sun": direction(keys((0, 0), (20, 120), (40, 240), (60, 359)), 30),
            "moon": "off",
            "stars": "off",
        },
        atmosphere="off",
        look={"exposure_ev": "auto", "white_balance": [1, 0.95, 0.9], "ground": "flat"},
    ),
    "bodies": scene(
        sky={
            "sun": "off",
            "bodies": [
                {
                    "name": "key-light",
                    "direction": direction(220, 35),
                    "radiance": 4,
                    "colour": "#fff1dc",
                    "size_deg": 3,
                },
                {
                    "name": "second-moon",
                    "module": module(
                        url="https://modules.example/second-moon.wasm",
                        digest="sha256:" + "1" * 64,
                        implements="body",
                        params={"period_days": "number", "tint": "colour"},
                    ),
                    "with": {"period_days": 9.2, "tint": "#d8d0c0"},
                },
            ],
        },
        atmosphere={"use": "hazy", "towns": {"glow": 0.5}},
    ),
}


class Shared(unittest.TestCase):
    def test_every_shared_document_is_built_here(self):
        self.assertEqual(sorted(BUILT), sorted(DIGESTS))

    def test_each_reaches_the_shared_digest(self):
        for name, document in BUILT.items():
            with self.subTest(name):
                built = check(document)
                self.assertEqual(built.digest, DIGESTS[name])
                written = (SHARED / f"{name}.json").read_text()
                self.assertEqual(from_json(written).digest, DIGESTS[name])
                self.assertEqual(from_yaml(built.yaml).digest, DIGESTS[name])


class Refusals(unittest.TestCase):
    def test_a_refusal_carries_its_node_and_its_name(self):
        with self.assertRaises(SceneRefusal) as caught:
            check(scene(look={"contrast": 9}))
        self.assertEqual(caught.exception.path, "/look/contrast")
        self.assertEqual(caught.exception.code, "out-of-range")
        self.assertTrue(str(caught.exception).startswith("/look/contrast: "))

        with self.assertRaises(SceneRefusal) as caught:
            from_yaml("scene: 0\nlook: &a { contrast: 1 }\n")
        self.assertEqual((caught.exception.path, caught.exception.code), ("/look", "yaml-anchor"))

        with self.assertRaises(SceneRefusal) as caught:
            # Refused by its type too: here the model is shown to refuse it.
            check({"scene": 0, "camera": {}})  # pyright: ignore[reportArgumentType]
        self.assertEqual(caught.exception.code, "not-in-this-version")

    def test_an_infinity_is_refused_before_the_model(self):
        with self.assertRaises(ValueError):
            check(scene(look={"contrast": float("inf")}))


class Builders(unittest.TestCase):
    def test_an_aware_datetime_is_written_in_utc(self):
        when = datetime(2026, 6, 21, 18, 30, tzinfo=timezone(timedelta(hours=2)))
        self.assertEqual(at(when), "2026-06-21T16:30:00Z")

    def test_a_naive_datetime_names_no_instant(self):
        with self.assertRaises(ValueError):
            at(datetime(2026, 6, 21, 18, 30))


if __name__ == "__main__":
    unittest.main()
