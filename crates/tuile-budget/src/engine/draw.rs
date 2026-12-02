// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The draw set, from acknowledged resources only: each tile's imagery
//! levels, what stands in for a tile not drawable yet, and the drapes a
//! mesh wears.

use std::cmp::Reverse;

use smallvec::SmallVec;

use crate::decisions::{DrapeChoice, DrawItem, Role};
use crate::imagery::{
    drape_rank, ideal_level, needed_level, DrapeCandidate, GeoRect, LevelClamp, UvTransform,
};
use crate::need::Membership;
use crate::need_state::TileNeed;
use crate::sorted::SortedMap;
use crate::tier::{PresenceOracle, Tier};
use crate::types::{sat_u32, Class, LayerId, Policy, ResourceId, TileId};
use crate::{Budget, TileInfo};

use super::{
    layers, layers_of_need, ItemBufs, ItemStats, KeptLevels, Reach, TileSelection, DRAPES, MESH,
    PLACE, WORN,
};

impl Budget {
    /// Whether `tn` asks for drapes at its own levels this step, with
    /// imagery: drawn or blocking, or a preload of the interactive view
    /// ([`Self::preload`]): a preloaded mesh comes with its drape (E4,
    /// `docs/explorations/budget-regulator.md`). A preload's drapes are
    /// preloads too, of the tile's own urgency and score, at the level it
    /// needs once drawn, and they enter only the preload envelope
    /// (`regulator`): the chain's drapes asked at their places were a load
    /// per ancestor and per layer at the finest levels, still views that
    /// never converged (`budget_sim`), and before the envelope they were
    /// admitted to the load and refused at the delivery (#364).
    ///
    /// What a drawn tile wears while its own drape loads is asked of its
    /// parent at the present need's urgency, and only while a child needs
    /// it ([`Self::stand_ins_of`]).
    pub(crate) fn draped(&self, tn: &TileNeed) -> bool {
        tn.need.imagery.is_some()
            && (matches!(tn.membership, Membership::Drawn | Membership::Blocker)
                || self.preload(tn))
    }

    /// Whether `tn` is a preload of the interactive view: a candidate or
    /// ancestor tile above the floor. Its drape levels are the ones it
    /// needs once drawn
    /// ([`TexelFootprint::at_threshold`](crate::imagery::TexelFootprint::at_threshold)),
    /// not the ones its place asks now (an ancestor under the eye would ask
    /// the finest its terrain allows). Batch preloads meshes only: a
    /// frame's chain holds no drape back.
    pub(super) fn preload(&self, tn: &TileNeed) -> bool {
        self.cfg.policy != Policy::Batch
            && matches!(tn.membership, Membership::Candidate | Membership::Ancestor)
            && !self.is_floor(tn.need.class, tn.need.level)
    }

    /// The drapes ancestor `p` (`pn` its need) asks for as its drawn
    /// children's stand-in, into `out`: for each layer, its drape one level under the finest need of
    /// its drawn children that wear two levels or more under their need,
    /// or nothing — the pinned floor's at best, a flat colour over the
    /// ground, wherever the view turns faster than the fine drapes come.
    /// One parent's drape dresses its four children at half their
    /// resolution, a quarter of their loads. A child dressed at that level
    /// or finer (its own drape on arrival) asks nothing: a dressed view
    /// asks for no stand-in, and a coarse ancestor further up is never
    /// asked (the parent's drape is the one that comes as soon as the
    /// children's). Reads at most the four children's levels and items
    /// (the wants pass reads a drawn tile's parent again with it).
    pub(super) fn stand_ins_of(
        &self,
        p: TileId,
        pn: &TileNeed,
        tiles: &SortedMap<TileId, TileNeed>,
        out: &mut SmallVec<[ResourceId; 4]>,
    ) {
        out.clear();
        let Some(img) = pn.need.imagery.as_ref() else {
            return;
        };
        let Some(kids) = crate::held::geometric_children(p) else {
            return;
        };
        let floor = self.cfg.pinned_level.unwrap_or(0);
        for reach in layers(img) {
            let mut finest: Option<u32> = None;
            for c in kids {
                self.walk(1);
                let drawn = tiles
                    .get(&c)
                    .is_some_and(|cn| cn.membership == Membership::Drawn);
                if !drawn || self.tiles.get(&c).and_then(|i| i.parent()) != Some(p) {
                    continue;
                }
                // Its level, chosen by the levels pass.
                let Some(n) = self.imagery_prev.get(&(c, reach.layer)).map(|x| x.level) else {
                    continue;
                };
                let Some(level) = n.checked_sub(1).filter(|l| *l >= floor) else {
                    continue;
                };
                let dressed = self
                    .down
                    .drawn(ResourceId::Mesh(c))
                    .and_then(|i| i.drape(reach.layer))
                    .is_some_and(|w| w.resource.layer() == Some(reach.layer) && w.level >= level);
                if !dressed {
                    finest = Some(finest.map_or(n, |f| f.max(n)));
                }
            }
            if let Some(n) = finest {
                out.push(ResourceId::drape(p, reach.layer, n - 1));
            }
        }
    }

    /// The imagery level of each layer tile `t` asks for this step, into
    /// `out` in layer order with the level the hysteresis carries (the
    /// footprint's, the same unless a stand-in is taken), a layer listed
    /// twice at its last listing's levels. `last` holds the levels kept
    /// from the step before: `imagery_prev`, and `imagery_stood_in` (the
    /// hysteresis' level where a stand-in was worn). `asked` is set when
    /// the presence index was
    /// asked: the levels then hold for this step only.
    ///
    /// The level follows the texel footprint (relaxed with the LOD, with
    /// hysteresis). Under a relaxation (`Budget::relaxing`), when that
    /// level is held nowhere locally, a level already held (GPU, decoded,
    /// store) is taken instead if it lies within one level of the window
    /// between the relaxed and the unrelaxed need: a relaxation never sends
    /// to the network what a local tier can show (I14, I15). With none in
    /// force the level is the need's own, fetched: a held neighbour of it
    /// dresses the tile meanwhile, as for any load, and never settles in
    /// its place — else a tile stood in for stayed a level coarser than its
    /// neighbours for good. Batch takes the exact level, a function of the
    /// frame.
    /// Returns the levels the terrain's level denies the tile's imagery
    /// ([`Self::capped_of`]), read in the same pass.
    pub(crate) fn drape_levels(
        &self,
        t: TileId,
        tn: &TileNeed,
        presence: &dyn PresenceOracle,
        last: KeptLevels<'_>,
        out: &mut Vec<(LayerId, u32, u32, u32)>,
        asked: &mut bool,
    ) -> u32 {
        out.clear();
        let Some(img) = tn.need.imagery.as_ref() else {
            return 0;
        };
        let floor = self.cfg.pinned_level.unwrap_or(0);
        let batch = self.cfg.policy == Policy::Batch;
        let cap = self.cfg.imagery_cap();
        // A preload's footprint is the one it will have once drawn.
        let footprint = if self.preload(tn) {
            img.footprint.at_threshold(tn.q.sse_excess)
        } else {
            img.footprint
        };
        for reach in layers(img) {
            self.walk(1);
            let key = (t, reach.layer);
            let drape = |l| ResourceId::drape(t, reach.layer, l);
            let clamp = LevelClamp {
                floor,
                terrain_level: tn.need.level,
                over_terrain_cap: cap,
                source_max: reach.max_level,
            };
            if batch {
                let level = needed_level(None, footprint, clamp);
                out.push((reach.layer, level, level, level));
                continue;
            }
            // The hysteresis reads the footprint's last level, never a
            // stand-in worn in its place.
            let prev = last
                .1
                .get(&key)
                .copied()
                .or_else(|| last.0.get(&key).map(|p| p.level));
            let relaxed = needed_level(prev, footprint.relaxed(self.scale), clamp);
            // What the picture needs at scale 1, for the quality deficit.
            let full = needed_level(prev, footprint, clamp);
            let mut level = relaxed;
            let tier = |r: ResourceId, asked: &mut bool| {
                self.tier_asked(r, self.arena.find(r), Class::Drape, presence, asked)
            };
            if self.relaxing() && tier(drape(relaxed), asked) == Tier::Remote {
                let ceiling = tn.need.level.saturating_add(cap).min(reach.max_level);
                let lo = relaxed.min(full).saturating_sub(1).max(floor);
                let hi = relaxed.max(full).saturating_add(1).min(ceiling);
                let best = (lo..=hi)
                    .map(|l| {
                        self.walk(1);
                        let tier = tier(drape(l), asked);
                        ((tier, l.abs_diff(relaxed), Reverse(l)), l)
                    })
                    .min();
                if let Some(((tier, ..), l)) = best {
                    if tier != Tier::Remote {
                        level = l;
                    }
                }
            }
            out.push((reach.layer, level, relaxed, full));
        }
        // The layers in order, a layer listed twice in the order listed
        // (a stable sort); then the last listing's levels.
        out.sort_by_key(|e| e.0);
        out.dedup_by(|later, earlier| {
            let same = later.0 == earlier.0;
            if same {
                earlier.1 = later.1;
                earlier.2 = later.2;
                earlier.3 = later.3;
            }
            same
        });
        self.capped_of(tn)
    }

    /// The levels a step keeps for the next: the chosen ones
    /// (`imagery_prev`), and the hysteresis' own where a stand-in was worn
    /// (`imagery_stood_in`).
    pub(crate) fn kept_levels(&self) -> KeptLevels<'_> {
        (&self.imagery_prev, &self.imagery_stood_in)
    }

    /// Whether a relaxation is in force: the LOD scale above one. A local
    /// stand-in is taken for a drape level under one only
    /// (`Budget::drape_levels`). A memory pressure relaxes through the
    /// scale (its targets shrink, the scale climbs); every level is read
    /// again when the scale moves, so the stand-ins follow it.
    pub(super) fn relaxing(&self) -> bool {
        self.scale > 1_000
    }

    /// Tile `t`'s drape needs this step — each layer it asks for, in layer
    /// order, at the level chosen — when it asks for drapes; into `out`.
    pub(crate) fn drapes_of(&self, t: TileId, tn: &TileNeed, out: &mut Vec<(LayerId, u32)>) {
        out.clear();
        if !self.draped(tn) {
            return;
        }
        let Some(img) = tn.need.imagery.as_ref() else {
            return;
        };
        out.extend(layers(img).iter().map(|x| (x.layer, 0)));
        out.sort_unstable_by_key(|e| e.0);
        out.dedup_by_key(|e| e.0);
        for (layer, level) in out.iter_mut() {
            debug_assert!(
                self.imagery_prev.contains_key(&(t, *layer)),
                "a drape need's level is chosen before it is read"
            );
            *level = self.imagery_prev.get(&(t, *layer)).map_or(0, |p| p.level);
        }
    }

    /// The levels the terrain's level denies tile `tn`'s imagery, the most
    /// over its layers: how far the level the footprint alone asks (the
    /// source's deepest at most) lies above the tile's terrain level plus
    /// the imagery cap ([`DrapeChoice::capped`]). Relaxation and hysteresis
    /// play no part: it measures the ceiling, not the step.
    pub(crate) fn capped_of(&self, tn: &TileNeed) -> u32 {
        let Some(img) = tn.need.imagery.as_ref() else {
            return 0;
        };
        let ideal = ideal_level(img.footprint);
        let ceiling = tn.need.level.saturating_add(self.cfg.imagery_cap());
        layers(img)
            .iter()
            .map(|r| ideal.min(r.max_level).saturating_sub(ceiling))
            .max()
            .unwrap_or(0)
    }

    /// Whether floor tile `t` is drawable with its floor drape of every
    /// layer it wears (P1.1).
    pub(crate) fn floor_ready(&self, t: TileId, tn: &TileNeed) -> bool {
        self.drawable(ResourceId::Mesh(t))
            && tn
                .need
                .imagery
                .as_ref()
                .map(layers)
                .unwrap_or(&[])
                .iter()
                .all(|r| self.drawable(ResourceId::drape(t, r.layer, tn.need.level)))
    }

    /// The drapes `mesh` wore last step.
    fn worn_last_of(&self, mesh: ResourceId) -> impl Iterator<Item = &DrapeChoice> + '_ {
        self.down.worn(mesh)
    }

    pub(super) fn drawable(&self, r: ResourceId) -> bool {
        self.arena.find(r).is_some_and(|s| self.arena.has_gpu(s))
    }

    /// The pairs (ancestor, held tile) a held tile adds to the ancestry: for
    /// each ancestor its walk from the held tile reaches, the lowest level
    /// it passed before reaching it — `held` is a descendant of `of` exactly
    /// when that level is above `of`'s own (or `of`'s is unknown). At most
    /// 64 ancestors, the first visit of each (a cycle visits one twice).
    /// `info` gives each tile's tree position.
    pub(crate) fn chain_of(
        h: TileId,
        info: impl Fn(TileId) -> Option<TileInfo>,
        out: &mut Vec<(TileId, u32)>,
    ) {
        out.clear();
        let mut t = h;
        let mut passed = u32::MAX;
        for _ in 0..64 {
            let Some(i) = info(t) else {
                break;
            };
            let Some(p) = i.parent() else {
                break;
            };
            if !out.iter().any(|x| x.0 == p) {
                out.push((p, passed));
            }
            passed = passed.min(i.level);
            t = p;
        }
    }

    /// The held tiles below `of`, in no particular order (`held`).
    fn held_below(&self, of: TileId) -> impl Iterator<Item = TileId> + '_ {
        let target = self.tiles.get(&of).map(|i| i.level);
        self.held_under(of, |t| self.tiles.get(&t).copied())
            .filter(move |(_, passed)| target.is_none_or(|l| *passed > l))
            .map(|(h, _)| h)
    }

    /// The tile's ancestors, nearest first, as far as the budget knows them:
    /// at most 64, lazily, so a caller that stops at the first hit walks no
    /// further.
    pub(super) fn ancestors(&self, t: TileId) -> impl Iterator<Item = TileId> + '_ {
        std::iter::successors(self.tiles.get(&t).and_then(|i| i.parent()), move |p| {
            self.tiles.get(p).and_then(|i| i.parent())
        })
        .take(64)
        .inspect(|_| self.walk(1))
    }

    /// The UV mapping of `tile`'s mesh into the drapes of `x`, the tile
    /// itself (`up == 0`) or one of its ancestors: `None` when either
    /// footprint is unknown.
    fn uv_into(&self, rect: Option<GeoRect>, up: usize, x: TileId) -> Option<UvTransform> {
        if up == 0 {
            return Some(UvTransform::IDENTITY);
        }
        match (rect, self.tiles.get(&x).and_then(|i| i.rect())) {
            (Some(a), Some(b)) => UvTransform::between(a, b),
            _ => None,
        }
    }

    /// The drawable drapes of `layer`'s family on `x`, with their levels
    /// and whether each is of the other layer of the family: `layer`'s own,
    /// then its sibling's ([`LayerId::sibling`]). A tile waiting for its
    /// substitute is dressed by the source it wore, or the other way round
    /// (never black ground); without a fallback rule no substitute drape
    /// exists and the sibling's range is empty.
    fn family_drapes(
        &self,
        x: TileId,
        layer: LayerId,
    ) -> impl Iterator<Item = (ResourceId, u32, bool)> + '_ {
        self.drawable_drapes(x, layer)
            .map(|(r, l)| (r, l, false))
            .chain(
                self.drawable_drapes(x, layer.sibling())
                    .map(|(r, l)| (r, l, true)),
            )
    }

    /// The drawable drapes of `layer` on `x`, with their levels.
    fn drawable_drapes(
        &self,
        x: TileId,
        layer: LayerId,
    ) -> impl Iterator<Item = (ResourceId, u32)> + '_ {
        // Only this layer's drapes: a layer never falls back on another's
        // but its family's (`family_drapes`).
        // Those on the GPU, by level: a range of the arena's ordered index.
        let lo = ResourceId::drape(x, layer, 0);
        let hi = ResourceId::drape(x, layer, u32::MAX);
        self.arena
            .gpu_drapes(lo..=hi)
            .inspect(|_| self.walk(1))
            .filter_map(|r| match r {
                ResourceId::Drape { level, .. } => Some((r, level)),
                ResourceId::Mesh(_) | ResourceId::Sea { .. } => None,
            })
    }

    /// The drape `tile`'s mesh wears for `layer`, needed at `need`; `reach`
    /// gets the tiles read beyond the tile's own drape at `need`.
    fn best_drape_for(
        &self,
        tile: TileId,
        layer: LayerId,
        need: u32,
        reach: &mut Reach,
    ) -> Option<DrapeChoice> {
        // The tile's own drape at exactly its need is the best there is:
        // the coarsest at or above the need, and the closest owner.
        let own = ResourceId::drape(tile, layer, need);
        if self.drawable(own) {
            return Some(DrapeChoice {
                resource: own,
                layer,
                level: need,
                need,
                capped: 0,
                uv: UvTransform::IDENTITY,
                sea: self.sea_worn(own),
            });
        }
        let rect = self.tiles.get(&tile).and_then(|i| i.rect());
        // `best_drape`'s fold, walked lazily: the first of equal ranks wins,
        // and of equal ranks the wanted layer's before its sibling's.
        let mut best: Option<(DrapeCandidate, bool, ResourceId, UvTransform)> = None;
        for (up, x) in std::iter::once(tile)
            .chain(self.ancestors(tile))
            .enumerate()
        {
            reach.saw(x, PLACE | DRAPES);
            let Some(uv) = self.uv_into(rect, up, x) else {
                continue;
            };
            for (r, level, other) in self.family_drapes(x, layer) {
                let c = DrapeCandidate {
                    level,
                    up: sat_u32(up),
                };
                if best.is_none_or(|(b, bo, ..)| {
                    (drape_rank(need, c), other) < (drape_rank(need, b), bo)
                }) {
                    best = Some((c, other, r, uv));
                }
            }
            // A drape of the wanted layer at exactly the need: nothing
            // farther up ranks before it (the closer owner wins a tie), so
            // the walk ends — the same answer, fewer ancestors read.
            if best.is_some_and(|(b, other, ..)| b.level == need && !other) {
                break;
            }
        }
        best.map(|(c, _, resource, uv)| DrapeChoice {
            resource,
            layer,
            level: c.level,
            need,
            capped: 0,
            uv,
            sea: self.sea_worn(resource),
        })
    }

    /// Whether `drape`'s sea is worn with it: drawable, and the optional
    /// classes not shed.
    pub(super) fn sea_worn(&self, drape: ResourceId) -> bool {
        !self.shedding && ResourceId::sea_of(drape).is_some_and(|s| self.drawable(s))
    }

    /// Whether `tile` has any drawable drape of `layer`, on itself or an
    /// ancestor it maps into: `best_drape_for(tile, layer, _).is_some()`,
    /// stopping at the first found. `reach` gets the tile and the ancestors
    /// read when the tile's own drapes did not answer.
    fn has_drape(&self, tile: TileId, layer: LayerId, reach: &mut Reach) -> bool {
        // Its own first: they need no mapping.
        if self.family_drapes(tile, layer).next().is_some() {
            return true;
        }
        let rect = self.tiles.get(&tile).and_then(|i| i.rect());
        self.ancestors(tile).enumerate().any(|(up, x)| {
            reach.saw(x, PLACE | DRAPES);
            self.family_drapes(x, layer).next().is_some() && self.uv_into(rect, up + 1, x).is_some()
        })
    }

    /// Whether `tile`'s mesh can be drawn dressed for `layers`: each layer
    /// has a drawable drape on the tile or one of its ancestors, or — a
    /// layer switch in progress — the mesh still wears a layer it no longer
    /// needs. A mesh that cannot is not drawn: bare ground is black ground
    /// (I1, D-A1).
    fn dressable(&self, tile: TileId, layers: &[LayerId], reach: &mut Reach) -> bool {
        let missing = layers.iter().any(|l| !self.has_drape(tile, *l, reach));
        if !missing {
            return true;
        }
        // Last step's item of the tile's mesh, and the drapes it wore.
        reach.saw(tile, WORN);
        self.worn_last_of(ResourceId::Mesh(tile)).any(|d| {
            reach.saw(d.resource.tile(), DRAPES);
            !layers.contains(&d.layer) && self.drawable(d.resource)
        })
    }

    /// The meshes that stand for drawn tile `t`, at levels up to `cap`, into
    /// `out` as (mesh, role): the tile itself when drawable and dressed for
    /// the layers of `needs` (its drape needs, (layer, level)); else the
    /// finer tiles it held last step (zoom-out); else its nearest drawable,
    /// dressed ancestor. `reach` gets the tiles read beyond the tile's own
    /// mesh and drapes (the held tiles below it, read from the ancestry, are
    /// its own: a change to them reads it again). A tile drawn by nothing is
    /// lost only if it is ground (`class`, P1.1): where a 3D Tiles tile is
    /// not drawn yet, the ground under it is.
    ///
    /// Two rules of replacement (Laurent, 2026-11-24) bound "drawn as
    /// itself":
    ///
    /// - all or nothing on a refine: while its parent can stand in, a tile
    ///   is not drawn as itself unless every wanted sibling can be
    ///   ([`Self::siblings_drawable`]): the parent stands for all of them,
    ///   then gives way to all of them in one step — never two levels inside
    ///   one parent;
    /// - the fine until its replacement on a zoom-out: while finer tiles
    ///   are held under it, a tile replaces them only once it wears, for
    ///   every layer, a drape at its need ([`Self::replaces_held`]); until
    ///   then they stay, its nearest drawable ancestor standing for what
    ///   they do not cover.
    ///
    /// All or nothing applies to a refine only: a tile drawn last step is
    /// never taken back because a sibling entered the need (a view that
    /// widens or turns keeps what it drew).
    ///
    /// Neither costs ground: a tile with no parent to stand for it and its
    /// siblings is drawn as soon as it can be, and a tile with nothing held
    /// under it is drawn in whatever drape it has.
    // The selection's inputs, as each caller holds them: no struct of its
    // own for three callers.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn select_tile(
        &self,
        t: TileId,
        class: Class,
        needs: &[(LayerId, u32)],
        tiles: &SortedMap<TileId, TileNeed>,
        cap: Option<u32>,
        out: &mut Vec<(ResourceId, Role)>,
        reach: &mut Reach,
    ) -> TileSelection {
        out.clear();
        let mut sel = TileSelection::default();
        let own: SmallVec<[LayerId; 4]> = needs.iter().map(|x| x.0).collect();
        let shown = |x: TileId, reach: &mut Reach| self.shown(x, &own, cap, reach);
        // All or nothing applies to a refine: a tile drawn last step (as
        // itself or held) is never taken back for a sibling.
        let refining = !self.held_last.contains_key(&t);
        // Held back only where an ancestor can stand for what the held
        // tiles do not cover: never a hole.
        if shown(t, reach)
            && (!refining || self.siblings_drawable(t, &own, tiles, cap, reach))
            && (!self
                .held_below(t)
                .fold(false, |any, h| shown(h, reach) | any)
                || self.replaces_held(t, needs, reach)
                || !self.ancestors(t).any(|a| shown(a, reach)))
        {
            out.push((ResourceId::Mesh(t), Role::Exact));
            sel.exact = true;
            return sel;
        }
        let mut held = false;
        for h in self.held_below(t) {
            if shown(h, reach) {
                out.push((ResourceId::Mesh(h), Role::Held));
                held = true;
            }
        }
        sel.held = held;
        let anc = self.ancestors(t).find(|a| shown(*a, reach));
        if let Some(a) = anc {
            out.push((ResourceId::Mesh(a), Role::Fallback));
            let level = |x: TileId| self.tiles.get(&x).map_or(0, |i| i.level);
            sel.depth = level(t).saturating_sub(level(a));
            sel.fallback = !held;
        } else {
            sel.lost = !held && class.is_ground();
        }
        // By mesh: an entry once (a cycle could name a tile twice).
        out.sort_unstable();
        out.dedup();
        sel
    }

    /// Whether `x` can be drawn, up to level `cap`: its mesh drawable and
    /// dressed for `layers`. `reach` gets what it read.
    fn shown(&self, x: TileId, layers: &[LayerId], cap: Option<u32>, reach: &mut Reach) -> bool {
        reach.saw(x, PLACE | MESH | DRAPES);
        let level = self.tiles.get(&x).map_or(0, |i| i.level);
        cap.is_none_or(|c| level <= c)
            && self.drawable(ResourceId::Mesh(x))
            && self.dressable(x, layers, reach)
    }

    /// All or nothing on a refine: whether drawn tile `t` may be drawn as
    /// itself as far as its siblings tell — its parent cannot stand in
    /// (not drawn last step, not drawable and dressed for `layers`, or not
    /// the quadtree's), or
    /// every sibling the need wants drawn can be drawn too. A 3D Tiles
    /// tile, whose siblings no quadtree names, is not held back. `reach`
    /// gets the parent and the siblings read; a sibling's need is read
    /// again through the selection pass (`downstream`: the siblings of a
    /// tile named for its shape, place or membership are read again).
    fn siblings_drawable(
        &self,
        t: TileId,
        layers: &[LayerId],
        tiles: &SortedMap<TileId, TileNeed>,
        cap: Option<u32>,
        reach: &mut Reach,
    ) -> bool {
        let Some(p) = self.tiles.get(&t).and_then(|i| i.parent()) else {
            return true;
        };
        if crate::held::geometric_parent(t) != Some(p) {
            return true;
        }
        let Some(kids) = crate::held::geometric_children(p) else {
            return true;
        };
        // The parent stays (Laurent's words): it holds its children back
        // only while it is drawn — a parent no longer on screen is not
        // brought back for them.
        if !self.held_last.contains_key(&p) || !self.shown(p, layers, cap, reach) {
            return true;
        }
        kids.into_iter().filter(|s| *s != t).all(|s| {
            self.walk(1);
            let Some(tn) = tiles
                .get(&s)
                .filter(|tn| tn.membership == Membership::Drawn)
            else {
                return true;
            };
            if self.tiles.get(&s).and_then(|i| i.parent()) != Some(p) {
                return true;
            }
            let own: SmallVec<[LayerId; 4]> = if self.draped(tn) {
                tn.need
                    .imagery
                    .as_ref()
                    .map(layers_of_need)
                    .unwrap_or_default()
            } else {
                SmallVec::new()
            };
            self.shown(s, &own, cap, reach)
        })
    }

    /// The fine until its replacement: whether drawn tile `t` wears, for
    /// every layer of `needs`, a drawable drape at its need or finer — on
    /// itself or an ancestor, the drape `best_drape_for` would choose — so
    /// that it may replace the finer tiles held under it. `reach` gets the
    /// ancestors read.
    fn replaces_held(&self, t: TileId, needs: &[(LayerId, u32)], reach: &mut Reach) -> bool {
        needs.iter().all(|&(layer, n)| {
            self.best_drape_for(t, layer, n, reach)
                .is_some_and(|d| d.level >= n)
        })
    }

    /// The draw item of `mesh`, drawn for `run` — (tile served, role) by
    /// tile, at least one — into `out` (its buffers reused), with what it
    /// adds to the step's statistics. `drapes` gives a served tile's drape
    /// needs, and the levels the terrain denies its imagery
    /// ([`Self::capped_of`]), told to every drape chosen (the most over the
    /// tiles served). `reach` gets what it read beyond its own tile's drapes at the
    /// levels needed (an ancestor's drapes; its own last item, in a layer
    /// switch).
    pub(crate) fn build_item(
        &self,
        mesh: ResourceId,
        run: &[(TileId, Role)],
        drapes: impl Fn(TileId, &mut Vec<(LayerId, u32)>) -> u32,
        reach: &mut Reach,
        bufs: &mut ItemBufs,
        out: &mut DrawItem,
    ) -> ItemStats {
        self.walk(run.len());
        let role = run.iter().map(|x| x.1).min().unwrap_or(Role::Exact);
        out.mesh = mesh;
        out.role = role;
        out.serves.clear();
        out.serves.extend(run.iter().map(|x| x.0));
        out.serves.dedup();
        let tile = mesh.tile();
        // The level each layer is needed at: the tile's own need when
        // exact; a held tile keeps its own last level; a fallback dresses
        // for the finest of the tiles it serves.
        let ItemBufs { needs, own } = bufs;
        needs.clear();
        let mut capped = 0;
        for s in &out.serves {
            capped = capped.max(drapes(*s, own));
            for (layer, n) in own.iter() {
                match needs.binary_search_by_key(layer, |x| x.0) {
                    Ok(i) => needs[i].1 = needs[i].1.max(*n),
                    Err(i) => needs.insert(i, (*layer, *n)),
                }
            }
        }
        if role == Role::Held {
            for (layer, n) in needs.iter_mut() {
                if let Some(p) = self.imagery_prev.get(&(tile, *layer)) {
                    *n = p.level;
                }
            }
        }
        let needed = |l: LayerId| needs.iter().any(|x| x.0 == l);
        let chosen = &mut out.drapes;
        chosen.clear();
        chosen.extend(
            needs
                .iter()
                .filter_map(|(layer, n)| self.best_drape_for(tile, *layer, *n, reach)),
        );
        if chosen.len() < needs.len() {
            // A layer switch in progress: a layer the tiles now ask for
            // is drawable nowhere yet, so the layers this mesh wore last
            // step and no longer needs stay worn until it is.
            reach.saw(tile, WORN);
            for old in self.worn_last_of(mesh) {
                reach.saw(old.resource.tile(), DRAPES);
                if !needed(old.layer) && self.drawable(old.resource) {
                    chosen.push(*old);
                }
            }
            // One drape per layer: an unstable sort is the stable one.
            chosen.sort_unstable_by_key(|d| d.layer);
        }
        for c in chosen.iter_mut() {
            c.capped = capped;
        }
        // Bare: a layer the tiles need is worn by no drape, and no old
        // layer stands in for it during a switch.
        let missing = needs
            .iter()
            .any(|(l, _)| !chosen.iter().any(|d| d.layer == *l));
        let switching = chosen.iter().any(|d| !needed(d.layer));
        let mut stats = ItemStats {
            bare: missing && !switching,
            underdraped: false,
            under_levels: 0,
            over_levels: 0,
            tile_level: self.tiles.get(&tile).map(|i| i.level).unwrap_or(0),
        };
        if role == Role::Exact {
            stats.underdraped = needs.iter().any(|(layer, n)| {
                !chosen
                    .iter()
                    .any(|d| d.layer == *layer && d.level.abs_diff(*n) <= 1)
            });
            // The deficit: each layer's worn level against the level the
            // step decided for it (what the decided level is short of the
            // unrelaxed need is counted apart, `imagery_short`). A layer
            // worn by nothing is bare, not a deficit.
            let (mut under, mut over) = (0u32, 0u32);
            for (layer, n) in needs.iter() {
                if let Some(d) = chosen.iter().find(|d| d.layer == *layer) {
                    under = under.saturating_add(n.saturating_sub(d.level));
                    over = over.saturating_add(d.level.saturating_sub(*n));
                }
            }
            stats.under_levels = u16::try_from(under).unwrap_or(u16::MAX);
            stats.over_levels = u16::try_from(over).unwrap_or(u16::MAX);
        }
        stats
    }
}
