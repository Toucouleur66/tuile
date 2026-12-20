// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev
//
// The scene document in Node: the same surface as index.js, the model
// reached through a native addon (`crates/tuile-scene/node`, Node-API) built
// for this platform as `native/tuile_scene.node`. Where no addon is built —
// a platform without a prebuilt binary — it falls back to the WebAssembly
// build, read from `wasm/` beside this file.

import { readFile } from "node:fs/promises";
import { createRequire } from "node:module";

import { surface } from "./core.js";

export { AIR_SCHEMA, LANGUAGE_VERSION, SceneRefusal, at, direction, keys, module, physical, scene } from "./core.js";

function nativeBinding() {
  try {
    return createRequire(import.meta.url)("./native/tuile_scene.node");
  } catch (error) {
    if (error && error.code === "MODULE_NOT_FOUND") {
      return undefined;
    }
    throw error;
  }
}

let bound;
const addon = nativeBinding();
if (addon) {
  bound = surface(addon);
}

let ready;

/**
 * Loads the model. With the native addon it is already loaded and this
 * resolves at once; without it, the WebAssembly build is read (`source` as
 * index.js's `load` takes it, by default `wasm/tuile_scene_bg.wasm`).
 */
export function load(source) {
  ready ??= bound
    ? Promise.resolve()
    : (async () => {
        const wasm = await import("./wasm/tuile_scene.js");
        const bytes = source ?? (await readFile(new URL("./wasm/tuile_scene_bg.wasm", import.meta.url)));
        await wasm.default({ module_or_path: bytes });
        bound = surface(wasm);
      })();
  return ready;
}

/** Which binding answers: `"native"`, or `"wasm"` (the fallback). */
export const binding = () => (addon ? "native" : "wasm");

function model() {
  if (!bound) {
    throw new Error("the scene model is not loaded: no native addon for this platform; await load() first");
  }
  return bound;
}

export const check = (document) => model().check(document);
export const fromJson = (text) => model().fromJson(text);
export const fromYaml = (text) => model().fromYaml(text);
export const schema = () => model().schema();
