// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The imagery crossfade's stacks (`docs/explorations/imagery-crossfade.md`).
//!
//! When the drape a drawn mesh wears for a layer changes, the one it wore
//! stays under the new one, so the new one can be faded in over it on the
//! same surface. When drawn meshes leave the draw set and an ancestor or a
//! descendant of theirs takes their ground (a zoom), the taker wears their
//! pictures over its own drape, fading out (law 11). This module keeps
//! those stacks: it starts one when a worn drape changes or a zoom swaps
//! meshes, puts a third drape on top of a stack already fading, drops a
//! drape once the fade it is part of has run for the fade and the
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
use crate::imagery::{GeoRect, UvTransform};
use crate::types::{LayerId, Micros, ResourceId, TileId};

/// The drapes fading in a stack can hold over its bottom: a third drape
/// arriving during a fade goes on top of the two, and a fourth drops the
/// bottom.
pub const MAX_FADING: usize = 2;

/// The pictures that can fade out over a mesh's drape for one layer: the
/// four quarters of a zoom-out, and as many carried from an earlier swap.
/// One more drops the oldest, the most faded out.
pub const MAX_OVER: usize = 8;

/// A drape beside the top of a stack. Under it: when the drape went on top
/// itself (the bottom's is not read: it is drawn opaque). Over it: when the
/// swap that put it there happened, which its fade out counts from.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Entry {
    drape: Underlay,
    since: Micros,
}

/// One drawn mesh's stack for one layer.
#[derive(Clone, Debug, PartialEq)]
struct Stack {
    /// Under the top, bottom first. In place: a stack holds at most a
    /// bottom and [`MAX_FADING`] drapes, one more for the instant a drape
    /// goes on top of a full one.
    under: SmallVec<[Entry; MAX_FADING + 1]>,
    /// Over the top, fading out, newest first: the pictures of the meshes
    /// whose ground this one took. At most [`MAX_OVER`].
    over: SmallVec<[Entry; 4]>,
    /// The top: the drape the mesh wears for the layer.
    top: ResourceId,
    /// When the top went on.
    since: Micros,
}

impl Stack {
    /// A stack with nothing beside its top yet.
    fn bare(top: ResourceId, since: Micros) -> Self {
        Stack {
            under: SmallVec::new(),
            over: SmallVec::new(),
            top,
            since,
        }
    }

    /// Drops what a drape over it has covered for `hold`: everything under
    /// the highest drape on top for that long — the whole stack once the top
    /// has been — and every picture over the top whose swap is `hold` old.
    fn expire(&mut self, now: Micros, hold: Micros) {
        self.over.retain(|e| now < e.since.plus(hold));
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

    /// Nothing beside the top.
    fn is_empty(&self) -> bool {
        self.under.is_empty() && self.over.is_empty()
    }

    /// The budget's time at which the drape over the `i`th under went on
    /// top.
    fn covered_since(&self, i: usize) -> Micros {
        self.under.get(i + 1).map_or(self.since, |e| e.since)
    }

    /// Everything beside the top, as the draw set carries it: the drapes
    /// under, bottom first, each with the time the drape over it went on
    /// top; then the pictures over, newest first.
    fn underlays(&self) -> impl Iterator<Item = Underlay> + '_ {
        let under = self.under.iter().enumerate().map(|(i, e)| Underlay {
            since: self.covered_since(i),
            over: false,
            ..e.drape
        });
        let over = self.over.iter().map(|e| Underlay {
            since: e.since,
            over: true,
            ..e.drape
        });
        under.chain(over)
    }
}

/// The stacks of every drawn mesh in a fade.
#[derive(Clone, Debug, Default)]
pub(crate) struct Fades {
    /// By mesh, then layer.
    stacks: BTreeMap<(ResourceId, LayerId), Stack>,
    /// The drapes beside a top, and the seas worn with them, and how many
    /// stacks hold each: kept from eviction while in one.
    held: BTreeMap<ResourceId, u32>,
    /// The drapes drawn meshes wore that this step's items replace, for
    /// the same layer: where a fade may start.
    changed: Vec<(ResourceId, DrapeChoice)>,
    /// The drapes of the meshes that left the draw set this step.
    vanished: Vec<(ResourceId, DrapeChoice)>,
    /// The meshes whose drawn item changed this step, still drawn.
    touched: Vec<ResourceId>,
}

/// What one step did to the stacks, for its statistics.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct FadeStep {
    /// Fades started this step.
    pub started: u32,
    /// Stacks collapsed by pressure this step.
    pub yielded: u32,
    /// Drapes changed on a mesh drawn before and after.
    pub changed: u32,
    /// Of those, a layer changed for its substitute or back.
    pub switched: u32,
    /// Changes that started no fade: pressed, or the old drape gone.
    pub refused: u32,
    /// Meshes that left the draw set, their ground taken by an ancestor or
    /// a descendant.
    pub swapped: u32,
    /// Meshes wearing the picture of a mesh whose ground they took.
    pub inherited: u32,
}

/// What a step reads of the tiles: a tile's parent and its footprint.
pub(crate) struct Places<P, R> {
    /// A tile's parent, as the need told it.
    pub parent: P,
    /// A tile's footprint, as the need told it.
    pub rect: R,
}

impl Fades {
    /// `mesh`'s drawn item no longer wears `was`: another drape replaces
    /// it for its layer this step.
    pub fn note(&mut self, mesh: ResourceId, was: DrapeChoice) {
        self.changed.push((mesh, was));
    }

    /// `mesh` left the draw set this step, wearing `was`.
    pub fn vanish(&mut self, mesh: ResourceId, was: DrapeChoice) {
        self.vanished.push((mesh, was));
    }

    /// `mesh`'s drawn item changed this step, and it is still drawn.
    pub fn touch(&mut self, mesh: ResourceId) {
        self.touched.push(mesh);
    }

    /// Whether `r` is beside the top of a stack.
    pub fn holds(&self, r: ResourceId) -> bool {
        !self.held.is_empty() && self.held.contains_key(&r)
    }

    /// The drapes beside a top, each once.
    pub fn held(&self) -> impl Iterator<Item = ResourceId> + '_ {
        self.held.keys().copied()
    }

    /// The stacks with a drape beside their top.
    pub fn fading(&self) -> usize {
        self.stacks.len()
    }

    /// The step: `worn(mesh)` is what each mesh now wears (none for a mesh
    /// not drawn), `drawable(r)` whether a drape (or its sea) is on the
    /// GPU and may be drawn, `places` where the tiles are. A changed mesh
    /// whose worn drape of a layer differs from the one it wore starts a
    /// fade, or puts the new drape on top of the stack it has; a mesh that
    /// took the ground of meshes that left the draw set wears their pictures
    /// over its drape; neither when the step is `pressed`. Every stack then
    /// drops what has faded for `hold`, or everything when `pressed`, and
    /// what is no longer drawable; a sea under a top no longer drawable
    /// stops being worn.
    pub fn step<'a, W, I, P, R>(
        &mut self,
        now: Micros,
        hold: Micros,
        pressed: bool,
        worn: W,
        drawable: impl Fn(ResourceId) -> bool,
        places: Places<P, R>,
    ) -> FadeStep
    where
        W: Fn(ResourceId) -> Option<I>,
        I: Iterator<Item = &'a crate::decisions::DrapeChoice>,
        P: Fn(TileId) -> Option<TileId>,
        R: Fn(TileId) -> Option<GeoRect>,
    {
        let mut out = FadeStep::default();
        let mut vanished = std::mem::take(&mut self.vanished);
        let mut touched = std::mem::take(&mut self.touched);
        let pairs = if !vanished.is_empty() && !touched.is_empty() {
            swaps(&mut vanished, &mut touched, &worn, &places.parent)
        } else {
            Vec::new()
        };
        if !pairs.is_empty() {
            let mut gone: Vec<ResourceId> = pairs.iter().map(|p| p.1).collect();
            gone.sort_unstable();
            gone.dedup();
            out.swapped = sat(gone.len());
        }
        if self.changed.is_empty() && self.stacks.is_empty() && pairs.is_empty() {
            vanished.clear();
            touched.clear();
            self.vanished = vanished;
            self.touched = touched;
            return out;
        }
        let mut changed = std::mem::take(&mut self.changed);
        // A drape replaced twice in a step: the first note is the drape it
        // wore. Sorted, so the order of the stacks touched is the meshes'.
        changed.sort_by_key(|(m, was)| (*m, was.layer));
        changed.dedup_by_key(|(m, was)| (*m, was.layer));
        for (mesh, old) in &changed {
            // A layer the mesh no longer wears is no fade: its stack, if
            // any, goes with the check of the tops below. A layer and its
            // substitute are one picture of the ground.
            let Some(c) = worn(*mesh)
                .and_then(|mut d| d.find(|c| c.layer.base() == old.layer.base()))
                .copied()
            else {
                continue;
            };
            if old.layer == c.layer && old.resource == c.resource && same_uv(old.uv, c.uv) {
                continue;
            }
            out.changed += 1;
            if old.layer != c.layer {
                out.switched += 1;
                // The stack of the layer it wore goes on as the new one's.
                if let Some(st) = self.stacks.remove(&(*mesh, old.layer)) {
                    let moved = Stack {
                        under: st.under.iter().map(|e| e.on(*mesh, c.layer)).collect(),
                        over: st.over.iter().map(|e| e.on(*mesh, c.layer)).collect(),
                        ..st
                    };
                    self.stacks.insert((*mesh, c.layer), moved);
                }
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
                    since: Micros::ZERO,
                    over: false,
                },
                since: Micros::ZERO,
            };
            let st = self.stacks.get_mut(&key);
            let fading = st.as_ref().is_some_and(|st| !st.under.is_empty());
            if !fading && (pressed || !drawable(old.resource)) {
                out.refused += 1;
                if let Some(st) = st {
                    st.top = c.resource;
                    st.since = now;
                }
                continue;
            }
            if !fading {
                out.started += 1;
            }
            let st = self
                .stacks
                .entry(key)
                .or_insert_with(|| Stack::bare(c.resource, now));
            // A drape over a fade: on top of the stack as it is.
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
        changed.clear();
        self.changed = changed;
        // A zoom: each taker wears the pictures of the meshes whose ground
        // it took, over its own drape (law 11).
        if !pressed && !pairs.is_empty() {
            out.inherited = self.hand_over(now, &pairs, &vanished, &worn, &drawable, &places.rect);
        }
        vanished.clear();
        touched.clear();
        self.vanished = vanished;
        self.touched = touched;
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
            st.over.retain(|e| drawable(e.drape.resource));
            // A sea under a fade stays worn while it is drawable.
            for e in &mut st.under {
                e.drape.sea &= e.drape.worn_sea().is_some_and(&drawable);
            }
            !st.is_empty()
        });
        self.held.clear();
        for st in self.stacks.values() {
            for e in st.under.iter().chain(&st.over) {
                *self.held.entry(e.drape.resource).or_insert(0) += 1;
                if let Some(sea) = e.drape.worn_sea() {
                    *self.held.entry(sea).or_insert(0) += 1;
                }
            }
        }
        out
    }

    /// Puts over each taker's drape, for each layer it wears, the picture
    /// the mesh it replaced wore for that layer's family, mapped onto the
    /// taker: that mesh's top, then the drapes under it, top-most first,
    /// then the pictures it was fading out itself. Returns the takers that
    /// wear one.
    fn hand_over<'a, W, I>(
        &mut self,
        now: Micros,
        pairs: &[(ResourceId, ResourceId)],
        vanished: &[(ResourceId, DrapeChoice)],
        worn: &W,
        drawable: &impl Fn(ResourceId) -> bool,
        rect: &impl Fn(TileId) -> Option<GeoRect>,
    ) -> u32
    where
        W: Fn(ResourceId) -> Option<I>,
        I: Iterator<Item = &'a DrapeChoice>,
    {
        let mut takers = 0;
        let mut last = None;
        for &(n, o) in pairs {
            let (Some(rn), Some(ro)) = (rect(n.tile()), rect(o.tile())) else {
                continue;
            };
            let Some(rel) = UvTransform::relative(rn, ro) else {
                continue;
            };
            let Some(choices) = worn(n) else {
                continue;
            };
            let from = vanished.partition_point(|(m, _)| *m < o);
            let wore = vanished[from..].iter().take_while(|(m, _)| *m == o);
            let mut any = false;
            for c in choices {
                let Some((_, v)) = wore.clone().find(|(_, v)| v.layer.base() == c.layer.base())
                else {
                    continue;
                };
                let mut add: SmallVec<[Entry; 4]> = SmallVec::new();
                let mut put = |resource: ResourceId, level: u32, uv: UvTransform, since: Micros| {
                    let uv = rel.then(uv);
                    let same = add
                        .iter()
                        .any(|e| e.drape.resource == resource && e.since == since);
                    if !same && drawable(resource) {
                        add.push(Entry {
                            drape: Underlay {
                                mesh: n,
                                layer: c.layer,
                                resource,
                                level,
                                uv,
                                sea: false,
                                since,
                                over: true,
                            },
                            since,
                        });
                    }
                };
                // Its top, unless it is the taker's own picture already.
                let mapped = rel.then(v.uv);
                if !(v.resource == c.resource && same_uv(mapped, c.uv)) {
                    put(v.resource, v.level, v.uv, now);
                }
                if let Some(st) = self.stacks.get(&(o, v.layer)) {
                    for i in (0..st.under.len()).rev() {
                        let e = &st.under[i].drape;
                        put(e.resource, e.level, e.uv, st.covered_since(i));
                    }
                    for e in &st.over {
                        put(e.drape.resource, e.drape.level, e.drape.uv, e.since);
                    }
                }
                if add.is_empty() {
                    continue;
                }
                any = true;
                let st = self
                    .stacks
                    .entry((n, c.layer))
                    .or_insert_with(|| Stack::bare(c.resource, now));
                for e in add.into_iter().rev() {
                    let dup = st
                        .over
                        .iter()
                        .any(|x| x.drape.resource == e.drape.resource && x.since == e.since);
                    if !dup {
                        st.over.insert(0, e);
                    }
                }
                st.over.truncate(MAX_OVER);
            }
            if any && last != Some(n) {
                takers += 1;
                last = Some(n);
            }
        }
        takers
    }

    /// Writes the stacks into `draw` ([`DrawSet::under`]: by mesh, then
    /// layer, as the stacks are kept; under bottom first, then over newest
    /// first, as each is), and the fade's duration. Every stack's mesh is
    /// drawn: [`Self::step`] drops the others.
    pub fn dress(&self, draw: &mut DrawSet, fade: Micros) {
        draw.fade = fade;
        draw.under.clear();
        for st in self.stacks.values() {
            draw.under.extend(st.underlays());
        }
    }
}

impl Entry {
    /// The same drape, on `mesh`'s stack for `layer`.
    fn on(&self, mesh: ResourceId, layer: LayerId) -> Entry {
        Entry {
            drape: Underlay {
                mesh,
                layer,
                ..self.drape
            },
            since: self.since,
        }
    }
}

/// The deepest a walk up the parents goes looking for a swap's other side.
const SWAP_DEPTH: usize = 64;

/// The meshes that left the draw set this step paired with the drawn mesh
/// that took their ground: `(taker, gone)`, the taker an ancestor of the
/// gone mesh (a zoom-out: the parent drawn in place of its children) or a
/// descendant of it (a zoom-in: the children in place of their parent),
/// the nearest found up the parent links. Only meshes that wore a drape,
/// and takers that wear one. Sorted by taker, then gone.
fn swaps<'a, W, I>(
    vanished: &mut [(ResourceId, DrapeChoice)],
    touched: &mut Vec<ResourceId>,
    worn: &W,
    parent: &impl Fn(TileId) -> Option<TileId>,
) -> Vec<(ResourceId, ResourceId)>
where
    W: Fn(ResourceId) -> Option<I>,
    I: Iterator<Item = &'a DrapeChoice>,
{
    vanished.sort_by_key(|(m, was)| (*m, was.layer));
    touched.sort_unstable();
    touched.dedup();
    touched.retain(|m| worn(*m).is_some_and(|mut d| d.next().is_some()));
    let gone = |m: ResourceId| vanished.binary_search_by_key(&m, |(g, _)| *g).is_ok();
    let taker = |m: ResourceId| touched.binary_search(&m).is_ok();
    let up = |t: TileId| {
        std::iter::successors(parent(t), |p| parent(*p))
            .take(SWAP_DEPTH)
            .map(ResourceId::Mesh)
    };
    let mut pairs = Vec::new();
    // A zoom-in: a taker below a mesh gone.
    for &n in touched.iter() {
        if let Some(o) = up(n.tile()).find(|a| gone(*a)) {
            pairs.push((n, o));
        }
    }
    // A zoom-out: a mesh gone below a taker.
    let mut last = None;
    for &(o, _) in vanished.iter() {
        if last == Some(o) {
            continue;
        }
        last = Some(o);
        if let Some(n) = up(o.tile()).find(|a| taker(*a)) {
            pairs.push((n, o));
        }
    }
    pairs.sort_unstable();
    pairs.dedup();
    pairs
}

/// A count, saturated.
fn sat(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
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
            places(),
        )
    }

    /// No tile's place known: no swap is ever found.
    fn places() -> Quad {
        Places {
            parent: |_| None,
            rect: |_| None,
        }
    }

    /// A quadtree over the unit square, `y` southward: `(level, x, y)`.
    fn tile(l: u32, x: u64, y: u64) -> TileId {
        TileId::from_terrain(l, x, y)
    }

    fn quad_parent(t: TileId) -> Option<TileId> {
        let (l, x, y) = t.terrain_coord();
        (l > 0).then(|| tile(l - 1, x / 2, y / 2))
    }

    fn quad_rect(t: TileId) -> Option<GeoRect> {
        let (l, x, y) = t.terrain_coord();
        let size = 1.0 / f64::from(1u32 << l);
        Some(GeoRect {
            west: x as f64 * size,
            east: (x + 1) as f64 * size,
            north: 1.0 - y as f64 * size,
            south: 1.0 - (y + 1) as f64 * size,
        })
    }

    type Quad = Places<fn(TileId) -> Option<TileId>, fn(TileId) -> Option<GeoRect>>;

    fn quad() -> Quad {
        Places {
            parent: quad_parent,
            rect: quad_rect,
        }
    }

    /// `t`'s own drape at `level`, worn as is.
    fn own(t: TileId, level: u32) -> DrapeChoice {
        DrapeChoice {
            resource: ResourceId::drape(t, L, level),
            layer: L,
            level,
            need: level,
            capped: 0,
            uv: UvTransform::IDENTITY,
            sea: false,
        }
    }

    /// One step where `gone` left the draw set and `drawn` is drawn, each
    /// mesh `drawn` names touched.
    fn swap_step(
        f: &mut Fades,
        now: u64,
        gone: &[(TileId, DrapeChoice)],
        drawn: &[(TileId, DrapeChoice)],
        pressed: bool,
    ) -> FadeStep {
        for (t, c) in gone {
            f.vanish(ResourceId::Mesh(*t), *c);
        }
        for (t, _) in drawn {
            f.touch(ResourceId::Mesh(*t));
        }
        let worn: Vec<(ResourceId, [DrapeChoice; 1])> = drawn
            .iter()
            .map(|(t, c)| (ResourceId::Mesh(*t), [*c]))
            .collect();
        f.step(
            Micros(now),
            HOLD,
            pressed,
            |m| worn.iter().find(|(w, _)| *w == m).map(|(_, c)| c.iter()),
            |_| true,
            quad(),
        )
    }

    fn beside(f: &Fades, t: TileId) -> Vec<Underlay> {
        let mut d = DrawSet::default();
        f.dress(&mut d, Micros(250_000));
        d.under(ResourceId::Mesh(t), L).copied().collect()
    }

    #[test]
    fn on_a_zoom_in_each_child_wears_its_parents_picture_over_its_own() {
        let p = tile(3, 2, 1);
        let kids = [tile(4, 4, 2), tile(4, 5, 2), tile(4, 4, 3), tile(4, 5, 3)];
        let mut f = Fades::default();
        let drawn: Vec<_> = kids.iter().map(|k| (*k, own(*k, 5))).collect();
        let done = swap_step(&mut f, 1_000, &[(p, own(p, 4))], &drawn, false);
        assert_eq!((done.swapped, done.inherited), (1, 4));
        for (i, k) in kids.iter().enumerate() {
            let b = beside(&f, *k);
            assert_eq!(b.len(), 1, "{k:?}");
            let u = b[0];
            assert!(u.over, "the parent's picture fades out over the child's");
            assert_eq!(u.resource, ResourceId::drape(p, L, 4));
            assert_eq!(u.since, Micros(1_000));
            // The child's quarter of the parent's drape.
            let (dx, dy) = ((i % 2) as f64, (i / 2) as f64);
            assert_eq!(u.uv.scale, [0.5, 0.5]);
            assert_eq!(u.uv.offset, [0.5 * dx, 0.5 * dy]);
        }
        assert!(f.holds(ResourceId::drape(p, L, 4)));
        // Released at the hold, as every fade.
        swap_step(&mut f, 1_000 + HOLD.0, &[], &drawn, false);
        assert!(kids.iter().all(|k| beside(&f, *k).is_empty()));
        assert!(!f.holds(ResourceId::drape(p, L, 4)));
    }

    #[test]
    fn on_a_zoom_out_the_parent_wears_its_childrens_pictures_over_its_own() {
        let p = tile(3, 2, 1);
        let kids = [tile(4, 4, 2), tile(4, 5, 2), tile(4, 4, 3)];
        let mut f = Fades::default();
        // Three of the four children drawn: the fourth quarter shows the
        // parent's own drape, under everything.
        let gone: Vec<_> = kids.iter().map(|k| (*k, own(*k, 5))).collect();
        let done = swap_step(&mut f, 1_000, &gone, &[(p, own(p, 4))], false);
        assert_eq!((done.swapped, done.inherited), (3, 1));
        let b = beside(&f, p);
        assert_eq!(b.len(), 3);
        for u in &b {
            assert!(u.over);
            let (_, x, y) = u.resource.tile().terrain_coord();
            let (dx, dy) = ((x - 4) as f64, (y - 2) as f64);
            // The parent's square onto the child's: twice as large, shifted.
            assert_eq!(u.uv.scale, [2.0, 2.0]);
            assert_eq!(u.uv.offset, [-dx, -dy]);
        }
    }

    #[test]
    fn a_picture_handed_over_twice_keeps_its_start() {
        let p = tile(3, 2, 1);
        let k = tile(4, 4, 2);
        let g = tile(5, 8, 4);
        let mut f = Fades::default();
        swap_step(&mut f, 1_000, &[(p, own(p, 4))], &[(k, own(k, 5))], false);
        let done = swap_step(&mut f, 2_000, &[(k, own(k, 5))], &[(g, own(g, 6))], false);
        assert_eq!(done.inherited, 1);
        let b = beside(&f, g);
        let got: Vec<_> = b.iter().map(|u| (u.resource, u.since, u.over)).collect();
        assert_eq!(
            got,
            [
                (ResourceId::drape(k, L, 5), Micros(2_000), true),
                (ResourceId::drape(p, L, 4), Micros(1_000), true),
            ],
            "the child's picture, newest first, then its parent's, still fading from its own swap"
        );
        // The grandchild's quarter of the grandparent's drape.
        assert_eq!(b[1].uv.scale, [0.25, 0.25]);
    }

    #[test]
    fn a_swap_under_pressure_hands_nothing_over() {
        let p = tile(3, 2, 1);
        let k = tile(4, 4, 2);
        let mut f = Fades::default();
        let done = swap_step(&mut f, 1_000, &[(p, own(p, 4))], &[(k, own(k, 5))], true);
        assert_eq!((done.swapped, done.inherited), (1, 0));
        assert!(beside(&f, k).is_empty());
    }

    #[test]
    fn a_child_wearing_its_parents_drape_already_has_nothing_to_fade() {
        let p = tile(3, 2, 1);
        let k = tile(4, 4, 2);
        let mut f = Fades::default();
        let mut worn = own(p, 4);
        worn.uv = UvTransform {
            scale: [0.5, 0.5],
            offset: [0.0, 0.0],
        };
        let done = swap_step(&mut f, 1_000, &[(p, own(p, 4))], &[(k, worn)], false);
        assert_eq!((done.swapped, done.inherited), (1, 0));
        assert!(beside(&f, k).is_empty());
    }

    #[test]
    fn a_switch_to_the_substitute_fades() {
        let sub = LayerId(LayerId::SUBSTITUTE);
        let mut f = Fades::default();
        f.note(mesh(), choice(3));
        let worn = [DrapeChoice {
            resource: ResourceId::Drape {
                tile: TileId(1),
                layer: sub,
                level: 3,
            },
            layer: sub,
            ..choice(3)
        }];
        let done = f.step(
            Micros(0),
            HOLD,
            false,
            |m| (m == mesh()).then(|| worn.iter()),
            |_| true,
            places(),
        );
        assert_eq!((done.changed, done.switched, done.started), (1, 1, 1));
        let mut d = DrawSet::default();
        f.dress(&mut d, Micros(250_000));
        let under: Vec<_> = d.under(mesh(), sub).map(|u| u.resource).collect();
        assert_eq!(under, [dr(3)], "the layer's drape under its substitute's");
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
            places(),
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
            places(),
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
