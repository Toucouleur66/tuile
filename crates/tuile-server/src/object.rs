// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A catalogue kept as an object of a bucket, written by conditional put.

use std::sync::Arc;

use async_trait::async_trait;
use bytes::Bytes;
use object_store::path::Path;
use object_store::{ObjectStore, ObjectStoreExt, PutMode, PutOptions, PutPayload, UpdateVersion};
use tuile_datasets::{CatalogueStorage, Snapshot, StorageError};

/// A catalogue object. A write names the version of the object it replaces
/// (the store's own `If-Match`): of two writers that read the same one, the
/// store lets one through, and the other is told it lost.
#[derive(Debug, Clone)]
pub struct ObjectStorage {
    store: Arc<dyn ObjectStore>,
    path: Path,
}

impl ObjectStorage {
    pub fn new(store: Arc<dyn ObjectStore>, path: Path) -> Self {
        Self { store, path }
    }

    /// The object, and the version a conditional write replaces.
    async fn read(&self) -> Result<(Bytes, UpdateVersion), StorageError> {
        let got = self.store.get(&self.path).await.map_err(unavailable)?;
        let version = UpdateVersion {
            e_tag: got.meta.e_tag.clone(),
            version: got.meta.version.clone(),
        };
        let bytes = got.bytes().await.map_err(unavailable)?;
        Ok((bytes, version))
    }
}

fn unavailable(e: object_store::Error) -> StorageError {
    StorageError::Unavailable(e.to_string())
}

#[async_trait]
impl CatalogueStorage for ObjectStorage {
    async fn load(&self) -> Result<Bytes, StorageError> {
        Ok(self.read().await?.0)
    }

    async fn swap(&self, next: Bytes, expected: &str) -> Result<(), StorageError> {
        let (kept, version) = self.read().await?;
        let kept = Snapshot::read(kept).map_err(|e| StorageError::Unavailable(e.to_string()))?;
        if kept.etag() != expected {
            return Err(StorageError::Conflict);
        }
        let options = PutOptions {
            mode: PutMode::Update(version),
            ..Default::default()
        };
        match self
            .store
            .put_opts(&self.path, PutPayload::from(next), options)
            .await
        {
            Ok(_) => Ok(()),
            Err(object_store::Error::Precondition { .. })
            | Err(object_store::Error::AlreadyExists { .. }) => Err(StorageError::Conflict),
            Err(e) => Err(unavailable(e)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use object_store::memory::InMemory;
    use tuile_datasets::catalogue::CatalogueRead;
    use tuile_datasets::{AdminError, CatalogueAdmin};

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

    fn entry(id: &str) -> serde_json::Value {
        serde_json::json!({
            "id": id, "name": id, "kind": "map", "reader": "tile-template",
            "template": "https://tiles.example.test/other/{z}/{x}/{y}.png",
            "crs": 3857, "licence": "CC-BY-4.0", "attribution": "Example survey",
        })
    }

    async fn bucket() -> ObjectStorage {
        let store: Arc<dyn ObjectStore> = Arc::new(InMemory::new());
        let path = Path::from("catalogue/catalogue.json");
        store
            .put(
                &path,
                PutPayload::from(Bytes::from_static(START.as_bytes())),
            )
            .await
            .expect("put");
        ObjectStorage::new(store, path)
    }

    #[tokio::test]
    async fn a_write_against_a_stale_revision_is_a_conflict_and_writes_nothing() {
        let storage = bucket().await;
        let kept = storage.load().await.expect("load");
        let etag = Snapshot::read(kept.clone())
            .expect("read")
            .etag()
            .to_owned();
        let next = Bytes::from_static(b"{\"schema_version\":1}");

        let stale = storage.swap(next.clone(), "\"stale\"").await;
        assert_eq!(stale, Err(StorageError::Conflict));
        assert_eq!(storage.load().await.expect("load"), kept);

        storage.swap(next.clone(), &etag).await.expect("swap");
        assert_eq!(storage.load().await.expect("load"), next);
    }

    #[tokio::test]
    async fn two_administrations_of_one_object_one_wins_and_the_other_is_told() {
        let storage = bucket().await;
        let first = CatalogueAdmin::open(storage.clone()).await.expect("first");
        let second = CatalogueAdmin::open(storage.clone()).await.expect("second");

        first.put(entry("won"), None).await.expect("first writes");
        let lost = second.put(entry("lost"), None).await;
        assert_eq!(lost, Err(AdminError::Conflict));
        assert!(second.reader().entry("won").await.expect("read").is_some());
        assert!(second.put(entry("lost"), None).await.is_ok());
    }
}
