# Point-cloud tiles written by the compression format's reference encoder

Five files from the test data of the standard's reference web client,
redistributed unchanged under the Apache License 2.0 (text:
`LICENSE-APACHE` at the root of this repository; recorded in `NOTICE`).

Source, fetched 2026-12-20:
`https://github.com/CesiumGS/cesium/tree/main/Specs/Data/Cesium3DTiles/PointCloud`
(directory of each file given below), Apache-2.0.

The compressed tiles were written by the samples generator of that project,
which compresses with the compression format's reference encoder (its C++
library, through its JavaScript build). The plain tiles were written by the
same generator from the same points, so each compressed tile has a plain twin.

| File | Source directory | What it holds | SHA-256 |
|---|---|---|---|
| `pointCloudDraco.pnts` | `PointCloudDraco` | 1000 points; position, RGB and normal compressed; three per-point batch-table properties compressed | `1a81d47fcfdbefd7b53c8cb027f2663f3ad62c714ce96135855641ef6d956e51` |
| `pointCloudDracoPartial.pnts` | `PointCloudDracoPartial` | position compressed, RGB and normal plain beside the stream | `d69ba2cfe95afc2b83a9a7d0c4d6c72ebeda267f1d1140ab5c15d70548a11434` |
| `pointCloudDracoBatched.pnts` | `PointCloudDracoBatched` | position, RGB, normal and batch id compressed; eight batches | `95a4afec778870767ff0daa5db4cdc0041eec731140eba2608e22bcb23cad6f2` |
| `pointCloudNormals.pnts` | `PointCloudNormals` | plain twin: position, RGB, normal | `01a3add0fa85776c3585524c46507f1daf49e385477bf8356bac467aea5c56db` |
| `pointCloudBatched.pnts` | `PointCloudBatched` | plain twin: position, normal, batch id; the same batch table | `3a49469c81af47a840a6501c7b5f23fb23e446e23740592e9fc1dedf105de7a7` |

Twins, checked byte for byte before the files were taken: the positions of
`pointCloudNormals` and `pointCloudBatched` are the same, their normals are
the same and are `pointCloudDracoPartial`'s plain normals, and the RGB of
`pointCloudNormals` is `pointCloudDracoPartial`'s plain RGB. The compressed
batch-table properties have no plain twin in that test data; they are checked
for one value a point only, and against a twin in the generated tests.

The other compressed tiles in `tests/compressed.rs` are generated at test
time by the Rust decoder's own encoder, from points the test writes.
