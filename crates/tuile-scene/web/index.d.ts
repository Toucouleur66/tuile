// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev
//
// The functions of index.js. The document's own types are not written here:
// they are generated from the model's JSON Schema into types/scene.d.ts, and
// every type below is read from them.

import type {
  Direction,
  Document,
  Interface,
  Module,
  ParamType,
  Physical,
} from "./types/scene.js";

export type * from "./types/scene.js";

/** A whole document, as the model's JSON Schema describes it. */
export type SceneDocument = Document;
/** `time`: in this version, `time.at` only. */
export type TimePart = NonNullable<Document["time"]>;
/** `sky`: the Sun, the Moon, the stars, the author's bodies and backdrop. */
export type SkyPart = NonNullable<Document["sky"]>;
/** `atmosphere`: `"off"`, or the air: a preset, plain numbers, `physical`, or a brought medium or air. */
export type AtmospherePart = NonNullable<Document["atmosphere"]>;
/** `look`: exposure, contrast, saturation, white balance, ground light. */
export type LookPart = NonNullable<Document["look"]>;

/**
 * A value keyed in time, as `keys()` returns it: the generated `KeysNumber`,
 * `KeysAngle` and `KeysTriple` are its instances. Expressions beyond a
 * constant and `keys` — the rest of the language's algebra, and a function
 * traced into an expression — are not in this version: the generated
 * `Expr…` unions are their place.
 */
export interface Keys<V> {
  keys: [[number, V], ...[number, V][]];
}

/** The `scene` number of the documents this package writes and reads. */
export const LANGUAGE_VERSION: 0;
/** The schema an atmosphere's `physical` block is written against. */
export const AIR_SCHEMA: "tuile-air-defaults/1";

/** A document the model refuses: the node, the refusal's name, its sentence. */
export class SceneRefusal extends Error {
  /** The node refused, as a JSON Pointer ("" for the whole document). */
  readonly path: string;
  /** The refusal's name: `out-of-range`, `unknown-field`… */
  readonly code: string;
}

/** A document as the model reads it, its canonical form, digest and YAML. */
export interface Checked {
  document: SceneDocument;
  /** RFC 8785 canonical JSON. */
  canonical: string;
  /** `sha256:` and the hexadecimal SHA-256 of `canonical`. */
  digest: string;
  yaml: string;
}

/**
 * Loads the model: the module's bytes, a `Response`, a `URL`, or a compiled
 * `WebAssembly.Module`; left out, `wasm/tuile_scene_bg.wasm` beside index.js
 * is fetched. Later calls return the first load.
 */
export function load(
  wasm?: BufferSource | Response | URL | string | WebAssembly.Module,
): Promise<void>;
/** Which binding answers: the native addon (Node) or WebAssembly. */
export function binding(): "native" | "wasm";
/** Validates a document given as an object, or throws a `SceneRefusal`. */
export function check(document: SceneDocument): Checked;
/** `check` for a document written in JSON. */
export function fromJson(text: string): Checked;
/** `check` for a document written in the strict YAML profile. */
export function fromYaml(text: string): Checked;
/** The JSON Schema the model emits, parsed. */
export function schema(): object;

/** A whole document: `scene` set, the parts given, nothing else. */
export function scene(parts?: {
  time?: TimePart;
  sky?: SkyPart;
  atmosphere?: AtmospherePart;
  look?: LookPart;
}): SceneDocument;
/** A value keyed in time: `keys([0, 0.4], [3600, 0.85])`. */
export function keys<V>(...pairs: [[number, V], ...[number, V][]]): Keys<V>;
/** `time.at`: `"now"`, an RFC 3339 text as written, or a `Date` (in UTC). */
export function at(when: string | Date): string;
/** A direction in the sky: azimuth clockwise from true north, elevation. */
export function direction(
  azimuth_deg: Direction["azimuth_deg"],
  elevation_deg: Direction["elevation_deg"],
): Direction;
/** An atmosphere's `physical` block, its schema written in. */
export function physical(parts?: Omit<Physical, "schema">): Physical;
/** A module brought by the author: where, its digest, what it implements. */
export function module(module: {
  url: string;
  digest: string;
  implements: Interface;
  params?: Record<string, ParamType>;
}): Module;
