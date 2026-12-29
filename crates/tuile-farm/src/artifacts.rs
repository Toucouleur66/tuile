// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The farm's object store as a film's [`Artifacts`]: the keys a page uses,
//! in the bucket or the directory the farm uses, so what one made the other
//! finds.

use async_trait::async_trait;
use futures_util::TryStreamExt;
use object_store::{ObjectStore, ObjectStoreExt, PutPayload};
use tuile_film::artifacts::{directory, ArtifactError, Artifacts};

use crate::{key_path, ObjectRunStore};

fn failed(key: &str, e: impl std::fmt::Display) -> ArtifactError {
    ArtifactError::new(key, e)
}

#[async_trait]
impl Artifacts for ObjectRunStore {
    async fn put(&self, key: &str, bytes: Vec<u8>) -> Result<(), ArtifactError> {
        let path = key_path(key).map_err(|e| failed(key, e))?;
        self.store
            .put(&path, PutPayload::from(bytes))
            .await
            .map(|_| ())
            .map_err(|e| failed(key, e))
    }

    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>, ArtifactError> {
        let path = key_path(key).map_err(|e| failed(key, e))?;
        match self.store.get(&path).await {
            Ok(found) => {
                let bytes = found.bytes().await.map_err(|e| failed(key, e))?;
                Ok(Some(bytes.to_vec()))
            }
            Err(object_store::Error::NotFound { .. }) => Ok(None),
            Err(e) => Err(failed(key, e)),
        }
    }

    async fn exists(&self, key: &str) -> Result<bool, ArtifactError> {
        let path = key_path(key).map_err(|e| failed(key, e))?;
        match self.store.head(&path).await {
            Ok(_) => Ok(true),
            Err(object_store::Error::NotFound { .. }) => Ok(false),
            Err(e) => Err(failed(key, e)),
        }
    }

    async fn list(&self, prefix: &str) -> Result<Vec<String>, ArtifactError> {
        let under = directory(prefix);
        let path = key_path(under.trim_end_matches('/')).map_err(|e| failed(prefix, e))?;
        let mut keys: Vec<String> = self
            .store
            .list(Some(&path))
            .map_ok(|meta| meta.location.to_string())
            .try_collect()
            .await
            .map_err(|e| failed(prefix, e))?;
        keys.retain(|key| key.starts_with(&under));
        keys.sort();
        Ok(keys)
    }
}

#[cfg(test)]
mod tests {
    use tuile_film::artifacts::{Artifacts, Keys};
    use tuile_film::parts::Stretch;

    use crate::{ObjectRunStore, RunStore, Tuning};

    /// What is put as an artifact is the farm's object under the same key,
    /// and what the farm put is an artifact: one layout for both.
    #[tokio::test]
    async fn the_farms_objects_are_the_films_artifacts() {
        let dir = tempfile::tempdir().unwrap();
        let store = ObjectRunStore::local(dir.path(), Tuning::default()).unwrap();
        let keys = Keys::new("packs/scene", "films/one");
        let part = Stretch { first: 1, last: 10 };

        assert_eq!(Artifacts::get(&store, &keys.segment(part)).await, Ok(None));
        Artifacts::put(&store, &keys.segment(part), vec![1, 2, 3])
            .await
            .unwrap();
        assert!(RunStore::exists(&store, &keys.segment(part)).await.unwrap());
        let elsewhere = tempfile::tempdir().unwrap();
        let file = elsewhere.path().join("pack");
        std::fs::write(&file, b"pack").unwrap();
        RunStore::put(&store, &file, &keys.pack(part))
            .await
            .unwrap();

        assert_eq!(
            Artifacts::get(&store, &keys.pack(part)).await,
            Ok(Some(b"pack".to_vec()))
        );
        assert_eq!(
            Artifacts::get(&store, &keys.segment(part)).await,
            Ok(Some(vec![1, 2, 3]))
        );
        assert_eq!(
            Artifacts::exists(&store, &keys.receipt(part)).await,
            Ok(false)
        );
        assert_eq!(
            Artifacts::list(&store, &keys.parts()).await.unwrap(),
            [keys.segment(part)]
        );
        assert_eq!(
            Artifacts::list(&store, "packs").await.unwrap(),
            [keys.pack(part)]
        );
    }
}
