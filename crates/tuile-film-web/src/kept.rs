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
