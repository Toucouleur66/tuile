// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The catalogue as one versioned document, read whole and conditionally.
//!
//! A [`Snapshot`] is a document read once: its exact bytes, its validator,
//! and the entries it holds. What serves a request is a snapshot held in
//! memory ([`Held`]), replaced when the document changes: a request never
//! reads the storage, and the validator is computed once per revision.

use std::sync::{Arc, PoisonError, RwLock};

use async_trait::async_trait;
use bytes::Bytes;
use tuile_catalogue::document::{DocumentError, Refusal};
use tuile_catalogue::{Catalogue, Source};

use crate::etag;

/// A document read: its bytes as given, its validator, its entries.
#[derive(Debug)]
pub struct Snapshot {
    bytes: Bytes,
    etag: String,
    catalogue: Catalogue,
    refusals: Vec<Refusal>,
}

impl Snapshot {
    /// Reads `bytes` as a catalogue. A document that is not one is refused
    /// whole; an entry that does not check is refused by name, and the rest
    /// stands (see [`Snapshot::refusals`]).
    pub fn read(bytes: Bytes) -> Result<Self, DocumentError> {
        let loaded = Catalogue::read(&bytes)?;
        Ok(Self {
            etag: etag::of(loaded.catalogue.revision()),
            catalogue: loaded.catalogue,
            refusals: loaded.refusals,
            bytes,
        })
    }

    /// The document's bytes, exactly as read: what `etag` is the digest of.
    pub fn bytes(&self) -> &Bytes {
        &self.bytes
    }

    /// The validator: the same bytes, the same one.
    pub fn etag(&self) -> &str {
        &self.etag
    }

    /// The catalogue, retired entries included.
    pub fn catalogue(&self) -> &Catalogue {
        &self.catalogue
    }

    /// The entries the document held and the reader refused, and why.
    pub fn refusals(&self) -> &[Refusal] {
        &self.refusals
    }

    /// The entries of the default list: those not retired.
    pub fn listed(&self) -> impl Iterator<Item = &Source> {
        self.catalogue
            .sources()
            .iter()
            .filter(|s| s.retired_at.is_none())
    }

    /// An entry by its id, retired or not: a retired entry stays readable.
    pub fn entry(&self, id: &str) -> Option<&Source> {
        self.catalogue.get(id)
    }
}

/// What a conditional read answers.
#[derive(Debug, Clone)]
pub enum Conditional<T> {
    /// The reader holds the current revision: nothing is sent.
    NotModified { etag: String },
    /// The current revision.
    Modified(T),
}

/// A catalogue could not be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ReadError {
    /// The storage did not answer, or answered what is no catalogue.
    #[error("the catalogue is unavailable: {0}")]
    Unavailable(String),
}

/// Where a host reads its catalogue from.
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
pub trait CatalogueRead: Send + Sync {
    /// The current document, unless `if_none_match` already names it.
    async fn document(
        &self,
        if_none_match: Option<&str>,
    ) -> Result<Conditional<Arc<Snapshot>>, ReadError>;

    /// An entry by its id, retired or not.
    async fn entry(&self, id: &str) -> Result<Option<Source>, ReadError> {
        Ok(match self.document(None).await? {
            Conditional::Modified(snapshot) => snapshot.entry(id).cloned(),
            Conditional::NotModified { .. } => None,
        })
    }
}

/// A snapshot held in memory, replaced as a whole: the reader every request
/// is answered from.
#[derive(Debug)]
pub struct Held {
    current: RwLock<Arc<Snapshot>>,
}

impl Held {
    pub fn new(snapshot: Snapshot) -> Self {
        Self {
            current: RwLock::new(Arc::new(snapshot)),
        }
    }

    /// The snapshot now held.
    pub fn current(&self) -> Arc<Snapshot> {
        Arc::clone(&self.current.read().unwrap_or_else(PoisonError::into_inner))
    }

    /// Replaces the snapshot; a request that began keeps the one it took.
    pub fn replace(&self, snapshot: Snapshot) {
        *self.current.write().unwrap_or_else(PoisonError::into_inner) = Arc::new(snapshot);
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
impl CatalogueRead for Held {
    async fn document(
        &self,
        if_none_match: Option<&str>,
    ) -> Result<Conditional<Arc<Snapshot>>, ReadError> {
        let snapshot = self.current();
        Ok(match if_none_match {
            Some(sent) if etag::names(sent, snapshot.etag()) => Conditional::NotModified {
                etag: snapshot.etag().to_owned(),
            },
            _ => Conditional::Modified(snapshot),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_executor::block_on;

    fn document(extra: &str) -> Bytes {
        Bytes::from(format!(
            r#"schema_version = 1

[[source]]
id = "aerial"
name = "Aerial"
kind = "imagery"
reader = "tile-template"
template = "https://tiles.example.test/{{z}}/{{x}}/{{y}}.jpeg"
crs = 3857
licence = "CC-BY-4.0"
attribution = "Example survey"

[[source]]
id = "old"
name = "Old"
kind = "imagery"
reader = "tile-template"
template = "https://tiles.example.test/old/{{z}}/{{x}}/{{y}}.jpeg"
crs = 3857
licence = "CC-BY-4.0"
attribution = "Example survey"
retired_at = "2024-01-01T00:00:00Z"
{extra}"#
        ))
    }

    fn held(extra: &str) -> Held {
        Held::new(Snapshot::read(document(extra)).expect("a catalogue"))
    }

    #[test]
    fn the_same_bytes_are_the_same_validator() {
        let a = Snapshot::read(document("")).expect("a");
        let b = Snapshot::read(document("")).expect("b");
        let c = Snapshot::read(document("# changed\n")).expect("c");
        assert_eq!(a.etag(), b.etag());
        assert_ne!(a.etag(), c.etag());
        assert_eq!(a.bytes(), &document(""));
    }

    #[test]
    fn a_reader_that_holds_the_revision_is_told_so_and_sent_nothing() {
        let held = held("");
        let etag = held.current().etag().to_owned();
        let again = block_on(held.document(Some(&etag))).expect("read");
        assert!(matches!(&again, Conditional::NotModified { etag: told } if *told == etag));
        let weak = format!("W/{etag}");
        assert!(matches!(
            block_on(held.document(Some(&weak))).expect("read"),
            Conditional::NotModified { .. }
        ));
        assert!(matches!(
            block_on(held.document(Some("\"stale\""))).expect("read"),
            Conditional::Modified(_)
        ));
        assert!(matches!(
            block_on(held.document(None)).expect("read"),
            Conditional::Modified(_)
        ));
    }

    #[test]
    fn a_retired_entry_stays_readable_and_leaves_the_default_list() {
        let held = held("");
        let snapshot = held.current();
        let listed: Vec<&str> = snapshot.listed().map(|s| s.id.as_str()).collect();
        assert_eq!(listed, ["aerial"]);
        let old = block_on(held.entry("old")).expect("read").expect("held");
        assert!(old.retired_at.is_some());
        assert!(block_on(held.entry("absent")).expect("read").is_none());
    }

    #[test]
    fn a_replaced_snapshot_changes_what_is_read_and_not_what_was_taken() {
        let held = held("");
        let before = held.current();
        held.replace(Snapshot::read(document("# changed\n")).expect("next"));
        assert_ne!(before.etag(), held.current().etag());
        assert_eq!(before.listed().count(), 1);
    }

    #[test]
    fn a_document_that_is_no_catalogue_is_refused_whole() {
        assert!(Snapshot::read(Bytes::from_static(b"schema_version = 99")).is_err());
        assert!(Snapshot::read(Bytes::from_static(b"{not json")).is_err());
    }
}
