// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The imagery crossfade's stacks (`docs/explorations/imagery-crossfade.md`).
//!
//! When the drape a drawn mesh wears for a layer changes, the one it wore
//! stays under the new one, so the new one can be faded in over it on the
//! same surface. This module keeps those stacks: it starts one when a worn
//! drape changes, puts a third drape on top of a stack already fading, drops
//! a drape once a drape over it has been on top for the fade and the
//! consumer's lag, and collapses every stack when the budget is pressed. It
//! keeps its drapes from eviction for as long as they are in a stack, and it
//! writes them into the draw set as [`DrawSet::under`](crate::DrawSet::under).
//!
//! It never changes the drape a mesh wears: the top of every stack is the
//! drape the step chose. Integers only, no clock: the step's time is the one
//! read.

use std::collections::BTreeMap;

use smallvec::SmallVec;

use crate::decisions::{DrapeChoice, DrawSet, Underlay};
use crate::imagery::UvTransform;
use crate::types::{LayerId, Micros, ResourceId};

/// The drapes fading in a stack can hold over its bottom: a third drape
/// arriving during a fade goes on top of the two, and a fourth drops the
/// bottom.
pub const MAX_FADING: usize = 2;

/// A drape under the top of a stack, and when it went on top itself (the
/// bottom's is not read: it is drawn opaque).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Entry {
    drape: Underlay,
    since: Micros,
}

/// One drawn mesh's stack for one layer.
#[derive(Clone, Debug, PartialEq)]
struct Stack {
    /// Under the top, bottom first: never empty while kept. In place: a
    /// stack holds at most a bottom and [`MAX_FADING`] drapes, one more
    /// for the instant a drape goes on top of a full one.
    under: SmallVec<[Entry; MAX_FADING + 1]>,
    /// The top: the drape the mesh wears for the layer.
    top: ResourceId,
    /// When the top went on.
    since: Micros,
}

impl Stack {
    /// Drops what a drape over it has covered for `hold`: everything under
    /// the highest drape on top for that long — the whole stack once the top
    /// has been.
    fn expire(&mut self, now: Micros, hold: Micros) {
        if now >= self.since.plus(hold) {
            self.under.clear();
            return;
        }
        let covered = self
            .under
            .iter()
            .enumerate()
            .skip(1)
            .rev()
            .find(|(_, e)| now >= e.since.plus(hold))
            .map(|(i, _)| i);
        if let Some(i) = covered {
            self.under.drain(..i);
        }
    }
}

/// The stacks of every drawn mesh in a fade.
#[derive(Clone, Debug, Default)]
pub(crate) struct Fades {
    /// By mesh, then layer.
    stacks: BTreeMap<(ResourceId, LayerId), Stack>,
    /// The drapes under a top, and the seas worn with them, and how many
    /// stacks hold each: kept from eviction while in one.
    held: BTreeMap<ResourceId, u32>,
    /// The drapes drawn meshes wore that this step's items replace, for
    /// the same layer: where a fade may start.
    changed: Vec<(ResourceId, DrapeChoice)>,
}

/// What one step did to the stacks, for its statistics.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct FadeStep {
    /// Fades started this step.
    pub started: u32,
    /// Stacks collapsed by pressure this step.
    pub yielded: u32,
}

impl Fades {
    /// `mesh`'s drawn item no longer wears `was`: another drape replaces
    /// it for its layer this step.
    pub fn note(&mut self, mesh: ResourceId, was: DrapeChoice) {
        self.changed.push((mesh, was));
    }

    /// Whether `r` is under the top of a stack.
    pub fn holds(&self, r: ResourceId) -> bool {
        !self.held.is_empty() && self.held.contains_key(&r)
    }

    /// The drapes under a top, each once.
    pub fn held(&self) -> impl Iterator<Item = ResourceId> + '_ {
        self.held.keys().copied()
    }

    /// The stacks with a drape under their top.
    pub fn fading(&self) -> usize {
        self.stacks.len()
    }

    /// The step: `worn(mesh)` is what each mesh now wears (none for a mesh
    /// not drawn), `drawable(r)` whether a drape (or its sea) is on the
    /// GPU and may be drawn. A changed
    /// mesh whose worn drape of a layer differs from the one it wore starts
    /// a fade, or puts the new drape on top of the stack it has, unless the
    /// step is `pressed`; every stack then drops what has been covered for
    /// `hold`, or everything when `pressed`, and what is no longer drawable;
    /// a sea under a top no longer drawable stops being worn.
    pub fn step<'a, W, I>(
        &mut self,
        now: Micros,
        hold: Micros,
        pressed: bool,
        worn: W,
        drawable: impl Fn(ResourceId) -> bool,
    ) -> FadeStep
    where
        W: Fn(ResourceId) -> Option<I>,
        I: Iterator<Item = &'a crate::decisions::DrapeChoice>,
    {
        let mut out = FadeStep::default();
        if self.changed.is_empty() && self.stacks.is_empty() {
            return out;
        }
        let mut changed = std::mem::take(&mut self.changed);
        // A drape replaced twice in a step: the first note is the drape it
        // wore. Sorted, so the order of the stacks touched is the meshes'.
        changed.sort_by_key(|(m, was)| (*m, was.layer));
        changed.dedup_by_key(|(m, was)| (*m, was.layer));
        for (mesh, old) in &changed {
            // A layer the mesh no longer wears is no fade: its stack, if
            // any, goes with the check of the tops below.
            let Some(c) = worn(*mesh)
                .and_then(|mut d| d.find(|c| c.layer == old.layer))
                .copied()
            else {
                continue;
            };
            if old.resource == c.resource && same_uv(old.uv, c.uv) {
                continue;
            }
            let key = (*mesh, c.layer);
            let off = Entry {
                drape: Underlay {
                    mesh: *mesh,
                    layer: c.layer,
                    resource: old.resource,
                    level: old.level,
                    uv: old.uv,
                    sea: old.sea,
                },
                since: Micros::ZERO,
            };
            match self.stacks.get_mut(&key) {
                // A drape over a fade: on top of the stack as it is.
                Some(st) => {
                    st.under.push(Entry {
                        since: st.since,
                        ..off
                    });
                    st.top = c.resource;
                    st.since = now;
                    if st.under.len() > MAX_FADING {
                        st.under.remove(0);
                    }
                }
                None if !pressed && drawable(old.resource) => {
                    self.stacks.insert(
                        key,
                        Stack {
                            under: smallvec::smallvec![off],
                            top: c.resource,
                            since: now,
                        },
                    );
                    out.started += 1;
                }
                None => {}
            }
        }
        changed.clear();
        self.changed = changed;
        // A stack whose mesh is no longer drawn, or no longer wears its
        // top for the layer, is no fade: dropped first, so the pressure
        // counts only the fades it cuts short.
        self.stacks.retain(|(mesh, layer), st| {
            worn(*mesh).is_some_and(|mut d| d.any(|c| c.layer == *layer && c.resource == st.top))
        });
        // The expiry, the pressure and what has left the GPU.
        self.stacks.retain(|_, st| {
            if pressed {
                out.yielded += 1;
                return false;
            }
            st.expire(now, hold);
            st.under.retain(|e| drawable(e.drape.resource));
            // A sea under a fade stays worn while it is drawable.
            for e in &mut st.under {
                e.drape.sea &= e.drape.worn_sea().is_some_and(&drawable);
            }
            !st.under.is_empty()
        });
        self.held.clear();
        for st in self.stacks.values() {
            for e in &st.under {
                *self.held.entry(e.drape.resource).or_insert(0) += 1;
                if let Some(sea) = e.drape.worn_sea() {
                    *self.held.entry(sea).or_insert(0) += 1;
                }
            }
        }
        out
    }

    /// Writes the stacks into `draw` ([`DrawSet::under`]: by mesh, then
    /// layer, as the stacks are kept; bottom first, as each is), and the
    /// fade's duration. Every stack's mesh is drawn: [`Self::step`] drops
    /// the others.
    pub fn dress(&self, draw: &mut DrawSet, fade: Micros) {
        draw.fade = fade;
        draw.under.clear();
        for st in self.stacks.values() {
            draw.under.extend(st.under.iter().map(|e| e.drape));
        }
    }
}

/// Whether two uv transforms are the same, bit for bit.
pub(crate) fn same_uv(a: UvTransform, b: UvTransform) -> bool {
    a.scale.map(f64::to_bits) == b.scale.map(f64::to_bits)
        && a.offset.map(f64::to_bits) == b.offset.map(f64::to_bits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decisions::DrapeChoice;
    use crate::types::TileId;

    const HOLD: Micros = Micros(350_000);
    const L: LayerId = LayerId(0);

    fn mesh() -> ResourceId {
        ResourceId::Mesh(TileId(1))
    }

    fn dr(level: u32) -> ResourceId {
        ResourceId::Drape {
            tile: TileId(1),
            layer: L,
            level,
        }
    }

    fn choice(level: u32) -> DrapeChoice {
        DrapeChoice {
            resource: dr(level),
            layer: L,
            level,
            need: level,
            capped: 0,
            uv: UvTransform::IDENTITY,
            sea: false,
        }
    }

    /// One step of a mesh that wore `was` and wears `now_worn`.
    fn step(f: &mut Fades, now: u64, was: Option<u32>, wears: u32, pressed: bool) -> FadeStep {
        if let Some(w) = was {
            f.note(mesh(), choice(w));
        }
        let worn = [choice(wears)];
        f.step(
            Micros(now),
            HOLD,
            pressed,
            |m| (m == mesh()).then(|| worn.iter()),
            |_| true,
        )
    }

    fn under(f: &Fades) -> Vec<ResourceId> {
        let mut d = DrawSet {
            items: vec![crate::DrawItem::new(mesh(), crate::Role::Exact)],
            ..Default::default()
        };
        f.dress(&mut d, Micros(250_000));
        d.under(mesh(), L).map(|u| u.resource).collect()
    }

    #[test]
    fn a_changed_drape_keeps_the_old_one_under_it_for_the_hold() {
        let mut f = Fades::default();
        assert_eq!(step(&mut f, 0, Some(3), 4, false).started, 1);
        assert_eq!(under(&f), [dr(3)]);
        assert!(f.holds(dr(3)));
        step(&mut f, HOLD.0 - 1, None, 4, false);
        assert_eq!(under(&f), [dr(3)], "still fading a microsecond before");
        step(&mut f, HOLD.0, None, 4, false);
        assert!(under(&f).is_empty(), "released at the hold");
        assert!(!f.holds(dr(3)));
    }

    #[test]
    fn a_third_drape_goes_on_top_of_the_stack_as_it_is() {
        let mut f = Fades::default();
        step(&mut f, 0, Some(3), 4, false);
        step(&mut f, 100_000, Some(4), 5, false);
        assert_eq!(under(&f), [dr(3), dr(4)]);
        // 4 has been on top for the hold: 3 under it goes, 4 stays under 5.
        step(&mut f, HOLD.0, None, 5, false);
        assert_eq!(under(&f), [dr(4)]);
        step(&mut f, 100_000 + HOLD.0, None, 5, false);
        assert!(under(&f).is_empty());
    }

    #[test]
    fn a_fourth_drape_drops_the_bottom() {
        let mut f = Fades::default();
        step(&mut f, 0, Some(3), 4, false);
        step(&mut f, 10, Some(4), 5, false);
        step(&mut f, 20, Some(5), 6, false);
        assert_eq!(under(&f), [dr(4), dr(5)]);
    }

    #[test]
    fn pressure_collapses_every_stack_and_starts_none() {
        let mut f = Fades::default();
        step(&mut f, 0, Some(3), 4, false);
        assert_eq!(step(&mut f, 10, None, 4, true).yielded, 1);
        assert!(under(&f).is_empty());
        assert_eq!(step(&mut f, 20, Some(4), 5, true).started, 0);
        assert!(under(&f).is_empty());
    }

    #[test]
    fn a_drape_gone_from_the_gpu_leaves_the_stack() {
        let mut f = Fades::default();
        step(&mut f, 0, Some(3), 4, false);
        let worn = [choice(4)];
        f.step(
            Micros(10),
            HOLD,
            false,
            |m| (m == mesh()).then(|| worn.iter()),
            |r| r != dr(3),
        );
        assert!(under(&f).is_empty());
    }

    #[test]
    fn a_mesh_no_longer_drawn_takes_its_stack() {
        let mut f = Fades::default();
        step(&mut f, 0, Some(3), 4, false);
        // Not drawn: no drape of it is replaced, so nothing is noted.
        f.step(
            Micros(10),
            HOLD,
            false,
            |_| None::<std::slice::Iter<'_, DrapeChoice>>,
            |_| true,
        );
        assert_eq!(f.fading(), 0);
    }

    #[test]
    fn the_same_drape_again_is_no_fade() {
        let mut f = Fades::default();
        assert_eq!(step(&mut f, 0, Some(4), 4, false).started, 0);
        assert_eq!(f.fading(), 0);
    }
}
