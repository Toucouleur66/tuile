// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Who may take whose place (Laurent, 2026-11-30): the one law every
//! eviction of a GPU copy asks, written once.
//!
//! A copy on the GPU has a **standing** — what holds it there at this step
//! — and what asks for its bytes is a **taker**. [`takes`] is the whole
//! law: every walk of the engine that evicts a GPU copy asks it, and none
//! carries conditions of its own.
//!
//! | taker ↓ · standing → | fixed | present | ahead | chain | reach | free |
//! |---|---|---|---|---|---|---|
//! | the present need's work | no | wanted less | yes | yes | yes | yes |
//! | work ahead of the view | no | no | weaker | weaker | coarser, of the list | yes |
//! | the envelope (E3) | no | no | yes | no | no | no |
//! | the proactive sweep | no | no | no | no | no | yes |
//! | back within the target | no | yes | yes | yes | yes | yes |
//!
//! The standings:
//!
//! - **fixed**: what the view is shown (drawn, in a swap, under a fade),
//!   the floor, a copy on its way. Nothing takes it.
//! - **present**: the present need wants it this step and is not shown it
//!   yet. Only more urgent work of the present need takes its place, or
//!   the way back within the target.
//! - **ahead**: wanted this step ahead of the view only — a preload — at
//!   its probability of use. It is there to give its place: to the present
//!   need, to the envelope when the present need has bytes pending
//!   (`regulator`, E3), and to work ahead likelier than it by more than the
//!   margin (the score's hysteresis, law 7).
//! - **chain**: a mesh of the fallback chain wanted ahead. As a preload,
//!   but the envelope does not count it as one: it is what the view falls
//!   back on.
//! - **reach**: the present need does not want it, and the camera can
//!   reach its tile before a load started now would land (`reach`): a
//!   turn, a pan or a tilt brings it back on screen sooner than the
//!   network would. A law of the scene (Laurent, 2026-11-30): no count of
//!   poses, no clock. No proactive release takes it. Of work ahead, only a
//!   coarser tile of the same reach does, likelier than it by more than
//!   the margin as between any two works ahead, and only the place of a
//!   copy a pose ahead lists — coverage before detail, and no exchange
//!   that the next step would undo; what no pose lists (the other heading,
//!   the past of a turn) nothing ahead takes.
//! - **free**: nothing wants it and the camera cannot reach it.
//!
//! A memory signal is not a taker of its own: the sweep then takes as the
//! way back within the target does.
//!
//! What the law does not say: the order the victims go in (the arena's
//! orders), and how many kept copies a walk passes over a step (`sweep`).

#![deny(clippy::float_arithmetic)]

use super::priority::Urgency;

/// What holds a GPU copy this step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Standing {
    /// Shown, of the floor, or on its way.
    Fixed,
    /// Wanted this step by the present need, at this urgency.
    Present(Urgency),
    /// Wanted this step ahead of the view only, at this probability of use
    /// (`value::CERTAIN` units); `chain`: a mesh of the fallback chain.
    Ahead {
        /// Its probability of use.
        prob: u32,
        /// A mesh of the fallback chain, not a preload.
        chain: bool,
    },
    /// Not wanted by the present need and within the camera's reach
    /// (`reach`), at this level; `listed`: a pose ahead wants it (the
    /// reachable floor's own), at this probability of use.
    Reach {
        /// Its level.
        level: u32,
        /// Its probability of use, wanted ahead of the view.
        listed: Option<u32>,
    },
    /// Nothing wants it, and the camera cannot reach it.
    Free,
}

/// What asks for a GPU copy's bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Taker {
    /// The present need's work of this urgency, being delivered.
    Present(Urgency),
    /// Work ahead of the view of this probability of use, being delivered.
    Ahead {
        /// Its probability of use.
        prob: u32,
        /// Its level, when its tile is within the camera's reach.
        within: Option<u32>,
    },
    /// The envelope tightening: room for what the present need has
    /// pending (E3).
    Envelope,
    /// The proactive sweep, under the target.
    Sweep,
    /// The way back within the target, I2's pass, a memory signal.
    Fit,
}

/// The law: whether `taker` may take the place of a copy of `standing`,
/// the margin between two works ahead being `margin_permille`.
pub(super) fn takes(taker: Taker, standing: Standing, margin_permille: u32) -> bool {
    // Likelier than what is held by more than the margin (law 7).
    let likelier = |prob: u32, held: u32| {
        u64::from(held) * (1_000 + u64::from(margin_permille)) < u64::from(prob) * 1_000
    };
    match (taker, standing) {
        (_, Standing::Fixed) => false,
        (Taker::Fit, _) => true,
        (Taker::Present(work), Standing::Present(held)) => held > work,
        (Taker::Present(_), _) => true,
        (Taker::Ahead { prob, .. }, Standing::Ahead { prob: held, .. }) => likelier(prob, held),
        (Taker::Ahead { .. }, Standing::Free) => true,
        // Within the reach, coverage before detail: the coarser takes
        // the finer's place, never the reverse — and, as between any two
        // works ahead, only the likelier by more than the margin.
        (Taker::Ahead { prob, within }, Standing::Reach { level, listed }) => {
            within.is_some_and(|l| l < level) && listed.is_some_and(|held| likelier(prob, held))
        }
        (Taker::Ahead { .. }, Standing::Present(_)) => false,
        (Taker::Envelope, Standing::Ahead { chain, .. }) => !chain,
        (Taker::Envelope, _) => false,
        (Taker::Sweep, Standing::Free) => true,
        (Taker::Sweep, _) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MARGIN: u32 = 250;
    const P: u32 = 16_000;

    fn standings() -> [Standing; 7] {
        [
            Standing::Fixed,
            Standing::Present(Urgency::Hole),
            Standing::Present(Urgency::Drape),
            Standing::Ahead {
                prob: P,
                chain: false,
            },
            Standing::Ahead {
                prob: P,
                chain: true,
            },
            Standing::Reach {
                level: 9,
                listed: None,
            },
            Standing::Free,
        ]
    }

    fn row(taker: Taker) -> [bool; 7] {
        standings().map(|s| takes(taker, s, MARGIN))
    }

    /// The whole table, one row a taker: fixed, a hole's, a drape's, a
    /// preload, a chain mesh, what is within reach, what is free.
    #[test]
    fn the_table_is_the_law() {
        // A blocker's work: less urgent than a hole, more than a drape.
        assert_eq!(
            row(Taker::Present(Urgency::Blocker)),
            [false, false, true, true, true, true, true]
        );
        // Work ahead, much likelier than what is held ahead.
        assert_eq!(
            row(Taker::Ahead {
                prob: 2 * P,
                within: None,
            }),
            [false, false, false, true, true, false, true]
        );
        assert_eq!(
            row(Taker::Envelope),
            [false, false, false, true, false, false, false]
        );
        assert_eq!(
            row(Taker::Sweep),
            [false, false, false, false, false, false, true]
        );
        assert_eq!(row(Taker::Fit), [false, true, true, true, true, true, true]);
    }

    /// Nothing takes what is fixed, whatever asks.
    #[test]
    fn nothing_takes_what_is_shown() {
        for taker in [
            Taker::Present(Urgency::Floor),
            Taker::Ahead {
                prob: u32::MAX,
                within: Some(0),
            },
            Taker::Envelope,
            Taker::Sweep,
            Taker::Fit,
        ] {
            assert!(!takes(taker, Standing::Fixed, 0), "{taker:?}");
        }
    }

    /// The present need displaces its own only by urgency: never its equal.
    #[test]
    fn the_present_need_takes_only_what_it_wants_less() {
        let held = Standing::Present(Urgency::Blocker);
        assert!(takes(Taker::Present(Urgency::Hole), held, MARGIN));
        assert!(!takes(Taker::Present(Urgency::Blocker), held, MARGIN));
        assert!(!takes(Taker::Present(Urgency::Drape), held, MARGIN));
    }

    /// Law 7: work ahead takes another's place only when likelier by more
    /// than the margin — at the margin exactly it does not.
    #[test]
    fn work_ahead_takes_a_weaker_ones_place_past_the_margin() {
        let held = |chain| Standing::Ahead { prob: 8_000, chain };
        for chain in [false, true] {
            let ahead = |prob| Taker::Ahead { prob, within: None };
            assert!(!takes(ahead(8_000), held(chain), MARGIN));
            assert!(!takes(ahead(10_000), held(chain), MARGIN));
            assert!(takes(ahead(10_001), held(chain), MARGIN));
        }
        let ahead = Taker::Ahead {
            prob: 8_001,
            within: None,
        };
        assert!(takes(ahead, held(false), 0));
    }

    /// What the camera can reach gives way to the view and to the target.
    /// Ahead of the view, only a coarser tile of the same reach takes a
    /// place, and only one a pose lists.
    #[test]
    fn within_the_reach_the_coarser_takes_a_listed_finer_ones_place() {
        let r = Standing::Reach {
            level: 9,
            listed: None,
        };
        let floor = Standing::Reach {
            level: 9,
            listed: Some(P),
        };
        let likely = |prob, within| Taker::Ahead { prob, within };
        let ahead = |within| likely(u32::MAX, within);
        for within in [None, Some(8), Some(9), Some(10)] {
            assert!(!takes(ahead(within), r, 0), "{within:?}");
        }
        // Among what is listed of the reach: the coarser takes its place,
        // not its equal, not the finer, and nothing from outside the reach.
        assert!(!takes(ahead(None), floor, 0));
        assert!(takes(ahead(Some(8)), floor, 0));
        assert!(!takes(ahead(Some(9)), floor, 0));
        assert!(!takes(ahead(Some(10)), floor, 0));
        // And only the likelier by more than the margin, as between any
        // two works ahead: an exchange of equals would be undone the next
        // step.
        assert!(!takes(likely(P, Some(8)), floor, 0));
        assert!(takes(likely(P + 1, Some(8)), floor, 0));
        assert!(!takes(likely(P + P / 20, Some(8)), floor, MARGIN));
        assert!(takes(likely(2 * P, Some(8)), floor, MARGIN));
        for held in [r, floor] {
            assert!(!takes(Taker::Envelope, held, 0));
            assert!(!takes(Taker::Sweep, held, 0));
            assert!(takes(Taker::Present(Urgency::Drape), held, 0));
            assert!(takes(Taker::Fit, held, 0));
        }
    }
}
