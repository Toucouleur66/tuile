// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The render's chunk cache in the origin's private file system, in a
//! browser: a chunk kept is given back as it was, by this opening and by the
//! next, and a render's reads through it reach the bucket once.

#![cfg(target_arch = "wasm32")]

use std::ops::Range;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use async_trait::async_trait;
use tuile_film_web::chunks::OpfsChunks;
use tuile_repository::{Cached, ChunkStore, Entry, Listing, Objects, RepoError, CHUNK};
use wasm_bindgen_test::{wasm_bindgen_test, wasm_bindgen_test_configure};

wasm_bindgen_test_configure!(run_in_browser);

/// A directory of its own per run: an origin's files outlive the test.
fn under(what: &str) -> String {
    format!("tuile-film-web/{what}-{}", js_sys::Date::now())
}

#[wasm_bindgen_test]
async fn a_chunk_comes_back_as_it_was_kept() {
    let under = under("chunks");
    let store = OpfsChunks::open(&under).await.expect("opened");
    assert_eq!(store.get("8m/20/a/b.tuilepack", 3).await, None);
    store.put("8m/20/a/b.tuilepack", 3, b"chunk three").await;
    assert_eq!(
        store.get("8m/20/a/b.tuilepack", 3).await.as_deref(),
        Some(&b"chunk three"[..])
    );
    assert_eq!(store.get("8m/20/a/b.tuilepack", 4).await, None);
    store.note_size("a/b.tuilepack", 20).await;
    assert_eq!(store.size("a/b.tuilepack").await, Some(20));

    // Opened again, as a page that reloaded would: the chunk is there, the
    // size noted in memory is not.
    let again = OpfsChunks::open(&under).await.expect("opened again");
    assert_eq!(
        again.get("8m/20/a/b.tuilepack", 3).await.as_deref(),
        Some(&b"chunk three"[..])
    );
    assert_eq!(again.size("a/b.tuilepack").await, None);
    // A key that climbs is not kept, and nothing is answered for it.
    again.put("../x", 0, b"no").await;
    assert_eq!(again.get("../x", 0).await, None);
}

/// One object of two chunks and a bit, and a count of every read of it.
struct Bucket {
    object: Vec<u8>,
    reads: AtomicUsize,
}

#[async_trait(?Send)]
impl Objects for Bucket {
    fn label(&self) -> String {
        "test".into()
    }
    async fn list(&self, _: &str) -> Result<Vec<Entry>, RepoError> {
        Ok(Vec::new())
    }
    async fn browse(&self, _: &str) -> Result<Listing, RepoError> {
        Ok(Listing::default())
    }
    async fn size(&self, _: &str) -> Result<u64, RepoError> {
        Ok(self.object.len() as u64)
    }
    async fn stat(&self, _: &str) -> Result<(u64, Option<String>), RepoError> {
        Ok((self.object.len() as u64, None))
    }
    async fn read(&self, _: &str, range: Range<u64>) -> Result<Vec<u8>, RepoError> {
        self.reads.fetch_add(1, Ordering::Relaxed);
        Ok(self.object[range.start as usize..range.end as usize].to_vec())
    }
}

#[wasm_bindgen_test]
async fn reads_through_the_cache_reach_the_bucket_once_across_a_reload() {
    let under = under("cached");
    let len = 2 * CHUNK as usize + 1000;
    let object: Vec<u8> = (0..len).map(|i| (i * 7 % 251) as u8).collect();
    let bucket = Arc::new(Bucket {
        object: object.clone(),
        reads: AtomicUsize::new(0),
    });
    let span = CHUNK - 10..CHUNK + 10;
    let want = object[span.start as usize..span.end as usize].to_vec();

    let cached = Cached::new(
        Arc::clone(&bucket) as Arc<dyn Objects>,
        OpfsChunks::open(&under).await.expect("opened"),
    );
    assert_eq!(
        cached
            .read("p.tuilepack", span.clone())
            .await
            .expect("read"),
        want.clone()
    );
    assert_eq!(bucket.reads.load(Ordering::Relaxed), 2, "the two chunks");
    assert_eq!(
        cached
            .read("p.tuilepack", span.clone())
            .await
            .expect("read"),
        want.clone()
    );
    assert_eq!(bucket.reads.load(Ordering::Relaxed), 2, "kept");

    // A page that reloaded: a new cache over the same directory.
    let again = Cached::new(
        Arc::clone(&bucket) as Arc<dyn Objects>,
        OpfsChunks::open(&under).await.expect("opened again"),
    );
    assert_eq!(again.read("p.tuilepack", span).await.expect("read"), want);
    assert_eq!(
        bucket.reads.load(Ordering::Relaxed),
        2,
        "read from the files"
    );
}
