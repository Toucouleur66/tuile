// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! What decides a bake's frames, resolved from what a caller asked for.
//!
//! The rules are here, once. What a machine changes of them ([`Tuning`]) is
//! handed in: this reads no environment, so two shells that state the same
//! tuning bake the same frames, and a page that states none bakes what a
//! machine with nothing set does.

use tuile_core::budget::{BudgetConfig, Micros};
use tuile_core::traversal::Config;

/// What a machine changes of a bake: nothing, by default.
///
/// All but the load timeout change what a pack holds: a job that is to be
/// baked in two places states them.
#[derive(Debug, Clone, PartialEq)]
pub struct Tuning {
    /// Drop what is off screen. Kept off, a diagnosis only: it answers
    /// whether ground that is missing was culled.
    pub cull: bool,
    /// Drop the far side of the planet. Each of the two things that can
    /// remove ground without being asked can be switched off on its own.
    pub horizon_culling: bool,
    /// The screen-space error in place of the one asked for.
    pub maximum_screen_space_error: Option<f64>,
    /// How far from the camera the frame is as fine as its nearest tile, in
    /// multiples of that tile's distance: LOD boundaries are walls across a
    /// rendered image. None is plain concentric detail.
    pub uniform_radius: Option<f64>,
    /// The coarse pyramid under the globe in place of the budget's: through
    /// this level, or none at all.
    pub pinned_level: Option<Option<u32>>,
    /// How many levels a drape may climb above its terrain tile.
    pub imagery_over_terrain: Option<u32>,
    /// How long one load may take before the session ends on it.
    pub load_timeout: Option<Micros>,
}

impl Default for Tuning {
    fn default() -> Self {
        Self {
            cull: true,
            horizon_culling: true,
            maximum_screen_space_error: None,
            uniform_radius: Some(8.0),
            pinned_level: None,
            imagery_over_terrain: None,
            load_timeout: None,
        }
    }
}

impl Tuning {
    /// The traversal a bulk frame runs, `asked` for: see
    /// [`crate::exact_traversal`].
    pub fn traversal(&self, mut asked: Config) -> Config {
        asked.forbid_holes = true;
        asked.cull = self.cull;
        asked.horizon_culling = self.horizon_culling;
        if let Some(sse) = self.maximum_screen_space_error {
            asked.maximum_screen_space_error = sse;
        }
        asked.uniform_detail = self.uniform_radius.is_some();
        if let Some(radius) = self.uniform_radius {
            asked.uniform_detail_radius = radius;
        }
        asked
    }

    /// The budget a bulk frame runs on, `asked` for: see
    /// [`crate::exact_budget`].
    pub fn budget(&self, mut asked: BudgetConfig) -> BudgetConfig {
        if let Some(level) = self.pinned_level {
            asked.pinned_level = level;
        }
        if let Some(cap) = self.imagery_over_terrain {
            asked.imagery_over_terrain_cap = cap;
        }
        if let Some(timeout) = self.load_timeout {
            asked.load_timeout = timeout;
        }
        asked
    }
}
