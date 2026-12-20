// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A catalogue kept in a file, written by atomic rename.

use std::path::{Path, PathBuf};

use async_trait::async_trait;
use bytes::Bytes;
use tokio::sync::Mutex;
use tuile_datasets::{CatalogueStorage, Snapshot, StorageError};

/// A catalogue file that a [`CatalogueAdmin`](tuile_datasets::CatalogueAdmin)
/// writes: the new document goes to a sibling file and replaces the old one
/// by a rename, so a reader of the file sees the one or the other, never a
/// half.
///
/// Writers in this process are serialised. A second process writing the same
/// file is not guarded against: one catalogue file has one writing process.
#[derive(Debug)]
pub struct FileStorage {
    path: PathBuf,
    writing: Mutex<()>,
}

impl FileStorage {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            writing: Mutex::new(()),
        }
    }

    fn sibling(&self) -> PathBuf {
        let mut name = self.path.file_name().unwrap_or_default().to_owned();
        name.push(".writing");
        self.path.with_file_name(name)
    }
}

fn unavailable(path: &Path, why: impl std::fmt::Display) -> StorageError {
    StorageError::Unavailable(format!("{}: {why}", path.display()))
}

#[async_trait]
impl CatalogueStorage for FileStorage {
    async fn load(&self) -> Result<Bytes, StorageError> {
        let bytes = tokio::fs::read(&self.path)
            .await
            .map_err(|e| unavailable(&self.path, e))?;
        Ok(Bytes::from(bytes))
    }

    async fn swap(&self, next: Bytes, expected: &str) -> Result<(), StorageError> {
        let _writing = self.writing.lock().await;
        let kept = self.load().await?;
        let kept = Snapshot::read(kept).map_err(|e| unavailable(&self.path, e))?;
        if kept.etag() != expected {
            return Err(StorageError::Conflict);
        }
        let sibling = self.sibling();
        tokio::fs::write(&sibling, &next)
            .await
            .map_err(|e| unavailable(&sibling, e))?;
        tokio::fs::rename(&sibling, &self.path)
            .await
            .map_err(|e| unavailable(&self.path, e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tuile_datasets::catalogue::CatalogueRead;
    use tuile_datasets::CatalogueAdmin;

    const START: &str = r#"schema_version = 1

[[source]]
id = "aerial"
name = "Aerial"
kind = "imagery"
reader = "tile-template"
template = "https://tiles.example.test/{z}/{x}/{y}.jpeg"
crs = 3857
licence = "CC-BY-4.0"
attribution = "Example survey"
"#;

    fn roads() -> serde_json::Value {
        serde_json::json!({
            "id": "roads", "name": "Roads", "kind": "map", "reader": "tile-template",
            "template": "https://tiles.example.test/roads/{z}/{x}/{y}.png",
            "crs": 3857, "licence": "CC-BY-4.0", "attribution": "Example survey",
        })
    }

    #[tokio::test]
    async fn the_file_is_replaced_whole_against_the_revision_read() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("catalogue.toml");
        std::fs::write(&path, START).expect("write");
        let storage = FileStorage::new(&path);
        let etag = Snapshot::read(storage.load().await.expect("load"))
            .expect("read")
            .etag()
            .to_owned();

        storage
            .swap(Bytes::from_static(b"{\"schema_version\":1}"), "\"stale\"")
            .await
            .expect_err("stale");
        assert_eq!(std::fs::read_to_string(&path).expect("read"), START);

        let next = Bytes::from_static(b"{\"schema_version\":1}");
        storage.swap(next.clone(), &etag).await.expect("swap");
        assert_eq!(std::fs::read(&path).expect("read"), next.to_vec());
        assert!(!storage.sibling().exists(), "no half-written file is left");
    }

    #[tokio::test]
    async fn an_administration_over_a_file_survives_a_restart() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("catalogue.toml");
        std::fs::write(&path, START).expect("write");
        let admin = CatalogueAdmin::open(FileStorage::new(&path))
            .await
            .expect("open");
        let etag = admin.put(roads(), None).await.expect("put");

        let again = CatalogueAdmin::open(FileStorage::new(&path))
            .await
            .expect("reopen");
        assert_eq!(again.reader().current().etag(), etag);
        assert!(again.reader().entry("roads").await.expect("read").is_some());
    }
}
