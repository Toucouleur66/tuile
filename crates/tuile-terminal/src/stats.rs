// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Where a frame's time goes, stage by stage, as the program really runs.
//!
//! Every frame is timed in its stages: the engine's (from the end of the
//! previous frame to this one being ready: render and GPU readback), the
//! encoder's (the whole encode, with zlib and base64 apart where the output
//! has them), and the write (the time `write` was blocked: the terminal's
//! back-pressure, since a pseudo-terminal's buffer takes a few tens of
//! kilobytes and then waits for the terminal to read). The last
//! [`WINDOW`] frames are kept and said as a median and a 95th percentile.
//!
//! Nothing here reads a clock: the session hands in the durations, so the
//! arithmetic is tested on numbers.

use std::collections::VecDeque;
use std::time::Duration;
use tuile_viewer::offscreen::RenderSplit;

/// How many frames the running figures cover.
pub const WINDOW: usize = 120;

/// Where the engine's wait for a frame went, summed over the turns since the
/// last frame was sent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EngineSplit {
    /// Waiting for input in the event poll.
    pub poll: Duration,
    /// Carrying out the person's gestures.
    pub gestures: Duration,
    /// The application's step.
    pub step: Duration,
    /// Drawing: building and submitting the frame, and the CPU side of the
    /// readback.
    pub draw: Duration,
    /// Waiting for the GPU: its frame, the copy, the mapping.
    pub gpu_wait: Duration,
    /// Waiting for the worker that reads and scans the frame.
    pub worker_wait: Duration,
    /// What follows the frame.
    pub land: Duration,
    /// Turns taken, those that drew nothing included.
    pub turns: u32,
    /// Of `draw`, where the frame's CPU time went, summed over the turns.
    pub parts: RenderSplit,
}

impl EngineSplit {
    /// Adds one turn's account.
    pub fn add_turn(&mut self, turn: tuile_viewer::offscreen::TurnSplit) {
        self.turns += 1;
        self.step += turn.step;
        self.gpu_wait += turn.gpu_wait;
        self.worker_wait += turn.worker_wait;
        self.draw += turn.render.saturating_sub(turn.gpu_wait + turn.worker_wait);
        self.land += turn.land;
        let (sum, add) = (&mut self.parts, turn.parts);
        sum.ease += add.ease;
        sum.stream += add.stream;
        sum.scene += add.scene;
        sum.view += add.view;
        sum.resolve += add.resolve;
        sum.encode += add.encode;
        sum.read += add.read;
        sum.total += add.total;
    }
}

/// The stages of one frame sent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FrameTimes {
    /// From the end of the previous frame's write to this frame being ready.
    pub engine: Duration,
    /// The whole encode, the status line included.
    pub encode: Duration,
    /// Of which zlib (zero for an output that has none).
    pub compress: Duration,
    /// Of which base64 (zero for an output that has none).
    pub base64: Duration,
    /// Time blocked writing the frame to the terminal.
    pub write: Duration,
    /// Time the finished frame waited in the hand-off before the writer took it.
    pub queued: Duration,
    /// What was written.
    pub bytes: usize,
    /// The frame's size, pixels.
    pub size: (u32, u32),
    /// From the end of the previous frame's write to the end of this one.
    pub interval: Option<Duration>,
    /// What the engine wait was made of.
    pub split: EngineSplit,
}

/// The last `capacity` values of one figure.
#[derive(Debug, Clone)]
struct Window {
    values: VecDeque<f64>,
    capacity: usize,
}

impl Window {
    fn new(capacity: usize) -> Self {
        Self {
            values: VecDeque::with_capacity(capacity),
            capacity,
        }
    }

    fn push(&mut self, value: f64) {
        if self.values.len() == self.capacity {
            self.values.pop_front();
        }
        self.values.push_back(value);
    }

    /// The nearest-rank percentile, `p` in `[0, 1]`; zero with no values.
    fn percentile(&self, p: f64) -> f64 {
        if self.values.is_empty() {
            return 0.0;
        }
        let mut sorted: Vec<f64> = self.values.iter().copied().collect();
        sorted.sort_by(f64::total_cmp);
        let rank = (p * sorted.len() as f64).ceil() as usize;
        sorted[rank.clamp(1, sorted.len()) - 1]
    }
}

/// Running figures for every stage over the last [`WINDOW`] frames.
#[derive(Debug, Clone)]
pub struct Stats {
    pub frames: u64,
    /// Frames the engine finished that a newer one replaced before the writer
    /// took them.
    pub dropped: u64,
    /// Writes that blocked longer than [`SLOW_WRITE`].
    pub slow_writes: u64,
    size: (u32, u32),
    engine: Window,
    encode: Window,
    compress: Window,
    base64: Window,
    write: Window,
    bytes: Window,
    interval: Window,
    /// Bytes a second through the write, per frame.
    throughput: Window,
    queued: Window,
    split: [Window; 8],
    /// The stages of the draw's CPU time, in the order of [`PARTS`].
    parts: [Window; 8],
    /// Every frame's write and interval, milliseconds, for the drift between
    /// the first third of a session and the last.
    history: Vec<(f32, f32, f32)>,
}

/// The names of [`EngineSplit`]'s figures, in the order they are kept.
const SPLIT: [&str; 8] = [
    "poll (input)",
    "gestures",
    "app step",
    "draw (cpu)",
    "gpu wait",
    "worker wait",
    "land",
    "turns / frame",
];

/// The stages of `draw (cpu)`, as the render thread spends them.
const PARTS: [&str; 8] = [
    "camera ease",
    "stream share",
    "scene, overlays",
    "view upload",
    "tile resolve",
    "pass + submit",
    "readback copy",
    "the rest",
];

/// A write blocked this long is a stall of the terminal worth counting.
pub const SLOW_WRITE: Duration = Duration::from_millis(100);

/// Frames kept for the drift; a longer session keeps its first ones.
const HISTORY: usize = 200_000;

impl Default for Stats {
    fn default() -> Self {
        Self::new(WINDOW)
    }
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1e3
}

impl Stats {
    pub fn new(window: usize) -> Self {
        let w = || Window::new(window.max(1));
        Self {
            frames: 0,
            dropped: 0,
            slow_writes: 0,
            queued: w(),
            size: (0, 0),
            engine: w(),
            encode: w(),
            compress: w(),
            base64: w(),
            write: w(),
            bytes: w(),
            interval: w(),
            throughput: w(),
            split: std::array::from_fn(|_| w()),
            parts: std::array::from_fn(|_| w()),
            history: Vec::new(),
        }
    }

    pub fn note(&mut self, frame: FrameTimes) {
        self.frames += 1;
        self.size = frame.size;
        self.queued.push(ms(frame.queued));
        if frame.write > SLOW_WRITE {
            self.slow_writes += 1;
        }
        self.engine.push(ms(frame.engine));
        self.encode.push(ms(frame.encode));
        self.compress.push(ms(frame.compress));
        self.base64.push(ms(frame.base64));
        self.write.push(ms(frame.write));
        self.bytes.push(frame.bytes as f64);
        if let Some(interval) = frame.interval {
            self.interval.push(ms(interval));
        }
        let s = frame.split;
        let figures = [
            ms(s.poll),
            ms(s.gestures),
            ms(s.step),
            ms(s.draw),
            ms(s.gpu_wait),
            ms(s.worker_wait),
            ms(s.land),
            f64::from(s.turns),
        ];
        for (window, figure) in self.split.iter_mut().zip(figures) {
            window.push(figure);
        }
        let p = s.parts;
        let parts = [
            ms(p.ease),
            ms(p.stream),
            ms(p.scene),
            ms(p.view),
            ms(p.resolve),
            ms(p.encode),
            ms(p.read),
            ms(p.rest()),
        ];
        for (window, figure) in self.parts.iter_mut().zip(parts) {
            window.push(figure);
        }
        if self.history.len() < HISTORY {
            self.history.push((
                ms(frame.write) as f32,
                frame.interval.map_or(0.0, ms) as f32,
                frame.bytes as f32,
            ));
        }
        let seconds = frame.write.as_secs_f64();
        if seconds > 0.0 {
            self.throughput.push(frame.bytes as f64 / seconds);
        }
    }

    /// Frames a second, from the median time between two frames.
    pub fn fps(&self) -> f64 {
        match self.interval.percentile(0.5) {
            i if i > 0.0 => 1e3 / i,
            _ => 0.0,
        }
    }

    /// The status line's account: the medians, compact.
    pub fn status(&self) -> String {
        format!(
            "{:.1} fps · eng {:.0} z {:.0} b64 {:.0} enc {:.0} wr {:.0} ms · {:.2} MB · {}x{}",
            self.fps(),
            self.engine.percentile(0.5),
            self.compress.percentile(0.5),
            self.base64.percentile(0.5),
            self.encode.percentile(0.5),
            self.write.percentile(0.5),
            self.bytes.percentile(0.5) / 1e6,
            self.size.0,
            self.size.1,
        )
    }

    /// The whole account, a figure a line, median and 95th percentile: what
    /// is written at exit and into the log.
    /// Where `draw (cpu)` went, stage by stage, as the exit report gives it.
    pub fn draw_report(&self) -> String {
        let mut text = "draw (cpu), made of (ms a frame):\n".to_owned();
        for (name, w) in PARTS.iter().zip(&self.parts) {
            text += &format!(
                "  {name:<16} p50 {:>9.2}   p95 {:>9.2}\n",
                w.percentile(0.5),
                w.percentile(0.95)
            );
        }
        text
    }

    pub fn report(&self) -> String {
        let line = |name: &str, unit: &str, w: &Window, scale: f64| {
            format!(
                "  {name:<14} p50 {:>9.2} {unit}   p95 {:>9.2} {unit}\n",
                w.percentile(0.5) / scale,
                w.percentile(0.95) / scale
            )
        };
        let mut text = format!(
            "frames sent: {}, last {} counted, frame {}x{}, {:.2} fps\n",
            self.frames,
            self.write.values.len(),
            self.size.0,
            self.size.1,
            self.fps()
        );
        text += &line("engine ready", "ms", &self.engine, 1.0);
        text += &line("encode (all)", "ms", &self.encode, 1.0);
        text += &line("  zlib", "ms", &self.compress, 1.0);
        text += &line("  base64", "ms", &self.base64, 1.0);
        text += &line("write blocked", "ms", &self.write, 1.0);
        text += &line("frame interval", "ms", &self.interval, 1.0);
        text += &line("bytes a frame", "MB", &self.bytes, 1e6);
        text += &line("write rate", "MB/s", &self.throughput, 1e6);
        text += &line("queued (slot)", "ms", &self.queued, 1.0);
        text += &format!(
            "  writes over {} ms: {}; frames replaced unsent: {}\n",
            SLOW_WRITE.as_millis(),
            self.slow_writes,
            self.dropped
        );
        text += "engine ready, made of (ms a frame):\n";
        for (name, window) in SPLIT.iter().zip(&self.split) {
            text += &line(name, "", window, 1.0);
        }
        text += &self.drift();
        text
    }
}

/// The median of `values`, 0 with none.
fn median(mut values: Vec<f32>) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(f32::total_cmp);
    values[values.len() / 2]
}

impl Stats {
    /// The first third of the session against the last third, medians: a
    /// stream that slows down shows here.
    pub fn drift(&self) -> String {
        let n = self.history.len();
        if n < 6 {
            return String::new();
        }
        let third = n / 3;
        let of = |frames: &[(f32, f32, f32)]| {
            let column = |pick: fn(&(f32, f32, f32)) -> f32| {
                median(frames.iter().map(pick).filter(|v| *v > 0.0).collect())
            };
            (column(|f| f.0), column(|f| f.1), column(|f| f.2 / 1e6))
        };
        let (first, last) = (of(&self.history[..third]), of(&self.history[n - third..]));
        format!(
            "drift, first third -> last third of {n} frames (p50):\n  write blocked {:.1} -> {:.1} ms\n  frame interval {:.1} -> {:.1} ms\n  bytes a frame {:.2} -> {:.2} MB\n",
            first.0, last.0, first.1, last.1, first.2, last.2
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(write_ms: u64, bytes: usize, interval_ms: u64) -> FrameTimes {
        FrameTimes {
            engine: Duration::from_millis(40),
            encode: Duration::from_millis(200),
            compress: Duration::from_millis(150),
            base64: Duration::from_millis(30),
            write: Duration::from_millis(write_ms),
            queued: Duration::ZERO,
            bytes,
            size: (1584, 1190),
            interval: Some(Duration::from_millis(interval_ms)),
            split: EngineSplit::default(),
        }
    }

    /// Nearest rank: the median of four is the second, the 95th percentile
    /// of a hundred is the ninety-fifth.
    #[test]
    fn percentiles_are_nearest_rank() {
        let mut w = Window::new(200);
        assert_eq!(w.percentile(0.5), 0.0);
        for v in [4.0, 1.0, 3.0, 2.0] {
            w.push(v);
        }
        assert_eq!(w.percentile(0.5), 2.0);
        assert_eq!(w.percentile(1.0), 4.0);
        assert_eq!(w.percentile(0.0), 1.0);
        let mut w = Window::new(200);
        for v in 1..=100 {
            w.push(f64::from(v));
        }
        assert_eq!(w.percentile(0.95), 95.0);
        assert_eq!(w.percentile(0.5), 50.0);
    }

    /// Only the last frames count: old ones leave the figures.
    #[test]
    fn the_window_keeps_the_last_frames() {
        let mut stats = Stats::new(3);
        for write in [1000, 1000, 10, 20, 30] {
            stats.note(frame(write, 1_000_000, 500));
        }
        assert_eq!(stats.frames, 5);
        assert_eq!(stats.write.percentile(0.5), 20.0);
        assert_eq!(stats.write.percentile(0.95), 30.0);
    }

    /// Two frames a second from a median interval of 500 ms, and a write
    /// rate that is bytes over blocked time.
    #[test]
    fn rates_come_from_intervals_and_blocked_time() {
        let mut stats = Stats::default();
        assert_eq!(stats.fps(), 0.0);
        for _ in 0..10 {
            stats.note(frame(250, 2_000_000, 500));
        }
        assert!((stats.fps() - 2.0).abs() < 1e-9);
        assert!((stats.throughput.percentile(0.5) - 8e6).abs() < 1.0);
        // A frame with no blocked time has no rate rather than an infinite one.
        stats.note(frame(0, 2_000_000, 500));
        assert!(stats.throughput.percentile(1.0).is_finite());
    }

    /// The status line, compact, from known figures.
    #[test]
    fn the_status_line_is_compact() {
        let mut stats = Stats::default();
        for _ in 0..5 {
            stats.note(frame(410, 1_580_000, 480));
        }
        assert_eq!(
            stats.status(),
            "2.1 fps · eng 40 z 150 b64 30 enc 200 wr 410 ms · 1.58 MB · 1584x1190"
        );
        assert!(stats.status().chars().count() < 80);
        assert!(Stats::default().status().starts_with("0.0 fps"));
    }

    /// A stream that slows shows it: the last third against the first.
    #[test]
    fn the_drift_compares_the_first_third_with_the_last() {
        let mut stats = Stats::default();
        assert_eq!(stats.drift(), "");
        for n in 0..30u64 {
            stats.note(frame(100 + n * 10, 1_000_000, 200 + n * 10));
        }
        let said = stats.drift();
        assert!(said.contains("write blocked 150.0 -> 350.0 ms"), "{said}");
        assert!(said.contains("frame interval 250.0 -> 450.0 ms"), "{said}");
    }

    /// The engine's turns add up.
    #[test]
    fn turns_are_summed_between_two_frames() {
        use tuile_viewer::offscreen::RenderSplit;
        use tuile_viewer::offscreen::TurnSplit;
        let mut split = EngineSplit::default();
        let turn = |ms: u64| TurnSplit {
            step: Duration::from_millis(ms),
            render: Duration::from_millis(10 * ms),
            gpu_wait: Duration::from_millis(4 * ms),
            worker_wait: Duration::from_millis(2 * ms),
            land: Duration::from_millis(ms),
            drew: true,
            parts: RenderSplit {
                encode: Duration::from_millis(ms),
                total: Duration::from_millis(3 * ms),
                ..RenderSplit::default()
            },
        };
        split.add_turn(turn(1));
        split.add_turn(turn(2));
        assert_eq!(split.turns, 2);
        assert_eq!(split.step, Duration::from_millis(3));
        assert_eq!(split.gpu_wait, Duration::from_millis(12));
        assert_eq!(split.worker_wait, Duration::from_millis(6));
        assert_eq!(split.draw, Duration::from_millis(12));
        assert_eq!(split.land, Duration::from_millis(3));
        assert_eq!(split.parts.encode, Duration::from_millis(3));
        assert_eq!(split.parts.rest(), Duration::from_millis(6));
    }

    /// Writes over the stall limit are counted, those under it are not.
    #[test]
    fn slow_writes_are_counted() {
        let mut stats = Stats::default();
        for write in [30, 100, 101, 400] {
            stats.note(frame(write, 1_000_000, 500));
        }
        assert_eq!(stats.slow_writes, 2);
        assert!(stats.report().contains("writes over 100 ms: 2"));
    }

    #[test]
    fn the_report_has_a_line_for_every_stage() {
        let mut stats = Stats::default();
        stats.note(frame(410, 1_580_000, 480));
        let report = stats.report();
        for stage in [
            "engine ready",
            "encode (all)",
            "zlib",
            "base64",
            "write blocked",
            "frame interval",
            "bytes a frame",
            "write rate",
            "gpu wait",
            "worker wait",
            "app step",
            "poll (input)",
        ] {
            assert!(report.contains(stage), "{stage} in\n{report}");
        }
        assert!(report.contains("1584x1190"), "{report}");
    }
}
