// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The waits of the lifecycle (`docs/23-flight-bench.md` §3.6) and the
//! download delay they make (§3.7, item 2).
//!
//! A resource enters the need at a step whose `/budget/need` lists it after
//! a step that did not: a mesh when its tile is listed, a drape
//! `drape/<tile>/<layer>/<level>` when its tile is listed and that tile's
//! drapes reach `level` on `layer` (the wait is the one for the deepest
//! level wanted, the drape the view asks for). A step without a need
//! message keeps the last one. The wait ends at the first drawn frame whose
//! draw set (the last `/budget/draw` at or before the frame's
//! `/budget/frame` `generation`) holds the resource in an item drawn
//! `exact`; a resource leaving the need before that ends its wait never
//! drawn, as does the end of the run. Attempts and cancels inside a wait do
//! not split it: the wait is read from the need and the draws alone.

use std::collections::{BTreeMap, BTreeSet};

use super::read::{Draw, Read};

/// One wait: a resource wanted, from when, and until its exact draw.
#[derive(Debug, Clone, PartialEq)]
pub struct Wait {
    pub resource: String,
    /// The tile's level, from its id (level at bit 54).
    pub level: u64,
    /// The tile was `present` in the need when the wait began.
    pub present_first: bool,
    /// µs since the run's origin.
    pub began_us: i64,
    /// µs since the run's origin of the first exact draw, if any.
    pub drawn_us: Option<i64>,
    /// µs since the run's origin when it left the need undrawn.
    pub left_us: Option<i64>,
}

/// What one drawn frame shows of the waits: the present view's waits open
/// at the frame, their count and the longest.
#[derive(Debug, Clone, PartialEq)]
pub struct AtFrame {
    pub waiting: u64,
    pub longest_s: f64,
    pub longest: Option<String>,
}

/// The level of a tile id spelled in 16 hex digits.
pub fn tile_level(hex: &str) -> Option<u64> {
    u64::from_str_radix(hex, 16).ok().map(|id| id >> 54)
}

/// The resources a need wants, with their tile's `present`.
fn wanted(need: &super::read::Need) -> BTreeMap<String, (u64, bool)> {
    let mut out = BTreeMap::new();
    for tile in &need.tiles {
        let level = tile_level(&tile.tile).unwrap_or(0);
        out.insert(format!("mesh/{}", tile.tile), (level, tile.present));
        for (layer, max_level) in &tile.drapes {
            out.insert(
                format!("drape/{}/{layer}/{max_level}", tile.tile),
                (level, tile.present),
            );
        }
    }
    out
}

/// The draw set in force at `generation`.
fn draw_set(draws: &[Draw], generation: u64) -> Option<&Draw> {
    let at = draws.partition_point(|d| d.step <= generation);
    at.checked_sub(1).map(|i| &draws[i])
}

/// The resources a draw set holds in items drawn `exact`.
fn exact(draw: &Draw) -> BTreeSet<&str> {
    draw.items
        .iter()
        .filter(|i| i.role == "exact")
        .flat_map(|i| std::iter::once(i.mesh.as_str()).chain(i.drapes.iter().map(String::as_str)))
        .collect()
}

/// Every drawn frame's time, µs since the origin: its `/budget/frame`
/// `now_us`, else the last need or draw message at or before its step.
pub fn frame_times(read: &Read) -> Vec<Option<i64>> {
    let origin = read.origin_us.unwrap_or(0);
    let by_step: BTreeMap<u64, i64> = read
        .frames
        .iter()
        .filter_map(|f| f.now_us.map(|t| (f.step, t - origin)))
        .collect();
    let mut steps: BTreeMap<u64, i64> = BTreeMap::new();
    for n in &read.needs {
        steps.insert(n.step, n.now_us - origin);
    }
    for d in &read.draws {
        steps.entry(d.step).or_insert(d.now_us - origin);
    }
    read.pace
        .iter()
        .map(|p| {
            by_step
                .get(&p.step)
                .copied()
                .or_else(|| steps.range(..=p.step).next_back().map(|(_, t)| *t))
        })
        .collect()
}

/// The waits of a session, in the order they began.
pub fn waits(read: &Read, times: &[Option<i64>]) -> Vec<Wait> {
    let origin = read.origin_us.unwrap_or(0);
    let generation: BTreeMap<u64, u64> =
        read.frames.iter().map(|f| (f.step, f.generation)).collect();
    // Events in time: a need changing at a step, or a frame drawn.
    enum Event<'a> {
        Need(&'a super::read::Need),
        Frame(usize),
    }
    let mut events: Vec<(i64, u8, Event)> = Vec::new();
    for n in &read.needs {
        events.push((n.now_us - origin, 0, Event::Need(n)));
    }
    for (index, t) in times.iter().enumerate() {
        if let Some(t) = t {
            events.push((*t, 1, Event::Frame(index)));
        }
    }
    events.sort_by_key(|(t, order, _)| (*t, *order));
    let mut open: BTreeMap<String, usize> = BTreeMap::new();
    let mut all: Vec<Wait> = Vec::new();
    for (t, _, event) in events {
        match event {
            Event::Need(need) => {
                let now = wanted(need);
                for (resource, index) in std::mem::take(&mut open) {
                    if now.contains_key(&resource) {
                        open.insert(resource, index);
                    } else {
                        all[index].left_us = Some(t);
                    }
                }
                for (resource, (level, present)) in now {
                    if !open.contains_key(&resource) {
                        open.insert(resource.clone(), all.len());
                        all.push(Wait {
                            resource,
                            level,
                            present_first: present,
                            began_us: t,
                            drawn_us: None,
                            left_us: None,
                        });
                    }
                }
            }
            Event::Frame(index) => {
                let Some(draw) = read
                    .pace
                    .get(index)
                    .and_then(|p| generation.get(&p.step))
                    .and_then(|g| draw_set(&read.draws, *g))
                else {
                    continue;
                };
                let drawn = exact(draw);
                open.retain(|resource, at| {
                    if drawn.contains(resource.as_str()) {
                        all[*at].drawn_us = Some(t);
                        false
                    } else {
                        true
                    }
                });
            }
        }
    }
    all
}

/// The present view's waits open at each drawn frame.
pub fn at_frames(waits: &[Wait], times: &[Option<i64>]) -> Vec<AtFrame> {
    times
        .iter()
        .map(|t| {
            let mut at = AtFrame {
                waiting: 0,
                longest_s: 0.0,
                longest: None,
            };
            let Some(t) = *t else {
                return at;
            };
            for w in waits.iter().filter(|w| w.present_first) {
                let ended = w.drawn_us.or(w.left_us);
                if w.began_us <= t && ended.is_none_or(|e| e > t) {
                    at.waiting += 1;
                    let s = (t - w.began_us) as f64 / 1e6;
                    if at.longest.is_none() || s > at.longest_s {
                        at.longest_s = s;
                        at.longest = Some(w.resource.clone());
                    }
                }
            }
            at
        })
        .collect()
}

/// The `q` quantile, nearest rank, of sorted values.
pub fn quantile(sorted: &[f64], q: f64) -> Option<f64> {
    if sorted.is_empty() {
        return None;
    }
    let rank = (q * sorted.len() as f64).ceil().max(1.0) as usize;
    sorted.get(rank.min(sorted.len()) - 1).copied()
}

/// The summary's `download_delay` figure.
pub fn figure(waits: &[Wait]) -> serde_json::Value {
    let present: Vec<&Wait> = waits.iter().filter(|w| w.present_first).collect();
    let delay = |w: &&Wait| w.drawn_us.map(|d| (d - w.began_us) as f64 / 1e6);
    let mut all: Vec<f64> = present.iter().filter_map(delay).collect();
    all.sort_by(f64::total_cmp);
    let mut per_level: BTreeMap<u64, Vec<f64>> = BTreeMap::new();
    for w in &present {
        if let Some(d) = delay(w) {
            per_level.entry(w.level).or_default().push(d);
        }
    }
    let per_level: serde_json::Map<String, serde_json::Value> = per_level
        .into_iter()
        .map(|(level, mut v)| {
            v.sort_by(f64::total_cmp);
            (
                level.to_string(),
                serde_json::json!({
                    "p50_s": quantile(&v, 0.5),
                    "p95_s": quantile(&v, 0.95),
                    "count": v.len(),
                }),
            )
        })
        .collect();
    serde_json::json!({
        "p95_s": quantile(&all, 0.95),
        "p50_s": quantile(&all, 0.5),
        "max_s": all.last(),
        "never_drawn": present.iter().filter(|w| w.drawn_us.is_none()).count(),
        "waits": present.len(),
        "per_level": per_level,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tile_id_holds_its_level_at_bit_54() {
        assert_eq!(
            tile_level(&format!("{:016x}", 7u64 << 54 | 5 << 27 | 3)),
            Some(7)
        );
        assert_eq!(tile_level("zz"), None);
    }

    #[test]
    fn the_nearest_rank_quantile() {
        let v = [1.0, 2.0, 3.0, 4.0];
        assert_eq!(quantile(&v, 0.5), Some(2.0));
        assert_eq!(quantile(&v, 0.95), Some(4.0));
        assert_eq!(quantile(&v, 0.0), Some(1.0));
        assert_eq!(quantile(&[], 0.5), None);
    }
}
