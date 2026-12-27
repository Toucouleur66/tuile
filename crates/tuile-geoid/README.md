<!-- SPDX-License-Identifier: MIT OR Apache-2.0 -->
<!-- Copyright (c) lapoule.dev -->

# tuile-geoid

Heights given above a geoid or a national vertical datum, made heights
above the WGS84 ellipsoid — the heights Tuile draws.

- [`VerticalDatum`] — the workspace's one vocabulary of what heights are
  measured from: ellipsoidal, a global geoid ([`GlobalGeoid`]: EGM96,
  computed here, or EGM2008, read from a grid), or a datum designated by
  its EPSG code and defined by a grid of offsets ("ellipsoidal height =
  stated height + grid(lon, lat)"). EPSG vertical codes map onto it through
  [`EPSG_TABLE`]; any other code is refused, naming it.
  [`ToEllipsoidal`] converts, in `f64`, reading the grid through
  [`HeightOffsets`] — which a grid reader implements — and refuses a place
  where the grid has no value rather than add nothing.
- [`VerticalReference`] — what a relief's heights are measured from: the
  ellipsoid, the EGM96 geoid (EPSG:5773), or a datum designated by its EPSG
  code and given as a grid of offsets ([`OffsetGridSource`], whose layout
  its documentation states).
- [`VerticalModel`] — made by an async constructor that fetches the grid,
  if the reference has one, through a [`GridFetcher`] the host implements:
  **at run time, never at build time**, and no national grid is embedded.
  The cache is the host's, behind its fetcher; the model keeps nothing
  between two of them.
- [`WorldGeoid`] — EGM96, from its spherical harmonics (the `egm96` crate,
  with no default features: no download, no dependency), read between nodes
  a quarter degree apart computed on first use. It answers wherever no
  regional grid does.

No runtime, no transport: it builds for `wasm32-unknown-unknown`.

## Example

```rust
use tuile_geoid::{GridFetchError, GridFetcher, VerticalModel, VerticalReference};

struct NoNetwork;

#[async_trait::async_trait]
impl GridFetcher for NoNetwork {
    async fn fetch_grid(&self, url: &url::Url) -> Result<bytes::Bytes, GridFetchError> {
        Err(GridFetchError(format!("no network for {url}")))
    }
}

let model = futures_executor::block_on(VerticalModel::new(
    &VerticalReference::Egm96,
    &NoNetwork,
))
.expect("the world geoid needs no download");
// A height of 100 m above the geoid off the Gulf of Guinea, where the geoid
// stands about 17 m above the ellipsoid.
let h = model.ellipsoidal(0.0, 0.0, 100.0);
assert!((h - 117.16).abs() < 0.5, "{h}");
```

## Where it sits

Depends on no other crate of the workspace. Used by `tuile-catalogue`,
which designates a relief's vertical reference, by `tuile-raster`, which
reports the datum a GeoTIFF states and reads a grid of offsets, and by
`tuile-raster-bake`, which makes the heights it bakes ellipsoidal.
