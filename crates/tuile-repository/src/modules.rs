// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Authors' modules in a bucket a repository reads (native):
//! filed by digest ([`tuile_module::store::key`]) below a prefix, found by
//! [`tuile_module::Modules`] like any store's. Read-only, as every
//! repository is: a module is published elsewhere.

use std::sync::Arc;

use bytes::Bytes;
use tuile_module::store::key;
use tuile_module::ModuleStore;

use crate::{Objects, RepoError};

/// The modules of `objects` below `prefix` (empty: the bucket's root).
pub struct ObjectModules {
    objects: Arc<dyn Objects>,
    prefix: String,
}

impl ObjectModules {
    pub fn new(objects: Arc<dyn Objects>, prefix: &str) -> Self {
        Self {
            objects,
            prefix: prefix.trim_matches('/').to_owned(),
        }
    }

    /// The key the module of `digest` is read from.
    pub fn object(&self, digest: &str) -> String {
        if self.prefix.is_empty() {
            key(digest)
        } else {
            format!("{}/{}", self.prefix, key(digest))
        }
    }
}

#[async_trait::async_trait]
impl ModuleStore for ObjectModules {
    fn label(&self) -> String {
        self.objects.label()
    }

    async fn get(&self, digest: &str) -> Result<Option<Bytes>, String> {
        match self.objects.read_all(&self.object(digest)).await {
            Ok(bytes) => Ok(Some(Bytes::from(bytes))),
            Err(RepoError::NotFound(_)) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    async fn put(&self, _digest: &str, _bytes: Bytes) -> Result<(), String> {
        Err("a repository is read-only".to_owned())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use tuile_farm::{ObjectRunStore, RunStore, Tuning};
    use tuile_module::digest;

    /// **A module in the bucket is read by its digest**, below its prefix;
    /// one that is not there is not held; nothing is written.
    #[tokio::test]
    async fn a_module_in_the_bucket_is_read_by_its_digest() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(ObjectRunStore::local(dir.path(), Tuning::default()).unwrap());
        let bytes = b"\0asm\x01\0\0\0".to_vec();
        let named = digest(&bytes);
        let file = dir.path().join("module.wasm");
        std::fs::write(&file, &bytes).unwrap();
        let hex = named.strip_prefix("sha256:").unwrap();
        store
            .put(&file, &format!("shared/modules/sha256/{hex}"))
            .await
            .unwrap();
        let modules = ObjectModules::new(store.clone(), "shared/");
        let found = modules.get(&named).await.unwrap().unwrap();
        assert_eq!(&found[..], &bytes[..]);
        let other = digest(b"other");
        assert_eq!(modules.get(&other).await.unwrap(), None);
        assert!(modules.put(&named, Bytes::from(bytes)).await.is_err());
    }
}
