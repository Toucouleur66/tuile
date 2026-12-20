// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

use std::sync::{Arc, Mutex};

use futures_executor::block_on;
use serde_json::{json, Value};
use tuile_catalogue::Catalogue;

use super::*;
use crate::catalogue::CatalogueRead;

const START: &str = r#"schema_version = 1

[[source]]
id = "aerial"
name = "Aerial"
kind = "imagery"
reader = "tile-template"
template = "https://tiles.example.test/{z}/{x}/{y}.jpeg"
crs = 3857
licence = "CC-BY-4.0"
attribution = "Example survey"
"#;

/// A storage in memory, shared by every administration opened over it, that
/// writes only against the document it was told it replaces.
#[derive(Clone)]
struct Memory(Arc<Mutex<Bytes>>);

impl Memory {
    fn holding(text: &str) -> Self {
        Self(Arc::new(Mutex::new(Bytes::from(text.to_owned()))))
    }

    fn kept(&self) -> Bytes {
        self.0.lock().expect("lock").clone()
    }
}

#[async_trait]
impl CatalogueStorage for Memory {
    async fn load(&self) -> Result<Bytes, StorageError> {
        Ok(self.kept())
    }

    async fn swap(&self, next: Bytes, expected: &str) -> Result<(), StorageError> {
        let mut kept = self.0.lock().expect("lock");
        let held =
            Snapshot::read(kept.clone()).map_err(|e| StorageError::Unavailable(e.to_string()))?;
        if held.etag() != expected {
            return Err(StorageError::Conflict);
        }
        *kept = next;
        Ok(())
    }
}

fn entry(id: &str, name: &str) -> Value {
    json!({
        "id": id,
        "name": name,
        "kind": "imagery",
        "reader": "tile-template",
        "template": "https://tiles.example.test/other/{z}/{x}/{y}.png",
        "crs": 3857,
        "licence": "CC-BY-4.0",
        "attribution": "Example survey",
    })
}

fn opened(storage: &Memory) -> CatalogueAdmin<Memory> {
    block_on(CatalogueAdmin::open(storage.clone())).expect("open")
}

fn listed(admin: &CatalogueAdmin<Memory>) -> Vec<String> {
    let snapshot = admin.reader().current();
    let ids = snapshot.listed().map(|s| s.id.clone()).collect();
    ids
}

#[test]
fn an_entry_is_added_and_replaced_and_the_validator_follows() {
    let storage = Memory::holding(START);
    let admin = opened(&storage);
    let first = admin.reader().current().etag().to_owned();

    let added = block_on(admin.put(entry("roads", "Roads"), None)).expect("added");
    assert_ne!(added, first);
    assert_eq!(listed(&admin), ["aerial", "roads"]);
    assert_eq!(admin.reader().current().etag(), added);

    let replaced = block_on(admin.put(entry("roads", "Roads, again"), None)).expect("replaced");
    assert_ne!(replaced, added);
    assert_eq!(listed(&admin), ["aerial", "roads"]);
    let roads = block_on(admin.reader().entry("roads"))
        .expect("read")
        .expect("held");
    assert_eq!(roads.name, "Roads, again");
    // What is kept is what is served.
    assert_eq!(
        Snapshot::read(storage.kept()).expect("kept").etag(),
        replaced
    );
}

#[test]
fn an_invalid_entry_is_refused_with_the_problems_the_loader_names() {
    let storage = Memory::holding(START);
    let admin = opened(&storage);
    let before = (storage.kept(), admin.reader().current().etag().to_owned());

    let mut bad = entry("keyed", "Keyed");
    bad["template"] = json!("https://tiles.example.test/{z}/{x}/{y}.png?key=abc123");

    // The loader, on a document that holds the entry.
    let document = json!({ "schema_version": 1, "source": [bad.clone()] });
    let loaded = Catalogue::read(document.to_string().as_bytes()).expect("a document");
    assert_eq!(loaded.refusals.len(), 1, "the loader refuses it");

    let refused = block_on(admin.put(bad, None)).expect_err("refused");
    assert_eq!(refused, AdminError::Invalid(loaded.refusals));
    assert_eq!(storage.kept(), before.0, "nothing was written");
    assert_eq!(admin.reader().current().etag(), before.1, "nothing changed");
}

#[test]
fn an_entry_with_no_id_is_refused() {
    let admin = opened(&Memory::holding(START));
    let mut nameless = entry("x", "X");
    nameless.as_object_mut().expect("object").remove("id");
    assert!(matches!(
        block_on(admin.put(nameless, None)),
        Err(AdminError::Invalid(_))
    ));
}

#[test]
fn if_match_must_name_the_current_revision() {
    let admin = opened(&Memory::holding(START));
    let current = admin.reader().current().etag().to_owned();

    let stale = block_on(admin.put(entry("a", "A"), Some("\"stale\""))).expect_err("refused");
    assert_eq!(
        stale,
        AdminError::PreconditionFailed {
            current: current.clone()
        }
    );
    let weak = format!("W/{current}");
    assert!(block_on(admin.put(entry("a", "A"), Some(&weak))).is_err());

    let named = block_on(admin.put(entry("a", "A"), Some(&current))).expect("named");
    assert!(block_on(admin.put(entry("b", "B"), Some("*"))).is_ok());
    assert_ne!(named, current);
}

#[test]
fn a_retired_entry_keeps_its_place_and_leaves_the_default_list() {
    let storage = Memory::holding(START);
    let admin = opened(&storage);
    block_on(admin.put(entry("roads", "Roads"), None)).expect("added");

    let retired = block_on(admin.retire("roads", 1_700_000_000.0, None)).expect("retired");
    assert_eq!(listed(&admin), ["aerial"]);
    let kept = block_on(admin.reader().entry("roads"))
        .expect("read")
        .expect("held");
    assert_eq!(kept.retired_at, Some(1_700_000_000.0));

    let again = block_on(admin.retire("roads", 1_800_000_000.0, None)).expect("again");
    assert_eq!(again, retired, "retiring twice changes nothing");
    assert_eq!(
        block_on(admin.retire("absent", 1.0, None)),
        Err(AdminError::NotFound("absent".to_owned()))
    );
}

#[test]
fn of_two_writers_that_read_the_same_document_one_wins_and_the_other_is_told() {
    let storage = Memory::holding(START);
    let first = opened(&storage);
    let second = opened(&storage);

    block_on(first.put(entry("won", "Won"), None)).expect("first writes");
    let lost = block_on(second.put(entry("lost", "Lost"), None)).expect_err("second loses");
    assert_eq!(lost, AdminError::Conflict);

    let kept = Snapshot::read(storage.kept()).expect("kept");
    assert!(kept.entry("won").is_some() && kept.entry("lost").is_none());
    // The loser now serves what the winner wrote, and may try again.
    assert_eq!(listed(&second), ["aerial", "won"]);
    assert!(block_on(second.put(entry("lost", "Lost"), None)).is_ok());
}

#[test]
fn editing_one_entry_keeps_the_rest_of_the_document_as_it_was() {
    let with_unreadable = format!("{START}\n[[source]]\nid = \"broken\"\nname = \"Broken\"\nkind = \"nonsense\"\nreader = \"tile-template\"\nlicence = \"x\"\nattribution = \"x\"\n");
    let storage = Memory::holding(&with_unreadable);
    let admin = opened(&storage);
    assert_eq!(admin.reader().current().refusals().len(), 1);

    block_on(admin.put(entry("roads", "Roads"), None)).expect("added");
    let kept = String::from_utf8(storage.kept().to_vec()).expect("text");
    assert!(kept.contains("\"broken\""), "the refused entry is not lost");
    assert!(kept.trim_start().starts_with('{'), "an edit writes JSON");
    assert_eq!(listed(&admin), ["aerial", "roads"]);
}
