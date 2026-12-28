// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

#![doc = include_str!("../README.md")]

// The render itself, shared with every host that makes a film: here under
// the paths it always had.
pub use tuile_film_render::{ahead, card, credits, observe, render, seams, source, tileset};

pub mod av1;
pub mod composite;
pub mod compress;
pub mod decode;
pub mod discs;
pub mod encode;
pub mod engine;
pub mod extract;
pub mod live;
pub mod meter;
#[cfg(all(target_os = "linux", feature = "nvenc"))]
pub mod nvenc;
pub mod produce_command;
pub mod progress;
pub mod reference;
pub mod scene;
pub mod serve;
pub mod setup;
pub mod sink;
pub mod timelapse;
#[cfg(all(target_os = "macos", feature = "videotoolbox"))]
pub mod videotoolbox;

pub use ahead::ReadAhead;
pub use card::{Card, CardLimits};
pub use discs::DiscEnergy;
pub use meter::LightMeter;
#[cfg(all(target_os = "linux", feature = "nvenc"))]
pub use nvenc::{NvencCodec, NvencFilm};
pub use observe::{Ahead, FrameOut, ImageryIn, Observer, Origin, SkyOut, TileIn, Timings};
pub use reference::{Reference, SetAgainst};
pub use render::{render, AbsentTiles, Order, RenewedTile, Tone};
pub use seams::SeamLog;
pub use sink::{Av1Film, Nothing, Pictures, Sink};
pub use source::{Counting, Film, Reads, Sources};
#[cfg(all(target_os = "macos", feature = "videotoolbox"))]
pub use videotoolbox::{VtCodec, VtFilm};
#[cfg(all(target_os = "macos", feature = "videotoolbox"))]
pub mod spatial;
#[cfg(all(target_os = "macos", feature = "videotoolbox"))]
pub use spatial::SpatialFilm;

/// What goes wrong here is told to a person, not matched on.
pub use tuile_film_render::Error;
