// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! What a bake is doing, and what it is waiting on, while it resolves a frame.
//!
//! A frame's log lines stop when the frame is resolved and start again at the
//! next one, so a bake that waits inside a frame is silent: it cannot be told
//! from one that computes, nor from one that hangs. This module keeps, in a
//! few atomics and one small lock, the frame being resolved, the phase each
//! lane of the bake is in and since when, and the counters that say whether
//! that phase moves; a heartbeat thread turns them into a line when a phase
//! lasts, and [`snapshot`] hands the same to a caller that is about to give up
//! (a supervisor's watchdog).
//!
//! The waits themselves — reads in flight, permits, channels — are those of
//! [`tuile_tile_server::waits`], and join the heartbeat and the snapshot.
//!
//! It only observes: nothing a bake decides reads any of it. A phase change is
//! one lock; the pump's counters are relaxed atomic stores.
//!
//! Lines, all on the `tuile_bake::progress` target:
//!
//! * `BAKE-PHASE`: a phase ended (INFO when it lasted as long as the beat
//!   threshold, DEBUG otherwise).
//! * `BAKE-PROGRESS`: a phase has lasted `TUILE_BAKE_BEAT_AFTER_S` (default 5)
//!   seconds; repeated every `TUILE_BAKE_BEAT_EVERY_S` (default 15) while it
//!   goes on.
//!
//! Metrics: `tuile_bake_phase_seconds{phase}` (histogram, a phase ended),
//! `tuile_bake_phase_age_seconds{lane,phase}`, `tuile_bake_frame`,
//! `tuile_bake_pump_idle_seconds`, `tuile_bake_waiting{site}` and
//! `tuile_bake_waiting_oldest_seconds{site}` (gauges, set by the heartbeat).

use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use tuile_tile_server::waits::{Clock, SiteWaits};

/// Where a phase runs: the bake's two threads of work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lane {
    /// Poses, selection, and handing frames to the writer.
    Main,
    /// Writing frames into the pack, in order.
    Writer,
}

/// What a lane is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Idle,
    /// Projecting the tile store for the bake's cameras.
    Project,
    /// The source gives the next pose.
    Pose,
    /// Announcing the frames to come to the loader.
    Announce,
    /// Resolving a frame: traversal, loads, finishing tiles.
    Select,
    /// Waiting for the writer to free a slot (it is behind).
    WriteSlot,
    /// Waiting for the writer to end after the last frame.
    WriterJoin,
    /// Writing the pack's footer and moving it into place.
    FinishPack,
    /// The writer waits for the next frame to be packed.
    WriterWait,
    /// The writer writes a frame.
    Writing,
}

impl Phase {
    pub fn name(self) -> &'static str {
        match self {
            Phase::Idle => "idle",
            Phase::Project => "project",
            Phase::Pose => "pose",
            Phase::Announce => "announce",
            Phase::Select => "select",
            Phase::WriteSlot => "write-slot",
            Phase::WriterJoin => "writer-join",
            Phase::FinishPack => "finish-pack",
            Phase::WriterWait => "writer-wait",
            Phase::Writing => "writing",
        }
    }
}

impl Lane {
    fn index(self) -> usize {
        self as usize
    }
    fn name(self) -> &'static str {
        match self {
            Lane::Main => "main",
            Lane::Writer => "writer",
        }
    }
}

/// When a phase is worth a line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BeatConfig {
    /// A phase that has lasted this long is reported.
    pub after: Duration,
    /// And again every this long, while it lasts.
    pub every: Duration,
}

impl Default for BeatConfig {
    fn default() -> Self {
        let secs = |name: &str, default: u64| {
            Duration::from_secs(
                std::env::var(name)
                    .ok()
                    .and_then(|v| v.parse().ok())
                    .filter(|s| *s > 0)
                    .unwrap_or(default),
            )
        };
        Self {
            after: secs("TUILE_BAKE_BEAT_AFTER_S", 5),
            every: secs("TUILE_BAKE_BEAT_EVERY_S", 15),
        }
    }
}

#[derive(Clone, Copy)]
struct LaneState {
    phase: Phase,
    since: Duration,
}

#[derive(Clone)]
struct FrameInfo {
    number: u32,
    index: usize,
    total: usize,
    since: Duration,
    position: Option<[f64; 3]>,
}

struct State {
    frame: Option<FrameInfo>,
    lanes: [LaneState; 2],
    last_beat: Option<Duration>,
}

/// The progress of a bake. One per process ([`progress`]); tests build their
/// own with a clock they move.
pub struct Progress {
    clock: Clock,
    config: BeatConfig,
    state: Mutex<State>,
    // What the pump of the frame being resolved last saw.
    visited: AtomicU64,
    max_visits: AtomicU64,
    selected: AtomicU64,
    requested: AtomicU64,
    resident: AtomicU64,
    finishing: AtomicU64,
    messages: AtomicU64,
    /// Nanoseconds on the clock, plus one: zero is "none yet".
    last_message: AtomicU64,
    frames_done: AtomicU64,
    waits: fn() -> Vec<SiteWaits>,
}

/// Where one lane is.
#[derive(Clone, Debug, PartialEq)]
pub struct LaneSnapshot {
    pub lane: &'static str,
    pub phase: &'static str,
    pub phase_seconds: f64,
}

/// What a bake is doing now: for a heartbeat line, or for a supervisor that is
/// about to stop it and wants the state in its report.
#[derive(Clone, Debug, PartialEq)]
pub struct ProgressSnapshot {
    /// The frame being resolved (its number in the range baked).
    pub frame: Option<u32>,
    /// Its place in the range, from zero, and the range's length.
    pub index: usize,
    pub total: usize,
    pub frame_seconds: f64,
    /// The camera position of that frame, ECEF metres.
    pub position: Option<[f64; 3]>,
    pub lanes: Vec<LaneSnapshot>,
    /// Frames fully resolved so far.
    pub frames_done: u64,
    /// The last selection answered: nodes visited, and the bound.
    pub visited: u64,
    pub max_visits: u64,
    /// The traversal stopped descending at its bound.
    pub visits_bound_reached: bool,
    pub selected: u64,
    pub requested: u64,
    /// Tiles finished and held.
    pub resident: u64,
    /// Tiles being finished on the pool.
    pub finishing: u64,
    /// Messages the pump took in for this frame.
    pub messages: u64,
    /// Seconds since the pump last took a message in; none before the first.
    pub pump_idle_seconds: Option<f64>,
    /// Per site, what the process waits on.
    pub waits: Vec<SiteWaits>,
}

impl fmt::Display for ProgressSnapshot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.frame {
            Some(n) => write!(
                f,
                "frame={n} ({}/{}) for {:.1}s",
                self.index + 1,
                self.total,
                self.frame_seconds
            )?,
            None => write!(f, "no frame")?,
        }
        for l in &self.lanes {
            write!(f, "; {}={} {:.1}s", l.lane, l.phase, l.phase_seconds)?;
        }
        write!(
            f,
            "; visited={}/{}{} selected={} requested={} resident={} finishing={} messages={}",
            self.visited,
            self.max_visits,
            if self.visits_bound_reached {
                " BOUND"
            } else {
                ""
            },
            self.selected,
            self.requested,
            self.resident,
            self.finishing,
            self.messages
        )?;
        if let Some(idle) = self.pump_idle_seconds {
            write!(f, " pump_idle={idle:.1}s")?;
        }
        write!(f, "; waits: {}", waits_line(&self.waits))
    }
}

fn waits_line(waits: &[SiteWaits]) -> String {
    if waits.is_empty() {
        return "none".into();
    }
    waits
        .iter()
        .map(|w| {
            format!(
                "{}={} (done {}, oldest {:.1}s on {})",
                w.site,
                w.waiting,
                w.completed,
                w.oldest.as_secs_f64(),
                w.oldest_detail
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// A phase that ended, to be told.
struct Ended {
    phase: Phase,
    lane: Lane,
    frame: Option<u32>,
    seconds: Duration,
}

impl Progress {
    pub fn new(clock: Clock, config: BeatConfig) -> Self {
        Self::with_waits(clock, config, || {
            tuile_tile_server::waits::waits().snapshot()
        })
    }

    /// The same, reading its waits from `waits`: a test's own.
    pub fn with_waits(clock: Clock, config: BeatConfig, waits: fn() -> Vec<SiteWaits>) -> Self {
        let now = clock();
        let idle = LaneState {
            phase: Phase::Idle,
            since: now,
        };
        Self {
            clock,
            config,
            state: Mutex::new(State {
                frame: None,
                lanes: [idle, idle],
                last_beat: None,
            }),
            visited: AtomicU64::new(0),
            max_visits: AtomicU64::new(0),
            selected: AtomicU64::new(0),
            requested: AtomicU64::new(0),
            resident: AtomicU64::new(0),
            finishing: AtomicU64::new(0),
            messages: AtomicU64::new(0),
            last_message: AtomicU64::new(0),
            frames_done: AtomicU64::new(0),
            waits,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The frame `number` (the `index`th of `total`) starts to be resolved.
    pub fn begin_frame(&self, number: u32, index: usize, total: usize) {
        let now = (self.clock)();
        self.messages.store(0, Relaxed);
        self.last_message.store(0, Relaxed);
        self.visited.store(0, Relaxed);
        self.selected.store(0, Relaxed);
        self.requested.store(0, Relaxed);
        self.finishing.store(0, Relaxed);
        self.lock().frame = Some(FrameInfo {
            number,
            index,
            total,
            since: now,
            position: None,
        });
        metrics::gauge!("tuile_bake_frame").set(f64::from(number));
    }

    /// Where the camera of the frame is.
    pub fn set_position(&self, position: [f64; 3]) {
        if let Some(f) = self.lock().frame.as_mut() {
            f.position = Some(position);
        }
    }

    /// The frame is resolved.
    pub fn frame_done(&self) {
        self.frames_done.fetch_add(1, Relaxed);
    }

    /// The number of the frame being resolved.
    pub fn frame_number(&self) -> Option<u32> {
        self.lock().frame.as_ref().map(|f| f.number)
    }

    /// `lane` goes to `phase`. The phase it leaves is told.
    pub fn enter(&self, lane: Lane, phase: Phase) {
        let now = (self.clock)();
        let ended = {
            let mut s = self.lock();
            let frame = s.frame.as_ref().map(|f| f.number);
            let l = &mut s.lanes[lane.index()];
            if l.phase == phase {
                return;
            }
            let ended = Ended {
                phase: l.phase,
                lane,
                frame,
                seconds: now.saturating_sub(l.since),
            };
            *l = LaneState { phase, since: now };
            ended
        };
        if ended.phase == Phase::Idle {
            return;
        }
        metrics::histogram!("tuile_bake_phase_seconds", "phase" => ended.phase.name())
            .record(ended.seconds.as_secs_f64());
        let (frame, seconds) = (ended.frame, ended.seconds.as_secs_f64());
        if ended.seconds >= self.config.after {
            tracing::info!(
                frame,
                lane = ended.lane.name(),
                phase = ended.phase.name(),
                seconds,
                "BAKE-PHASE"
            );
        } else {
            tracing::debug!(
                frame,
                lane = ended.lane.name(),
                phase = ended.phase.name(),
                seconds,
                "BAKE-PHASE"
            );
        }
    }

    /// What the pump saw after taking a message in.
    pub fn pump(&self, stats: PumpStats) {
        self.visited.store(stats.visited, Relaxed);
        self.max_visits.store(stats.max_visits, Relaxed);
        self.selected.store(stats.selected, Relaxed);
        self.requested.store(stats.requested, Relaxed);
        self.resident.store(stats.resident, Relaxed);
        self.finishing.store(stats.finishing, Relaxed);
        self.messages.fetch_add(1, Relaxed);
        self.last_message
            .store((self.clock)().as_nanos() as u64 + 1, Relaxed);
    }

    /// Tiles being finished, when that changes without a message.
    pub fn set_finishing(&self, n: u64) {
        self.finishing.store(n, Relaxed);
    }

    /// The state now.
    pub fn snapshot(&self) -> ProgressSnapshot {
        let now = (self.clock)();
        let s = self.lock();
        let (frame, index, total, frame_seconds, position) = match &s.frame {
            Some(f) => (
                Some(f.number),
                f.index,
                f.total,
                now.saturating_sub(f.since).as_secs_f64(),
                f.position,
            ),
            None => (None, 0, 0, 0.0, None),
        };
        let lanes = [Lane::Main, Lane::Writer]
            .into_iter()
            .map(|lane| {
                let l = s.lanes[lane.index()];
                LaneSnapshot {
                    lane: lane.name(),
                    phase: l.phase.name(),
                    phase_seconds: now.saturating_sub(l.since).as_secs_f64(),
                }
            })
            .collect();
        drop(s);
        let visited = self.visited.load(Relaxed);
        let max_visits = self.max_visits.load(Relaxed);
        let last = self.last_message.load(Relaxed);
        ProgressSnapshot {
            frame,
            index,
            total,
            frame_seconds,
            position,
            lanes,
            frames_done: self.frames_done.load(Relaxed),
            visited,
            max_visits,
            visits_bound_reached: max_visits > 0 && visited >= max_visits,
            selected: self.selected.load(Relaxed),
            requested: self.requested.load(Relaxed),
            resident: self.resident.load(Relaxed),
            finishing: self.finishing.load(Relaxed),
            messages: self.messages.load(Relaxed),
            pump_idle_seconds: (last > 0).then(|| {
                now.saturating_sub(Duration::from_nanos(last - 1))
                    .as_secs_f64()
            }),
            waits: (self.waits)(),
        }
    }

    /// The snapshot to tell, if a phase has lasted the threshold and the last
    /// telling is old enough. Sets the metrics gauges at the same time.
    pub fn beat(&self) -> Option<ProgressSnapshot> {
        let now = (self.clock)();
        let due = {
            let mut s = self.lock();
            let long = s.lanes.iter().any(|l| {
                l.phase != Phase::Idle && now.saturating_sub(l.since) >= self.config.after
            });
            let spaced = s
                .last_beat
                .is_none_or(|b| now.saturating_sub(b) >= self.config.every);
            let due = long && spaced;
            if due {
                s.last_beat = Some(now);
            }
            due
        };
        if !due {
            return None;
        }
        let snap = self.snapshot();
        for l in &snap.lanes {
            metrics::gauge!("tuile_bake_phase_age_seconds", "lane" => l.lane, "phase" => l.phase)
                .set(l.phase_seconds);
        }
        if let Some(idle) = snap.pump_idle_seconds {
            metrics::gauge!("tuile_bake_pump_idle_seconds").set(idle);
        }
        for w in &snap.waits {
            metrics::gauge!("tuile_bake_waiting", "site" => w.site).set(w.waiting as f64);
            metrics::gauge!("tuile_bake_waiting_oldest_seconds", "site" => w.site)
                .set(w.oldest.as_secs_f64());
        }
        Some(snap)
    }
}

pub use crate::watch::PumpStats;
use crate::watch::{At, Resolved, Watch};

/// The process's record of a session's frames: its [`progress`], and its
/// waits ([`tuile_tile_server::waits`]).
pub(crate) struct ProcessWatch;

impl Watch for ProcessWatch {
    fn finishing(&self, tiles: u64) {
        progress().set_finishing(tiles);
    }

    fn pump(&self, stats: PumpStats) {
        progress().pump(stats);
    }

    fn waits(&self, site: &'static str, detail: String) -> Box<dyn std::any::Any> {
        Box::new(tuile_tile_server::waits::waiting(site, detail))
    }

    fn resolved(&self, frame: Resolved) {
        progress().frame_done();
        tracing::info!(
            frame = progress().frame_number(),
            tiles = frame.tiles,
            reused = frame.reused,
            resident = frame.resident,
            "frame resolved (reused = drapes already baked by an earlier frame)"
        );
    }

    fn at(&self, at: At) {
        let (lane, phase) = match at {
            At::Idle => (Lane::Main, Phase::Idle),
            At::WriteSlot => (Lane::Main, Phase::WriteSlot),
            At::WriterJoin => (Lane::Main, Phase::WriterJoin),
            At::Writing => (Lane::Writer, Phase::Writing),
            At::Written => (Lane::Writer, Phase::WriterWait),
        };
        progress().enter(lane, phase);
    }
}

/// The process's progress.
pub fn progress() -> &'static Progress {
    static PROGRESS: OnceLock<Progress> = OnceLock::new();
    static STARTED: AtomicBool = AtomicBool::new(false);
    let p = PROGRESS.get_or_init(|| {
        let origin = Instant::now();
        Progress::new(Arc::new(move || origin.elapsed()), BeatConfig::default())
    });
    if !STARTED.swap(true, Relaxed) {
        std::thread::Builder::new()
            .name("bake-progress".into())
            .spawn(move || loop {
                std::thread::sleep(Duration::from_secs(1));
                if let Some(s) = p.beat() {
                    tracing::info!(
                        frame = s.frame,
                        index = s.index,
                        total = s.total,
                        frame_seconds = s.frame_seconds,
                        visited = s.visited,
                        max_visits = s.max_visits,
                        visits_bound_reached = s.visits_bound_reached,
                        selected = s.selected,
                        requested = s.requested,
                        resident = s.resident,
                        finishing = s.finishing,
                        messages = s.messages,
                        pump_idle_seconds = s.pump_idle_seconds,
                        state = %s,
                        "BAKE-PROGRESS"
                    );
                }
            })
            .ok();
    }
    p
}

/// What the bake is doing now, for a supervisor about to stop it.
pub fn snapshot() -> ProgressSnapshot {
    progress().snapshot()
}

/// A lane's phase for a scope: the lane goes back to `Idle` when it ends.
pub struct InPhase(Lane);

impl InPhase {
    pub fn new(lane: Lane, phase: Phase) -> Self {
        progress().enter(lane, phase);
        Self(lane)
    }
}

impl Drop for InPhase {
    fn drop(&mut self) {
        progress().enter(self.0, Phase::Idle);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;

    fn clocked() -> (Arc<AtomicU64>, Progress) {
        let t = Arc::new(AtomicU64::new(0));
        let tc = Arc::clone(&t);
        let clock: Clock = Arc::new(move || Duration::from_millis(tc.load(Relaxed)));
        let p = Progress::with_waits(
            clock,
            BeatConfig {
                after: Duration::from_secs(5),
                every: Duration::from_secs(15),
            },
            || {
                vec![SiteWaits {
                    site: "tile.read",
                    waiting: 3,
                    completed: 40,
                    oldest: Duration::from_secs(600),
                    oldest_detail: "mesh/x/1/2/3".into(),
                }]
            },
        );
        (t, p)
    }

    #[test]
    fn a_phase_that_lasts_is_told_with_what_it_waits_on_and_not_before() {
        let (t, p) = clocked();
        p.begin_frame(17501, 3, 100);
        p.enter(Lane::Main, Phase::Select);
        p.pump(PumpStats {
            visited: 1749,
            max_visits: 1749,
            selected: 10,
            requested: 4,
            resident: 2071,
            finishing: 0,
        });
        t.store(4_000, Relaxed);
        assert!(p.beat().is_none(), "under the threshold, silent");
        t.store(6_000, Relaxed);
        let s = p.beat().expect("past the threshold");
        assert_eq!(s.frame, Some(17501));
        assert_eq!(s.lanes[0].phase, "select");
        assert!(s.visits_bound_reached);
        assert_eq!(s.waits[0].waiting, 3);
        assert!(s.pump_idle_seconds.unwrap() > 5.0);
        let line = s.to_string();
        assert!(line.contains("frame=17501"), "{line}");
        assert!(line.contains("select 6.0s"), "{line}");
        assert!(
            line.contains("tile.read=3 (done 40, oldest 600.0s on mesh/x/1/2/3)"),
            "{line}"
        );
        // Not again until the interval has gone by.
        t.store(10_000, Relaxed);
        assert!(p.beat().is_none());
        t.store(21_500, Relaxed);
        assert!(p.beat().is_some());
    }

    #[test]
    fn a_phase_that_moves_on_is_not_told_as_a_stall() {
        let (t, p) = clocked();
        p.begin_frame(1, 0, 1);
        p.enter(Lane::Main, Phase::Select);
        t.store(4_000, Relaxed);
        p.enter(Lane::Main, Phase::WriteSlot);
        t.store(8_000, Relaxed);
        // 8 s in all, but the phase it is in is 4 s old.
        assert!(p.beat().is_none());
        t.store(9_500, Relaxed);
        let s = p.beat().expect("write slot has lasted");
        assert_eq!(s.lanes[0].phase, "write-slot");
    }

    #[test]
    fn idle_lanes_are_never_a_beat() {
        let (t, p) = clocked();
        t.store(3_600_000, Relaxed);
        assert!(p.beat().is_none());
        assert_eq!(p.snapshot().frame, None);
    }
}
