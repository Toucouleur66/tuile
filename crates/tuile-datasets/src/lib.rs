// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! What a dataset server decides, with no I/O: built for every target, wasm32
//! included.
//!
//! A dataset is one entry of a catalogue (`tuile-catalogue`, whose types and
//! validation this crate reuses and never repeats). This crate holds the
//! catalogue as **one versioned document**: read whole, with a validator that
//! is the same for the same bytes, and read conditionally (a reader that
//! holds the current revision is told so, and sent nothing).
//!
//! Where the bytes come from, and the HTTP that carries them, are the host's:
//! `tuile-server` reads a file, a bucket serves an object.

pub mod admin;
pub mod catalogue;
pub mod etag;
pub mod render;

pub use admin::{AdminError, CatalogueAdmin, CatalogueStorage, StorageError};
pub use catalogue::{CatalogueRead, Conditional, Held, ReadError, Snapshot};
