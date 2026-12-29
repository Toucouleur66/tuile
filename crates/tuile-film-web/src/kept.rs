// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Values kept by key in the origin's private file system: what a page's
//! film keeps between two renders, and between two reloads — the tile
//! store's small objects with their validators, and the source tiles a bake
//! reads as its frames ask for them.
//!
//! A value is the file of its key under the store's directory, written whole
//! or not at all ([`Opfs`]). A key is a path whose every name is escaped:
//! an address (`https://…?…`) is a key like any other. Nothing expires
//! here: a value is the bytes the origin gave, and whoever reads it knows
//! how to ask whether they are still the right ones (a validator, a digest).

use std::fmt::Write as _;
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use tuile_core::storage::ContentStore;
use tuile_film::artifacts::Artifacts;

use crate::opfs::Opfs;

/// Values kept in the private file system.
///
/// `Send + Sync` as the contract asks, and soundly so: it holds the names of
/// its directory, never a JavaScript handle ([`Opfs`]).
pub struct OpfsKept {
    files: Opfs,
}

impl OpfsKept {
    /// The values under the directory `under`, made when it is not there.
    pub async fn open(under: &str) -> Result<Self, String> {
        let files = Opfs::open(under).await.map_err(|e| e.to_string())?;
        Ok(Self { files })
    }
}

/// `key` as a path the private file system takes: each name escaped but
/// for letters, digits, `-`, `_` and `.`, and none of them empty, `.` or
/// `..`. Two keys are never one path.
pub fn path_of(key: &str) -> String {
    let mut path = String::with_capacity(key.len() + 8);
    for (i, name) in key.split('/').enumerate() {
        if i > 0 {
            path.push('/');
        }
        // `~` marks a name that is not one as given: empty, `.`, `..`.
        match name {
            "" => path.push('~'),
            "." => path.push_str("~."),
            ".." => path.push_str("~.."),
            _ => {
                for byte in name.bytes() {
                    match byte {
                        b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' => {
                            path.push(byte as char)
                        }
                        _ => {
                            let _ = write!(path, "%{byte:02X}");
                        }
                    }
                }
            }
        }
    }
    path
}

#[async_trait(?Send)]
impl ContentStore for OpfsKept {
    async fn get(&self, key: &str) -> Option<Bytes> {
        self.files
            .get(&path_of(key))
            .await
            .ok()
            .flatten()
            .map(Bytes::from)
    }

    /// Kept whatever the origin said of its lifetime: see the module.
    async fn put(&self, key: &str, value: Bytes, _ttl: Option<Duration>) {
        // Not kept is not an error: the value is asked of the origin again.
        let _ = self.files.put(&path_of(key), value.to_vec()).await;
    }

    async fn get_stale(&self, key: &str) -> Option<Bytes> {
        self.get(key).await
    }
}

/// The tiles a bake downloaded, read back as a tile store's layers: what a
/// page's render reads its pack's references in when no store was ever
/// written (`tuile_repository::ArchivedTiles::with_kept`).
///
/// A bake keeps a relief's tile under `mesh/<layer>/<level>/<x>/<y>` and an
/// imagery's under `img/<layer>/<level>/<x>/<y>`, as its source gave the
/// bytes; an empty value is the source's "nothing here". The render checks
/// each against the digest the pack recorded.
pub struct KeptTiles {
    kept: std::sync::Arc<OpfsKept>,
    layers: Vec<(tuile_repository::LayerInfo, &'static str)>,
}

impl KeptTiles {
    pub fn new(kept: std::sync::Arc<OpfsKept>) -> Self {
        Self {
            kept,
            layers: Vec::new(),
        }
    }

    /// The relief kept as `layer`, on the geographic grid.
    pub fn terrain(mut self, layer: &str) -> Self {
        self.layers.push((
            tuile_repository::LayerInfo {
                name: layer.to_string(),
                grid: "geographic".into(),
                max_level: 24,
                content_type: "application/vnd.quantized-mesh".into(),
            },
            "mesh",
        ));
        self
    }

    /// The imagery kept as `layer`, on its grid.
    pub fn imagery(mut self, layer: &str, geographic: bool) -> Self {
        self.layers.push((
            tuile_repository::LayerInfo {
                name: layer.to_string(),
                grid: if geographic {
                    "geographic"
                } else {
                    "web-mercator"
                }
                .into(),
                max_level: 24,
                content_type: "image/png".into(),
            },
            "img",
        ));
        self
    }
}

/// What an image's first bytes say it is.
fn sniffed(bytes: &[u8]) -> &'static str {
    match bytes {
        [0x89, b'P', b'N', b'G', ..] => "image/png",
        [0xFF, 0xD8, ..] => "image/jpeg",
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => "image/webp",
        _ => "application/octet-stream",
    }
}

#[async_trait(?Send)]
impl tuile_repository::TileRepository for KeptTiles {
    fn layers(&self) -> Vec<tuile_repository::LayerInfo> {
        self.layers.iter().map(|(info, _)| info.clone()).collect()
    }

    async fn tile(
        &self,
        layer: &str,
        level: u8,
        x: u32,
        y: u32,
    ) -> Result<Option<tuile_repository::Tile>, tuile_repository::RepoError> {
        let Some((info, kind)) = self.layers.iter().find(|(l, _)| l.name == layer) else {
            return Err(tuile_repository::RepoError::NotFound(format!(
                "layer {layer}"
            )));
        };
        let Some(bytes) = self
            .kept
            .get(&format!("{kind}/{layer}/{level}/{x}/{y}"))
            .await
        else {
            return Ok(None);
        };
        if bytes.is_empty() {
            return Ok(None);
        }
        let content_type = match *kind {
            "img" => sniffed(&bytes).to_string(),
            _ => info.content_type.clone(),
        };
        Ok(Some(tuile_repository::Tile {
            bytes: bytes.to_vec(),
            content_type,
        }))
    }
}
