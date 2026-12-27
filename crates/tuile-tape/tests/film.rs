// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A film's cameras from a tape: a recording at the speed flown, a path
//! written frame by frame to the bit.

use glam::DVec3;
use tuile_tape::film::{cameras, Timing};
use tuile_tape::session::FrameContext;
use tuile_tape::{Clock, Frame, Pace, Tape};

/// A wall instant as a recording states it, Unix seconds.
const BEGAN: f64 = 1_782_043_200.123;

/// The flight, `t` seconds in: 100 m/s along x, turning 0.2 rad/s about z.
fn flown(t: f64) -> Frame {
    let (s, c) = libm::sincos(0.2 * t);
    Frame {
        position: [6_400_000.0, 100.0 * t, 0.0],
        direction: [c, s, 0.0],
        up: [0.0, 0.0, 1.0],
        fovy: 0.8,
    }
}

fn context(wall: f64) -> FrameContext {
    FrameContext {
        wall,
        instant: wall,
        rate: 1.0,
        offset: 0.0,
        viewport: [1280, 720],
        scale: 1.0,
        render_origin: [0.0; 3],
    }
}

/// A session as a page records one, in memory: each camera with the wall
/// instant it was drawn at, or none.
fn recording(frames: &[(Option<f64>, Frame)]) -> Vec<u8> {
    let mut tape = Tape::in_memory().expect("opens");
    for (at, camera) in frames {
        tape.push(*camera);
        if let Some(at) = at {
            tape.push_context(&context(BEGAN + at));
        }
    }
    tape.finish_in_memory().expect("closes").1
}

fn near(frame: &Frame, t: f64) {
    let want = flown(t);
    let apart = DVec3::from_array(frame.position).distance(DVec3::from_array(want.position));
    // A wall instant is resolved to 2.4e-7 s: 24 µm at 100 m/s.
    assert!(apart < 1e-3, "at {t} s: {apart} m from the path");
    let turned = DVec3::from_array(frame.direction).distance(DVec3::from_array(want.direction));
    assert!(turned < 1e-5, "at {t} s: the look is {turned} off");
}

/// Recorded at an uneven pace, the film shows where the eye was at each of
/// its own instants: as many pictures as the flight lasted, not as many as
/// the display drew.
#[test]
fn a_recording_plays_at_the_speed_flown() {
    let drawn = [0.0, 0.008, 0.05, 0.25, 0.262, 0.5, 0.9, 1.0];
    let bytes = recording(&drawn.map(|t| (Some(t), flown(t))));
    let film = cameras(&bytes, 10).expect("reads");
    assert_eq!(film.frames.len(), 11);
    for (k, frame) in film.frames.iter().enumerate() {
        near(frame, k as f64 / 10.0);
    }
    assert!(
        matches!(film.timing, Timing::AsRecorded { cameras: 8, seconds } if (seconds - 1.0).abs() < 1e-6),
        "{:?}",
        film.timing
    );
    // Twice the rate, the same flight.
    assert_eq!(cameras(&bytes, 20).expect("reads").frames.len(), 21);
}

/// A camera held, which the tape stores once, is held for the time it was,
/// not for the number of frames drawn meanwhile.
#[test]
fn a_hold_lasts_the_time_it_lasted() {
    let (here, there) = (flown(0.0), flown(1.0));
    let bytes = recording(&[
        (Some(0.0), here),
        (Some(0.01), here),
        (Some(0.02), here),
        (Some(1.0), here),
        (Some(1.5), there),
    ]);
    let film = cameras(&bytes, 4).expect("reads");
    assert_eq!(film.frames.len(), 7);
    assert!(film.frames[..4].iter().all(|f| *f == here));
    // Still here as the second ends, half way half a second later.
    near(&film.frames[4], 0.0);
    near(&film.frames[5], 0.5);
    near(&film.frames[6], 1.0);
}

/// A camera drawn with no picture states no instant and is passed over; a
/// wall clock set back takes no time off the flight.
#[test]
fn what_states_no_time_takes_none() {
    let bytes = recording(&[
        (Some(10.0), flown(0.0)),
        (None, flown(9.0)),
        (Some(10.5), flown(0.5)),
        (Some(3.0), flown(0.5)),
        (Some(3.5), flown(1.0)),
    ]);
    let film = cameras(&bytes, 4).expect("reads");
    assert_eq!(film.frames.len(), 5);
    for (k, frame) in film.frames.iter().enumerate() {
        near(frame, k as f64 / 4.0);
    }
}

/// A path written frame by frame is its own film, camera for camera and bit
/// for bit, at any frame rate — whatever it states of its sky's instants or
/// its frame period.
#[test]
fn a_tape_written_frame_by_frame_is_drawn_frame_for_frame() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("path.mcap");
    let written = [flown(0.0), flown(0.1), flown(0.1), flown(0.1), flown(2.0)];
    let mut tape = Tape::recording(&path).expect("records");
    tape.set_clock(Clock {
        start_utc: BEGAN,
        seconds_per_frame: 3600.0,
    })
    .expect("clock");
    tape.set_pace(Pace::per_second(24).expect("pace"))
        .expect("pace");
    for camera in written {
        tape.push(camera);
    }
    tape.finish().expect("closes");
    let bytes = std::fs::read(&path).expect("read");
    for fps in [1, 30, 60] {
        let film = cameras(&bytes, fps).expect("reads");
        assert_eq!(film.timing, Timing::FrameForFrame);
        assert_eq!(film.frames, written);
    }
}
