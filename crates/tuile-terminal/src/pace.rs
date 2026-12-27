// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The frame-rate cap when the command line sets one. How long a frame takes
//! is [`crate::stats`]'s.
//!
//! Without a cap, frames are sent as fast as the engine draws them and the
//! terminal takes them: a write blocks until the terminal has room, so the
//! terminal's own speed paces the stream.

use std::time::{Duration, Instant};

/// The stream's pace.
#[derive(Debug)]
pub struct Pace {
    cap: Option<Duration>,
    last: Option<Instant>,
    pub frames: u64,
}

impl Pace {
    pub fn new(max_fps: Option<f64>) -> Self {
        Self {
            cap: max_fps
                .filter(|f| *f > 0.0)
                .map(|f| Duration::from_secs_f64(1.0 / f)),
            last: None,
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

    /// How long until a frame may be sent, when a cap holds the next one back.
    pub fn until_due(&self, now: Instant) -> Option<Duration> {
        match (self.cap, self.last) {
            (Some(cap), Some(last)) => cap.checked_sub(now.duration_since(last)),
            _ => None,
        }
        .filter(|rest| !rest.is_zero())
    }

    /// A frame was sent at `now`.
    pub fn note(&mut self, now: Instant) {
        self.last = Some(now);
        self.frames += 1;
    }
}

/// Whether the next turn waits for the link: the waves are all that moves
/// (`only_waves`), the person did nothing since the last turn (`acted`), and
/// the frame before still waits for the terminal (`waiting`). Drawn anyway,
/// it would replace that frame unshown, at the engine's full rate, for as
/// long as the sea is in view — a slow link turned into heat. What the
/// person does and what loads is never held: there the newest frame wins.
pub fn waves_wait(only_waves: bool, acted: bool, waiting: bool) -> bool {
    only_waves && !acted && waiting
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_waves_wait_for_the_link() {
        assert!(waves_wait(true, false, true));
        assert!(!waves_wait(true, false, false), "the link keeps up");
        assert!(!waves_wait(true, true, true), "a gesture is drawn at once");
        assert!(!waves_wait(false, false, true), "so is what loads");
    }

    #[test]
    fn a_cap_spaces_frames_and_no_cap_never_waits() {
        let start = Instant::now();
        let mut capped = Pace::new(Some(10.0));
        assert!(capped.due(start));
        capped.note(start);
        assert!(!capped.due(start + Duration::from_millis(50)));
        assert!(capped.due(start + Duration::from_millis(100)));
        assert_eq!(
            capped.until_due(start + Duration::from_millis(40)),
            Some(Duration::from_millis(60))
        );
        assert_eq!(capped.until_due(start + Duration::from_millis(100)), None);
        let mut free = Pace::new(None);
        free.note(start);
        assert!(free.due(start));
        assert_eq!(free.frames, 1);
        assert_eq!(free.until_due(start), None);
    }
}
