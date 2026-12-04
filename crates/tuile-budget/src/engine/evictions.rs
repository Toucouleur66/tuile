// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Evictions: the way back within the targets, the proactive sweep, and
//! the pooled classes.

use crate::claim::{self, Standing, Taker};
use crate::decisions::Decisions;
use crate::downstream::Wants;
use crate::score::Reason;
use crate::state::{Ahead, Held, Scope, Slot};
use crate::stats::{BudgetStats, EvictReason};
use crate::sweep::Verdict;
use crate::types::{Bytes, Class, Micros, PerClass, Pressure};
use crate::{Budget, Ledger};

use super::{Eff, Grouped, PoolEff, Room, Walk};

impl Budget {
    /// E3: the preloads leave the envelope — the GPU copies held ahead of
    /// the view, of the classes `class` takes, the least likely used first
    /// (`Arena::next_ahead`) — for as long as `over` says so: `None` when
    /// nothing is over any more, else whether a copy of that class and
    /// those bytes goes. A class whose copy stays is left: the walk looks
    /// at what it evicts and at one copy a class, not at what is held.
    fn release_ahead(
        &mut self,
        now: Micros,
        class: impl Fn(Class) -> bool,
        wants: Wants<'_>,
        d: &mut Decisions,
        st: &mut BudgetStats,
        mut over: impl FnMut(&Budget, (Class, Bytes)) -> Option<bool>,
    ) {
        let mut open = PerClass::from_fn(&class);
        let mut after = None;
        while let Some(k) = self
            .arena
            .next_ahead(Ahead::Preload, after.as_ref(), |c| open[c])
        {
            after = Some(k);
            st.work = st.work.saturating_add(1);
            let r = k.2;
            let a = &self.arena;
            let Some((s, g)) = a.find(r).and_then(|s| Some((s, a.gpu(s)?))) else {
                continue;
            };
            let c = a.class(s);
            let Some(goes) = over(self, (c, g.bytes)) else {
                break;
            };
            // Still a preload's, by the law (`claim`).
            if !self.takes(Taker::Envelope, s, wants) {
                continue;
            }
            if goes {
                self.evict_as(now, s, c, Some(Reason::Envelope), d, st);
            } else {
                open[c] = false;
            }
        }
    }

    pub(super) fn evict(
        &mut self,
        now: Micros,
        eff: &Eff,
        wants: Wants<'_>,
        d: &mut Decisions,
        st: &mut BudgetStats,
    ) {
        debug_assert_eq!(
            self.room_drift(),
            None,
            "the room counts the bytes of its residents still evictable"
        );
        debug_assert!(
            self.arena.room_consistent(),
            "the room drifted from the slots"
        );
        debug_assert!(self.firm_marked(), "the firm marks drifted from the fades");
        debug_assert_eq!(
            self.room_by_sort(wants),
            self.room_kept(),
            "the room the arena keeps is the one a sort of the grouped finds"
        );
        if let Some(p) = eff.pool {
            self.evict_pooled(now, p, wants, d, st);
        }
        for class in Class::ALL {
            if !eff.pool.is_some_and(|p| p.members[class]) {
                self.evict_class(now, eff, class, wants, d, st);
            }
        }
        // Only a step under pressure built one: nothing kept across steps.
        self.scratch.room = None;
        self.release_below_floor_value(now, d, st);
        // The decoded tier: over its target, down to it — a copy demoted
        // from the GPU is what a turn back finds without the network, so it
        // is not released below the target for room's sake alone.
        if self.ledger.decoded > eff.decoded {
            self.release_decoded(eff.decoded, d, st);
        }
    }

    /// A class outside the pool, back to its target less what the present
    /// need has pending now — its room made ahead, the preloads leaving it
    /// first; not less the reserve, which bounds what enters (a preload is
    /// not evicted for bytes already delivered) (E3). What the
    /// compressions in flight give back counts as given back (CB9, law 4):
    /// the sweep evicts what they cannot free.
    fn evict_class(
        &mut self,
        now: Micros,
        eff: &Eff,
        class: Class,
        wants: Wants<'_>,
        d: &mut Decisions,
        st: &mut BudgetStats,
    ) {
        let used = self.settled().gpu[class];
        let high = eff.target[class];
        let low = high.minus(self.ahead[class]);
        if used <= low {
            return;
        }
        let mut room = self.sweep_class(now, class, low, wants, d, st);
        if room.is_none() {
            self.release_ahead(
                now,
                |c| c == class,
                wants,
                d,
                st,
                |b, _| (b.settled().gpu[class] > low).then_some(true),
            );
        }
        // Still over the target: back within it, the law's keepers
        // included (`Reason::Fit`).
        if self.ledger.gpu[class] > high {
            let all = match room.take() {
                Some(room) => room,
                None => self.take_room(wants),
            };
            let mut walk = Walk::default();
            while let Some((_, s)) = walk.next(
                &self.arena,
                Grouped::Room,
                |c| c == class,
                &Held::GPU,
                Scope::Every,
                &mut st.work,
            ) {
                if self.ledger.gpu[class] <= high {
                    break;
                }
                st.work = st.work.saturating_add(1);
                if !self.arena.has_gpu(s) || !self.takes(Taker::Fit, s, wants) {
                    continue;
                }
                self.evict_as(now, s, class, Some(Reason::Fit), d, st);
            }
            room = Some(all);
        }
        if room.is_some() {
            self.scratch.room = room;
        }
    }

    /// The sweep of `class` down to `low`, in the eviction order: a
    /// preload leaves the envelope (E3); the rest goes as the law lets the
    /// sweep take it (`claim`). The copies needed at the step's time or
    /// the step before are the sweep's a step or two later: the walk is
    /// the filed copies', and the step's room — those the arena keeps in
    /// order — is walked only under a memory signal (`walks_grouped`).
    /// Returns that room, when it was built.
    fn sweep_class(
        &mut self,
        now: Micros,
        class: Class,
        low: Bytes,
        wants: Wants<'_>,
        d: &mut Decisions,
        st: &mut BudgetStats,
    ) -> Option<Room> {
        let mut law = self.sweep_law();
        let room = match law.walks_grouped() {
            true => Some(self.take_room(wants)),
            false => None,
        };
        let grouped = if room.is_some() {
            Grouped::Room
        } else {
            Grouped::None
        };
        let scope = law.scope();
        let mut walk = Walk::default();
        while let Some((_, s)) = walk.next(
            &self.arena,
            grouped,
            |c| c == class,
            &Held::GPU,
            scope,
            &mut st.work,
        ) {
            if self.settled().gpu[class] <= low {
                break;
            }
            st.work = st.work.saturating_add(1);
            // The order holds no copy that is fixed, and none gone from
            // the GPU: not the law's to pass over.
            let standing = self.standing(s, wants);
            if standing == Standing::Fixed || !self.arena.has_gpu(s) {
                continue;
            }
            let margin = self.spec.params.margin_permille;
            let preload = claim::takes(Taker::Envelope, standing, margin);
            if !preload {
                match law.pass(claim::takes(law.taker(), standing, margin)) {
                    Verdict::Release => {}
                    Verdict::Keep => continue,
                    Verdict::Stop => break,
                }
            }
            let why = preload.then_some(Reason::Envelope);
            self.evict_as(now, s, class, why, d, st);
        }
        room
    }

    /// Whether `s`, no longer wanted, is of a level more than one finer than
    /// what the view needs now: nothing selects it soon, it goes once out
    /// of the need for the thrash window, whatever it was.
    pub(super) fn far_finer(&self, s: Slot) -> bool {
        self.need_level
            .is_some_and(|n| self.arena.level(s) > n.saturating_add(1))
    }

    /// D-A3: one sweep over the pool's members, in the one eviction order,
    /// down to the pool's target less what its members' present need has
    /// pending, no member below its
    /// floor except to keep I2, none left above its ceiling.
    fn evict_pooled(
        &mut self,
        now: Micros,
        p: PoolEff,
        wants: Wants<'_>,
        d: &mut Decisions,
        st: &mut BudgetStats,
    ) {
        let used = |l: &Ledger| {
            Class::ALL
                .iter()
                .filter(|c| p.members[**c])
                .fold(Bytes::ZERO, |a, c| a.plus(l.gpu[*c]))
        };
        let floor = |c: Class| p.floor(c, p.target);
        // A member over its own ceiling (its own target) is trimmed to its
        // line, as a class outside the pool is (E3).
        let ceiling_high = |c: Class| p.ceil_target[c];
        let ahead = self.ahead;
        let ceiling_low = |c: Class| p.ceil_target[c].minus(ahead[c]);
        // What the compressions in flight give back counts as given back
        // (CB9, law 4).
        let high = p.target;
        let low = p.target.minus(
            Class::ALL
                .iter()
                .filter(|c| p.members[**c])
                .fold(Bytes::ZERO, |a, c| a.plus(ahead[*c])),
        );
        let pool_over = used(&self.settled()) > low;
        if !pool_over
            && Class::ALL
                .iter()
                .all(|c| !(p.members[*c] && self.settled().gpu[*c] > ceiling_low(*c)))
        {
            return;
        }
        // I2 (Laurent, 2026-10-21): what is not protected fits in the
        // member's target. The sweep evicts only unprotected residents, so
        // the protected bytes do not move while it runs; the target does, as
        // the other members shrink.
        let protected = self.protected_bytes();
        let short = |l: &Ledger, c: Class| {
            p.members[c] && l.gpu[c].minus(protected[c]) > p.target(c, &l.gpu)
        };
        let member = |c: Class| p.members[c];
        // A candidate: a member's GPU resident that is not fixed (`claim`).
        let candidate = |b: &Budget, s: Slot| b.arena.has_gpu(s) && b.takes(Taker::Fit, s, wants);
        // Two passes in the one order. The first is proactive: down to the
        // low watermarks, under the law (`sweep`) — not what the view wants
        // now or the camera can reach. The second brings what is still
        // over its high watermark (the target) back within it, the law's
        // keepers included: they fit the target (`Reason::Fit`), as I2's
        // pass below.
        let mut law = self.sweep_law();
        // The copies needed at the step's time or the step before are the
        // sweep's a step or two later: its walk is the filed copies', and
        // the step's room — those the arena keeps in order — is walked
        // only by the walks that take from them: the law's under a memory
        // signal (`walks_grouped`), the way back within the target, I2's.
        let mut room = match law.walks_grouped() {
            true => Some(self.take_room(wants)),
            false => None,
        };
        for lawful in [true, false] {
            let line = |c: Class| {
                if lawful {
                    ceiling_low(c)
                } else {
                    ceiling_high(c)
                }
            };
            let mut over: PerClass<bool> =
                PerClass::from_fn(|c| p.members[c] && self.settled().gpu[c] > line(c));
            let pool_over = used(&self.settled()) > if lawful { low } else { high };
            if !pool_over && Class::ALL.iter().all(|c| !over[*c]) {
                break;
            }
            let pool_bound = if lawful { low } else { high };
            let ceiling = |c: Class| {
                if lawful {
                    ceiling_low(c)
                } else {
                    ceiling_high(c)
                }
            };
            if !lawful && room.is_none() {
                room = Some(self.take_room(wants));
            }
            let grouped = if room.is_some() {
                Grouped::Room
            } else {
                Grouped::None
            };
            // The way back within the target takes the law's keepers too.
            let scope = if lawful { law.scope() } else { Scope::Every };
            let mut walk = Walk::default();
            while let Some((_, s)) = walk.next(
                &self.arena,
                grouped,
                member,
                &Held::GPU,
                scope,
                &mut st.work,
            ) {
                st.work = st.work.saturating_add(1);
                if !candidate(self, s) {
                    continue;
                }
                // A preload leaves the envelope (E3); the rest goes as
                // the law lets the sweep take it (`claim`).
                let standing = self.standing(s, wants);
                let margin = self.spec.params.margin_permille;
                let preload = claim::takes(Taker::Envelope, standing, margin);
                if lawful && !preload {
                    match law.pass(claim::takes(law.taker(), standing, margin)) {
                        Verdict::Release => {}
                        Verdict::Keep => continue,
                        Verdict::Stop => break,
                    }
                }
                let (class, bytes) = (
                    self.arena.class(s),
                    self.arena.gpu(s).map_or(Bytes::ZERO, |g| g.bytes),
                );
                let settled = self.settled();
                for c in Class::ALL {
                    over[c] &= settled.gpu[c] > ceiling(c);
                }
                let pool_trim = pool_over && used(&settled) > pool_bound;
                if !pool_trim && Class::ALL.iter().all(|c| !over[*c]) {
                    break;
                }
                // Over its ceiling it goes; for the pool's sake, only down to
                // its floor.
                let goes =
                    over[class] || (pool_trim && settled.gpu[class].minus(bytes) >= floor(class));
                if goes {
                    let why = if !lawful {
                        Some(Reason::Fit)
                    } else {
                        preload.then_some(Reason::Envelope)
                    };
                    self.evict_as(now, s, class, why, d, st);
                }
            }
            if lawful && room.is_none() {
                // The preloads leave the envelope after what nothing
                // wants (E3), on the walk's terms: over its ceiling a copy
                // goes; for the pool's sake, only down to its member's
                // floor.
                self.release_ahead(now, member, wants, d, st, |b, (class, bytes)| {
                    let settled = b.settled();
                    for c in Class::ALL {
                        over[c] &= settled.gpu[c] > ceiling(c);
                    }
                    let pool_trim = pool_over && used(&settled) > pool_bound;
                    if !pool_trim && Class::ALL.iter().all(|c| !over[*c]) {
                        return None;
                    }
                    Some(
                        over[class]
                            || (pool_trim && settled.gpu[class].minus(bytes) >= floor(class)),
                    )
                });
            }
        }
        // The floor yields to I2 (Laurent, 2026-10-21), and only as far as
        // I2 needs: a member whose unprotected bytes are still over its
        // target once the pool is trimmed goes below its floor, in the same
        // order, until they fit.
        if Class::ALL.iter().any(|c| short(&self.ledger, *c)) {
            let all = match room.take() {
                Some(room) => room,
                None => self.take_room(wants),
            };
            let mut walk = Walk::default();
            while let Some((_, s)) = walk.next(
                &self.arena,
                Grouped::Room,
                member,
                &Held::GPU,
                Scope::Every,
                &mut st.work,
            ) {
                if Class::ALL.iter().all(|c| !short(&self.ledger, *c)) {
                    break;
                }
                st.work = st.work.saturating_add(1);
                let class = self.arena.class(s);
                if candidate(self, s) && short(&self.ledger, class) {
                    self.evict_as(now, s, class, Some(Reason::Fit), d, st);
                }
            }
            room = Some(all);
        }
        if room.is_some() {
            self.scratch.room = room;
        }
    }

    /// The proactive sweep's law (`sweep`), bound but under a memory
    /// signal.
    pub(super) fn sweep_law(&self) -> crate::sweep::SweepLaw {
        crate::sweep::SweepLaw::new(
            self.spec.params.release_visits,
            self.pressure == Pressure::Normal,
        )
    }

    /// Evicts the resource of `s`, of `class`, from the GPU, and counts it:
    /// for the sweep (or a memory signal's) when `reason` is `None`.
    fn evict_as(
        &mut self,
        now: Micros,
        s: Slot,
        class: Class,
        reason: Option<Reason>,
        d: &mut Decisions,
        st: &mut BudgetStats,
    ) {
        let why = if self.pressure == Pressure::Normal {
            EvictReason::Sweep
        } else {
            EvictReason::Pressure
        };
        let reason = reason.unwrap_or(match why {
            // An optional resource is let go of as shed while it is.
            _ if self.shedding && class.is_optional() => Reason::Shed,
            EvictReason::Sweep => Reason::Sweep,
            _ => Reason::Pressure,
        });
        self.evict_gpu(now, s, class, reason, why, d, st);
    }
}
