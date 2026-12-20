# tuile-scene-node

The Node side of the JavaScript and TypeScript package the package in `crates/tuile-scene/web`:
`tuile-scene`'s reader, validator, canonical form and digest as a Node-API
addon, through `napi-rs`. In a browser the same package reaches the same
functions through WebAssembly (`tuile-scene-web`); both return the same
outcome objects, which the package turns into one surface.

- `check(text, notation)`: `{ ok: true, canonical, digest, yaml }`, or
  `{ ok: false, message, path, code }`.
- `schema()`: the JSON Schema the model emits, as text.
- `languageVersion()`: the `scene` number this model reads.

`crates/tuile-scene/web/build-native.sh` builds it as `native/tuile_scene.node`.
