// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev
//
// The package from JavaScript's side: the shared documents
// (crates/tuile-scene/tests/shared/), read through the bindings wasm-bindgen
// wrote, each reaching the digest the Rust and Python surfaces reach. One of
// the few files of the package written by hand: it proves the generated
// surface from the language its authors use. Run against the Node build by
// default, the browser build with TUILE_SCENE_BUILD=web.

import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";

const build = process.env.TUILE_SCENE_BUILD ?? "node";
const surface = await import(`../wasm/${build}/tuile_scene.js`);
if (build === "web") {
  surface.initSync({
    module: await readFile(new URL("../wasm/web/tuile_scene_bg.wasm", import.meta.url)),
  });
}
const { check, fromJson, fromYaml, languageVersion, schema, SceneRefusal } = surface;

const shared = new URL("../../tests/shared/", import.meta.url);
const digests = JSON.parse(await readFile(new URL("digests.json", shared), "utf8"));

test(`the ${build} build reads scene ${languageVersion()}`, () => {
  assert.equal(languageVersion(), 0);
  assert.equal(JSON.parse(schema()).properties.scene.type, "integer");
});

for (const [name, digest] of Object.entries(digests)) {
  test(`${name}: read as text and as data, it reaches the shared digest`, async () => {
    const written = await readFile(new URL(`${name}.json`, shared), "utf8");
    const read = fromJson(written);
    assert.equal(read.digest, digest);
    assert.equal(check(JSON.parse(written)).digest, digest);
    // Its YAML reads back to the same document.
    assert.equal(fromYaml(read.yaml).digest, digest);
  });
}

test("a refusal carries its node and its name", () => {
  assert.throws(
    () => check({ scene: 0, look: { contrast: 9 } }),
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
  // A number JSON cannot hold reaches the model as `null`, which it refuses.
  assert.throws(
    () => check({ scene: 0, look: { contrast: Number.NaN } }),
    (error) => error instanceof SceneRefusal && error.path === "/look/contrast",
  );
});
