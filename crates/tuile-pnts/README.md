<!-- SPDX-License-Identifier: MIT OR Apache-2.0 -->
<!-- Copyright (c) lapoule.dev -->

# tuile-pnts

Codec for the Point Cloud tile (pnts, 3D Tiles 1.0): a 28-byte header, a
feature table that says where each point is and what colour, and a batch
table of per-point (or per-batch) properties.

[`parse`] reads every semantic of the format into typed values, without
losing precision:

- positions plain (`POSITION`, float32) or quantized (`POSITION_QUANTIZED`,
  uint16, with `QUANTIZED_VOLUME_OFFSET` and `QUANTIZED_VOLUME_SCALE`),
  read back in f64 by [`Positions::get`];
- the `RTC_CENTER` translation, inline or in the binary body;
- colours `RGBA`, `RGB`, `RGB565` or `CONSTANT_RGBA`, in the specification's
  order of precedence, as RGBA8 by [`Colours::rgba8`];
- normals plain (`NORMAL`) or oct-encoded (`NORMAL_OCT16P`), as unit
  vectors by [`Normals::get`];
- `BATCH_ID` (8, 16 or 32 bits) and `BATCH_LENGTH`;
- every batch-table property as a typed column (binary, any component type
  and VEC2 to VEC4) or as the JSON array it was written as.

Compressed attributes (`3DTILES_draco_point_compression`) are decoded:
positions, colours, normals, batch ids and per-point batch-table
properties, any of them compressed and the others plain beside the stream.
A compressed position is placed on its quantization grid in f64
([`Positions::Exact`]), never through f32. The stream is decoded within the
tile's own counts (`POINTS_LENGTH`, the components the tables name): one
that claims more is refused before anything is allocated for it, and a cut
or corrupt stream is a named error ([`compressed::CompressedError`]). The
[`compressed`] module also decodes glTF's compressed primitives.

Extensions it does not read (a batch-table hierarchy, for one) are named in
[`Pnts::unread`], never dropped without a word.

[`encode`] builds a valid container around tables a caller wrote: what
tests and tilers need.

No I/O, no unsafe, wasm-clean.

## Where it sits

No workspace dependency. Used by `tuile-core`, whose content decoder turns
a pnts tile into a point-cloud content placed in the tile's local frame.

## Example

```rust
// Two points, float positions, RGB colours.
let mut binary = Vec::new();
for v in [0.0f32, 0.0, 0.0, 1.0, 2.0, 3.0] {
    binary.extend_from_slice(&v.to_le_bytes());
}
binary.extend_from_slice(&[255, 0, 0, 0, 255, 0]);
let pnts = tuile_pnts::encode(
    r#"{"POINTS_LENGTH":2,"POSITION":{"byteOffset":0},"RGB":{"byteOffset":24}}"#,
    &binary,
    "",
    &[],
);
let parsed = tuile_pnts::parse(&pnts)?;
assert_eq!(parsed.points_length, 2);
assert_eq!(parsed.positions.get(1), Some([1.0, 2.0, 3.0]));
assert_eq!(parsed.colours.rgba8(0), Some([255, 0, 0, 255]));
# Ok::<(), tuile_pnts::PntsError>(())
```

## Features

None.

## Documentation

- [`docs/02-3d-tiles-primer.md`](https://github.com/lapoule-dev/tuile/blob/main/docs/02-3d-tiles-primer.md)
- [`docs/10-crate-core.md`](https://github.com/lapoule-dev/tuile/blob/main/docs/10-crate-core.md)
