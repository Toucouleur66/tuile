// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The corridor staged in memory and looked up: `docs/23-flight-bench.md`
//! §3.1 and §3.2. The corridor's format, its checks and its writer are
//! `tuile_raster_bake::corridor`.
//!
//! **Opening stages the corridor in memory** ([`Corridor::open`]): every
//! archive is read once into one buffer and hashed there, once, so a run
//! reads no disk and the checksum costs one pass over bytes already read
//! (about a second and a half per gigabyte of SHA-256 on a core without
//! hardware support, much less with it). Resident cost is the archives' total
//! size, which [`Corridor::staged_bytes`] reports and
//! [`StageOptions::max_staged_bytes`] bounds before anything is read.

use std::path::{Path, PathBuf};

use bytes::Bytes;
use pmtiles::Compression;
use sha2::{Digest, Sha256};
use tuile_raster_bake::corridor::{
    archive_coord, digest_of, hex, open_reader, Layer, Reader, Role, Spec, CORRIDOR_FILE,
};

use crate::scenario::Scenario;

/// How a corridor is opened.
#[derive(Debug, Clone, Copy, Default)]
pub struct StageOptions {
    /// Refuse a corridor whose archives total more than this, before reading
    /// any. `None`: no limit (the runner states one for its task).
    pub max_staged_bytes: Option<u64>,
}

/// One layer, staged.
pub struct Staged {
    pub layer: Layer,
    /// The archive's size, bytes.
    pub bytes: u64,
    reader: Reader,
}

/// What looking a tile up found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lookup {
    /// A layer declares the tile and holds it.
    Held { layer: usize, bytes: Bytes },
    /// At least one layer declares the tile and none holds it: the corridor
    /// is defective.
    Incomplete,
    /// No layer declares it.
    Outside,
}

/// A corridor, opened, verified and staged in memory.
pub struct Corridor {
    pub spec: Spec,
    /// The first 16 hex digits of the SHA-256 of `corridor.toml`'s bytes.
    pub digest: String,
    pub dir: PathBuf,
    layers: Vec<Staged>,
    staged_bytes: u64,
}

impl Corridor {
    /// Opens `dir` (`…/corridors/<name>/<digest>`): reads and checks
    /// `corridor.toml`, checks the directory against its name and digest,
    /// reads every archive into memory and verifies its `sha256` there.
    ///
    /// Reads and hashes each archive once, on a blocking thread of its own,
    /// the archives in parallel; the hash is one pass over bytes already in
    /// memory, so verifying costs no second read of the disk.
    pub async fn open(dir: &Path, options: StageOptions) -> Result<Self, String> {
        let dir = dir
            .canonicalize()
            .map_err(|e| format!("{}: {e}", dir.display()))?;
        let file = dir.join(CORRIDOR_FILE);
        let raw = std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
        let text = std::str::from_utf8(&raw).map_err(|e| format!("{CORRIDOR_FILE}: {e}"))?;
        let spec = Spec::parse(text)?;
        let digest = digest_of(&raw);
        let component = |p: Option<&Path>| {
            p.and_then(|p| p.file_name())
                .and_then(|n| n.to_str())
                .map(str::to_owned)
        };
        if component(Some(&dir)).as_deref() != Some(digest.as_str()) {
            return Err(format!(
                "{} is not where its corridor.toml belongs: the digest of the file is {digest}",
                dir.display()
            ));
        }
        if component(dir.parent()).as_deref() != Some(spec.name.as_str()) {
            return Err(format!(
                "{} is not where corridor {} belongs: the parent directory is named for it",
                dir.display(),
                spec.name
            ));
        }
        let mut total = 0u64;
        for layer in &spec.layers {
            let path = dir.join(&layer.archive);
            total += std::fs::metadata(&path)
                .map_err(|e| format!("layer {}: {}: {e}", layer.name, path.display()))?
                .len();
        }
        if let Some(limit) = options.max_staged_bytes {
            if total > limit {
                return Err(format!(
                    "the corridor's archives total {total} bytes, over the {limit} allowed to \
                     stage in memory"
                ));
            }
        }
        let staging = spec.layers.iter().cloned().map(|layer| {
            let path = dir.join(&layer.archive);
            async move {
                let staged = tokio::task::spawn_blocking(move || stage(layer, &path))
                    .await
                    .map_err(|e| e.to_string())??;
                Ok::<_, String>(staged)
            }
        });
        let bytes = futures_util::future::try_join_all(staging).await?;
        let mut layers = Vec::with_capacity(bytes.len());
        for (layer, data) in bytes {
            let size = data.len() as u64;
            let reader = open_reader(data)
                .await
                .map_err(|e| format!("layer {}: {}: {e}", layer.name, layer.archive))?;
            let header = reader.get_header();
            if header.tile_compression != Compression::None {
                return Err(format!(
                    "layer {}: the archive's tiles are compressed ({:?}); a corridor's are stored \
                     as served",
                    layer.name, header.tile_compression
                ));
            }
            if header.tile_type != layer.role.tile_type() {
                return Err(format!(
                    "layer {}: the archive holds {:?}, a {} layer's are {:?}",
                    layer.name,
                    header.tile_type,
                    layer.role.route(),
                    layer.role.tile_type()
                ));
            }
            layers.push(Staged {
                layer,
                bytes: size,
                reader,
            });
        }
        Ok(Self {
            spec,
            digest,
            dir,
            layers,
            staged_bytes: total,
        })
    }

    /// The archives' total size: what staging holds in memory, bytes.
    pub fn staged_bytes(&self) -> u64 {
        self.staged_bytes
    }

    /// The staged layers, in file order.
    pub fn layers(&self) -> &[Staged] {
        &self.layers
    }

    /// Checks the corridor opened against the scenario that will fly it: the
    /// scenario names this corridor and the digest it was composed over.
    pub fn check_scenario(&self, scenario: &Scenario) -> Result<(), String> {
        let name = scenario
            .corridor
            .as_deref()
            .ok_or("the scenario names no corridor (scenario.corridor)")?;
        let digest = scenario
            .corridor_digest
            .as_deref()
            .ok_or("the scenario names no corridor digest (scenario.corridor_digest)")?;
        if name != self.spec.name {
            return Err(format!(
                "the scenario flies corridor {name}, this is {}",
                self.spec.name
            ));
        }
        if digest != self.digest {
            return Err(format!(
                "the scenario was composed over corridor digest {digest}, this corridor's is {}",
                self.digest
            ));
        }
        Ok(())
    }

    /// Looks tile `(level, x, y)` up as a client addresses it (terrain TMS,
    /// imagery XYZ): the first layer of the role, in file order, that
    /// declares it and holds it answers.
    pub async fn lookup(&self, role: Role, level: u32, x: u64, y: u64) -> Lookup {
        let mut declared = false;
        for (index, staged) in self.layers.iter().enumerate() {
            if staged.layer.role != role || !staged.layer.declares(level, x, y) {
                continue;
            }
            declared = true;
            let Some(coord) = archive_coord(role, level, x, y) else {
                continue;
            };
            if let Ok(Some(bytes)) = staged.reader.get_tile(coord).await {
                return Lookup::Held {
                    layer: index,
                    bytes,
                };
            }
        }
        if declared {
            Lookup::Incomplete
        } else {
            Lookup::Outside
        }
    }
}

/// Reads an archive into memory and checks its checksum there.
fn stage(layer: Layer, path: &Path) -> Result<(Layer, Bytes), String> {
    let data = std::fs::read(path)
        .map_err(|e| format!("layer {}: {}: {e}", layer.name, path.display()))?;
    let got = hex(&Sha256::digest(&data));
    if got != layer.sha256 {
        return Err(format!(
            "layer {}: archive {} has sha256 {got}, corridor.toml says {}",
            layer.name, layer.archive, layer.sha256
        ));
    }
    Ok((layer, Bytes::from(data)))
}
