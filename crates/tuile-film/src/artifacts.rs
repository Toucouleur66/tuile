// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Where a film's artifacts are kept: what every chunk needs, the packs, the
//! parts and their receipts, the film. A farm keeps them in its object
//! store, a page in its origin's private file system; both under the same
//! keys ([`Keys`]), so what one made the other can find.
//!
//! Whole objects, as bytes: a page holds what it makes in memory anyway,
//! and the farm's own store, which streams files, is the one that holds
//! gigabytes.

use std::collections::BTreeMap;
use std::sync::Mutex;

use async_trait::async_trait;

use crate::parts::Stretch;

/// Why an artifact could not be read, written or listed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{key}: {why}")]
pub struct ArtifactError {
    pub key: String,
    pub why: String,
}

impl ArtifactError {
    pub fn new(key: &str, why: impl std::fmt::Display) -> Self {
        Self {
            key: key.to_string(),
            why: why.to_string(),
        }
    }
}

/// A store of whole objects under `/`-separated keys.
///
/// A store that cannot be reached is an error, never an absence: "not
/// there" sends a bake or a render off again, for nothing.
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait Artifacts {
    /// Puts `bytes` under `key`, replacing whatever was there: whole or not
    /// at all.
    async fn put(&self, key: &str, bytes: Vec<u8>) -> Result<(), ArtifactError>;

    /// The bytes under `key`, `None` when there is nothing there.
    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>, ArtifactError>;

    /// Whether there is something under `key`.
    async fn exists(&self, key: &str) -> Result<bool, ArtifactError>;

    /// Every key under the directory `prefix`, at any depth, sorted.
    async fn list(&self, prefix: &str) -> Result<Vec<String>, ArtifactError>;
}

/// The keys of a production: its packs under one directory, shared by every
/// film made from the same scene whatever its look, and its film under
/// another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keys {
    packs: String,
    film: String,
}

impl Keys {
    pub fn new(packs: &str, film: &str) -> Self {
        Self {
            packs: packs.trim_matches('/').to_string(),
            film: film.trim_matches('/').to_string(),
        }
    }

    /// That what every chunk needs is made: beside the packs.
    pub fn shared(&self) -> String {
        format!("{}/shared.json", self.packs)
    }

    pub fn pack(&self, frames: Stretch) -> String {
        format!("{}/{frames}.tuilepack", self.packs)
    }

    /// The directory of the parts.
    pub fn parts(&self) -> String {
        format!("{}/parts", self.film)
    }

    /// A part's encoded video.
    pub fn segment(&self, frames: Stretch) -> String {
        format!("{}/parts/{frames}.mp4", self.film)
    }

    /// What a part's segment is: put once the segment is.
    pub fn receipt(&self, frames: Stretch) -> String {
        format!("{}/parts/{frames}.json", self.film)
    }

    /// Said to stop the production.
    pub fn stop(&self) -> String {
        format!("{}/STOP", self.film)
    }

    pub fn film(&self) -> String {
        format!("{}/film.mp4", self.film)
    }

    /// What was joined: put once the film is.
    pub fn film_receipt(&self) -> String {
        format!("{}/film.json", self.film)
    }
}

/// Artifacts held in memory: for tests, and for a film that need not
/// outlive its process.
#[derive(Debug, Default)]
pub struct MemoryArtifacts {
    objects: Mutex<BTreeMap<String, Vec<u8>>>,
}

impl MemoryArtifacts {
    fn objects(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Vec<u8>>> {
        self.objects.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// `prefix` as a directory: `a/b` and `a/b/` hold `a/b/c`, not `a/bc`.
pub fn directory(prefix: &str) -> String {
    let prefix = prefix.trim_matches('/');
    if prefix.is_empty() {
        String::new()
    } else {
        format!("{prefix}/")
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl Artifacts for MemoryArtifacts {
    async fn put(&self, key: &str, bytes: Vec<u8>) -> Result<(), ArtifactError> {
        self.objects().insert(key.to_string(), bytes);
        Ok(())
    }

    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>, ArtifactError> {
        Ok(self.objects().get(key).cloned())
    }

    async fn exists(&self, key: &str) -> Result<bool, ArtifactError> {
        Ok(self.objects().contains_key(key))
    }

    async fn list(&self, prefix: &str) -> Result<Vec<String>, ArtifactError> {
        let under = directory(prefix);
        Ok(self
            .objects()
            .keys()
            .filter(|key| key.starts_with(&under))
            .cloned()
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stretch(first: u32, last: u32) -> Stretch {
        Stretch { first, last }
    }

    /// The layout a farm's production writes, key for key.
    #[test]
    fn the_keys_are_the_productions() {
        let keys = Keys::new("/packs/scene/", "films/one/");
        assert_eq!(keys.shared(), "packs/scene/shared.json");
        assert_eq!(keys.pack(stretch(1, 450)), "packs/scene/1-450.tuilepack");
        assert_eq!(keys.parts(), "films/one/parts");
        assert_eq!(keys.segment(stretch(1, 225)), "films/one/parts/1-225.mp4");
        assert_eq!(keys.receipt(stretch(1, 225)), "films/one/parts/1-225.json");
        assert_eq!(keys.stop(), "films/one/STOP");
        assert_eq!(keys.film(), "films/one/film.mp4");
        assert_eq!(keys.film_receipt(), "films/one/film.json");
    }

    /// What is put is got back, replaced whole; a listing holds what is
    /// under the directory, not what merely starts with its name.
    #[test]
    fn memory_artifacts_keep_what_is_put() {
        futures_executor::block_on(async {
            let store = MemoryArtifacts::default();
            assert_eq!(store.get("a/b").await, Ok(None));
            store.put("a/b", vec![1, 2]).await.unwrap();
            store.put("a/b", vec![3]).await.unwrap();
            store.put("a/c/d", vec![4]).await.unwrap();
            store.put("ab/e", vec![5]).await.unwrap();
            assert_eq!(store.get("a/b").await, Ok(Some(vec![3])));
            assert_eq!(store.exists("a/c/d").await, Ok(true));
            assert_eq!(store.exists("a/c").await, Ok(false));
            assert_eq!(store.list("a").await.unwrap(), ["a/b", "a/c/d"]);
            assert_eq!(store.list("/a/c/").await.unwrap(), ["a/c/d"]);
        });
    }
}
