// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Layers kept elsewhere than in archives (`ArchivedTiles::with_kept`): a
//! store whose catalog names none answers them by what keeps them, reads no
//! zone for them, and every view of it does the same.

#![cfg(not(target_arch = "wasm32"))]

use std::ops::Range;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use async_trait::async_trait;
use tuile_repository::{
    ArchivedTiles, Entry, LayerInfo, Listing, Objects, RepoError, Tile, TileRepository,
};

/// A store of no layer, counting what is read of it.
#[derive(Default)]
struct Empty {
    reads: AtomicUsize,
}

#[async_trait]
impl Objects for Empty {
    fn label(&self) -> String {
        "empty".into()
    }
    async fn list(&self, _: &str) -> Result<Vec<Entry>, RepoError> {
        Ok(Vec::new())
    }
    async fn browse(&self, _: &str) -> Result<Listing, RepoError> {
        Ok(Listing::default())
    }
    async fn size(&self, key: &str) -> Result<u64, RepoError> {
        Ok(self.read_all(key).await?.len() as u64)
    }
    async fn read(&self, key: &str, range: Range<u64>) -> Result<Vec<u8>, RepoError> {
        let all = self.read_all(key).await?;
        Ok(all[range.start as usize..range.end as usize].to_vec())
    }
    async fn read_all(&self, key: &str) -> Result<Vec<u8>, RepoError> {
        self.reads.fetch_add(1, Ordering::Relaxed);
        match key {
            "catalog.json" => Ok(br#"{"layers": []}"#.to_vec()),
            _ => Err(RepoError::NotFound(key.into())),
        }
    }
}

/// One layer, its tiles their address as text.
struct Kept;

#[async_trait]
impl TileRepository for Kept {
    fn layers(&self) -> Vec<LayerInfo> {
        vec![LayerInfo {
            name: "asset-2".into(),
            grid: "web-mercator".into(),
            max_level: 19,
            content_type: "image/png".into(),
        }]
    }
    async fn tile(
        &self,
        layer: &str,
        level: u8,
        x: u32,
        y: u32,
    ) -> Result<Option<Tile>, RepoError> {
        Ok((level < 10).then(|| Tile {
            bytes: format!("{layer}/{level}/{x}/{y}").into_bytes(),
            content_type: "image/png".into(),
        }))
    }
}

#[tokio::test]
async fn a_kept_layer_is_answered_by_what_keeps_it() {
    let empty = Arc::new(Empty::default());
    let store = ArchivedTiles::open(empty.clone(), empty.clone(), Arc::new(|| 0))
        .await
        .expect("opened")
        .with_kept(Arc::new(Kept));
    let read = empty.reads.load(Ordering::Relaxed);

    let layers: Vec<String> = store.layers().into_iter().map(|l| l.name).collect();
    assert_eq!(layers, ["asset-2"]);
    assert!(matches!(
        store.open_zones("asset-2", [(3, 1, 2)]).await,
        Ok(0)
    ));
    for reader in [store.view(), store] {
        let tile = reader.tile("asset-2", 3, 1, 2).await.expect("answered");
        assert_eq!(tile.map(|t| t.bytes), Some(b"asset-2/3/1/2".to_vec()));
        assert!(matches!(reader.tile("asset-2", 12, 1, 2).await, Ok(None)));
        assert!(matches!(
            reader.tile("asset-1", 3, 1, 2).await,
            Err(RepoError::NotFound(_))
        ));
    }
    assert_eq!(
        empty.reads.load(Ordering::Relaxed),
        read,
        "nothing read of the store for a kept layer"
    );
}
