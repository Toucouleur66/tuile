// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The private file system read as a bucket: what a render reads its packs
//! from in a page, the bake having put them there ([`Opfs`] as
//! [`Artifacts`]). Ranges are read from the file's own slice, never the
//! whole file: a pack runs to hundreds of megabytes, and a frame reads a
//! few of them.

use std::ops::Range;

use async_trait::async_trait;
use js_sys::Uint8Array;
use tuile_film::artifacts::Artifacts;
use tuile_repository::{Entry, Listing, Objects, RepoError};
use wasm_bindgen_futures::JsFuture;
use web_sys::File;

use crate::opfs::{resolved, said, Opfs};

impl Opfs {
    /// The file under `key`, as the browser hands it: its size, when it was
    /// written, and its bytes by slice.
    async fn found(&self, key: &str) -> Result<File, RepoError> {
        let handle = self
            .file(key, false)
            .await
            .map_err(|e| RepoError::Store(e.to_string()))?
            .ok_or_else(|| RepoError::NotFound(key.to_string()))?;
        resolved(handle.get_file())
            .await
            .map_err(|e| RepoError::Store(format!("{key}: {}", said(&e))))
    }

    /// The directory a prefix lists, and what the names under it must
    /// start with: `a/b/` is the directory `a/b`, `a/b` the names of `a`
    /// that start with `b`.
    fn listed(prefix: &str) -> (&str, &str) {
        match prefix.rfind('/') {
            Some(at) => (&prefix[..at], prefix),
            None => ("", prefix),
        }
    }
}

#[async_trait(?Send)]
impl Objects for Opfs {
    fn label(&self) -> String {
        format!("private files: {}", self.under())
    }

    async fn list(&self, prefix: &str) -> Result<Vec<Entry>, RepoError> {
        let (directory, start) = Self::listed(prefix);
        let keys = Artifacts::list(self, directory)
            .await
            .map_err(|e| RepoError::Store(e.to_string()))?;
        let mut entries = Vec::new();
        for key in keys.into_iter().filter(|k| k.starts_with(start)) {
            let size = self.found(&key).await?.size() as u64;
            entries.push(Entry { key, size });
        }
        Ok(entries)
    }

    async fn browse(&self, prefix: &str) -> Result<Listing, RepoError> {
        let below = if prefix.is_empty() || prefix.ends_with('/') {
            prefix.to_string()
        } else {
            format!("{prefix}/")
        };
        let mut listing = Listing::default();
        for entry in Objects::list(self, &below).await? {
            match entry.key[below.len()..].find('/') {
                None => listing.files.push(entry),
                Some(at) => {
                    let dir = entry.key[..below.len() + at + 1].to_string();
                    if listing.dirs.last() != Some(&dir) {
                        listing.dirs.push(dir);
                    }
                }
            }
        }
        listing.dirs.dedup();
        Ok(listing)
    }

    async fn size(&self, key: &str) -> Result<u64, RepoError> {
        Ok(self.found(key).await?.size() as u64)
    }

    /// The size and the time the file was last written: a file put again
    /// under its key is another validator.
    async fn stat(&self, key: &str) -> Result<(u64, Option<String>), RepoError> {
        let file = self.found(key).await?;
        let size = file.size() as u64;
        Ok((size, Some(format!("{size}-{}", file.last_modified()))))
    }

    async fn read(&self, key: &str, range: Range<u64>) -> Result<Vec<u8>, RepoError> {
        let file = self.found(key).await?;
        let size = file.size() as u64;
        if range.start > range.end || range.end > size {
            return Err(RepoError::Store(format!(
                "{key}: bytes {}..{} are outside its {size}",
                range.start, range.end
            )));
        }
        let fail = |e: wasm_bindgen::JsValue| RepoError::Store(format!("{key}: {}", said(&e)));
        let slice = file
            .slice_with_f64_and_f64(range.start as f64, range.end as f64)
            .map_err(fail)?;
        let buffer = JsFuture::from(slice.array_buffer()).await.map_err(fail)?;
        let bytes = Uint8Array::new(&buffer).to_vec();
        if bytes.len() as u64 != range.end - range.start {
            return Err(RepoError::Store(format!(
                "{key}: {} bytes read of {}",
                bytes.len(),
                range.end - range.start
            )));
        }
        Ok(bytes)
    }
}
