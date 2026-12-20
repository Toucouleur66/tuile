// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev
//
// What both environments share: the builders, the refusal, and the surface
// over a binding. A binding is the Rust model reached one way or the other —
// the native addon in Node, WebAssembly in a browser — and offers the same
// three functions: `check(text, notation)` returning an outcome object,
// `schema()` and `languageVersion()`. Nothing here re-implements a rule.

/** The `scene` number of the documents this package writes and reads. */
export const LANGUAGE_VERSION = 0;

/** The schema an atmosphere's `physical` block is written against. */
export const AIR_SCHEMA = "tuile-air-defaults/1";

/** A document the model refuses: the node, the refusal's name, its sentence. */
export class SceneRefusal extends Error {
  constructor(message, path, code) {
    super(message);
    this.name = "SceneRefusal";
    /** The node refused, as a JSON Pointer ("" for the whole document). */
    this.path = path;
    /** The refusal's name: `out-of-range`, `unknown-field`… */
    this.code = code;
  }
}

/** The surface over a binding: `check`, `fromJson`, `fromYaml`, `schema`. */
export function surface(binding) {
  const version = binding.languageVersion();
  if (version !== LANGUAGE_VERSION) {
    throw new Error(`the model reads scene ${version}, this package writes scene ${LANGUAGE_VERSION}`);
  }
  const run = (text, notation) => {
    const out = binding.check(text, notation);
    if (!out.ok) {
      throw new SceneRefusal(out.message, out.path, out.code);
    }
    return {
      document: JSON.parse(out.canonical),
      canonical: out.canonical,
      digest: out.digest,
      yaml: out.yaml,
    };
  };
  return {
    check: (document) => run(JSON.stringify(document), "json"),
    fromJson: (text) => run(text, "json"),
    fromYaml: (text) => run(text, "yaml"),
    schema: () => JSON.parse(binding.schema()),
  };
}

// Builders. Each returns plain data, the document's own words; the parts left
// out are left out of the document, so the model's defaults fill them.

function defined(object) {
  return Object.fromEntries(
    Object.entries(object).filter(([, value]) => value !== undefined),
  );
}

/** A whole document: `scene` set, the parts given, nothing else. */
export function scene(parts = {}) {
  return { scene: LANGUAGE_VERSION, ...defined(parts) };
}

/** A value keyed in time: `keys([0, 0.4], [3600, 0.85])`. */
export function keys(...pairs) {
  return { keys: pairs.map(([time, value]) => [time, value]) };
}

/** `time.at`: `"now"`, an RFC 3339 text as written, or a `Date` (in UTC). */
export function at(when) {
  return when instanceof Date ? when.toISOString() : when;
}

/** A direction in the sky: azimuth clockwise from true north, elevation. */
export function direction(azimuth_deg, elevation_deg) {
  return { azimuth_deg, elevation_deg };
}

/** An atmosphere's `physical` block, its schema written in. */
export function physical(parts = {}) {
  return { schema: AIR_SCHEMA, ...defined(parts) };
}

/** A module brought by the author: where, its digest, what it implements. */
export function module({ url, digest, implements: interface_, params }) {
  return defined({ from: { url }, digest, implements: interface_, params });
}
