// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The chunks a render has read, kept in the origin's private file system:
//! what the disk cache is to a machine's render. A page that reloads finds
//! the chunks it had read, and reads none of them again.
//!
//! A chunk is the file `<key>/<index>` under the store's directory, written
//! whole or not at all ([`Opfs`]). A chunk that cannot be kept is not: the
//! store is a cache, and a chunk it lost is read again.

use std::collections::HashMap;
use std::sync::Mutex;

use async_trait::async_trait;
use tuile_film::artifacts::Artifacts;
use tuile_repository::ChunkStore;

use crate::opfs::Opfs;

/// How long a size once asked of the bucket is believed, in milliseconds:
/// a machine's disk cache believes it for as long.
const SIZE_IS_BELIEVED_MS: f64 = 60_000.0;

/// Chunks kept in the private file system.
///
/// `Send + Sync` as the contract asks, and soundly so: what it holds is the
/// names of its directory and the sizes it noted, never a JavaScript handle
/// ([`Opfs`]).
pub struct OpfsChunks {
    files: Opfs,
    /// Sizes noted, and when, in the page's milliseconds.
    sizes: Mutex<HashMap<String, (u64, f64)>>,
}

impl OpfsChunks {
    /// The chunks under the directory `under`, made when it is not there.
    pub async fn open(under: &str) -> Result<Self, String> {
        let files = Opfs::open(under).await.map_err(|e| e.to_string())?;
        Ok(Self {
            files,
            sizes: Mutex::default(),
        })
    }

    fn path(key: &str, index: u64) -> String {
        format!("{key}/{index:08}")
    }
}

#[async_trait(?Send)]
impl ChunkStore for OpfsChunks {
    async fn get(&self, key: &str, index: u64) -> Option<Vec<u8>> {
        self.files.get(&Self::path(key, index)).await.ok().flatten()
    }

    async fn put(&self, key: &str, index: u64, bytes: &[u8]) {
        // Not kept is not an error: the chunk is read again when asked.
        let _ = self
            .files
            .put(&Self::path(key, index), bytes.to_vec())
            .await;
    }

    /// In memory, and for a minute: an object can be replaced under its key,
    /// and its size is how that is noticed.
    async fn size(&self, key: &str) -> Option<u64> {
        let sizes = self.sizes.lock().ok()?;
        let (size, noted) = sizes.get(key)?;
        (js_sys::Date::now() - noted < SIZE_IS_BELIEVED_MS).then_some(*size)
    }

    async fn note_size(&self, key: &str, size: u64) {
        if let Ok(mut sizes) = self.sizes.lock() {
            sizes.insert(key.to_string(), (size, js_sys::Date::now()));
        }
    }
}
