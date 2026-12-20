// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A source addressed by a URL template: what it answers is bounded by what
//! the host agreed to hold.

use async_trait::async_trait;
use bytes::Bytes;
use tuile_core::fetch::{FetchError, TileFetcher};
use tuile_tile_server::{TemplateUpstream, Upstream};
use url::Url;

/// A local fake source: answers `len` bytes to every URL.
struct Fixed {
    len: usize,
}

#[async_trait]
impl TileFetcher for Fixed {
    async fn fetch(&self, _url: &Url) -> Result<Bytes, FetchError> {
        Ok(Bytes::from(vec![7u8; self.len]))
    }
}

const TEMPLATE: &str = "https://tiles.example.test/{z}/{x}/{y}.png";

#[tokio::test]
async fn an_answer_larger_than_the_bound_is_refused() {
    let up = TemplateUpstream::new(TEMPLATE, Fixed { len: 101 }).with_max_bytes(100);
    let err = up.fetch(3, 1, 2).await.expect_err("refused");
    assert!(err.0.contains("101") && err.0.contains("100"), "{err}");
}

#[tokio::test]
async fn an_answer_within_the_bound_is_a_tile() {
    for len in [1, 100] {
        let up = TemplateUpstream::new(TEMPLATE, Fixed { len }).with_max_bytes(100);
        let tile = up.fetch(3, 1, 2).await.expect("answer").expect("tile");
        assert_eq!(tile.len(), len);
    }
}

#[tokio::test]
async fn with_no_bound_nothing_is_refused() {
    let up = TemplateUpstream::new(TEMPLATE, Fixed { len: 1 << 20 });
    assert!(up.fetch(3, 1, 2).await.expect("answer").is_some());
}
