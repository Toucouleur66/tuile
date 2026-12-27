// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A ground served by a host of one's own: a terrain layer and an imagery
//! layer, by their addresses, as the environment names them.
//!
//! ```text
//! TUILE_HOST_TERRAIN  the directory holding the terrain's layer.json
//! TUILE_HOST_IMAGERY  {z}/{x}/{y} template, Web Mercator
//! TUILE_HOST_HEADER   <name>: <value>, sent with every request
//! ```

use std::sync::Arc;

use bytes::Bytes;
use tuile_core::fetch::{Credential, FetchError, Fetched, TileFetcher};
use tuile_core::raster::{ImageryCoord, ImageryProvider, RasterError, TilingScheme};
use tuile_planetary::Sources;
use tuile_terrain::{LayerJson, TerrainSource, TerrainSourceError, TileCoord};
use url::Url;

/// The asset numbers a host's two layers are named by in packs and stores.
pub const HOST_TERRAIN: i64 = 1_000_001_001;
pub const HOST_IMAGERY: i64 = 1_000_001_002;

/// A host's ground: where its two layers are.
#[derive(Clone)]
pub struct HostGround {
    pub terrain: Url,
    pub imagery: String,
    header: Option<(String, String)>,
}

impl std::fmt::Debug for HostGround {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "HostGround({}, {})", self.terrain, self.imagery)
    }
}

impl HostGround {
    /// The host's ground as the environment names it; `None` when it names
    /// no terrain.
    pub fn from_env() -> Result<Option<Self>, String> {
        let said = |name: &str| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
        let Some(terrain) = said("TUILE_HOST_TERRAIN") else {
            return Ok(None);
        };
        let terrain = Url::parse(&format!("{}/", terrain.trim_end_matches('/')))
            .map_err(|e| format!("TUILE_HOST_TERRAIN: {e}"))?;
        let imagery =
            said("TUILE_HOST_IMAGERY").ok_or("TUILE_HOST_TERRAIN without TUILE_HOST_IMAGERY")?;
        let header = match said("TUILE_HOST_HEADER") {
            None => None,
            Some(line) => {
                let (name, value) = line
                    .split_once(':')
                    .ok_or("TUILE_HOST_HEADER is <name>: <value>")?;
                Some((name.trim().to_string(), value.trim().to_string()))
            }
        };
        Ok(Some(Self {
            terrain,
            imagery,
            header,
        }))
    }

    /// The transport: no cache of its own, the tile store keeps the tiles.
    async fn http(&self) -> Result<Arc<dyn TileFetcher>, String> {
        let http = tuile_native_fetchers::NativeHttp::with_transport(
            tuile_native_fetchers::TransportConfig {
                retry: tuile_native_fetchers::RetryConfig::patient(),
                ..tuile_native_fetchers::TransportConfig::at(
                    std::env::temp_dir().join("tuile-host-ground"),
                )
            },
        )
        .await
        .map_err(|e| e.to_string())?;
        Ok(match &self.header {
            Some((name, value)) => Arc::new(http.with_credential(Credential::under(name, value))),
            None => Arc::new(http),
        })
    }
}

#[async_trait::async_trait]
impl Sources for HostGround {
    async fn terrain(&self, asset: i64) -> Result<(LayerJson, Arc<dyn TerrainSource>), String> {
        if asset != HOST_TERRAIN {
            return Err(format!("terrain asset {asset} is not the host's"));
        }
        let http = self.http().await?;
        let url = self
            .terrain
            .join("layer.json")
            .map_err(|e| format!("layer.json: {e}"))?;
        let body = http.fetch(&url).await.map_err(|e| e.to_string())?;
        let layer = LayerJson::from_slice(&body).map_err(|e| format!("layer.json: {e}"))?;
        let source = HostTerrain {
            http,
            base: self.terrain.clone(),
            layer: layer.clone(),
        };
        Ok((layer, Arc::new(source)))
    }

    async fn imagery(&self, asset: i64) -> Result<Arc<dyn ImageryProvider>, String> {
        if asset != HOST_IMAGERY {
            return Err(format!("imagery asset {asset} is not the host's"));
        }
        Ok(Arc::new(HostImagery {
            http: self.http().await?,
            template: self.imagery.clone(),
        }))
    }
}

struct HostTerrain {
    http: Arc<dyn TileFetcher>,
    base: Url,
    layer: LayerJson,
}

#[async_trait::async_trait]
impl TerrainSource for HostTerrain {
    async fn fetch_tile(&self, coord: TileCoord) -> Result<Fetched<Vec<u8>>, TerrainSourceError> {
        let relative = self
            .layer
            .tile_url(coord)
            .ok_or_else(|| TerrainSourceError::failed("layer.json has no tile template"))?;
        let url = self
            .base
            .join(&relative)
            .map_err(|e| TerrainSourceError::failed(e.to_string()))?;
        match self.http.fetch(&url).await {
            Ok(bytes) => Ok(Fetched {
                value: bytes.to_vec(),
                ttl: None,
            }),
            Err(FetchError::NotFound(url)) => Err(TerrainSourceError::no_such_tile(format!(
                "{url}: no such tile"
            ))),
            Err(e) => Err(TerrainSourceError::failed(e.to_string())),
        }
    }
}

struct HostImagery {
    http: Arc<dyn TileFetcher>,
    template: String,
}

#[async_trait::async_trait]
impl ImageryProvider for HostImagery {
    fn tiling_scheme(&self) -> TilingScheme {
        TilingScheme::web_mercator()
    }

    async fn fetch_tile_bytes(&self, c: ImageryCoord) -> Result<Fetched<Bytes>, RasterError> {
        let url: Url = self
            .template
            .replace("{z}", &c.level.to_string())
            .replace("{x}", &c.x.to_string())
            .replace("{y}", &c.y.to_string())
            .parse()
            .map_err(|e: url::ParseError| RasterError::Image(e.to_string()))?;
        let value = self.http.fetch(&url).await?;
        Ok(Fetched { value, ttl: None })
    }
}

/// The store's two layers of a host's ground.
pub fn host_layers() -> Vec<tuile_tile_server::LayerDef> {
    use tuile_tile_server::{Grid, LayerDef};
    let layer = |asset: i64, grid, tile_type: &str, content_type: &str, zone_level| LayerDef {
        name: crate::source_namespace(asset),
        grid,
        tile_type: tile_type.into(),
        tile_compression: "none".into(),
        zone_level,
        expiry_days: None,
        content_type: content_type.into(),
        index: false,
        licence: Some("The host's sources' terms".into()),
        attribution: None,
        derived_from: None,
    };
    vec![
        layer(
            HOST_TERRAIN,
            Grid::Geographic,
            "other",
            "application/vnd.quantized-mesh",
            9,
        ),
        layer(HOST_IMAGERY, Grid::WebMercator, "webp", "image/webp", 10),
    ]
}
