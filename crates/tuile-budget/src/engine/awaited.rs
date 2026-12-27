// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! What the view waits for, said for whoever looks at it: whether something
//! it needs is on its way, and whether something it needs has failed. Read
//! by no decision.
//!
//! The work is the touched resources only, never a walk of what is at rest:
//! what failed or was late (`troubled`, kept as the events arrive), and,
//! until one of them is found needed, what the view waits on in flight
//! (`Downstream::flying`, kept by the downstream's own changes) and what
//! the step started or handed over. A step with nothing in flight, nothing
//! started, handed over or troubled looks at nothing.

use crate::decisions::Decisions;
use crate::downstream::Wants;
use crate::need::Membership;
use crate::need_state::TileNeed;
use crate::priority::{PriorityKey, Urgency};
use crate::sorted::SortedMap;
use crate::tier::Tier;
use crate::types::{Class, Micros, ResourceId, TileId};
use crate::Budget;

use super::{Eff, Job, Want};

/// The tiles under ground in view not drawn as themselves, and all above
/// them (`Budget::under_bare_ground`), kept across steps for their room.
/// Read for membership only, so its order decides nothing.
pub(super) type Bare = hashbrown::HashSet<TileId, foldhash::fast::FixedState>;

impl Budget {
    /// Sets `d.view_loading` and `d.view_failing`, once the step's starts
    /// and deliveries are in `d`. `jobs` is the work it ranked.
    ///
    /// Looks at what is in flight for the view, at what this step started or
    /// handed over, at what failed, and while an origin is down or a class
    /// has no slot left at what waits for it: nothing at rest.
    pub(super) fn say_awaited(
        &mut self,
        now: Micros,
        eff: &Eff,
        jobs: &[(PriorityKey, Job, Want)],
        wants: Wants<'_>,
        tiles: &SortedMap<TileId, TileNeed>,
        d: &mut Decisions,
    ) {
        let arena = &self.arena;
        self.troubled
            .retain(|r| arena.find(*r).is_some_and(|s| arena.cold(s).failures > 0));
        let troubled = std::mem::take(&mut self.troubled);
        let mut bare = std::mem::take(&mut self.scratch.awaited_bare);
        let mut bare_read = false;
        let (mut loading, mut failing) = (false, false);
        {
            // Worked out once a step at most, for the first floor resource
            // that comes up.
            let mut is_needed = |r: ResourceId, urgency: Urgency| match urgency {
                Urgency::Floor => {
                    if !bare_read {
                        self.under_bare_ground(tiles, &mut bare);
                        bare_read = true;
                    }
                    bare.contains(&r.tile())
                }
                _ => urgency <= Urgency::Drape,
            };
            // What failed has failed since its last landing and is in
            // `troubled`; so is what was only late.
            for &r in &troubled {
                if loading && failing {
                    break;
                }
                self.walk(1);
                if let Some((has_failed, urgency)) = self.awaited_as(r, wants, now) {
                    let tells = if has_failed { !failing } else { !loading };
                    if tells && is_needed(r, urgency) {
                        failing |= has_failed;
                        loading |= !has_failed;
                    }
                }
            }
            // Then what is on its way, until one needed is found.
            let started = d.start.iter().map(|s| s.resource);
            let handed = d.deliver.iter().map(|(r, _)| *r);
            for r in self.down.flying().chain(started).chain(handed) {
                if loading {
                    break;
                }
                self.walk(1);
                if let Some((false, urgency)) = self.awaited_as(r, wants, now) {
                    loading |= is_needed(r, urgency);
                }
            }
            // Due, and no slot for it: those that have them may be loads the
            // view does not wait for, which end. One refused for want of room
            // is not told apart while they last, and says nothing once they
            // have ended.
            let is_full = |class: Class| self.in_flight[class] >= eff.quota[class];
            let no_reads = self.local_reads >= eff.local;
            let any_full = no_reads || Class::ALL.into_iter().any(is_full);
            for (key, job, w) in jobs.iter().filter(|_| any_full) {
                if loading {
                    break;
                }
                self.walk(1);
                let r = key.resource;
                let class = self.class_of(r, w.class);
                let is_held = match key.tier {
                    Tier::Stored => no_reads,
                    // A derivation waits for a slot and for no origin.
                    Tier::Derived => is_full(class),
                    _ => is_full(class) && !self.origin_holds_back(r, class, now),
                };
                let has_failed = || arena.find(r).is_some_and(|s| arena.cold(s).has_failed());
                loading = *job == Job::Load && is_held && !has_failed() && is_needed(r, w.urgency);
            }
            // Not tried itself yet, for its origin's sake: an origin is down
            // only after loads of it failed (an answer "under way" is an
            // answer, `origin`), so what it holds up is failing.
            if !failing && self.origins.any_down() {
                for (key, job, w) in jobs {
                    self.walk(1);
                    let (r, class) = (key.resource, self.class_of(key.resource, w.class));
                    let is_new = arena
                        .find(r)
                        .is_none_or(|s| !arena.loading(s) && arena.cold(s).failures == 0);
                    if *job == Job::Load
                        && is_new
                        && self.origin_holds_back(r, class, now)
                        && is_needed(r, w.urgency)
                    {
                        failing = true;
                        break;
                    }
                }
            }
        }
        self.troubled = troubled;
        self.scratch.awaited_bare = bare;
        (d.view_loading, d.view_failing) = (loading, failing);
    }

    /// Whether `r`, wanted, is waited for: in flight, in transit, failed, or
    /// late and due to be tried again (not one that waits for room). If so,
    /// whether it has failed, and its urgency.
    fn awaited_as(&self, r: ResourceId, wants: Wants<'_>, now: Micros) -> Option<(bool, Urgency)> {
        let a = &self.arena;
        let (w, s) = (wants.get(&r)?, a.find(r)?);
        let has_failed = a.cold(s).has_failed();
        let is_late = || {
            !a.has_cpu(s)
                && a.cold(s).failures > 0
                && (a.backing_off(s, now) || self.origin_holds_back(r, a.class(s), now))
        };
        let is_awaited = has_failed || a.loading(s) || a.has_transit(s) || is_late();
        is_awaited.then_some((has_failed, w.urgency))
    }

    /// Fills `under` with the tiles in view that are not drawn as themselves
    /// in what they need, and all above them: where the floor is what is
    /// seen, or what is waited for.
    fn under_bare_ground(&self, tiles: &SortedMap<TileId, TileNeed>, under: &mut Bare) {
        under.clear();
        self.walk(tiles.len());
        for (t, tn) in tiles.iter() {
            let is_seen = matches!(tn.membership, Membership::Drawn | Membership::Blocker);
            if !is_seen || self.tile_exact(*t, tn) {
                continue;
            }
            let mut up = Some(*t);
            while let Some(tile) = up.filter(|tile| under.insert(*tile)) {
                self.walk(1);
                up = self.tiles.get(&tile).and_then(|i| i.parent());
            }
        }
    }
}
