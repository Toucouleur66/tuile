// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A film's cameras, from a tape.
//!
//! A tape is one of two things, and says which. A **recorded session** states
//! the wall instant each of its frames was drawn at
//! ([`crate::session::FrameContext::wall`], on
//! [`crate::session::FRAME_TOPIC`]): its frames came at a display's uneven
//! pace, and a film of it takes its cameras by those instants. A tape that
//! states none was **written frame by frame**, to be drawn frame for frame:
//! its film is its cameras, one a picture.
//!
//! The camera messages' log time tells them apart in nothing and times
//! nothing: in both it is the frame index over sixty.

use std::fmt;

use crate::{pace, session, Frame, Pace, TapeError};

/// A film's cameras: frame `n` (from 1) is `frames[n - 1]`.
#[derive(Debug, Clone, PartialEq)]
pub struct FilmCameras {
    pub frames: Vec<Frame>,
    pub timing: Timing,
}

/// How a film's cameras were taken from its tape.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Timing {
    /// One picture a camera of the tape, as written.
    FrameForFrame,
    /// Resampled by the instants of a recording: `cameras` recorded with one,
    /// over `seconds`.
    AsRecorded { cameras: usize, seconds: f64 },
}

impl fmt::Display for Timing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FrameForFrame => write!(f, "frame for frame: the tape states no instants"),
            Self::AsRecorded { cameras, seconds } => write!(
                f,
                "a recording of {cameras} cameras over {seconds:.3} s, resampled by its instants"
            ),
        }
    }
}

/// How short of a picture's instant a recording may end and still have that
/// picture, in pictures: a wall instant in Unix seconds is resolved to a
/// quarter of a microsecond, so a whole number of periods is not read back
/// whole.
const LAST_PICTURE_SLACK: f64 = 1e-3;

/// The cameras of a film of `fps` pictures a second, from the bytes of a
/// tape.
///
/// Of a recording, picture `k` (from 0) is the camera `k / fps` seconds after
/// the first recorded one: the camera recorded there, or the two around it
/// blended ([`pace::blend`]). A camera recorded with no instant was not drawn
/// and is passed over. A wall clock set back during the session takes no time
/// off it: the step counts for nothing.
///
/// Of any other tape, its frames as [`crate::Tape::next_frame`] gives them,
/// whatever `fps` is.
pub fn cameras(bytes: &[u8], fps: u32) -> Result<FilmCameras, TapeError> {
    let recorded = session::read_bytes(bytes)?;
    let mut timed: Vec<(f64, Frame)> = Vec::new();
    let (mut seconds, mut before) = (0.0_f64, None::<f64>);
    for frame in &recorded {
        let Some(context) = frame.context else {
            continue;
        };
        seconds += before.map_or(0.0, |wall| (context.wall - wall).max(0.0));
        before = Some(context.wall);
        timed.push((seconds, frame.camera));
    }
    if timed.is_empty() {
        return Ok(FilmCameras {
            frames: recorded.into_iter().map(|r| r.camera).collect(),
            timing: Timing::FrameForFrame,
        });
    }
    let period = Pace::per_second(u64::from(fps)).map_err(TapeError::NotAPath)?;
    Ok(FilmCameras {
        frames: resample(&timed, period),
        timing: Timing::AsRecorded {
            cameras: timed.len(),
            seconds,
        },
    })
}

/// One camera every `period`, from cameras at instants that never go back.
/// `timed` is not empty and begins at 0.
fn resample(timed: &[(f64, Frame)], period: Pace) -> Vec<Frame> {
    let last = timed.len() - 1;
    let pictures = (period.index_at(timed[last].0) + LAST_PICTURE_SLACK) as u64 + 1;
    let mut at = 0;
    (0..pictures)
        .map(|k| {
            let t = period.time_of(k);
            while at < last && timed[at + 1].0 <= t {
                at += 1;
            }
            let (t0, a) = timed[at];
            match timed.get(at + 1) {
                // `t1 > t`, by the loop above, and `t0 <= t`.
                Some(&(t1, b)) => pace::blend(&a, &b, (t - t0) / (t1 - t0)),
                None => a,
            }
        })
        .collect()
}
