// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The dataset server. It is native: what it reads from, it reads with I/O;
//! what it decides lives in `tuile-datasets`, which builds for every target.
//!
//! It does not know about USD.

pub mod file;
pub mod object;
pub mod storage;

pub use file::FileCatalogue;
pub use object::ObjectStorage;
pub use storage::FileStorage;
