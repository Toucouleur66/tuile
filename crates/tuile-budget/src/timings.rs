// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Where a load's time goes, and how fast the need arrives (M1 of
//! `docs/explorations/budget-preload-by-expected-value.md`): measures only.
//!
//! A load's life is three waits:
//!
//! - **queue**: from the step a resource is first ranked for a load (and
//!   not started) to the step `decide` starts it. The engine keeps this
//!   clock (`QueueClock`) beside its decisions and hands the result out in
//!   [`Decisions::timings`](crate::Decisions) — statistics, out of the
//!   decisions' digest, never read back by `decide`;
//! - **service**: from the start to the host's `on_loaded`, the fetch and
//!   the decode together as the budget sees them (the fetchers' own
//!   `tuile_tiles_fetch_seconds{source}` takes the transfer out of it: the
//!   rest is the decode and the hand-off);
//! - **upload**: from `on_loaded` to `on_drawable`: the wait for a delivery
//!   credit and the upload itself.
//!
//! The meter follows the second and third from the step's events
//! (`TimingTracker`); like the waits of [`crate::waits`], it observes and
//! decides nothing. All times are the steps' own (`StepRecord::now`), so a
//! wait has the resolution of a step, and the same code measures in a
//! browser, which has no clock of its own.
//!
//! The arrival rate of the need is counted where a resource first appears
//! as a load to start, by class and kind (need or prefetch): the input of
//! the reserve's sizing by Little's law (`L = λ·W`).

use hashbrown::HashMap;

use crate::decisions::Decisions;
use crate::observe::BudgetEvent;
use crate::stats::{level_index, LoadKind, LATENCY_BUCKETS, LEVELS};
use crate::tier::Source;
use crate::types::{Class, Generation, Micros, PerClass, ResourceId};

/// One load's wait in the queue, as the step that started it saw it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueueWait {
    /// What was started.
    pub resource: ResourceId,
    /// The generation of the load.
    pub gen: Generation,
    /// Its class.
    pub class: Class,
    /// Its level (the drape's own, for a drape).
    pub level: u32,
    /// Where it reads from.
    pub source: Source,
    /// The present need's (`true`) or a preload's (`false`) at the start.
    pub need: bool,
    /// How long it waited: for a need, since it became one; for a preload,
    /// since it was first ranked. `None` when the clock never saw it ranked
    /// (it is then left out of the queue's histogram).
    pub wait: Option<Micros>,
}

/// The step's timing statistics: out of the decisions' digest.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Timings {
    /// The loads the step started, with their wait in the queue.
    pub queue_waits: Vec<QueueWait>,
    /// Resources first ranked for a load this step, by kind
    /// ([`LoadKind`]) and class. A preload that becomes the need counts
    /// again, as a need.
    pub arrivals: [PerClass<u32>; LoadKind::COUNT],
}

impl Timings {
    pub(crate) fn clear(&mut self) {
        self.queue_waits.clear();
        self.arrivals = [PerClass::splat(0); 2];
    }
}

#[derive(Clone, Copy, Debug)]
struct Entry {
    first: u64,
    /// `NO_NEED` until the resource is the need.
    need_since: u64,
}

const NO_NEED: u64 = u64::MAX;

/// The engine's clock of the queue: when each resource ranked for a load
/// first was, and when it became the need. Kept beside the decisions, read
/// by none, and event-driven: it is touched where the engine's work set
/// changes (`update_jobs`), not walked every step.
#[derive(Clone, Debug)]
pub(crate) struct QueueClock {
    map: HashMap<ResourceId, Entry, foldhash::fast::FixedState>,
    /// The arrivals since the last [`QueueClock::drain`].
    arrivals: [PerClass<u32>; 2],
}

impl Default for QueueClock {
    fn default() -> Self {
        QueueClock {
            map: HashMap::with_hasher(foldhash::fast::FixedState::with_seed(0x71e5_a11e)),
            arrivals: [PerClass::splat(0); 2],
        }
    }
}

impl QueueClock {
    /// `r` is ranked for a load and not started: new ones start their
    /// clock and are counted as arrivals; a preload that is now the need
    /// starts its need clock and counts again.
    pub(crate) fn ranked(&mut self, now: Micros, r: ResourceId, class: Class, need: bool) {
        match self.map.get_mut(&r) {
            Some(e) => {
                if need && e.need_since == NO_NEED {
                    e.need_since = now.0;
                    self.arrivals[LoadKind::Need.index()][class] += 1;
                }
            }
            None => {
                self.map.insert(
                    r,
                    Entry {
                        first: now.0,
                        need_since: if need { now.0 } else { NO_NEED },
                    },
                );
                self.arrivals[LoadKind::needed(need).index()][class] += 1;
            }
        }
    }

    /// `r` is not ranked for a load any more (started elsewhere, loaded,
    /// no longer wanted): its clock is over.
    pub(crate) fn left(&mut self, r: &ResourceId) {
        self.map.remove(r);
        self.shrink();
    }

    /// A burst of work does not keep its room once it is done.
    fn shrink(&mut self) {
        if self.map.is_empty() && self.map.capacity() > 32 {
            self.map = Self::default().map;
        } else if self.map.capacity() > 4 * self.map.len() + 64 {
            self.map.shrink_to(2 * self.map.len() + 32);
        }
    }

    /// The step's arrivals, handed out.
    pub(crate) fn drain(&mut self, t: &mut Timings) {
        t.arrivals = std::mem::replace(&mut self.arrivals, [PerClass::splat(0); 2]);
    }

    /// The resource starts: how long it waited, and its clock is over.
    pub(crate) fn started(&mut self, now: Micros, r: &ResourceId, need: bool) -> Option<Micros> {
        let e = self.map.remove(r)?;
        self.shrink();
        Some(now.since(Micros(if need && e.need_since != NO_NEED {
            e.need_since
        } else {
            e.first
        })))
    }
}

/// A histogram of waits: [`crate::waits::bucket`]'s buckets, and the sum.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Hist {
    /// Waits by bucket: `[2^(i-1), 2^i)` ms, bucket 0 under 1 ms, the last
    /// the rest.
    pub buckets: [u64; LATENCY_BUCKETS],
    /// The waits' sum, µs.
    pub sum_micros: u64,
}

impl Hist {
    fn record(&mut self, w: Micros) {
        self.buckets[crate::waits::bucket(w)] += 1;
        self.sum_micros = self.sum_micros.saturating_add(w.0);
    }

    /// How many waits.
    pub fn count(&self) -> u64 {
        self.buckets.iter().sum()
    }
}

/// A histogram per class, level and one more label.
pub type ByClassLevel = PerClass<[[Hist; 2]; LEVELS]>;

/// What the tracker has measured since the meter's start.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TimingTotals {
    /// `load_queue_ms{class,level,kind}`: start of the need or of the
    /// ranking to the start of the load; kind = need, prefetch.
    pub queue: ByClassLevel,
    /// `load_service_ms{class,level,source}`: start to `on_loaded`;
    /// source = local, network (a derivation is not timed).
    pub service: ByClassLevel,
    /// `load_upload_ms{class,level,kind}`: `on_loaded` to `on_drawable`,
    /// by the kind the load started as.
    pub upload: ByClassLevel,
    /// `load_arrivals_total{class,kind}`.
    pub arrivals: [PerClass<u64>; LoadKind::COUNT],
    /// `load_aborted_total{class,kind}`: loads started and cancelled or
    /// failed before they landed.
    pub aborted: [PerClass<u64>; LoadKind::COUNT],
    /// `need_arrivals_peak_per_s{class}`: the most need arrivals in one
    /// second (tumbling) since the last publish.
    pub need_arrivals_peak: PerClass<u32>,
    /// `need_in_system_peak{class}`: the most need loads ranked or in
    /// flight at once since the last publish: Little's `L`.
    pub need_in_system_peak: PerClass<u32>,
}

impl TimingTotals {
    /// The peaks start again.
    pub(crate) fn publish(&mut self) {
        self.need_arrivals_peak = PerClass::splat(0);
        self.need_in_system_peak = PerClass::splat(0);
    }
}

#[derive(Clone, Copy, Debug)]
enum Stage {
    Loading { started: Micros },
    Loaded { at: Micros },
}

#[derive(Clone, Copy, Debug)]
struct Open {
    gen: Generation,
    class: Class,
    level: u8,
    need: bool,
    source: Source,
    stage: Stage,
}

/// Loaded copies kept to time their upload: past this, those older than
/// [`STALE`] are dropped (a preload may sit decoded a long while).
const OPEN_CAP: usize = 8_192;
const STALE: Micros = Micros::from_secs(60);

/// The meter's follower of loads from their start to their upload.
#[derive(Clone, Debug)]
pub(crate) struct TimingTracker {
    open: HashMap<ResourceId, Open, foldhash::fast::FixedState>,
    window: Option<Micros>,
    in_window: PerClass<u32>,
}

impl Default for TimingTracker {
    fn default() -> Self {
        TimingTracker {
            open: HashMap::with_hasher(foldhash::fast::FixedState::with_seed(0x71e5_a11e)),
            window: None,
            in_window: PerClass::splat(0),
        }
    }
}

impl TimingTracker {
    /// A step's events and decisions, followed: each load from its start
    /// to its upload, its times recorded into `totals`.
    pub(crate) fn step(
        &mut self,
        now: Micros,
        events: &[BudgetEvent],
        d: &Decisions,
        totals: &mut TimingTotals,
    ) {
        for e in events {
            self.arrived(now, e, totals);
        }
        for (r, g) in &d.cancel {
            self.aborted(*r, *g, totals);
        }
        for r in &d.release {
            let loaded = |o: &Open| matches!(o.stage, Stage::Loaded { .. });
            if self.open.get(r).is_some_and(loaded) {
                self.open.remove(r);
            }
        }
        for w in &d.timings.queue_waits {
            let k = usize::from(!w.need);
            let level = level_index(w.level);
            if let Some(wait) = w.wait {
                totals.queue[w.class][level][k].record(wait);
            }
            self.open.insert(
                w.resource,
                Open {
                    gen: w.gen,
                    class: w.class,
                    level: u8::try_from(level).unwrap_or(u8::MAX),
                    need: w.need,
                    source: w.source,
                    stage: Stage::Loading { started: now },
                },
            );
        }
        if self.open.len() > OPEN_CAP {
            self.open.retain(|_, o| match o.stage {
                Stage::Loading { .. } => true,
                Stage::Loaded { at } => now.since(at) < STALE,
            });
        }
        self.count_arrivals(now, d, totals);
        Self::count_in_system(d, totals);
    }

    /// One recorded event of a load followed: answered, uploaded, failed,
    /// or gone from where it was read or sent.
    fn arrived(&mut self, now: Micros, e: &BudgetEvent, totals: &mut TimingTotals) {
        match *e {
            BudgetEvent::Loaded(r, g, _) => self.loaded(now, r, g, totals),
            BudgetEvent::Drawable(r, g, _) => self.uploaded(now, r, g, totals),
            BudgetEvent::Failed(r, g, _) => self.aborted(r, g, totals),
            BudgetEvent::StoreMiss(r, g) | BudgetEvent::Discarded(r, g)
                if self.open.get(&r).is_some_and(|o| o.gen == g) =>
            {
                self.open.remove(&r);
            }
            _ => {}
        }
    }

    /// `r`'s load of generation `g` answered: its service time is
    /// recorded, and it waits for its upload from `now`.
    fn loaded(&mut self, now: Micros, r: ResourceId, g: Generation, totals: &mut TimingTotals) {
        let Some(o) = self.open.get_mut(&r) else {
            return;
        };
        if let (true, Stage::Loading { started }) = (o.gen == g, o.stage) {
            // A derivation is answered at once: its time is the GPU's, in
            // its upload's wait, and it has no service to time.
            let src = match o.source {
                Source::Local => Some(0),
                Source::Network => Some(1),
                Source::Derived => None,
            };
            if let Some(src) = src {
                totals.service[o.class][usize::from(o.level)][src].record(now.since(started));
            }
            o.stage = Stage::Loaded { at: now };
        }
    }

    /// `r`, loaded at generation `g`, is on the GPU: its wait for the
    /// upload is recorded, and it is followed no more.
    fn uploaded(&mut self, now: Micros, r: ResourceId, g: Generation, totals: &mut TimingTotals) {
        let Some(o) = self.open.get(&r) else {
            return;
        };
        if let (true, Stage::Loaded { at }) = (o.gen == g, o.stage) {
            totals.upload[o.class][usize::from(o.level)][usize::from(!o.need)]
                .record(now.since(at));
            self.open.remove(&r);
        }
    }

    /// `r`'s load of generation `g` ended before it answered — failed or
    /// cancelled: counted aborted, and followed no more.
    fn aborted(&mut self, r: ResourceId, g: Generation, totals: &mut TimingTotals) {
        let Some(o) = self.open.get(&r) else {
            return;
        };
        if o.gen == g && matches!(o.stage, Stage::Loading { .. }) {
            totals.aborted[LoadKind::needed(o.need).index()][o.class] += 1;
            self.open.remove(&r);
        }
    }

    /// The step's arrivals in the queue, and the present need's peak over
    /// a second.
    fn count_arrivals(&mut self, now: Micros, d: &Decisions, totals: &mut TimingTotals) {
        // Arrivals.
        for k in LoadKind::ALL.map(LoadKind::index) {
            for c in Class::ALL {
                totals.arrivals[k][c] += u64::from(d.timings.arrivals[k][c]);
            }
        }
        let start = *self.window.get_or_insert(now);
        if now.since(start) >= Micros::from_secs(1) {
            for c in Class::ALL {
                totals.need_arrivals_peak[c] = totals.need_arrivals_peak[c].max(self.in_window[c]);
            }
            self.window = Some(now);
            self.in_window = PerClass::splat(0);
        }
        for c in Class::ALL {
            self.in_window[c] += d.timings.arrivals[LoadKind::Need.index()][c];
        }
    }

    /// Little's `L`: the need ranked or in flight now, at its peak.
    fn count_in_system(d: &Decisions, totals: &mut TimingTotals) {
        let l = &d.stats.levels;
        let need = LoadKind::Need.index();
        for c in Class::ALL {
            let n: u32 = (0..LEVELS)
                .map(|i| l.queued[c][i][need].saturating_add(l.in_flight[c][i][need]))
                .fold(0, u32::saturating_add);
            totals.need_in_system_peak[c] = totals.need_in_system_peak[c].max(n);
        }
    }
}

/// `le` of a bucket, in milliseconds as an integer: bucket `i` holds the
/// waits of at most `2^i - 1` ms; the last, the rest.
pub const LE: [&str; LATENCY_BUCKETS] = [
    "0", "1", "3", "7", "15", "31", "63", "127", "255", "511", "1023", "2047", "4095", "8191",
    "16383", "32767", "65535", "+Inf",
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::TileId;

    /// A resource that leaves the queue starts its clock again on return:
    /// it arrives again, and its wait runs from then.
    #[test]
    fn a_resource_that_leaves_the_queue_starts_its_clock_again() {
        let r = ResourceId::Mesh(TileId(7));
        let mut c = QueueClock::default();
        c.ranked(Micros(100), r, Class::TerrainMesh, true);
        c.ranked(Micros(200), r, Class::TerrainMesh, true);
        c.left(&r);
        c.ranked(Micros(1_000), r, Class::TerrainMesh, true);
        let mut t = Timings::default();
        c.drain(&mut t);
        assert_eq!(
            t.arrivals[LoadKind::Need.index()][Class::TerrainMesh],
            2,
            "twice, not three times"
        );
        assert_eq!(c.started(Micros(1_500), &r, true), Some(Micros(500)));
        assert_eq!(
            c.started(Micros(1_600), &r, true),
            None,
            "over once started"
        );
    }

    /// A preload that becomes the need: its need wait runs from then; as a
    /// preload it still counted from its first ranking.
    #[test]
    fn the_need_clock_starts_at_the_promotion() {
        let r = ResourceId::Mesh(TileId(9));
        let mut c = QueueClock::default();
        c.ranked(Micros(0), r, Class::TerrainMesh, false);
        c.ranked(Micros(800), r, Class::TerrainMesh, true);
        let mut t = Timings::default();
        c.drain(&mut t);
        assert_eq!(
            t.arrivals[LoadKind::Prefetch.index()][Class::TerrainMesh],
            1
        );
        assert_eq!(t.arrivals[LoadKind::Need.index()][Class::TerrainMesh], 1);
        assert_eq!(c.started(Micros(1_000), &r, true), Some(Micros(200)));
    }
}
