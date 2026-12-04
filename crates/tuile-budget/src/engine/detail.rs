// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The level of detail relaxed with time, never with frames.

use crate::types::{Bytes, Class, Micros, PerClass, Pressure};
use crate::Budget;
use crate::ScaleHold;

use super::Eff;

impl Budget {
    /// Whether the step's need changed, read for the scale's hold: the
    /// traversal reads a step's need at the scale of the step before, so
    /// once the scale has stood two steps a change of the need is the
    /// view's own (or the tree's), not the scale's.
    fn note_need(&mut self, need_changed: bool) {
        if self.scale_quiet >= 2 {
            if need_changed {
                // The view moved: what a descent was refused for is to be
                // tried again.
                self.need_quiet = 0;
                self.scale_hold = ScaleHold::Free;
            } else {
                self.need_quiet = self.need_quiet.saturating_add(1);
                if self.scale_hold == ScaleHold::Waiting && self.need_quiet >= 2 {
                    self.scale_hold = ScaleHold::Probing;
                }
            }
        } else {
            self.need_quiet = 0;
        }
    }

    /// The relaxation of the detail: the scale rises while the view
    /// asks for more than the budget holds, and comes down again when what
    /// must be held fits — once, from a view that stands still. A descent
    /// is a trial: the budget cannot tell what a finer view weighs before
    /// the traversal has asked for it. Refused at a scale, it would be
    /// refused there again every few steps for as long as nothing moves, the
    /// need flapping with the scale and a still camera never at rest
    /// ([`ScaleHold`]). `flags`: (blocked, strained) of the step's
    /// deliveries; `need_changed`: whether the step's need differs from the
    /// one before. Returns why the scale was held or raised
    /// ([`crate::stats::ScaleCause`]'s bits).
    pub(super) fn relax(
        &mut self,
        now: Micros,
        eff: &Eff,
        protected: &PerClass<Bytes>,
        flags: (bool, bool),
        need_changed: bool,
    ) -> u8 {
        use crate::stats::ScaleCause;
        let (blocked, strained) = flags;
        let mut cause = 0u8;
        if eff.batch {
            self.scale = 1_000;
            self.relax_at_hard = false;
            return cause;
        }
        let dt = self
            .last_now
            .map(|l| now.since(l))
            .unwrap_or(Micros::ZERO)
            .0;
        self.note_need(need_changed);
        // A pressure lifted lifts the relaxation it drove: under a warning,
        // a critical or a background pressure the targets shrink and the
        // scale climbs to its ceiling in seconds, and it would come down at
        // its own pace — a quarter a second, half a minute from the ceiling
        // — with the view coarse and called converged the while. Back under
        // `Normal` it comes down sixteen times as fast, a couple of seconds
        // from the ceiling: not at once, which would ask for every finer
        // level in one step. What still presses raises it again.
        if self.pressure == Pressure::Normal && self.pressure_relaxed != Pressure::Normal {
            self.relax_lifted = true;
        }
        self.pressure_relaxed = self.pressure;
        // An optional class's bytes never coarsen the others' detail: the
        // scale reads the classes the scene needs, and an optional one that
        // does not fit gives way instead.
        let needed = || Class::ALL.iter().copied().filter(|c| !c.is_optional());
        let protected_over = needed().any(|c| protected[c] > eff.target[c].plus(eff.overflow[c]));
        let mut over = strained || protected_over;
        if let Some(p) = eff.pool {
            // The pool's members relax on the pool's protected bytes too.
            let pooled = needed()
                .filter(|c| p.members[*c])
                .fold(Bytes::ZERO, |a, c| a.plus(protected[c]));
            // And each member on its own share, as before.
            if pooled > p.target.plus(p.overflow) {
                over = true;
                cause |= ScaleCause::PoolOver.bit();
            }
        }
        if strained {
            cause |= ScaleCause::Strained.bit();
        }
        if protected_over {
            cause |= ScaleCause::ProtectedOver.bit();
        }
        if blocked {
            cause |= ScaleCause::Blocked.bit();
        }
        let at_hard = blocked
            || needed().any(|c| {
                eff.hard[c] != Bytes::MAX && self.ledger.gpu[c] >= eff.hard[c].minus(eff.reserve[c])
            });
        self.relax_at_hard = at_hard;
        if at_hard && !blocked {
            cause |= ScaleCause::AtHard.bit();
        }
        // The scale is kept in millionths of a thousandth, so no step's
        // rounding is lost: a rate is the same at 30 and at 120 fps.
        let r = self.cfg.relax;
        let one = 1_000u64 * 1_000_000;
        let max = u64::from(r.max_scale) * 1_000_000;
        let before = self.scale;
        if over || at_hard {
            if self.scale_descended {
                // The scale came down and the view it gave does not fit.
                self.scale_hold = match self.scale_hold {
                    ScaleHold::Free => ScaleHold::Waiting,
                    ScaleHold::Probing => ScaleHold::Held,
                    hold => hold,
                };
                self.scale_descended = false;
            }
            let rate = u64::from(r.up_per_second) * if at_hard { 4 } else { 1 };
            self.scale_fine = self
                .scale_fine
                .saturating_add(rate.saturating_mul(dt))
                .min(max);
        } else if matches!(self.scale_hold, ScaleHold::Free | ScaleHold::Probing) {
            // Calm when what must be held — the protected bytes: drawn, in a
            // swap, the floor — fits under the low watermarks again. The
            // copies nobody draws are a cache the sweep and the admission
            // let go of as the detail asks for room: counting them kept a
            // class between its watermarks relaxed for ever (Laurent's stall,
            // 2026-11-23: drapes at 97–99 % of target, imagery under need,
            // nothing loading).
            let mut calm = needed()
                .all(|c| protected[c] <= eff.line(c) && self.ledger.gpu[c] <= eff.target[c]);
            if let Some(p) = eff.pool {
                let pooled = needed()
                    .filter(|c| p.members[*c])
                    .fold(Bytes::ZERO, |a, c| a.plus(protected[c]));
                calm &= pooled <= p.target.minus(eff.pool_env(&p));
            }
            // Under its target, over its line: what holds the scale up is
            // the envelope's reserve, the pending work of the present need.
            if !calm && needed().all(|c| protected[c] <= eff.target[c]) {
                cause |= ScaleCause::Envelope.bit();
            }
            if calm {
                let haste = if self.relax_lifted { 16 } else { 1 };
                let down = u64::from(r.down_per_second)
                    .saturating_mul(haste)
                    .saturating_mul(dt);
                self.scale_fine = self.scale_fine.saturating_sub(down).max(one);
            }
        }
        if self.scale_fine <= one {
            self.relax_lifted = false;
        }
        // At most `max_scale`, a u32: `scale_fine` is capped at it.
        self.scale = u32::try_from(self.scale_fine / 1_000_000).unwrap_or(u32::MAX);
        if self.scale < before {
            self.scale_descended = true;
        }
        if self.scale_fine == one {
            // All the way down: nothing was refused, nothing is held.
            self.scale_hold = ScaleHold::Free;
            self.scale_descended = false;
        }
        self.scale_quiet = if self.scale == before {
            self.scale_quiet.saturating_add(1)
        } else {
            0
        };
        cause
    }
}
