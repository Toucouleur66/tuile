// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A film's artifacts in the origin's private file system: a key's
//! directories are directories, its last name a file. A page that reloads,
//! or a worker started again, finds there what was made before it.
//!
//! A file is written whole or not at all: its writable stream writes aside
//! and replaces the file when it is closed.
//!
//! A store holds the names of its directory, never a handle to it: a handle
//! is a JavaScript object, which is neither `Send` nor `Sync`, and the
//! directory is found again from the global scope's storage for each call.
//! The store can then be kept where a machine's would be — behind the
//! `Send + Sync` contracts the render's caches are written against — with
//! nothing unsound said of it.

use async_trait::async_trait;
use js_sys::{Array, Promise, Reflect, Uint8Array};
use tuile_film::artifacts::{ArtifactError, Artifacts};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    DomException, File, FileSystemDirectoryHandle, FileSystemFileHandle,
    FileSystemGetDirectoryOptions, FileSystemGetFileOptions, FileSystemWritableFileStream,
    StorageManager,
};

/// The artifacts under one directory of the origin's private file system.
#[derive(Debug, Clone)]
pub struct Opfs {
    /// The directory's names, from the top of the private file system.
    under: Vec<String>,
}

pub(crate) fn said(error: &JsValue) -> String {
    if let Some(error) = error.dyn_ref::<DomException>() {
        return format!("{}: {}", error.name(), error.message());
    }
    error
        .dyn_ref::<js_sys::Error>()
        .map(|e| String::from(e.message()))
        .or_else(|| error.as_string())
        .unwrap_or_else(|| format!("{error:?}"))
}

/// Whether `error` says there is nothing there, or something of the other
/// kind: a file where a directory is looked for, or the reverse.
fn absent(error: &JsValue) -> bool {
    error
        .dyn_ref::<DomException>()
        .is_some_and(|e| matches!(e.name().as_str(), "NotFoundError" | "TypeMismatchError"))
}

pub(crate) async fn resolved<T: JsCast>(promise: Promise) -> Result<T, JsValue> {
    JsFuture::from(promise).await?.dyn_into::<T>()
}

/// The global scope's storage: a window's or a worker's.
fn storage() -> Result<StorageManager, String> {
    let global = js_sys::global();
    if let Some(window) = global.dyn_ref::<web_sys::Window>() {
        Ok(window.navigator().storage())
    } else if let Some(worker) = global.dyn_ref::<web_sys::WorkerGlobalScope>() {
        Ok(worker.navigator().storage())
    } else {
        Err("no window nor worker: no private file system".into())
    }
}

/// A key's directories and its file's name.
fn split(key: &str) -> Result<(Vec<&str>, &str), ArtifactError> {
    let mut names: Vec<&str> = key.split('/').filter(|n| !n.is_empty()).collect();
    if names.iter().any(|n| *n == "." || *n == "..") {
        return Err(ArtifactError::new(key, "no `.` or `..` in a key"));
    }
    let file = names
        .pop()
        .ok_or_else(|| ArtifactError::new(key, "an empty key"))?;
    Ok((names, file))
}

impl Opfs {
    /// The artifacts under the directory `under` of the origin's private
    /// file system, made when it is not there.
    pub async fn open(under: &str) -> Result<Self, ArtifactError> {
        let store = Self {
            under: under
                .split('/')
                .filter(|n| !n.is_empty())
                .map(String::from)
                .collect(),
        };
        if store.under.iter().any(|n| n == "." || n == "..") {
            return Err(ArtifactError::new(under, "no `.` or `..` in a directory"));
        }
        store.root(under).await?;
        Ok(store)
    }

    /// The names of the store's directory, joined: where it is, for a log
    /// line.
    pub fn under(&self) -> String {
        self.under.join("/")
    }

    /// The store's directory, found again from the top, made when it was
    /// taken away since.
    async fn root(&self, key: &str) -> Result<FileSystemDirectoryHandle, ArtifactError> {
        let fail = |e: String| ArtifactError::new(key, e);
        let mut at: FileSystemDirectoryHandle = resolved(storage().map_err(fail)?.get_directory())
            .await
            .map_err(|e| fail(said(&e)))?;
        let options = FileSystemGetDirectoryOptions::new();
        options.set_create(true);
        for name in &self.under {
            at = resolved(at.get_directory_handle_with_options(name, &options))
                .await
                .map_err(|e| fail(said(&e)))?;
        }
        Ok(at)
    }

    /// The directory `names` below the root; `None` when it is not there and
    /// is not to be made.
    async fn directory(
        &self,
        key: &str,
        names: &[&str],
        create: bool,
    ) -> Result<Option<FileSystemDirectoryHandle>, ArtifactError> {
        let options = FileSystemGetDirectoryOptions::new();
        options.set_create(create);
        let mut at = self.root(key).await?;
        for name in names {
            match resolved(at.get_directory_handle_with_options(name, &options)).await {
                Ok(next) => at = next,
                Err(e) if absent(&e) && !create => return Ok(None),
                Err(e) => return Err(ArtifactError::new(key, said(&e))),
            }
        }
        Ok(Some(at))
    }

    /// The file under `key`, `None` when it is not there and is not to be
    /// made.
    pub(crate) async fn file(
        &self,
        key: &str,
        create: bool,
    ) -> Result<Option<FileSystemFileHandle>, ArtifactError> {
        let (names, name) = split(key)?;
        let Some(directory) = self.directory(key, &names, create).await? else {
            return Ok(None);
        };
        let options = FileSystemGetFileOptions::new();
        options.set_create(create);
        match resolved(directory.get_file_handle_with_options(name, &options)).await {
            Ok(file) => Ok(Some(file)),
            Err(e) if absent(&e) && !create => Ok(None),
            Err(e) => Err(ArtifactError::new(key, said(&e))),
        }
    }
}

#[async_trait(?Send)]
impl Artifacts for Opfs {
    async fn put(&self, key: &str, bytes: Vec<u8>) -> Result<(), ArtifactError> {
        let fail = |e: JsValue| ArtifactError::new(key, said(&e));
        let file = self
            .file(key, true)
            .await?
            .ok_or_else(|| ArtifactError::new(key, "not made"))?;
        let stream: FileSystemWritableFileStream =
            resolved(file.create_writable()).await.map_err(fail)?;
        let written = match stream.write_with_u8_array(&bytes) {
            Ok(promise) => JsFuture::from(promise).await.map(|_| ()),
            Err(e) => Err(e),
        };
        if let Err(e) = written {
            // Nothing replaces the file: what was written aside is dropped.
            let _ = JsFuture::from(stream.abort()).await;
            return Err(fail(e));
        }
        JsFuture::from(stream.close()).await.map_err(fail)?;
        Ok(())
    }

    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>, ArtifactError> {
        let fail = |e: JsValue| ArtifactError::new(key, said(&e));
        let Some(file) = self.file(key, false).await? else {
            return Ok(None);
        };
        let file: File = resolved(file.get_file()).await.map_err(fail)?;
        let buffer = JsFuture::from(file.array_buffer()).await.map_err(fail)?;
        Ok(Some(Uint8Array::new(&buffer).to_vec()))
    }

    async fn exists(&self, key: &str) -> Result<bool, ArtifactError> {
        Ok(self.file(key, false).await?.is_some())
    }

    async fn list(&self, prefix: &str) -> Result<Vec<String>, ArtifactError> {
        let fail = |e: JsValue| ArtifactError::new(prefix, said(&e));
        let names: Vec<&str> = prefix.split('/').filter(|n| !n.is_empty()).collect();
        let Some(top) = self.directory(prefix, &names, false).await? else {
            return Ok(Vec::new());
        };
        let mut keys = Vec::new();
        let mut left = vec![(names.join("/"), top)];
        while let Some((path, directory)) = left.pop() {
            let entries = directory.entries();
            loop {
                let next = JsFuture::from(entries.next().map_err(fail)?)
                    .await
                    .map_err(fail)?;
                if Reflect::get(&next, &"done".into())
                    .map_err(fail)?
                    .is_truthy()
                {
                    break;
                }
                let entry: Array = Reflect::get(&next, &"value".into())
                    .map_err(fail)?
                    .dyn_into()
                    .map_err(fail)?;
                let name = entry.get(0).as_string().unwrap_or_default();
                let key = if path.is_empty() {
                    name
                } else {
                    format!("{path}/{name}")
                };
                match entry.get(1).dyn_into::<FileSystemDirectoryHandle>() {
                    Ok(below) => left.push((key, below)),
                    Err(_) => keys.push(key),
                }
            }
        }
        keys.sort();
        Ok(keys)
    }
}

/// What the module says of the store, held to by the compiler: it can be
/// kept behind a `Send + Sync` contract.
const _: fn() = || {
    fn shared<T: Send + Sync>() {}
    shared::<Opfs>();
};
