// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The step's arrivals and its need: the recorded events applied in a
//! canonical order, then the need read and the camera's reach marked on the
//! copies.

use crate::cost::within_drift;
use crate::error::SessionError;
use crate::need_state::NeedState;
use crate::origin::Origin;
use crate::state::{CpuCopy, Gpu, Load, Mark, Slot};
use crate::stats::{layer_index, level_index, BudgetStats};
use crate::tier::{Presence, Source};
use crate::types::{sat_u32, Class, Failure, LayerId, Micros, Policy, ResourceId};
use crate::{Budget, Event, FrameInput, NeedInput};

use super::{backoff, latency_bucket, release};

impl Budget {
    // 1. Arrivals.
    pub(crate) fn apply_events(&mut self, now: Micros, st: &mut BudgetStats) {
        let mut events = std::mem::take(&mut self.events);
        // Events are compared whole: equal ones are identical, and an
        // unstable sort orders them as a stable one would.
        events.sort_unstable();
        // The origins that answered after they were down.
        let mut back: Vec<Origin> = Vec::new();
        for &ev in &events {
            match ev {
                Event::Loaded(r, g, cost) => {
                    let Some(s) = self.arena.find(r) else {
                        st.stale += 1;
                        continue;
                    };
                    match self.arena.load(s) {
                        Load::Loading {
                            gen,
                            source,
                            started,
                            epoch,
                        } if gen == g => {
                            // The answer of a down origin: its resources
                            // that back off are retried (`origin`). Not an
                            // expired copy's load, which the store may have
                            // served for an origin that cannot answer.
                            if source == Source::Network
                                && !self.arena.cold(s).store_missed
                                && self.origins.answered(Origin::of(r, self.arena.class(s)))
                            {
                                back.push(Origin::of(r, self.arena.class(s)));
                            }
                            self.arena.set_load(s, Load::Idle);
                            match source {
                                Source::Network => release(
                                    &mut self.in_flight[self.arena.class(s)],
                                    &mut self.underflows,
                                ),
                                Source::Local => {
                                    release(&mut self.local_reads, &mut self.underflows);
                                    st.network_bytes_avoided =
                                        st.network_bytes_avoided.plus(cost.gpu);
                                }
                            }
                            self.arena.put_cpu(
                                s,
                                &mut self.ledger,
                                CpuCopy {
                                    gen,
                                    cost,
                                    epoch,
                                    delivered_before: false,
                                },
                            );
                            let cold = self.arena.cold_mut(s);
                            cold.failures = 0;
                            cold.store_missed = false;
                            st.completed += 1;
                            let (c, at) = (self.arena.class(s), level_index(self.arena.level(s)));
                            st.levels.completions[c][at] += 1;
                            if let Some(l) = self.arena.id(s).layer() {
                                st.layers.completions[layer_index(l)] += 1;
                            }
                            st.latency_ms[latency_bucket(now.since(started))] += 1;
                        }
                        _ => st.stale += 1,
                    }
                }
                Event::Failed(r, g, why) => {
                    let Some(s) = self.arena.find(r) else {
                        continue;
                    };
                    if let Load::Loading { gen, source, .. } = self.arena.load(s) {
                        if gen == g {
                            self.arena.set_load(s, Load::Idle);
                            let class = self.arena.class(s);
                            match source {
                                Source::Network => {
                                    release(&mut self.in_flight[class], &mut self.underflows)
                                }
                                Source::Local => {
                                    release(&mut self.local_reads, &mut self.underflows)
                                }
                            }
                            st.failed += 1;
                            st.failures[class][usize::from(why == Failure::Permanent)] += 1;
                            if let Some(l) = r.layer() {
                                st.layers.failures[layer_index(l)] += 1;
                            }
                            if self.cfg.policy == Policy::Batch {
                                self.fatal.get_or_insert(SessionError::LoadFailed(r));
                            } else {
                                if source == Source::Network {
                                    self.origins.failed(
                                        Origin::of(r, class),
                                        now,
                                        &self.cfg.origin,
                                    );
                                }
                                let cold = self.arena.cold_mut(s);
                                cold.failures += 1;
                                cold.retry_at =
                                    now.plus(backoff(self.cfg.failure, cold.failures, why));
                            }
                        }
                    }
                }
                Event::StoreMiss(r, g) => {
                    let Some(s) = self.arena.find(r) else {
                        continue;
                    };
                    if let Load::Loading {
                        gen,
                        source: Source::Local,
                        ..
                    } = self.arena.load(s)
                    {
                        if gen == g {
                            self.arena.set_load(s, Load::Idle);
                            release(&mut self.local_reads, &mut self.underflows);
                            let cold = self.arena.cold_mut(s);
                            cold.store_missed = true;
                            cold.presence = Some(Presence::Absent);
                            self.arena.note_tier(s);
                            st.store_misses += 1;
                        }
                    }
                }
                Event::Drawable(r, g, actual) => {
                    let Some(s) = self.arena.find(r) else {
                        // Uploaded although its delivery was withdrawn and
                        // its slot is gone: the GPU holds a copy nothing
                        // tracks; the step evicts it (a consumer a message
                        // late, the web's worker, uploads what it was handed
                        // before it reads the withdrawal).
                        st.stale += 1;
                        if self.cfg.policy == Policy::Interactive {
                            self.orphans.push(r);
                        }
                        continue;
                    };
                    // The epoch now, for a copy whose delivery is forgotten.
                    let epoch_now = self.epoch(r, self.arena.class(s));
                    let a = &mut self.arena;
                    // The cost it was delivered at, once drawable: what
                    // the compression reads of it (CB9).
                    let mut landed = None;
                    if a.transit(s).is_some_and(|t| t.gen == g) {
                        if let Some(t) = a.take_transit(s, &mut self.ledger) {
                            landed = Some(t.cost);
                            if t.cost.is_fallback(actual) {
                                // An encode that fell back to the form it
                                // crossed in: charged as it is held, and
                                // not the estimator's error.
                                st.fallbacks[a.class(s)] += 1;
                            } else if !within_drift(t.cost.gpu, actual) {
                                st.drift_exceeded[a.class(s)] += 1;
                            }
                            a.put_gpu(
                                s,
                                &mut self.ledger,
                                Gpu {
                                    gen: g,
                                    bytes: actual,
                                    epoch: t.epoch,
                                },
                            );
                        }
                        a.mark_delivered(s, g);
                    } else if !a.has_transit(s) && !a.has_gpu(s) {
                        // Uploaded although its delivery was withdrawn: the
                        // GPU holds it, so the ledger does — its decoded
                        // copy kept or not (released since the withdrawal,
                        // the copy on the GPU is the same content: of the
                        // epoch the copy had, or the epoch now).
                        let same = a.cpu(s).filter(|c| c.gen == g);
                        let epoch = same.map_or(epoch_now, |c| c.epoch);
                        landed = same.map(|c| c.cost);
                        a.put_gpu(
                            s,
                            &mut self.ledger,
                            Gpu {
                                gen: g,
                                bytes: actual,
                                epoch,
                            },
                        );
                    } else {
                        st.stale += 1;
                    }
                    if self.arena.has_gpu(s) {
                        self.landed_in_reach(s);
                    }
                    if let Some(cost) = landed {
                        self.compress_admit(r, g, cost, actual);
                    }
                }
                Event::Compressed(r, g, actual) => {
                    self.compress_done(r, g, actual, st);
                }
                Event::Discarded(r, g) => {
                    let Some(s) = self.arena.find(r) else {
                        continue;
                    };
                    if self.arena.transit(s).is_some_and(|t| t.gen == g) {
                        self.arena.take_transit(s, &mut self.ledger);
                        let cold = self.arena.cold_mut(s);
                        cold.discards += 1;
                        cold.deliver_after =
                            now.plus(backoff(self.cfg.failure, cold.discards, Failure::Transient));
                    }
                }
            }
        }
        events.clear();
        self.events = events;
        for o in back {
            self.retry_origin(o, now);
        }
    }

    /// `o` answered after it was down: every resource of it backing off is
    /// due at `now` — wanted now or not yet (a drape whose tile's mesh is
    /// still on its way) — its work read again this step, and the prune
    /// free to let go of the ones the view left. Its failure count stays
    /// (the load timeout it earned, the next backoff). A walk of every
    /// slot, once per origin that comes back.
    fn retry_origin(&mut self, o: Origin, now: Micros) {
        let mut due = std::mem::take(&mut self.scratch.origin_due);
        due.clear();
        due.extend(self.arena.iter().filter(|&s| {
            self.arena.backing_off(s, now) && Origin::of(self.arena.id(s), self.arena.class(s)) == o
        }));
        self.walk(self.arena.len());
        for &s in &due {
            self.arena.cold_mut(s).retry_at = now;
            self.arena.note_work(s);
        }
        self.scratch.origin_due = due;
    }

    /// Whether `r`'s load waits for its origin, down and between two probes
    /// (`origin`). A resource whose stored copy expired is never held back:
    /// its load serves that copy when the origin cannot answer.
    pub(super) fn origin_holds_back(&self, r: ResourceId, class: Class, now: Micros) -> bool {
        self.origins.any_down()
            && self.origins.blocks(Origin::of(r, class), now)
            && !self
                .arena
                .find(r)
                .is_some_and(|s| self.arena.cold(s).store_missed)
    }

    // 2. The need: the one kept, changed by what the step is told.
    pub(super) fn read_need(
        &mut self,
        need: &mut NeedState,
        input: &FrameInput<'_>,
        st: &mut BudgetStats,
    ) {
        // The tree positions of the tiles that entered or changed; what a
        // tile that did not change told the budget is already known.
        let named = match input.need {
            NeedInput::Full(n) => need.apply_full(n, &mut self.tiles),
            NeedInput::Delta(d) => need.apply_delta(d, &mut self.tiles),
        };
        #[cfg(debug_assertions)]
        for (t, info) in need.positions() {
            assert_eq!(
                self.tiles.get(&t),
                Some(&info),
                "the tree position of {t:?} is the whole need's"
            );
        }
        st.rejected_inputs = st.rejected_inputs.saturating_add(sat_u32(need.rejected()));
        st.work = st.work.saturating_add(named);
        self.mark_reach(need);
    }

    /// The camera's reach on the copies the GPU holds (`Mark::Reach`): the
    /// tiles that entered it or left it at this step mark their mesh and
    /// their drapes there, or stop marking them. A copy that lands is
    /// marked as it lands (`landed_in_reach`); a copy that leaves loses its
    /// mark with it. The mark is all a walk reads of the reach
    /// afterwards: what the reach keeps is in orders of its own, and costs
    /// a step only when it changes.
    fn mark_reach(&mut self, need: &NeedState) {
        let moved = need.reached();
        self.walk(moved.len());
        let mut drapes = std::mem::take(&mut self.scratch.reached);
        for &(t, within) in moved {
            if let Some(s) = self.arena.find(ResourceId::Mesh(t)) {
                self.arena.mark(s, Mark::Reach, within);
            }
            // Its drapes on the GPU, whatever their layer and level: a
            // range of the arena's ordered index.
            let lo = ResourceId::drape(t, LayerId(0), 0);
            let hi = ResourceId::drape(t, LayerId(u16::MAX), u32::MAX);
            drapes.clear();
            drapes.extend(self.arena.gpu_drapes(lo..=hi));
            self.walk(drapes.len());
            for r in &drapes {
                if let Some(s) = self.arena.find(*r) {
                    self.arena.mark(s, Mark::Reach, within);
                }
            }
        }
        drapes.clear();
        self.scratch.reached = drapes;
    }

    /// A copy of `s` landed on the GPU: it is within the camera's reach, or
    /// not, as the need last listed its tile.
    fn landed_in_reach(&mut self, s: Slot) {
        let within = self.need.reach().contains_key(&self.arena.id(s).tile());
        self.arena.mark(s, Mark::Reach, within);
    }
}
