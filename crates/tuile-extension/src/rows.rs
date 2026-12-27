// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A host's data, by source: read live by the viewer, baked with a film.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::canonical::Digest;

/// One value of a row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Cell {
    Bool(bool),
    Number(f64),
    Text(String),
    /// A place, or any fixed list of numbers.
    Numbers(Vec<f64>),
}

/// One row, by column.
pub type Row = BTreeMap<String, Cell>;

/// The rows of the sources a layer names. An instance reads them alike live
/// and baked.
pub trait Rows {
    /// The rows of `source` now; `None` for a source the layer does not
    /// name.
    fn rows(&self, source: &str) -> Option<&[Row]>;

    /// Another number once `source` has other rows: when an instance builds
    /// again what it made of them.
    fn version(&self, source: &str) -> u64;
}

/// A layer that names no source.
impl Rows for () {
    fn rows(&self, _: &str) -> Option<&[Row]> {
        None
    }

    fn version(&self, _: &str) -> u64 {
        0
    }
}

/// Rows kept with a film: the same on every machine, whatever the host's
/// have become since.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct BakedRows(BTreeMap<String, Vec<Row>>);

impl BakedRows {
    /// The rows `live` has of `sources` now.
    pub fn of(live: &dyn Rows, sources: &[&str]) -> Self {
        let kept = |name: &&str| Some(((*name).to_owned(), live.rows(name)?.to_vec()));
        Self(sources.iter().filter_map(kept).collect())
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn digest(&self) -> Digest {
        Digest::of(self)
    }
}

impl Rows for BakedRows {
    fn rows(&self, source: &str) -> Option<&[Row]> {
        self.0.get(source).map(Vec::as_slice)
    }

    fn version(&self, _: &str) -> u64 {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Live(Vec<Row>);

    impl Rows for Live {
        fn rows(&self, source: &str) -> Option<&[Row]> {
            (source == "huts").then_some(self.0.as_slice())
        }

        fn version(&self, _: &str) -> u64 {
            self.0.len() as u64
        }
    }

    fn hut(name: &str) -> Row {
        [
            ("name".to_owned(), Cell::Text(name.to_owned())),
            ("at".to_owned(), Cell::Numbers(vec![6.1, 45.0, 0.1 + 0.2])),
        ]
        .into()
    }

    /// What a film keeps is what was there when it was baked, read back from
    /// its JSON to the same digest.
    #[test]
    fn baked_rows_stay_when_the_live_ones_change() {
        let mut live = Live(vec![hut("a")]);
        let baked = BakedRows::of(&live, &["huts", "trails"]);
        live.0.push(hut("b"));
        assert_eq!(baked.rows("huts").map(<[Row]>::len), Some(1));
        assert!(baked.rows("trails").is_none());
        let text = serde_json::to_string(&baked).expect("JSON");
        let read: BakedRows = serde_json::from_str(&text).expect("reads back");
        assert_eq!(read, baked);
        assert_eq!(read.digest(), baked.digest());
        assert_ne!(BakedRows::of(&live, &["huts"]).digest(), baked.digest());
    }
}
