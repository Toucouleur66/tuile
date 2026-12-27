// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The runtime a disk cache runs on: its own, ended once the cache is closed.
//!
//! **Why not the host's.** The library starts to reclaim a block by spawning
//! a task with the lock of its blocks held. A tokio runtime being shut down
//! refuses the task and drops it on the spot; its drop takes that lock again,
//! and the thread waits for itself for ever (foyer-storage 0.22.3,
//! `engine/block/manager.rs`: `reclaim_if_needed`, then `ReclaimingBlock::drop`
//! and `on_reclaim_finish`; the same in 0.22.6). On the host's runtime that
//! is an application that does not quit: the drop of the runtime waits for
//! that thread. It takes a cache whose blocks are all in use, still writing
//! when the host lets go of its runtime — any cache nobody closed, since the
//! library writes its memory tier down when the last handle goes.
//!
//! So the runtime of a cache must outlive its writes, whatever the host does
//! with its own and in whatever order. A cache is given a runtime, and what
//! ends that runtime ([`KeptCache`]) closes the cache first.
//!
//! Handing the library the runtime to own (`Spawner::Runtime`) is not enough:
//! its flusher keeps a sender to itself through the block manager, never
//! ends, and would keep the runtime and the write buffers with it, once per
//! suspend of a phone's store.

use foyer::{HybridCache, Spawner};

/// A cache of bytes by name, as the tile store and the HTTP cache keep them.
pub type ByteCache = HybridCache<String, Vec<u8>>;

/// A runtime ended in the background when dropped: a tokio runtime dropped as
/// it is panics in async code.
struct Ended(Option<tokio::runtime::Runtime>);

impl Drop for Ended {
    fn drop(&mut self) {
        if let Some(runtime) = self.0.take() {
            runtime.shutdown_background();
        }
    }
}

/// A runtime for one disk cache, to build it on.
///
/// Dropped before [`Self::keep`] — the cache was not built — it ends: nothing
/// on it has a block to reclaim yet.
pub struct CacheRuntime {
    handle: tokio::runtime::Handle,
    runtime: Ended,
}

impl CacheRuntime {
    /// As many workers as the runtime this is called on, which is the one
    /// the cache's work would otherwise share: a phone's few, a desktop's
    /// cores.
    ///
    /// # Panics
    ///
    /// Outside a tokio runtime, as the library does.
    pub fn like_the_hosts() -> std::io::Result<Self> {
        let workers = tokio::runtime::Handle::current().metrics().num_workers();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(workers)
            .thread_name("tuile-cache")
            .enable_time()
            .build()?;
        Ok(Self {
            handle: runtime.handle().clone(),
            runtime: Ended(Some(runtime)),
        })
    }

    /// What the cache's builder spawns on (`with_spawner`).
    pub fn spawner(&self) -> Spawner {
        self.handle.clone().into()
    }

    /// Keeps the runtime for `cache`, built on it, until it is closed.
    pub fn keep(self, cache: ByteCache) -> KeptCache {
        KeptCache {
            cache,
            handle: self.handle,
            runtime: Some(self.runtime),
        }
    }
}

/// A disk cache and the runtime it runs on.
///
/// Dropped, it closes the cache, which writes down what is queued, and only
/// then ends the runtime; it waits for neither. A host that must know the
/// writes are down closes the cache itself first.
pub struct KeptCache {
    cache: ByteCache,
    handle: tokio::runtime::Handle,
    runtime: Option<Ended>,
}

impl std::ops::Deref for KeptCache {
    type Target = ByteCache;

    fn deref(&self) -> &ByteCache {
        &self.cache
    }
}

impl Drop for KeptCache {
    fn drop(&mut self) {
        let Some(runtime) = self.runtime.take() else {
            return;
        };
        let cache = self.cache.clone();
        self.handle.spawn(async move {
            if let Err(error) = cache.close().await {
                tracing::warn!(%error, "a disk cache did not close");
            }
            // Closed, it takes no more writes and has none under way: there
            // is no block left to reclaim.
            drop(runtime);
        });
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    /// **The runtime of a cache ends with its last handle**: a store
    /// suspended and resumed all day keeps the threads of one.
    #[test]
    fn a_cache_let_go_of_ends_its_runtime() {
        let host = tokio::runtime::Runtime::new().expect("a runtime");
        let dir = tempfile::tempdir().expect("dir");
        let store = host
            .block_on(crate::FoyerStore::with_config(crate::StoreConfig {
                disk_bytes: 64 << 20,
                memory_bytes: 1 << 20,
                ..crate::StoreConfig::at(dir.path())
            }))
            .expect("store");
        let own = store.cache.handle.clone();
        assert_ne!(own.id(), host.handle().id());
        let refuses = || {
            let probe = own.spawn(std::future::pending::<()>());
            let refused = probe.is_finished();
            probe.abort();
            refused
        };
        assert!(!refuses(), "it runs while the store does");
        let clone = store.clone();
        drop(store);
        host.block_on(clone.close()).expect("closed");
        assert!(!refuses(), "a handle is left");
        drop(clone);
        let began = std::time::Instant::now();
        while !refuses() {
            assert!(began.elapsed() < Duration::from_secs(30), "never ended");
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}
