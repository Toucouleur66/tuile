# @lapoule-dev/tuile-scene

The scene document from JavaScript and TypeScript, for the parts the model
reads in this version: `time.at`, `sky`, `atmosphere` and `look`.

Nothing of this package is written by hand in JavaScript or TypeScript:

- **The functions and classes** are the Rust crate of this directory,
  `tuile-scene-web`, compiled to WebAssembly; `wasm-bindgen` writes their
  JavaScript and their declarations. `check(document)`, `fromJson(text)` and
  `fromYaml(text)` hand the document to the model (`tuile-scene`), which
  validates it, writes its canonical form (RFC 8785 JSON) and its digest
  (`sha256:` and the hexadecimal SHA-256 of the canonical form) — the same
  as the Rust and Python surfaces give — and returns them in a `Checked`,
  with the document in the YAML profile. A refusal is thrown as a
  `SceneRefusal` carrying `path` (a JSON Pointer), `code` (the refusal's
  stable name) and the model's sentence. There is no second validator in
  JavaScript.
- **The document's types** (`Document`, `ExprNumber`, `KeysAngle`…) are
  derived from the model's own Rust types (`tuile_scene::types`, through a
  `specta` derive behind the crate's `types` feature) into
  `types/scene.d.ts`, which a Rust test holds equal to what the model
  derives, and which `wasm-bindgen` writes into the package's declarations.
  Not generated from the JSON Schema: the schema is for editors and tools.

One build, two entry points, chosen by the package's conditional exports:
Node gets `wasm/node/` (an ES module that reads its WebAssembly beside
itself when imported), anything else `wasm/web/` (handed its bytes or its
address by `init`).

```ts
import init, { check, type Document } from "@lapoule-dev/tuile-scene";

await init(); // in a browser or a worker; in Node, nothing to load
const evening: Document = {
  scene: 0,
  time: { at: "2026-06-21T18:30:00+02:00" },
  atmosphere: { use: "clear", clarity: { keys: [[0, 0.4], [3600, 0.85]] } },
};
const { digest, yaml } = check(evening);
```

Build: `crates/tuile-scene/web/build.sh` (wasm-bindgen at the version in
`Cargo.lock`), then `npm ci`, `npm run check` (tsc over the declarations and
`test/types.ts`), `npm test` (the shared documents through each entry
point). Not published.

Written by hand, and why: `package.json` (the package's metadata and
exports), `tsconfig.json` and `build.sh` (the tools' configuration), and the
tests in `test/`, which prove the generated surface from the language its
authors write.

Not in this version: the rest of the language (layers, camera, `define`,
imports) and every operator but `keys`.

## The crate `tuile-scene-web`

This directory is also the Rust crate `tuile-scene-web`, a sub-crate of
`tuile-scene` and a member of the workspace: the package's whole surface, in
`src/bindings.rs`. The crate's manifest stays `rlib`; `build.sh` asks for
the `cdylib` for the one wasm build, as the viewer's package does.
