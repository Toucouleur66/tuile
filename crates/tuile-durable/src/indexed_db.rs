// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright lapoule.dev

//! The engine's history in the browser's IndexedDB: a page that reloads, or
//! a worker started again, opens the same database by its name and the
//! production resumes from it.
//!
//! The history is held in memory and every change written through, one
//! read-write transaction per call of the engine, before the call returns
//! (see [`crate::history`]). A transaction is made of IndexedDB requests
//! only, all of them made before anything is awaited: nothing in it waits
//! on a timer or the network, which would let it commit early.

use std::cell::RefCell;
use std::rc::Rc;

use async_trait::async_trait;
use futures_channel::oneshot;
use js_sys::Array;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{
    IdbDatabase, IdbFactory, IdbOpenDbRequest, IdbRequest, IdbTransaction, IdbTransactionMode,
};

use crate::history::{Change, History, Journal, Records, TABLES};

/// The engine's history kept in IndexedDB.
pub type IndexedDbHistory = History<IndexedDb>;

/// The database the history is written to.
pub struct IndexedDb {
    db: IdbDatabase,
}

/// The schema's version: one object store per table, keys out of line.
const VERSION: u32 = 1;

/// Opens the history kept in the IndexedDB database `name`, made when it is
/// not there, in a page or in a worker.
pub async fn open(name: &str) -> Result<IndexedDbHistory, String> {
    let db = database(name).await?;
    let records = load(&db).await?;
    let nonce = format!("{:016x}", (js_sys::Math::random() * u64::MAX as f64) as u64);
    History::open(records, nonce, IndexedDb { db })
}

/// Deletes the database `name`: the history of every production it holds.
pub async fn delete(name: &str) -> Result<(), String> {
    let request = factory()?.delete_database(name).map_err(said)?;
    done(&request).await.map(|_| ())
}

fn said(error: JsValue) -> String {
    error
        .dyn_ref::<js_sys::Error>()
        .map(|e| String::from(e.message()))
        .or_else(|| error.as_string())
        .unwrap_or_else(|| format!("{error:?}"))
}

/// The global scope's IndexedDB: a window's or a worker's.
fn factory() -> Result<IdbFactory, String> {
    let global = js_sys::global();
    let found = if let Some(window) = global.dyn_ref::<web_sys::Window>() {
        window.indexed_db()
    } else if let Some(worker) = global.dyn_ref::<web_sys::WorkerGlobalScope>() {
        worker.indexed_db()
    } else {
        return Err("no window nor worker: no IndexedDB".into());
    };
    found
        .map_err(said)?
        .ok_or_else(|| "IndexedDB is not available".into())
}

async fn database(name: &str) -> Result<IdbDatabase, String> {
    let request: IdbOpenDbRequest = factory()?.open_with_u32(name, VERSION).map_err(said)?;
    let upgrade = Closure::<dyn FnMut(web_sys::Event)>::new(move |event: web_sys::Event| {
        let Some(request) = event.target().and_then(|t| t.dyn_into::<IdbRequest>().ok()) else {
            return;
        };
        let Ok(db) = request.result().and_then(|db| db.dyn_into::<IdbDatabase>()) else {
            return;
        };
        let names = db.object_store_names();
        for table in TABLES {
            if !names.contains(table) {
                let _ = db.create_object_store(table);
            }
        }
    });
    request.set_onupgradeneeded(Some(upgrade.as_ref().unchecked_ref()));
    let opened = done(&request).await;
    request.set_onupgradeneeded(None);
    drop(upgrade);
    opened?.dyn_into::<IdbDatabase>().map_err(said)
}

/// Resolves with the request's result, or its error. Its handlers are set
/// when it is called, not when it is first polled: a request made beside
/// others may end while an earlier one is awaited.
fn done(request: &IdbRequest) -> impl std::future::Future<Output = Result<JsValue, String>> {
    let (sender, receiver) = oneshot::channel::<Result<(), String>>();
    let sender = Rc::new(RefCell::new(Some(sender)));
    let succeeded = {
        let sender = sender.clone();
        Closure::<dyn FnMut()>::new(move || {
            if let Some(sender) = sender.borrow_mut().take() {
                let _ = sender.send(Ok(()));
            }
        })
    };
    let failed = {
        let request = request.clone();
        Closure::<dyn FnMut()>::new(move || {
            let why = match request.error() {
                Ok(Some(error)) => format!("{}: {}", error.name(), error.message()),
                _ => "the request failed".into(),
            };
            if let Some(sender) = sender.borrow_mut().take() {
                let _ = sender.send(Err(why));
            }
        })
    };
    request.set_onsuccess(Some(succeeded.as_ref().unchecked_ref()));
    request.set_onerror(Some(failed.as_ref().unchecked_ref()));
    let request = request.clone();
    async move {
        let ended = receiver
            .await
            .unwrap_or_else(|_| Err("the request was dropped".into()));
        request.set_onsuccess(None);
        request.set_onerror(None);
        drop((succeeded, failed));
        ended?;
        request.result().map_err(said)
    }
}

/// Resolves once the transaction has committed, or with why it did not.
async fn committed(transaction: &IdbTransaction) -> Result<(), String> {
    let (sender, receiver) = oneshot::channel::<Result<(), String>>();
    let sender = Rc::new(RefCell::new(Some(sender)));
    let complete = {
        let sender = sender.clone();
        Closure::<dyn FnMut()>::new(move || {
            if let Some(sender) = sender.borrow_mut().take() {
                let _ = sender.send(Ok(()));
            }
        })
    };
    let failed = {
        let transaction = transaction.clone();
        Closure::<dyn FnMut()>::new(move || {
            let why = transaction
                .error()
                .map(|error| format!("{}: {}", error.name(), error.message()))
                .unwrap_or_else(|| "the transaction was aborted".into());
            if let Some(sender) = sender.borrow_mut().take() {
                let _ = sender.send(Err(why));
            }
        })
    };
    transaction.set_oncomplete(Some(complete.as_ref().unchecked_ref()));
    transaction.set_onerror(Some(failed.as_ref().unchecked_ref()));
    transaction.set_onabort(Some(failed.as_ref().unchecked_ref()));
    receiver
        .await
        .unwrap_or_else(|_| Err("the transaction was dropped".into()))
}

fn tables() -> JsValue {
    TABLES
        .iter()
        .map(|t| JsValue::from_str(t))
        .collect::<Array>()
        .into()
}

/// Every table's records, read in one transaction.
async fn load(db: &IdbDatabase) -> Result<Records, String> {
    let transaction = db
        .transaction_with_str_sequence_and_mode(&tables(), IdbTransactionMode::Readonly)
        .map_err(said)?;
    // Every request is made before the first is awaited.
    let mut asked = Vec::new();
    for table in TABLES {
        let store = transaction.object_store(table).map_err(said)?;
        let keys = done(&store.get_all_keys().map_err(said)?);
        let values = done(&store.get_all().map_err(said)?);
        asked.push((table, keys, values));
    }
    let mut records = Records::new();
    for (table, keys, values) in asked {
        let keys: Array = keys.await?.dyn_into().map_err(said)?;
        let values: Array = values.await?.dyn_into().map_err(said)?;
        let rows = keys
            .iter()
            .zip(values.iter())
            .filter_map(|(key, value)| Some((key.as_string()?, value.as_string()?)))
            .collect();
        records.insert(table, rows);
    }
    Ok(records)
}

#[async_trait(?Send)]
impl Journal for IndexedDb {
    async fn write(&self, changes: Vec<Change>) -> Result<(), String> {
        let transaction = self
            .db
            .transaction_with_str_sequence_and_mode(&tables(), IdbTransactionMode::Readwrite)
            .map_err(said)?;
        for change in changes {
            match change {
                Change::Put { table, key, value } => {
                    let store = transaction.object_store(table).map_err(said)?;
                    store
                        .put_with_key(&JsValue::from_str(&value), &JsValue::from_str(&key))
                        .map_err(said)?;
                }
                Change::Delete { table, key } => {
                    let store = transaction.object_store(table).map_err(said)?;
                    store.delete(&JsValue::from_str(&key)).map_err(said)?;
                }
            }
        }
        committed(&transaction).await
    }
}
