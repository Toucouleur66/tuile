// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The closed label sets of the published series: everything a series'
//! label may say.
//!
//! A set of names is an enum ([`crate::Labelled`]): its members, their
//! order and their labels are written once, and the arrays the signals
//! count by it are sized by it. A set of numbers — a level, a layer, an
//! eye, a gap — is the table of its numerals.
//!
//! The sets the budget itself counts by are declared where they belong and
//! label their series from there: `role` is [`crate::Role`], `source` of a
//! load [`crate::Source`], `reason` of a cancel [`crate::CancelReason`],
//! `kind` of a failure [`crate::Failure`], `kind` of a load
//! [`crate::LoadKind`].

use crate::labelled::labelled;
use crate::stats::EvictReason;
use crate::types::Class;

/// A class's label.
pub fn class(c: Class) -> &'static str {
    match c {
        Class::TerrainMesh => "terrain_mesh",
        Class::Tiles3dMesh => "tiles3d_mesh",
        Class::Drape => "drape",
        Class::Overlay => "overlay",
        Class::Sea => "sea",
    }
}

labelled! {
    /// `state` of the GPU bytes a class holds (`bytes`, `bytes_by_level`).
    pub enum CopyState {
        /// Uploaded and acknowledged: drawable.
        Drawable => "drawable",
        /// Handed to the consumer, not acknowledged yet.
        InTransit => "in_transit",
    }
}

labelled! {
    /// `reason` of `evictions_total`: why a GPU copy was let go. The step's
    /// own reasons ([`EvictReason`]), and the host's.
    pub enum Evicted {
        /// The sweep to the low watermark.
        Sweep => "sweep",
        /// The sweep, under a memory signal.
        Pressure => "pressure",
        /// Room made for a delivery.
        Admission => "admission",
        /// Dropped by the host between two frames of a film.
        ReleaseBeyond => "release_beyond",
        /// Gone with the resource it is derived from (a drape's sea).
        Dependent => "dependent",
    }
}

impl From<EvictReason> for Evicted {
    fn from(reason: EvictReason) -> Self {
        match reason {
            EvictReason::Sweep => Evicted::Sweep,
            EvictReason::Pressure => Evicted::Pressure,
            EvictReason::Admission => Evicted::Admission,
            EvictReason::Dependent => Evicted::Dependent,
        }
    }
}

labelled! {
    /// `kind` of `flaps_total`: what changed level twice within the flap
    /// window while the views stood still.
    pub enum Flap {
        /// A tile's mesh.
        Terrain => "terrain",
        /// A tile's drape.
        Imagery => "imagery",
    }
}

labelled! {
    /// `kind` of the quality deficit's series: what is drawn under or over
    /// the level the step needs.
    pub enum DeficitKind {
        /// A tile's mesh.
        Mesh => "mesh",
        /// A tile's imagery.
        Imagery => "imagery",
    }
}

labelled! {
    /// `source` of `spec_info`: where the specification in force comes
    /// from.
    pub enum SpecSource {
        /// Chosen from the context the host declares.
        Context => "context",
        /// Set by the host over that choice.
        Override => "override",
    }
}

labelled! {
    /// `lane` of a frame's deferred uploads: what the frame ran out of.
    pub enum UploadLane {
        /// The frame's bytes.
        Bytes => "bytes",
        /// The frame's encode blocks.
        Encode => "encode",
    }
}

labelled! {
    /// `kind` of `swaps_total`: what a swap replaced on screen.
    pub enum SwapKind {
        /// Finer tiles in place of a coarser one.
        Refine => "refine",
        /// A coarser tile in place of finer ones.
        Coarsen => "coarsen",
        /// A mesh and a drape of the same tile, uploaded in the same frame.
        MeshDrape => "mesh_drape",
        /// A drawn tile's set of layers changed.
        Layer => "layer",
    }
}

labelled! {
    /// `tier` of `copies_by_level`: where a copy is held.
    pub enum CopyTier {
        /// On the GPU.
        Gpu => "gpu",
        /// Decoded in memory.
        Decoded => "decoded",
    }
}

labelled! {
    /// `state` of `tiles_by_level`, `loads_by_level` and `drapes_by_layer`.
    pub enum LevelState {
        /// Drawn.
        Drawn => "drawn",
        /// Selected: wanted on screen.
        Selected => "selected",
        /// Drawn under the level it needs.
        UnderNeed => "under_need",
        /// Its load in flight.
        InFlight => "in_flight",
        /// Its load ranked, not started.
        Queued => "queued",
        /// Held on the GPU.
        Gpu => "gpu",
    }
}

labelled! {
    /// `kind` of `layer_loads_total`: how a layer's drapes came.
    pub enum LayerLoad {
        /// A load started from a local store.
        Store => "store",
        /// A load started from the network.
        Network => "network",
        /// A decoded copy kept from before, delivered with no load.
        Ram => "ram",
        /// A load completed.
        Completion => "completion",
        /// A load failed.
        Failure => "failure",
    }
}

labelled! {
    /// `kind` of `level_events_total`: what happened to a level's loads and
    /// copies.
    pub enum LevelEvent {
        /// A load started.
        Start => "start",
        /// A load completed.
        Completion => "completion",
        /// A load cancelled unneeded.
        Wasted => "wasted",
        /// A decoded copy released.
        Release => "release",
    }
}

/// `eye`.
pub const EYE: [&str; 4] = ["0", "1", "2", "3"];
/// `name` of a `param`: the score's parameters
/// (`crate::score::ScoreParams::pairs`).
pub const PARAM: [&str; 7] = [
    "horizon_ms",
    "reach_gap_levels",
    "margin_permille",
    "floor_level",
    "preload_slots_permille",
    "headroom_permille",
    "floor_value_permille",
];
/// `reason` of `released_by_level_due`.
pub const RELEASE: [&str; 3] = crate::score::RELEASE_REASONS;
/// `due`: a deadline band of the poses' uses.
pub const DUE: [&str; crate::score::DUE_BANDS] = crate::score::DUE_BAND_LABELS;
/// `side` of the score.
pub const SIDE: [&str; 4] = ["preload", "evict", "held", "decoded"];
/// `term` of the score.
pub const TERM: [&str; 5] = crate::score::TERM_LABELS;
/// `le` of the loads' histograms (`crate::timings`).
pub const LE: [&str; super::LATENCY_BUCKETS] = crate::timings::LE;
/// `kind` of `waits_total`, `wait_p50_ms`, `wait_p95_ms`.
pub const WAIT_KIND: [&str; 3] = crate::waits::WAIT_KINDS;
/// `reason` of `blocked_tiles` and `blocked_oldest_seconds`.
pub const BLOCKED: [&str; crate::blocked::BLOCKED] = crate::blocked::BLOCKED_LABELS;
/// `reason` of `reloads_total`.
pub const RELOAD: [&str; 4] = ["headroom", "below_floor_value", "make_room", "recycled"];
/// `q` of `score_quantile`.
pub const QUANTILE: [&str; 3] = ["0.1", "0.5", "0.9"];
/// `tier` of `restore_cost_seconds`.
pub const RESTORE_TIER: [&str; 4] = crate::score::RESTORE_TIERS;
/// An imagery layer's index (`stats::layer_index`): never its name.
pub const LAYER: [&str; super::LAYERS] = ["0", "1", "2", "3"];
/// `level`, 0 to 24: a level of the budget's per-level series
/// (`stats::level_index`; deeper levels count in the last).
pub const LEVEL: [&str; super::LEVELS] = [
    "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15", "16",
    "17", "18", "19", "20", "21", "22", "23", "24",
];
/// `gap`, −8 to 8.
pub const GAP: [&str; 17] = [
    "-8", "-7", "-6", "-5", "-4", "-3", "-2", "-1", "0", "1", "2", "3", "4", "5", "6", "7", "8",
];
/// `invariant`.
pub const INVARIANT: [&str; 22] = [
    "I1", "I2", "I3", "I4", "I5", "I6", "I7", "I8", "I9", "I10", "I11", "I12", "I13", "I14", "I15",
    "I16", "I17", "I18", "IS1", "IS2", "IS3", "IS4",
];
