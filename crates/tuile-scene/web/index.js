// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev
//
// The scene document in a browser (and wherever no native addon is built):
// builders that write the document the model reads, and the model itself —
// `tuile-scene`, compiled to WebAssembly — to validate it, write its
// canonical form and digest it. In Node, the package's `node` export
// (node.js) reaches the same model through a native addon instead; the two
// have one surface and one set of types (index.d.ts).
//
// Plain JavaScript, usable without a TypeScript toolchain.

import init, * as wasm from "./wasm/tuile_scene.js";
import { surface } from "./core.js";

export { AIR_SCHEMA, LANGUAGE_VERSION, SceneRefusal, at, direction, keys, module, physical, scene } from "./core.js";

let ready;
let bound;

/**
 * Loads the model. `source` is what wasm-bindgen's `init` takes: the
 * module's bytes, a `Response`, a `URL`, or a compiled `WebAssembly.Module`;
 * left out, `wasm/tuile_scene_bg.wasm` beside this file is fetched. Later
 * calls return the first load.
 */
export function load(source) {
  ready ??= init(source === undefined ? undefined : { module_or_path: source }).then(() => {
    bound = surface(wasm);
  });
  return ready;
}

function model() {
  if (!bound) {
    throw new Error("the scene model is not loaded: await load() first");
  }
  return bound;
}

/**
 * Validates a document given as an object: returns it as the model reads
 * it, its canonical form (RFC 8785), its digest (`sha256:…`) and its YAML,
 * or throws a `SceneRefusal`.
 */
export const check = (document) => model().check(document);
/** `check` for a document written in JSON. */
export const fromJson = (text) => model().fromJson(text);
/** `check` for a document written in the strict YAML profile. */
export const fromYaml = (text) => model().fromYaml(text);
/** The JSON Schema the model emits, parsed. */
export const schema = () => model().schema();
/** Which binding answers: always `"wasm"` here; node.js says `"native"` when its addon is built. */
export const binding = () => "wasm";
