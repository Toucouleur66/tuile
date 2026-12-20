// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev
//
// The shared documents (crates/tuile-scene/tests/shared/), built with this
// package's builders, validated and digested by the Rust model: each must
// reach the digest the Rust and Python surfaces reach.

import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";

// The same suite against both bindings: the native addon (the package's
// `node` export) by default, WebAssembly with TUILE_SCENE_BINDING=wasm.
const wanted = process.env.TUILE_SCENE_BINDING ?? "native";
const surface = await import(wanted === "wasm" ? "../index.js" : "../node.js");
const { at, check, direction, fromJson, fromYaml, keys, module, physical, scene, SceneRefusal } =
  surface;

const shared = new URL("../../tests/shared/", import.meta.url);
await surface.load(
  wanted === "wasm"
    ? await readFile(new URL("../wasm/tuile_scene_bg.wasm", import.meta.url))
    : undefined,
);
const digests = JSON.parse(await readFile(new URL("digests.json", shared), "utf8"));

test(`the ${wanted} binding answers`, () => {
  assert.equal(surface.binding(), wanted);
});

const built = {
  empty: scene(),
  evening: scene({
    time: { at: at("2026-06-21T18:30:00+02:00") },
    sky: { sun: "real", moon: "real", stars: "on" },
    atmosphere: {
      use: "clear",
      clarity: keys([0, 0.4], [3600, 0.85]),
      refraction: "off",
      aerial_perspective: "on",
    },
    look: {
      exposure_ev: keys([0, 0.5], [20, 1]),
      contrast: 1.05,
      saturation: 0.95,
      white_balance: "daylight",
      ground: "lit",
    },
  }),
  physical: scene({
    atmosphere: {
      physical: physical({
        medium: {
          rayleigh: { scattering_per_m: [5.802e-6, 13.558e-6, 33.1e-6], scale_height_m: 8000 },
          aerosol: {
            aod_550: 0.06,
            scale_height_m: 1200,
            single_scattering_albedo: 0.9,
            anisotropy: 0.8,
          },
          ozone: {
            absorption_per_m: [0.65e-6, 1.881e-6, 0.085e-6],
            centre_m: 25000,
            half_width_m: 15000,
          },
        },
        planet: { thickness_m: 100000, ground_albedo: 0.3 },
      }),
    },
  }),
  diagram: scene({
    time: { at: at("now") },
    sky: {
      sun: direction(keys([0, 0], [20, 120], [40, 240], [60, 359]), 30),
      moon: "off",
      stars: "off",
    },
    atmosphere: "off",
    look: { exposure_ev: "auto", white_balance: [1, 0.95, 0.9], ground: "flat" },
  }),
  bodies: scene({
    sky: {
      sun: "off",
      bodies: [
        {
          name: "key-light",
          direction: direction(220, 35),
          radiance: 4,
          colour: "#fff1dc",
          size_deg: 3,
        },
        {
          name: "second-moon",
          module: module({
            url: "https://modules.example/second-moon.wasm",
            digest: `sha256:${"1".repeat(64)}`,
            implements: "body",
            params: { period_days: "number", tint: "colour" },
          }),
          with: { period_days: 9.2, tint: "#d8d0c0" },
        },
      ],
    },
    atmosphere: { use: "hazy", towns: { glow: 0.5 } },
  }),
};

test("every shared document is built here", () => {
  assert.deepEqual(Object.keys(built).sort(), Object.keys(digests).sort());
});

for (const [name, document] of Object.entries(built)) {
  test(`${name}: built, it reaches the shared digest`, async () => {
    const written = await readFile(new URL(`${name}.json`, shared), "utf8");
    const fromBuilders = check(document);
    assert.equal(fromBuilders.digest, digests[name]);
    assert.equal(fromJson(written).digest, digests[name]);
    // Its YAML reads back to the same document.
    assert.equal(fromYaml(fromBuilders.yaml).digest, digests[name]);
  });
}

test("a refusal carries its node and its name", () => {
  assert.throws(
    () => check(scene({ look: { contrast: 9 } })),
    (error) =>
      error instanceof SceneRefusal &&
      error.path === "/look/contrast" &&
      error.code === "out-of-range" &&
      error.message.startsWith("/look/contrast: "),
  );
  assert.throws(
    () => fromYaml("scene: 0\nlook: &a { contrast: 1 }\n"),
    (error) => error instanceof SceneRefusal && error.code === "yaml-anchor" && error.path === "/look",
  );
  assert.throws(
    () => check({ scene: 0, camera: {} }),
    (error) => error instanceof SceneRefusal && error.code === "not-in-this-version",
  );
  assert.equal(surface.schema().properties.scene.type, "integer");
});

test("a Date is written in UTC", () => {
  assert.equal(at(new Date(Date.UTC(2026, 5, 21, 16, 30))), "2026-06-21T16:30:00.000Z");
});
