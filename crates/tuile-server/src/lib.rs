// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The dataset server. It is native: what it reads from, it reads with I/O;
//! what it decides lives in `tuile-datasets`, which builds for every target.
//!
//! It does not know about USD.

pub mod file;

pub use file::FileCatalogue;
