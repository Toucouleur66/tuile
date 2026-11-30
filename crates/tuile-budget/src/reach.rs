// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! What the camera can reach (Laurent, 2026-11-30): the scene's own answer
//! to "what may the view come back to?".
//!
//! A copy on the GPU that the present need does not want keeps its place
//! against everything ahead of the view for as long as the camera can
//! reach it — some pose within the envelope of its fastest gesture draws
//! its tile — and is free once it cannot (`claim`: the standing *recent*).
//! The envelope is the reachable floor's
//! (`docs/explorations/budget-preload-by-expected-value.md` §2.2 b): the
//! eye carried as far as the fastest gesture takes it before a load started
//! at its start lands, any heading, any pitch. A turn back, a device's
//! other orientation, a pan undone are within it; the ground the camera
//! has left behind is not.
//!
//! Nothing in it counts steps, poses or seconds: a camera that stays keeps
//! what it can reach for as long as it stays, and one that leaves lets go
//! of what it leaves as it leaves it.
//!
//! The host answers, by the traversal's own refinement rule: the budget
//! knows no geometry. It is asked only about a copy whose place something
//! is about to take.

use super::TileId;

/// The camera's reach this step, asked by the budget of the host.
///
/// Must be deterministic for the budget's decisions to be: a function of
/// the step's views and of the tree.
pub trait Reach {
    /// Whether some pose within the camera's reach draws `tile` at its own
    /// level.
    fn reaches(&self, tile: TileId) -> bool;
}

/// No reach known: nothing is kept for the camera's return.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoReach;

impl Reach for NoReach {
    fn reaches(&self, _: TileId) -> bool {
        false
    }
}
