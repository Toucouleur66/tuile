// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The step's statistics by level: what is held, drawn and selected, and
//! why each tile under its need waits.

use crate::blocked::Blocked;
use crate::decisions::{Decisions, Role};
use crate::downstream::Wants;
use crate::need::Membership;
use crate::need_state::TileNeed;
use crate::sorted::SortedMap;
use crate::state::Load;
use crate::stats::{layer_index, level_index, BudgetStats, LoadKind};
use crate::tier::Source;
use crate::types::{Class, Micros, PerClass, ResourceId, TileId};
use crate::Budget;

use super::{note_blocked, predicted, WalkedLevels};

impl Budget {
    /// The step's [`LevelStats`] and [`crate::stats::LayerStats`] that are
    /// read off its results: the copies held (kept with the ledger), the
    /// loads in flight, and — walked over the selection, the draw set and
    /// the GPU drapes — what is drawn and selected, what is under its need,
    /// and the layers' copies and drapes worn. The walk is taken again only
    /// when the step may have changed it (`quiet` false): a still view's
    /// step reads the last one's. Statistics only: not the step's work.
    pub(super) fn level_stats(
        &mut self,
        tiles: &SortedMap<TileId, TileNeed>,
        quiet: bool,
        d: &Decisions,
        wants: Wants<'_>,
        now: Micros,
        st: &mut BudgetStats,
    ) {
        if !(quiet && self.scratch.walked_levels.is_some()) {
            let walked = self.walk_levels(tiles, d, wants, now);
            self.scratch.walked_levels = Some(walked);
        }
        let Some(w) = self.scratch.walked_levels.as_ref() else {
            return;
        };
        let a = &self.arena;
        let l = &mut st.levels;
        l.gpu_tiles = *a.gpu_tiles_by_level();
        let (bytes, count) = a.cpu_by_level();
        l.decoded = *bytes;
        l.decoded_tiles = *count;
        l.selected = w.selected;
        l.drawn = w.drawn;
        l.under_need = w.under_need;
        l.blocked = w.blocked;
        for c in Class::ALL {
            for (lv, since) in w.blocked_since[c].iter().enumerate() {
                for (k, at) in since.iter().enumerate() {
                    l.blocked_oldest_ms[c][lv][k] = if w.blocked[c][lv][k] > 0 {
                        u32::try_from(now.since(*at).0 / 1_000).unwrap_or(u32::MAX)
                    } else {
                        0
                    };
                }
            }
        }
        let y = &mut st.layers;
        y.drawn = w.layer_drawn;
        let (layer_tiles, layer_bytes) = a.gpu_by_layer();
        y.gpu_tiles = *layer_tiles;
        y.gpu_bytes = *layer_bytes;
        let mut preloads = PerClass::splat(0u32);
        for &s in a.active() {
            if a.loading(s) {
                // By what wants it now: a load's rank is of the step it
                // started on, and is gone the step after — a need in flight
                // for ten steps is a need for ten steps. A load nothing
                // wants any more is no need, nor is the refresh of a copy
                // still drawn (`key_of`).
                let want = wants.get(&a.id(s));
                let refresh = a.stale_gpu(s, self.epoch(a.id(s), a.class(s)));
                let kind = if refresh {
                    LoadKind::Prefetch
                } else {
                    LoadKind::of(want.map(|w| w.urgency))
                };
                l.in_flight[a.class(s)][level_index(a.level(s))][kind.index()] += 1;
                if let Some(x) = a.id(s).layer() {
                    y.in_flight[layer_index(x)] += 1;
                }
                if want.is_some_and(predicted)
                    && matches!(
                        a.load(s),
                        Load::Loading {
                            source: Source::Network,
                            ..
                        }
                    )
                {
                    preloads[a.class(s)] += 1;
                }
            }
        }
        self.preloads_in_flight = preloads;
    }

    /// Why the tile waiting on `r` is not drawn at its need
    /// ([`crate::blocked`]): read off `r`'s state as the step leaves it.
    /// `mesh_class` is a mesh's class; `by_one`, a drape worn one level
    /// under the level wanted, which waits for its deficit's dwell before
    /// it is wanted (`tile_wants`).
    fn blocked_of(
        &self,
        r: ResourceId,
        mesh_class: Class,
        wants: Wants<'_>,
        now: Micros,
        by_one: bool,
    ) -> Blocked {
        let a = &self.arena;
        let class = self.class_of(r, mesh_class);
        let epoch = self.epoch(r, class);
        if let Some(s) = a.find(r) {
            if let Load::Loading { source, .. } = a.load(s) {
                return match source {
                    Source::Local => Blocked::FetchingStore,
                    Source::Network => Blocked::FetchingNetwork,
                    // A derivation is GPU work under way, as an upload is.
                    Source::Derived => Blocked::Uploading,
                };
            }
            if a.has_transit(s) {
                return Blocked::Uploading;
            }
            if a.gpu(s).is_some_and(|g| g.epoch == epoch) {
                return Blocked::Swap;
            }
            if a.fresh_cpu(s, epoch).is_some() {
                return Blocked::Decoded;
            }
            if a.backing_off(s, now) {
                return Blocked::Backoff;
            }
        }
        if wants.get(&r).is_none() {
            return if by_one {
                Blocked::Deferred
            } else {
                Blocked::NotRequested
            };
        }
        if self.origin_holds_back(r, class, now) {
            return Blocked::OriginDown;
        }
        Blocked::Queued
    }

    /// The walked part of [`Self::level_stats`].
    fn walk_levels(
        &mut self,
        tiles: &SortedMap<TileId, TileNeed>,
        d: &Decisions,
        wants: Wants<'_>,
        now: Micros,
    ) -> WalkedLevels {
        let mut chosen = std::mem::take(&mut self.scratch.chosen);
        let since = std::mem::take(&mut self.scratch.blocked_since);
        let mut next = std::mem::take(&mut self.scratch.blocked_next);
        next.clear();
        let mut w = WalkedLevels::default();
        let a = &self.arena;
        for (t, n) in tiles.iter() {
            if n.membership == Membership::Drawn {
                w.selected[n.need.class][level_index(n.need.level)] += 1;
                // The drape level the selection chose for each layer.
                self.drapes_of(*t, n, &mut chosen);
                for (_, level) in &chosen {
                    w.selected[Class::Drape][level_index(*level)] += 1;
                }
            }
        }
        for item in &d.draw.items {
            if let Some(s) = a.find(item.mesh) {
                w.drawn[a.class(s)][level_index(a.level(s))] += 1;
            }
            for x in &item.drapes {
                w.drawn[Class::Drape][level_index(x.level)] += 1;
                w.layer_drawn[layer_index(x.layer)] += 1;
            }
            if item.role == Role::Fallback {
                for t in item.serves.iter() {
                    if let Some(n) = tiles.get(t) {
                        let at = level_index(n.need.level);
                        w.under_need[n.need.class][at] += 1;
                        let r = ResourceId::Mesh(*t);
                        let why = self.blocked_of(r, n.need.class, wants, now, false);
                        note_blocked(&mut w, &since, &mut next, r, n.need.class, at, why, now);
                    }
                }
            }
        }
        for (k, i) in self.down.items() {
            let stats = i.item_stats();
            if i.role == Role::Exact && stats.under_levels > 0 {
                let at = level_index(stats.tile_level);
                w.under_need[Class::Drape][at] += 1;
                // The drape it waits on: its first layer worn under the
                // level decided for it, at that level.
                let t = k.tile();
                if let Some(tn) = tiles.get(&t) {
                    self.drapes_of(t, tn, &mut chosen);
                }
                let short = chosen.iter().find_map(|&(layer, n)| {
                    let worn = i.drape(layer).map(|x| x.level);
                    worn.is_none_or(|l| l < n).then_some((layer, n, worn))
                });
                let (r, by_one) = match short {
                    Some((layer, n, worn)) => (
                        ResourceId::drape(t, layer, n),
                        worn.is_some_and(|l| l.saturating_add(1) == n),
                    ),
                    None => (*k, false),
                };
                let why = self.blocked_of(r, Class::Drape, wants, now, by_one);
                note_blocked(&mut w, &since, &mut next, r, Class::Drape, at, why, now);
            }
        }
        next.sort_unstable_by_key(|e| e.0);
        next.dedup_by_key(|e| e.0);
        self.scratch.blocked_since = next;
        self.scratch.blocked_next = since;
        // The layers' GPU copies: kept by the arena (`gpu_by_layer`).

        self.scratch.chosen = chosen;
        w
    }
}
