// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

#![doc = include_str!("../README.md")]

pub mod date;
pub mod document;
pub mod entry;
pub mod feed;
pub mod footprints;
pub mod pick;
mod raw;
pub mod time;

pub use date::{Asked, Basis, Choice, DateDimension, Vintage};
pub use document::{Catalogue, Changes, Loaded, Refusal, Revision};
pub use entry::{Depicts, Kind, Level, Reader, Source};
pub use footprints::{Footprint, Footprints};
pub use pick::{Pick, PickRule};
