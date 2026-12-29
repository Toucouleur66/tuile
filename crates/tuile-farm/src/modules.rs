// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Authors' modules in the run store: filed by digest
//! ([`tuile_module::store::key`]) under a run's prefix, where every task of
//! the run reads the same bytes, or at the store's root, where a module
//! published once ([`tuile_module::Modules::publish`]) is found by every
//! scene that names its digest.

use std::sync::Arc;

use bytes::Bytes;
use tuile_module::store::key;
use tuile_module::ModuleStore;

use crate::{RunStore, StoreError};

/// The modules of a [`RunStore`] below `prefix` (empty: the store's root).
pub struct RunModules {
    store: Arc<dyn RunStore>,
    prefix: String,
}

impl RunModules {
    /// The modules of `store` below `prefix`.
    pub fn new(store: Arc<dyn RunStore>, prefix: &str) -> Self {
        Self {
            store,
            prefix: prefix.trim_matches('/').to_owned(),
        }
    }

    /// The key the module of `digest` is filed under.
    pub fn object(&self, digest: &str) -> String {
        if self.prefix.is_empty() {
            key(digest)
        } else {
            format!("{}/{}", self.prefix, key(digest))
        }
    }
}

#[async_trait::async_trait]
impl ModuleStore for RunModules {
    fn label(&self) -> String {
        if self.prefix.is_empty() {
            "the run store".to_owned()
        } else {
            format!("the run store under {}", self.prefix)
        }
    }

    async fn get(&self, digest: &str) -> Result<Option<Bytes>, String> {
        let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
        let here = dir.path().join("module.wasm");
        match self.store.get(&self.object(digest), &here).await {
            Ok(_) => std::fs::read(&here)
                .map(|bytes| Some(Bytes::from(bytes)))
                .map_err(|e| e.to_string()),
            Err(StoreError::NotFound(_)) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    async fn put(&self, digest: &str, bytes: Bytes) -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
        let here = dir.path().join("module.wasm");
        std::fs::write(&here, &bytes).map_err(|e| e.to_string())?;
        self.store
            .put(&here, &self.object(digest))
            .await
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::{ObjectRunStore, Tuning};
    use tuile_module::{digest, Modules};

    fn in_memory() -> Arc<dyn RunStore> {
        let dir = tempfile::tempdir().unwrap();
        let store = ObjectRunStore::local(dir.path(), Tuning::default())
            .unwrap()
            .wrapped(
                |_| Arc::new(object_store::memory::InMemory::new()),
                "in memory",
            );
        Arc::new(store)
    }

    /// **A module published at the store's root is found by its digest**,
    /// from a run that has not got it, and kept in the run, so that every
    /// task of the run reads the bytes from the run.
    #[tokio::test]
    async fn a_published_module_is_found_and_kept_in_the_run() {
        let store = in_memory();
        let bytes = b"\0asm\x01\0\0\0".to_vec();
        let shared = Arc::new(RunModules::new(store.clone(), ""));
        let named = Modules::default()
            .with_store(shared.clone())
            .publish(&bytes)
            .await
            .unwrap();
        assert_eq!(named, digest(&bytes));
        let hex = named.strip_prefix("sha256:").unwrap();
        assert!(store
            .exists(&format!("modules/sha256/{hex}"))
            .await
            .unwrap());
        let run = Arc::new(RunModules::new(store.clone(), "runs/r1/"));
        assert_eq!(run.get(&named).await.unwrap(), None);
        let module = tuile_scene::brought::Module {
            from: tuile_scene::brought::ModuleSource {
                url: "https://example.org/rig.wasm".to_owned(),
            },
            digest: named.clone(),
            implements: tuile_scene::brought::Interface::PoseSignal,
            params: Default::default(),
        };
        let found = Modules::default()
            .with_store(run.clone())
            .with_store(shared)
            .resolve(&module)
            .await
            .unwrap();
        assert_eq!(&found[..], &bytes[..]);
        assert_eq!(run.object(&named), format!("runs/r1/modules/sha256/{hex}"));
        let kept = run.get(&named).await.unwrap().unwrap();
        assert_eq!(&kept[..], &bytes[..]);
    }
}
