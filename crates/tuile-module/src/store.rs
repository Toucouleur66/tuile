// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Where a module's bytes are found: by their digest, in the stores a host
//! keeps, before the address the document gives (design §5b, road 3).
//!
//! A module is **content-addressed**: a document names it by the SHA-256 of
//! its bytes, and the address beside the digest is only where it was put.
//! So whoever holds the bytes may give them, and they are checked on the
//! way in, whoever gave them: a store that holds other bytes under the
//! digest is passed over, never believed. There is no server and no
//! registry: sharing a module is putting its bytes where a host looks
//! ([`Modules::publish`]), and naming its digest.
//!
//! [`Modules::resolve`] asks each store in turn, then the address; what it
//! found is offered to the stores asked before, so it is fetched once.
//! [`Modules::signals`] makes a scene's camera module ready, after the
//! host's own implementations: one a host registered under the digest is
//! taken first, and its bytes are never fetched.
//!
//! A store is anything that keeps bytes by key: [`InMemory`]; a directory
//! ([`Directory`], native); a [`ContentStore`] ([`Content`]); a bucket a
//! repository reads, a run of the farm and a page's private files have
//! their own, in the crates that know them. Every one files a module under
//! [`key`].

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use bytes::Bytes;
use tuile_core::fetch::TileFetcher;
use tuile_core::storage::ContentStore;
use tuile_scene::brought::{Interface, Module};
use tuile_scene::{ResolvedScene, Signals};

use crate::{digest, ModuleError, WasmSignal};

/// The key a store files the module of `digest` under, below its own
/// root: `modules/sha256/<hex>`. One layout for every store, so that a
/// directory copied into a bucket is still found.
pub fn key(digest: &str) -> String {
    let (scheme, hex) = digest.split_once(':').unwrap_or(("sha256", digest));
    format!("modules/{scheme}/{hex}")
}

/// Where a host keeps modules' bytes, by digest.
///
/// A store answers what it holds; it does not check it, and it need not
/// keep what it is offered. [`Modules`] checks every byte it is given.
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait ModuleStore: Send + Sync {
    /// Where the bytes are, for a refusal or a log line.
    fn label(&self) -> String;

    /// The bytes filed under `digest`; `Ok(None)` when it holds none, an
    /// error when it cannot say.
    async fn get(&self, digest: &str) -> Result<Option<Bytes>, String>;

    /// Keeps `bytes` under `digest`, the digest of those bytes. A store
    /// that keeps nothing (read-only) refuses, saying so.
    async fn put(&self, digest: &str, bytes: Bytes) -> Result<(), String>;
}

/// Why a module was not found, or not made ready.
#[derive(Debug, thiserror::Error)]
pub enum Unresolved {
    /// No store holds its bytes and its address did not give them: each
    /// place asked, and what it answered.
    #[error("the module {digest} was found nowhere: {}", .tried.join("; "))]
    NotFound { digest: String, tried: Vec<String> },
    /// The module is not one this runner makes a camera of.
    #[error("the module {digest} implements {implements:?}: a camera is a pose-signal")]
    NotACamera {
        digest: String,
        implements: Interface,
    },
    /// Its bytes were found and are no module this runner takes.
    #[error(transparent)]
    Module(#[from] ModuleError),
    /// No store kept what was published.
    #[error("no store kept the module {digest}: {}", .tried.join("; "))]
    NotKept { digest: String, tried: Vec<String> },
}

/// The stores a host looks in for a module, in order, and how it fetches
/// one by its address when none holds it.
#[derive(Clone, Default)]
pub struct Modules {
    stores: Vec<Arc<dyn ModuleStore>>,
    fetcher: Option<Arc<dyn TileFetcher>>,
}

impl std::fmt::Debug for Modules {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let labels: Vec<String> = self.stores.iter().map(|s| s.label()).collect();
        f.debug_struct("Modules")
            .field("stores", &labels)
            .field("fetches", &self.fetcher.is_some())
            .finish()
    }
}

impl Modules {
    /// These, and `store` asked after them.
    pub fn with_store(mut self, store: Arc<dyn ModuleStore>) -> Self {
        self.stores.push(store);
        self
    }

    /// These, fetching by `fetcher` a module no store holds, from the
    /// address its declaration gives. Without one, a module is found in
    /// the stores or not at all.
    pub fn fetching_by(mut self, fetcher: Arc<dyn TileFetcher>) -> Self {
        self.fetcher = Some(fetcher);
        self
    }

    /// Puts `bytes` where these stores keep modules and returns the digest
    /// a document names it by: kept in the first store that keeps it.
    pub async fn publish(&self, bytes: &[u8]) -> Result<String, Unresolved> {
        let digest = digest(bytes);
        let bytes = Bytes::copy_from_slice(bytes);
        let mut tried = Vec::new();
        for store in &self.stores {
            match store.put(&digest, bytes.clone()).await {
                Ok(()) => return Ok(digest),
                Err(why) => tried.push(format!("{}: {why}", store.label())),
            }
        }
        if tried.is_empty() {
            tried.push("no store".to_owned());
        }
        Err(Unresolved::NotKept { digest, tried })
    }

    /// The bytes of `module`, checked against its digest: from the first
    /// store that holds them, else from its address. What was found is
    /// offered to the stores asked before it.
    pub async fn resolve(&self, module: &Module) -> Result<Bytes, Unresolved> {
        let named = module.digest.as_str();
        let mut tried = Vec::new();
        for (i, store) in self.stores.iter().enumerate() {
            match store.get(named).await {
                Ok(Some(bytes)) => match checked(&bytes, named) {
                    Ok(()) => {
                        self.keep(&self.stores[..i], named, &bytes).await;
                        return Ok(bytes);
                    }
                    Err(found) => tried.push(format!(
                        "{} holds other bytes under it ({found})",
                        store.label()
                    )),
                },
                Ok(None) => tried.push(format!("{}: not held", store.label())),
                Err(why) => tried.push(format!("{}: {why}", store.label())),
            }
        }
        match self.fetched(module).await {
            Ok(bytes) => {
                self.keep(&self.stores, named, &bytes).await;
                Ok(bytes)
            }
            Err(why) => {
                tried.push(why);
                Err(Unresolved::NotFound {
                    digest: named.to_owned(),
                    tried,
                })
            }
        }
    }

    /// `native`, and the runner of the scene's camera module when it is
    /// one and `native` has no implementation of its own under its digest.
    pub async fn signals(
        &self,
        scene: &ResolvedScene,
        native: Signals,
    ) -> Result<Signals, Unresolved> {
        let Some(module) = scene.signal_wanted() else {
            return Ok(native);
        };
        if native.get(&module.digest).is_some() {
            return Ok(native);
        }
        if module.implements != Interface::PoseSignal {
            return Err(Unresolved::NotACamera {
                digest: module.digest.clone(),
                implements: module.implements,
            });
        }
        let bytes = self.resolve(module).await?;
        let signal = WasmSignal::checked(&bytes, &module.digest)?;
        Ok(native.with(&module.digest, Arc::new(signal)))
    }

    /// The module's bytes from its address, checked.
    async fn fetched(&self, module: &Module) -> Result<Bytes, String> {
        let url = module.from.url.as_str();
        let Some(fetcher) = &self.fetcher else {
            return Err(format!("{url}: this host fetches no module"));
        };
        let parsed = url::Url::parse(url).map_err(|e| format!("{url}: {e}"))?;
        let bytes = fetcher
            .fetch(&parsed)
            .await
            .map_err(|e| format!("{url}: {e}"))?;
        checked(&bytes, &module.digest)
            .map_err(|found| format!("{url} gives other bytes ({found})"))?;
        Ok(bytes)
    }

    /// Offers `bytes` to `stores`: best effort, a store that declines
    /// takes nothing from the module found.
    async fn keep(&self, stores: &[Arc<dyn ModuleStore>], digest: &str, bytes: &Bytes) {
        for store in stores {
            // Declined: nothing is lost, the module was found.
            let _ = store.put(digest, bytes.clone()).await;
        }
    }
}

/// `Ok` when `bytes` are the module `named`; else the digest they have.
fn checked(bytes: &[u8], named: &str) -> Result<(), String> {
    let found = digest(bytes);
    if found == named {
        Ok(())
    } else {
        Err(found)
    }
}

/// Modules kept in memory: those a host bundles, and a test's.
#[derive(Debug, Default)]
pub struct InMemory {
    by_digest: Mutex<BTreeMap<String, Bytes>>,
}

impl InMemory {
    /// How many modules it holds.
    pub fn len(&self) -> usize {
        self.by_digest.lock().map_or(0, |held| held.len())
    }

    /// Whether it holds none.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl ModuleStore for InMemory {
    fn label(&self) -> String {
        "memory".to_owned()
    }

    async fn get(&self, digest: &str) -> Result<Option<Bytes>, String> {
        let held = self.by_digest.lock().map_err(|_| "poisoned".to_owned())?;
        Ok(held.get(digest).cloned())
    }

    async fn put(&self, digest: &str, bytes: Bytes) -> Result<(), String> {
        let mut held = self.by_digest.lock().map_err(|_| "poisoned".to_owned())?;
        held.insert(digest.to_owned(), bytes);
        Ok(())
    }
}

/// Modules in a [`ContentStore`], filed under [`key`]: a cache, so a
/// module it lets go is found again where it was found first.
pub struct Content(pub Arc<dyn ContentStore>);

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl ModuleStore for Content {
    fn label(&self) -> String {
        "the content store".to_owned()
    }

    async fn get(&self, digest: &str) -> Result<Option<Bytes>, String> {
        Ok(self.0.get(&key(digest)).await)
    }

    async fn put(&self, digest: &str, bytes: Bytes) -> Result<(), String> {
        // Content named by its digest never goes stale.
        self.0.put(&key(digest), bytes, None).await;
        Ok(())
    }
}

/// Modules in a directory, filed under [`key`] below it.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone)]
pub struct Directory(pub std::path::PathBuf);

#[cfg(not(target_arch = "wasm32"))]
#[async_trait::async_trait]
impl ModuleStore for Directory {
    fn label(&self) -> String {
        self.0.display().to_string()
    }

    async fn get(&self, digest: &str) -> Result<Option<Bytes>, String> {
        let path = self.0.join(key(digest));
        match std::fs::read(&path) {
            Ok(bytes) => Ok(Some(Bytes::from(bytes))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    async fn put(&self, digest: &str, bytes: Bytes) -> Result<(), String> {
        let path = self.0.join(key(digest));
        let said = |e: std::io::Error| format!("{}: {e}", path.display());
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(said)?;
        }
        // Whole or not at all: written beside, then renamed into place.
        let partial = path.with_extension("partial");
        std::fs::write(&partial, &bytes).map_err(said)?;
        std::fs::rename(&partial, &path).map_err(said)
    }
}
