// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! What the camera can reach (Laurent, 2026-11-30): the scene's own answer
//! to "what may the view come back to?".
//!
//! A copy on the GPU that the present need does not want keeps its place
//! against everything ahead of the view for as long as the camera can
//! reach it — some pose within the envelope of its fastest gesture draws
//! its tile — and is free once it cannot (`claim`: the standing *reach*).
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
//! The host lists it in the need ([`NeedSet::reach`](crate::NeedSet::reach)),
//! by the traversal's own refinement rule: the budget knows no geometry. It
//! lists every source the view draws — the ground, a tileset — each no
//! finer than the view draws it.
//! Listed, it is an input of the step like the rest of the need — recorded
//! with it, and changed from one step to the next by the tiles that entered
//! it and those that left ([`NeedDelta`](crate::NeedDelta)).
