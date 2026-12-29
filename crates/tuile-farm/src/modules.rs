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
use tuile_module::{ModuleStore, Modules};
use tuile_scene::Notation;

use crate::{RunStore, StoreError};

/// The key a film's cameras are put under in the run below `prefix`: a
/// scene keeps its notation's extension, by which the production tells it
/// from a tape.
pub fn cameras_key(prefix: &str, cameras: &std::path::Path) -> String {
    match Notation::of_file(cameras) {
        Some(Notation::Json) => format!("{prefix}/scene.json"),
        Some(Notation::Yaml) => format!("{prefix}/scene.yaml"),
        None => format!("{prefix}/traj.mcap"),
    }
}

/// The camera module of the scene at `file`, when its camera is one: found
/// by `modules`, checked, and put in the run below `prefix`, beside the
/// scene, so that it is fetched once, here, and every task of the film
/// reads the same bytes from the run. Its digest; `None` for a tape, or a
/// scene whose camera is no module. A scene that does not read, or a
/// module found nowhere or that the runner refuses, is refused before
/// anything is launched.
pub async fn stage_module(
    store: &Arc<dyn RunStore>,
    file: &std::path::Path,
    prefix: &str,
    modules: &Modules,
) -> Result<Option<String>, String> {
    let Some(notation) = Notation::of_file(file) else {
        return Ok(None);
    };
    let name = file.display();
    let text = std::fs::read_to_string(file).map_err(|e| format!("{name}: {e}"))?;
    let document = match notation {
        Notation::Json => tuile_scene::from_json(&text),
        Notation::Yaml => tuile_scene::from_yaml(&text),
    }
    .map_err(|e| format!("{name}: {e}"))?;
    let scene = document.compile();
    let Some(module) = scene.signal_wanted() else {
        return Ok(None);
    };
    let bytes = modules
        .resolve(module)
        .await
        .map_err(|e| format!("{name}: {e}"))?;
    tuile_module::WasmSignal::checked(&bytes, &module.digest)
        .map_err(|e| format!("{name}: {e}"))?;
    RunModules::new(store.clone(), prefix)
        .put(&module.digest, bytes)
        .await?;
    Ok(Some(module.digest.clone()))
}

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
    use tuile_module::digest;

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

    /// A module that gives a still eye.
    fn module() -> Vec<u8> {
        wat::parse_str(
            r#"(module
  (memory (export "memory") 1)
  (func (export "tuile_alloc") (param i32) (result i32) (i32.const 1024))
  (func (export "tuile_init") (param i32 i32) (result i64) (i64.const 0))
  (func (export "tuile_at") (param f64) (result i32)
    (f64.store (i32.const 0) (f64.const 7e6))
    (f64.store (i32.const 24) (f64.const -1))
    (f64.store (i32.const 64) (f64.const 1))
    (f64.store (i32.const 72) (f64.const 40))
    (f64.store (i32.const 80) (f64.const nan))
    (i32.const 0)))"#,
        )
        .unwrap()
    }

    fn scene_naming(digest: &str) -> String {
        format!(
            "scene: 0\n\
             time: {{ at: \"2026-06-21T06:00:00Z\", chapters: {{ end: 4 }} }}\n\
             define:\n  \
               rig: {{ module: {{ from: {{ url: \"https://example.invalid/rig.wasm\" }}, digest: \"{digest}\", implements: pose-signal }} }}\n\
             camera: {{ use: rig, until: end }}\n"
        )
    }

    /// **A film's camera module is put in its run before it is launched**,
    /// found where it was published, beside the scene kept under its
    /// notation's name: every task reads those bytes. A tape stages none;
    /// a module found nowhere is refused.
    #[tokio::test]
    async fn a_films_module_is_staged_in_its_run() {
        let store = in_memory();
        let bytes = module();
        let shared = Arc::new(RunModules::new(store.clone(), ""));
        let named = Modules::default()
            .with_store(shared.clone())
            .publish(&bytes)
            .await
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("walk.yaml");
        std::fs::write(&file, scene_naming(&named)).unwrap();
        assert_eq!(cameras_key("renders/r1", &file), "renders/r1/scene.yaml");
        let tape = dir.path().join("walk.mcap");
        assert_eq!(cameras_key("renders/r1", &tape), "renders/r1/traj.mcap");
        let modules = Modules::default().with_store(shared);
        let staged = stage_module(&store, &file, "renders/r1", &modules).await;
        assert_eq!(staged.unwrap(), Some(named.clone()));
        let run = RunModules::new(store.clone(), "renders/r1");
        let kept = run.get(&named).await.unwrap().unwrap();
        assert_eq!(&kept[..], &bytes[..]);
        assert_eq!(
            stage_module(&store, &tape, "renders/r1", &modules).await,
            Ok(None)
        );
        let elsewhere = format!("sha256:{}", "0".repeat(64));
        std::fs::write(&file, scene_naming(&elsewhere)).unwrap();
        let refused = stage_module(&store, &file, "renders/r2", &modules).await;
        assert!(refused.unwrap_err().contains("found nowhere"));
    }
}
