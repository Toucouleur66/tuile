// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! What a bake says of itself while it works, to whoever keeps the clock.
//!
//! The core of a bake reads no time and keeps no record: it says what it is
//! at, and the shell stamps it — the process's progress and its waits on a
//! machine ([`crate::progress`]), a page's progress bar in a browser.
//! Nothing here can change what is baked: nothing answers.

use std::any::Any;

/// What the pump of a frame reports after each message.
#[derive(Clone, Copy, Debug, Default)]
pub struct PumpStats {
    pub visited: u64,
    pub max_visits: u64,
    pub selected: u64,
    pub requested: u64,
    pub resident: u64,
    pub finishing: u64,
}

/// A frame resolved: its tiles, those whose drape an earlier frame had
/// baked, and what the session holds finished.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Resolved {
    pub tiles: usize,
    pub reused: usize,
    pub resident: usize,
}

/// What the driver of a bake is at, beside converging its frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum At {
    /// Nothing of its own.
    Idle,
    /// Waiting for a frame to be written, before handing over another.
    WriteSlot,
    /// Waiting for the last frames to be written.
    WriterJoin,
    /// A frame is being written into the pack.
    Writing,
    /// It is written: the pack waits for the next one.
    Written,
}

impl At {
    /// The name a wait there is known by.
    pub(crate) fn site(self) -> &'static str {
        match self {
            At::Idle => "bake.idle",
            At::WriteSlot => "bake.write-slot",
            At::WriterJoin => "bake.writer-join",
            At::Writing => "bake.writing",
            At::Written => "bake.written",
        }
    }
}

/// Whoever is told what a bake is at.
pub(crate) trait Watch: Send + Sync {
    /// So many tiles are being finished.
    fn finishing(&self, tiles: u64);
    /// A message of the server was taken in.
    fn pump(&self, stats: PumpStats);
    /// The bake waits, at `site`, on `detail`: until what is returned is
    /// dropped.
    fn waits(&self, site: &'static str, detail: String) -> Box<dyn Any>;
    /// A frame is resolved.
    fn resolved(&self, frame: Resolved);
    /// The driver is at something else.
    fn at(&self, at: At);
}

/// Nobody: a bake that says nothing of itself.
pub(crate) struct Silent;

impl Watch for Silent {
    fn finishing(&self, _: u64) {}
    fn pump(&self, _: PumpStats) {}
    fn waits(&self, _: &'static str, _: String) -> Box<dyn Any> {
        Box::new(())
    }
    fn resolved(&self, _: Resolved) {}
    fn at(&self, _: At) {}
}
