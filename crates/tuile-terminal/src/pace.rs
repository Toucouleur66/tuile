// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! How long a frame takes to reach the terminal, measured frame by frame,
//! and the frame-rate cap when the command line sets one.
//!
//! Without a cap, frames are sent as fast as the engine draws them and the
//! terminal takes them: a write blocks until the terminal has room, so the
//! terminal's own speed paces the stream.

use std::time::{Duration, Instant};

/// How much of a new measure the running mean takes.
const SMOOTHING: f64 = 0.2;

/// A running mean, seconds.
#[derive(Debug, Clone, Copy, Default)]
struct Mean(Option<f64>);

impl Mean {
    fn note(&mut self, value: f64) {
        self.0 = Some(self.0.map_or(value, |m| m + (value - m) * SMOOTHING));
    }

    fn get(self) -> f64 {
        self.0.unwrap_or(0.0)
    }
}

/// One frame sent.
#[derive(Debug, Clone, Copy)]
pub struct Sent {
    pub encode: Duration,
    pub write: Duration,
    pub bytes: usize,
}

/// The stream's pace.
#[derive(Debug)]
pub struct Pace {
    cap: Option<Duration>,
    last: Option<Instant>,
    encode: Mean,
    write: Mean,
    interval: Mean,
    bytes: Mean,
    pub frames: u64,
}

impl Pace {
    pub fn new(max_fps: Option<f64>) -> Self {
        Self {
            cap: max_fps
                .filter(|f| *f > 0.0)
                .map(|f| Duration::from_secs_f64(1.0 / f)),
            last: None,
            encode: Mean::default(),
            write: Mean::default(),
            interval: Mean::default(),
            bytes: Mean::default(),
            frames: 0,
        }
    }

    /// Whether a frame may be sent now.
    pub fn due(&self, now: Instant) -> bool {
        match (self.cap, self.last) {
            (Some(cap), Some(last)) => now.duration_since(last) >= cap,
            _ => true,
        }
    }

    pub fn note(&mut self, sent: Sent, now: Instant) {
        if let Some(last) = self.last {
            self.interval.note(now.duration_since(last).as_secs_f64());
        }
        self.last = Some(now);
        self.encode.note(sent.encode.as_secs_f64());
        self.write.note(sent.write.as_secs_f64());
        self.bytes.note(sent.bytes as f64);
        self.frames += 1;
    }

    /// The status line's account: emit time, size and rate.
    pub fn summary(&self) -> String {
        let fps = match self.interval.get() {
            i if i > 0.0 => 1.0 / i,
            _ => 0.0,
        };
        format!(
            "encode {:.1} ms · write {:.1} ms · {:.0} KiB · {fps:.1} fps",
            self.encode.get() * 1e3,
            self.write.get() * 1e3,
            self.bytes.get() / 1024.0,
        )
    }
}
