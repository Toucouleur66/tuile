// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Adding, changing and retiring entries, under the validation every reader
//! applies.
//!
//! Written once, over any [`CatalogueStorage`]. An edit is made on the
//! generic value the document is read from, so what the edit does not touch
//! is kept as it was (an entry this reader refuses is not lost by editing its
//! neighbour). The edited document is then **read by the catalogue's own
//! reader**: the problems an entry is refused with here are the ones the
//! viewer's loader names, the same function. Only then is it written, against
//! the revision it was derived from, and only then does the snapshot that
//! serves reads change.
//!
//! A document written by an edit is JSON, whatever it was before: the
//! catalogue reads either.

use std::sync::Arc;

use async_trait::async_trait;
use bytes::Bytes;
use serde_json::Value;
use tuile_catalogue::document::Refusal;
use tuile_catalogue::time::format_instant;

use crate::catalogue::{Held, ReadError, Snapshot};
use crate::etag;

/// Where the document is kept, written only against what was read.
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
pub trait CatalogueStorage: Send + Sync {
    /// The document as kept.
    async fn load(&self) -> Result<Bytes, StorageError>;

    /// Replaces the document whose validator is `expected` with `next`. If
    /// what is kept is no longer that document, nothing is written:
    /// [`StorageError::Conflict`].
    async fn swap(&self, next: Bytes, expected: &str) -> Result<(), StorageError>;
}

/// The storage failed, or someone else wrote first.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StorageError {
    #[error("the catalogue was changed by another writer")]
    Conflict,
    #[error("the catalogue's storage failed: {0}")]
    Unavailable(String),
}

/// Why an edit was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AdminError {
    /// The entry does not check: the refusals the loader would name.
    #[error("the entry is refused: {}", join(.0))]
    Invalid(Vec<Refusal>),
    /// No entry has that id.
    #[error("no entry {0:?}")]
    NotFound(String),
    /// `If-Match` does not name the current revision.
    #[error("the revision named is not the current one ({current})")]
    PreconditionFailed { current: String },
    /// Another writer changed the document first: read again.
    #[error("the catalogue was changed by another writer")]
    Conflict,
    #[error("the catalogue is unavailable: {0}")]
    Unavailable(String),
}

fn join(refusals: &[Refusal]) -> String {
    refusals
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("; ")
}

impl From<StorageError> for AdminError {
    fn from(e: StorageError) -> Self {
        match e {
            StorageError::Conflict => Self::Conflict,
            StorageError::Unavailable(why) => Self::Unavailable(why),
        }
    }
}

impl From<ReadError> for AdminError {
    fn from(e: ReadError) -> Self {
        let ReadError::Unavailable(why) = e;
        Self::Unavailable(why)
    }
}

/// The administration of a catalogue kept in a storage; reads are answered
/// from [`CatalogueAdmin::reader`], never from the storage.
pub struct CatalogueAdmin<S> {
    storage: S,
    held: Arc<Held>,
}

/// An edit of the document's entries.
enum Edit<'a> {
    Put(Value),
    Retire { id: &'a str, at: f64 },
}

impl<S: CatalogueStorage> CatalogueAdmin<S> {
    /// Reads the storage once; what it holds must be a catalogue.
    pub async fn open(storage: S) -> Result<Self, AdminError> {
        let snapshot = read(&storage).await?;
        Ok(Self {
            storage,
            held: Arc::new(Held::new(snapshot)),
        })
    }

    /// What answers reads: the snapshot, replaced by every successful edit.
    pub fn reader(&self) -> Arc<Held> {
        Arc::clone(&self.held)
    }

    /// Creates the entry `entry`, or replaces the one with its `id`. Returns
    /// the new validator. `if_match` is the `If-Match` header value, if any.
    pub async fn put(&self, entry: Value, if_match: Option<&str>) -> Result<String, AdminError> {
        self.edit(Edit::Put(entry), if_match).await
    }

    /// Retires the entry `id` at `at` (Unix seconds): it keeps its place in
    /// the document, readable by id, and leaves the default list. Retiring
    /// an entry already retired changes nothing.
    pub async fn retire(
        &self,
        id: &str,
        at: f64,
        if_match: Option<&str>,
    ) -> Result<String, AdminError> {
        self.edit(Edit::Retire { id, at }, if_match).await
    }

    async fn edit(&self, edit: Edit<'_>, if_match: Option<&str>) -> Result<String, AdminError> {
        let current = self.held.current();
        if let Some(sent) = if_match {
            if !etag::names_strongly(sent, current.etag()) {
                return Err(AdminError::PreconditionFailed {
                    current: current.etag().to_owned(),
                });
            }
        }
        let Some(next) = edited(&current, edit)? else {
            return Ok(current.etag().to_owned());
        };
        match self
            .storage
            .swap(next.bytes().clone(), current.etag())
            .await
        {
            Ok(()) => {
                let etag = next.etag().to_owned();
                self.held.replace(next);
                Ok(etag)
            }
            Err(StorageError::Conflict) => {
                self.refresh().await;
                Err(AdminError::Conflict)
            }
            Err(e) => Err(e.into()),
        }
    }

    /// Takes the storage's document as the one served, if it reads.
    async fn refresh(&self) {
        if let Ok(snapshot) = read(&self.storage).await {
            self.held.replace(snapshot);
        }
    }
}

async fn read<S: CatalogueStorage>(storage: &S) -> Result<Snapshot, AdminError> {
    let bytes = storage.load().await?;
    Snapshot::read(bytes).map_err(|e| AdminError::Unavailable(e.to_string()))
}

/// The snapshot `edit` makes of `current`, checked; `None` when the edit
/// changes nothing.
fn edited(current: &Snapshot, edit: Edit<'_>) -> Result<Option<Snapshot>, AdminError> {
    let mut document = as_value(current.bytes())?;
    let id = match &edit {
        Edit::Put(entry) => entry_id(entry)?,
        Edit::Retire { id, .. } => (*id).to_owned(),
    };
    let entries = entries_of(&mut document)?;
    let place = entries
        .iter()
        .position(|e| e.get("id").and_then(Value::as_str) == Some(&id));
    match edit {
        Edit::Put(entry) => match place {
            Some(at) => entries[at] = entry,
            None => entries.push(entry),
        },
        Edit::Retire { at, .. } => {
            let entry = place
                .map(|at| &mut entries[at])
                .ok_or(AdminError::NotFound(id.clone()))?;
            if entry.get("retired_at").is_some() {
                return Ok(None);
            }
            entry["retired_at"] = Value::String(format_instant(at));
        }
    }
    let bytes =
        serde_json::to_vec_pretty(&document).map_err(|e| AdminError::Unavailable(e.to_string()))?;
    let next =
        Snapshot::read(Bytes::from(bytes)).map_err(|e| AdminError::Unavailable(e.to_string()))?;
    check(&next, &id)?;
    Ok(Some(next))
}

/// The refusals the reader gave the entry `id` of the edited document.
fn check(next: &Snapshot, id: &str) -> Result<(), AdminError> {
    let refused: Vec<Refusal> = next
        .refusals()
        .iter()
        .filter(|r| r.entry == id)
        .cloned()
        .collect();
    if refused.is_empty() && next.entry(id).is_some() {
        Ok(())
    } else {
        Err(AdminError::Invalid(refused))
    }
}

fn entry_id(entry: &Value) -> Result<String, AdminError> {
    match entry.get("id").and_then(Value::as_str) {
        Some(id) => Ok(id.to_owned()),
        None => Err(AdminError::Invalid(vec![Refusal {
            entry: "#new".to_owned(),
            field: Some("id".to_owned()),
            reason: "an entry has an id".to_owned(),
        }])),
    }
}

fn entries_of(document: &mut Value) -> Result<&mut Vec<Value>, AdminError> {
    let object = document
        .as_object_mut()
        .ok_or_else(|| AdminError::Unavailable("the document is not a table".to_owned()))?;
    object
        .entry("source")
        .or_insert_with(|| Value::Array(Vec::new()))
        .as_array_mut()
        .ok_or_else(|| AdminError::Unavailable("`source` is not a list".to_owned()))
}

/// The document as a generic value: JSON when it begins with `{`, TOML
/// otherwise, as the catalogue reads it.
fn as_value(bytes: &[u8]) -> Result<Value, AdminError> {
    let text = std::str::from_utf8(bytes).map_err(|e| AdminError::Unavailable(e.to_string()))?;
    if text.trim_start().starts_with('{') {
        return serde_json::from_str(text).map_err(|e| AdminError::Unavailable(e.to_string()));
    }
    let table: toml::Table =
        toml::from_str(text).map_err(|e| AdminError::Unavailable(e.to_string()))?;
    serde_json::to_value(table).map_err(|e| AdminError::Unavailable(e.to_string()))
}

#[cfg(test)]
mod tests;
