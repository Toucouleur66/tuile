// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The tiles of a baked layer: which are tried, in what order, which were
//! made, and how far each level lies from the deepest.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Mutex;

use tuile_terrain::{AvailabilityRange, GeoRect, TileCoord};

use crate::bake::parallel;

/// The least and greatest heights of some ground, metres.
pub(super) type HeightRange = (f32, f32);

/// Makes a tile whose header spans the heights beneath it too, and says the
/// range it spans; `None` for a tile it did not make.
pub(super) type Make<'a> =
    dyn Fn(TileCoord, Option<HeightRange>) -> Result<Option<HeightRange>, String> + Sync + 'a;

/// The tiles tried: at each level, those lying wholly inside the bounds.
pub(super) struct Pyramid {
    rect: GeoRect,
    /// The levels that have one, shallowest first.
    levels: Vec<(u32, AvailabilityRange)>,
}

impl Pyramid {
    /// `None` when no tile of `min..=max` fits inside `rect`.
    pub(super) fn within(rect: GeoRect, min: u32, max: u32) -> Option<Self> {
        let levels: Vec<_> = (min..=max)
            .filter_map(|level| Some((level, AvailabilityRange::within(rect, level)?)))
            .collect();
        (!levels.is_empty()).then_some(Self { rect, levels })
    }

    fn shallowest(&self) -> u32 {
        self.levels.first().map_or(0, |(level, _)| *level)
    }

    fn deepest(&self) -> u32 {
        self.levels.last().map_or(0, |(level, _)| *level)
    }

    fn holds(&self, c: TileCoord) -> bool {
        self.levels
            .iter()
            .any(|(level, r)| *level == c.level && r.contains(c.x, c.y))
    }

    /// Makes every tile, the ones beneath a tile before it, on `jobs`
    /// threads: `make` is told the heights they span.
    ///
    /// Memory holds one path of the tree a thread, and one range for each
    /// tile of the level the threads share the work at.
    pub(super) fn walk(&self, jobs: usize, make: &Make<'_>) -> Result<Missing, String> {
        let missing = Missing::default();
        let shared = self.shared_level(jobs);
        let mut below = self.each(shared, jobs, &|c| self.subtree(c, make, &missing))?;
        for level in (self.shallowest()..shared).rev() {
            below = self.each(level, jobs, &|c| {
                let beneath = union(c.children().iter().map(|k| below.get(k).copied()));
                self.tile(c, beneath, make, &missing)
            })?;
        }
        Ok(missing)
    }

    /// The level whose tiles are the threads' units of work: the first with
    /// several for each.
    fn shared_level(&self, jobs: usize) -> u32 {
        let enough = 8 * jobs.max(1) as u64;
        (self.shallowest()..self.deepest())
            .find(|&l| self.touched(l).is_some_and(|r| r.count() >= enough))
            .unwrap_or(self.deepest())
    }

    /// The tiles of `level` with anything of the bounds in them: those of
    /// the layer, and those above some of its finer tiles only.
    fn touched(&self, level: u32) -> Option<AvailabilityRange> {
        AvailabilityRange::covering(self.rect, level)
    }

    /// `work` on every tile of `level`, and what each found beneath itself.
    fn each(
        &self,
        level: u32,
        jobs: usize,
        work: &(dyn Fn(TileCoord) -> Result<Option<HeightRange>, String> + Sync),
    ) -> Result<HashMap<TileCoord, HeightRange>, String> {
        let Some(r) = self.touched(level) else {
            return Ok(HashMap::new());
        };
        let found = Mutex::new(HashMap::new());
        let across = r.end_x - r.start_x + 1;
        let count = usize::try_from(r.count()).map_err(|e| e.to_string())?;
        parallel(count, jobs, &|i| {
            let i = i as u64;
            let c = TileCoord::new(level, r.start_x + i % across, r.start_y + i / across);
            if let Some(range) = work(c)? {
                found.lock().expect("found").insert(c, range);
            }
            Ok(())
        })?;
        Ok(found.into_inner().expect("found"))
    }

    fn subtree(
        &self,
        c: TileCoord,
        make: &Make<'_>,
        missing: &Missing,
    ) -> Result<Option<HeightRange>, String> {
        if AvailabilityRange::covering(self.rect, c.level).is_none_or(|r| !r.contains(c.x, c.y)) {
            return Ok(None);
        }
        let mut beneath = None;
        if c.level < self.deepest() {
            for child in c.children() {
                beneath = union([beneath, self.subtree(child, make, missing)?]);
            }
        }
        self.tile(c, beneath, make, missing)
    }

    fn tile(
        &self,
        c: TileCoord,
        beneath: Option<HeightRange>,
        make: &Make<'_>,
        missing: &Missing,
    ) -> Result<Option<HeightRange>, String> {
        if !self.holds(c) {
            return Ok(beneath);
        }
        let made = make(c, beneath)?;
        if made.is_none() {
            missing.note(c);
        }
        Ok(made.or(beneath))
    }

    /// `available[level]`, as a `layer.json` lists it, without what is
    /// missing.
    pub(super) fn available(&self, missing: &Missing) -> Vec<Vec<AvailabilityRange>> {
        let mut out = vec![Vec::new(); self.deepest() as usize + 1];
        for (level, range) in &self.levels {
            out[*level as usize] = missing.cut_from(*level, *range);
        }
        out
    }
}

fn union(ranges: impl IntoIterator<Item = Option<HeightRange>>) -> Option<HeightRange> {
    ranges
        .into_iter()
        .flatten()
        .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
}

/// The tiles tried and not made: a hole in the survey reaches them.
#[derive(Default)]
pub(super) struct Missing {
    /// By level and row, the columns.
    tiles: Mutex<BTreeMap<(u32, u64), BTreeSet<u64>>>,
}

impl Missing {
    fn note(&self, c: TileCoord) {
        let mut tiles = self.tiles.lock().expect("missing");
        tiles.entry((c.level, c.y)).or_default().insert(c.x);
    }

    pub(super) fn count(&self) -> u64 {
        let tiles = self.tiles.lock().expect("missing");
        tiles.values().map(|row| row.len() as u64).sum()
    }

    /// `range` without its missing tiles: rectangles that do not overlap,
    /// rows of the same runs taken together.
    fn cut_from(&self, level: u32, range: AvailabilityRange) -> Vec<AvailabilityRange> {
        let tiles = self.tiles.lock().expect("missing");
        let mut out: Vec<AvailabilityRange> = Vec::new();
        // The last row's rectangles, still open: `out[open..]`.
        let mut open = 0;
        for y in range.start_y..=range.end_y {
            let runs = runs(range, tiles.get(&(level, y)));
            let goes_on = y > range.start_y
                && out[open..]
                    .iter()
                    .map(|r| (r.start_x, r.end_x))
                    .eq(runs.iter().copied());
            if goes_on {
                out[open..].iter_mut().for_each(|r| r.end_y = y);
                continue;
            }
            open = out.len();
            out.extend(runs.into_iter().map(|(start_x, end_x)| AvailabilityRange {
                start_x,
                start_y: y,
                end_x,
                end_y: y,
            }));
        }
        out
    }
}

/// The runs of columns of `range` that `missing` leaves.
fn runs(range: AvailabilityRange, missing: Option<&BTreeSet<u64>>) -> Vec<(u64, u64)> {
    let mut out = Vec::new();
    let mut from = range.start_x;
    for &x in missing.into_iter().flatten() {
        if x > from {
            out.push((from, x - 1));
        }
        from = x + 1;
    }
    if from <= range.end_x {
        out.push((from, range.end_x));
    }
    out
}

/// How far a level's surface lies from the deepest one's, metres, over the
/// tiles baked: what a client sees move when it goes down to it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Departure {
    pub level: u32,
    /// 95 % of the ground is nearer, within a sixteenth.
    pub p95_m: f64,
    pub max_m: f64,
}

/// Departures counted by size, so that a level of millions of tiles costs a
/// few hundred counts, the same whatever order they come in.
pub(super) struct Departures {
    levels: Mutex<BTreeMap<u32, Tally>>,
}

struct Tally {
    counts: Vec<u64>,
    max: f64,
}

/// Classes to a doubling, and the smallest departure told from none.
const PER_DOUBLING: f64 = 12.0;
const SMALLEST_M: f64 = 1e-3;
const CLASSES: usize = 320;

impl Departures {
    pub(super) fn new() -> Self {
        Self {
            levels: Mutex::new(BTreeMap::new()),
        }
    }

    pub(super) fn add(&self, level: u32, departures: &[f64]) {
        let mut levels = self.levels.lock().expect("departures");
        let tally = levels.entry(level).or_insert_with(|| Tally {
            counts: vec![0; CLASSES],
            max: 0.0,
        });
        for d in departures {
            let class = (d.max(SMALLEST_M) / SMALLEST_M).log2() * PER_DOUBLING;
            tally.counts[(class.ceil() as usize).min(CLASSES - 1)] += 1;
            tally.max = tally.max.max(*d);
        }
    }

    pub(super) fn by_level(&self) -> Vec<Departure> {
        let levels = self.levels.lock().expect("departures");
        levels
            .iter()
            .map(|(level, tally)| Departure {
                level: *level,
                p95_m: tally.p95().min(tally.max),
                max_m: tally.max,
            })
            .collect()
    }
}

impl Tally {
    /// The upper edge of the class the 95th hundredth falls in.
    fn p95(&self) -> f64 {
        let total: u64 = self.counts.iter().sum();
        let mut left = total - total / 20;
        for (class, count) in self.counts.iter().enumerate() {
            if left <= *count {
                return SMALLEST_M * (class as f64 / PER_DOUBLING).exp2();
            }
            left -= count;
        }
        self.max
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Cut around its holes, a range lists every tile left once, and no
    /// other.
    #[test]
    fn a_range_cut_around_its_holes_lists_what_is_left_once() {
        let range = AvailabilityRange {
            start_x: 10,
            start_y: 5,
            end_x: 17,
            end_y: 11,
        };
        let missing = Missing::default();
        let holes = [
            (10, 5),
            (12, 7),
            (13, 7),
            (12, 8),
            (13, 8),
            (17, 11),
            (10, 10),
        ];
        for (x, y) in holes {
            missing.note(TileCoord::new(9, x, y));
        }
        missing.note(TileCoord::new(8, 11, 6));
        let left = missing.cut_from(9, range);
        for x in 9..=18 {
            for y in 4..=12 {
                let times = left.iter().filter(|r| r.contains(x, y)).count();
                let held = range.contains(x, y) && !holes.contains(&(x, y));
                assert_eq!(times, usize::from(held), "{x},{y}: {left:?}");
            }
        }
        assert!(left.len() < 12, "rows alike are taken together: {left:?}");
        assert_eq!(missing.count(), 8);
        assert_eq!(Missing::default().cut_from(9, range), vec![range]);
    }

    #[test]
    fn a_level_s_departure_is_the_size_most_of_it_stays_under() {
        let departures = Departures::new();
        let sizes: Vec<f64> = (1..=1000).map(|k| f64::from(k) * 0.01).collect();
        let (a, b) = sizes.split_at(300);
        departures.add(12, b);
        departures.add(12, a);
        let found = departures.by_level();
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].level, found[0].max_m), (12, 10.0));
        assert!((9.5..9.5 * 1.0625).contains(&found[0].p95_m), "{found:?}");
    }
}
