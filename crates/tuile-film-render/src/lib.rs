// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A film's render: its frames drawn from its packs and the tile store, one
//! after the other, each handed to a [`Sink`], instruments told of
//! everything ([`Observer`]).
//!
//! One renderer for every host that makes a film. `tuile-film-native`
//! gives it a machine's encoders, caches and command lines, and re-exports
//! it under its own paths; a page opens its own device ([`render_on`],
//! [`Device::Given`]) and its own caches ([`Sources::over`]), and builds it
//! for wasm32.

pub mod ahead;
pub mod card;
pub mod credits;
pub mod observe;
pub mod render;
pub mod seams;
pub mod sink;
pub mod source;
pub mod tileset;

pub use ahead::ReadAhead;
pub use card::{Card, CardLimits};
pub use observe::{Ahead, FrameOut, ImageryIn, Observer, Origin, SkyOut, TileIn, Timings};
pub use render::{
    adapter_from_env, render, render_on, AbsentTiles, Device, Gpu, Order, RenewedTile, Tone,
};
pub use seams::SeamLog;
pub use sink::{Nothing, Sink};
pub use source::{Counting, Film, Reads, Sources};

/// What goes wrong here is told to a person, not matched on.
pub type Error = Box<dyn std::error::Error + Send + Sync>;
