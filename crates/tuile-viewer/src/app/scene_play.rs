// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A scene played in the viewer: each frame drawn at its own second of
//! picture, on the shown clock — the eye the scene's view at that second
//! ([`tuile_scene::ResolvedScene::view_at`]), the instant its clocks say
//! ([`tuile_scene::ResolvedScene::clocks`]) — the same second a film of the
//! scene shows in its picture of that second.
//!
//! Whoever drives the viewer plays it, pauses it and moves it along
//! (`tuile://scene?playing=on|off&at=<seconds>`). It plays from the first
//! picture drawn, and holds its last picture at its end. Paused or ended, the
//! eye is the person's again, from the view it was left at.

use std::sync::Arc;

use tuile_camera::GlobeCamera;
use tuile_scene::ResolvedScene;

use crate::scene::Played;
use crate::steer::SceneAsk;

/// What a frame of a played scene shows: the eye, when the scene puts it
/// on this frame, and the scene's instant, when it states one.
#[derive(Debug, Clone, Copy)]
pub(super) struct Shown {
    pub(super) shown_s: f64,
    pub(super) camera: Option<GlobeCamera>,
    pub(super) instant: Option<f64>,
}

/// The shown clock, as whoever drives the viewer sets it.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Transport {
    /// The second of picture shown at `since`.
    from_s: f64,
    /// The wall instant `from_s` was shown at; `None` until the first frame.
    since: Option<f64>,
    playing: bool,
}

impl Transport {
    /// The second of picture shown at `wall`, never past `length_s`.
    fn at(&mut self, wall: f64, length_s: Option<f64>) -> f64 {
        let since = *self.since.get_or_insert(wall);
        let run = if self.playing {
            (wall - since).max(0.0)
        } else {
            0.0
        };
        let shown = self.from_s + run;
        match length_s {
            Some(length) => shown.min(length),
            None => shown,
        }
    }

    /// Holds the shown clock where it is at `wall`, and runs it again or
    /// not.
    fn set(&mut self, wall: f64, length_s: Option<f64>, from_s: Option<f64>, playing: bool) {
        let now = self.at(wall, length_s);
        let from = from_s.unwrap_or(now).max(0.0);
        self.from_s = length_s.map_or(from, |length| from.min(length));
        self.since = Some(wall);
        self.playing = playing;
    }
}

/// A scene being played.
pub(super) struct ScenePlay {
    scene: Arc<ResolvedScene>,
    length_s: Option<f64>,
    drives_the_eye: bool,
    transport: Transport,
    /// The eye is to be put once more though the scene does not run: it was
    /// just paused, or moved along.
    put_once: bool,
    /// The last frame showed the scene's last second.
    over: bool,
    /// Where `now` stands for a scene whose `time.at` is `now`: the wall's
    /// instant of the first frame.
    now_at: Option<f64>,
}

impl ScenePlay {
    pub(super) fn of(played: Option<Played>) -> Option<Self> {
        let played = played?;
        Some(Self {
            scene: played.scene,
            length_s: played.length_s,
            drives_the_eye: played.drives_the_eye,
            transport: Transport {
                from_s: 0.0,
                since: None,
                playing: true,
            },
            put_once: true,
            over: false,
            now_at: None,
        })
    }

    /// What the frame drawn at `wall` shows.
    pub(super) fn at(&mut self, wall: f64) -> Shown {
        let shown_s = self.transport.at(wall, self.length_s);
        // Its last second is shown once, then held with the eye let go.
        let runs = self.transport.playing && !self.over;
        self.over = self.is_over(shown_s);
        let camera = if self.drives_the_eye && (runs || self.put_once) {
            match self.scene.view_at(shown_s) {
                Ok(Some(view)) => Some(view.camera()),
                // No view at this second, or one only the ground gives:
                // the eye stays where it is.
                Ok(None) | Err(_) => None,
            }
        } else {
            None
        };
        self.put_once = false;
        let clocks = self.scene.clocks(shown_s);
        let at = clocks.at_unix.unwrap_or(*self.now_at.get_or_insert(wall));
        Shown {
            shown_s,
            camera,
            instant: Some(at + clocks.scene_s),
        }
    }

    /// Plays, pauses or moves the scene along as `ask` says, at `wall`.
    pub(super) fn ask(&mut self, ask: SceneAsk, wall: f64) {
        let playing = ask.playing.unwrap_or(self.transport.playing);
        self.transport.set(wall, self.length_s, ask.at_s, playing);
        self.put_once = true;
        self.over = false;
    }

    /// Whether the next frame shows another second of the scene.
    pub(super) fn moves(&self) -> bool {
        self.put_once || (self.transport.playing && !self.over)
    }

    fn is_over(&self, shown_s: f64) -> bool {
        self.length_s.is_some_and(|length| shown_s >= length)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn played(text: &str) -> ScenePlay {
        let opened = crate::scene::open(text, crate::scene::Notation::Yaml).expect("opens");
        ScenePlay::of(opened.played).expect("played")
    }

    const SPANS: &str = "scene: 0\ntime:\n  at: \"2026-06-21T12:00:00Z\"\ncamera:\n  then:\n    - { pose: { eye: { lon: 0, lat: 0, height_m: 1000 }, heading_deg: 0, pitch_deg: 10 }, until: 5 }\n    - { pose: { eye: { lon: 1, lat: 0, height_m: 1000 }, heading_deg: 0, pitch_deg: 10 }, until: 10 }\n";

    /// Whether `shown` puts the eye where the scene's view at `second` is.
    fn eye_at(play: &ScenePlay, shown: &Shown, second: f64) -> bool {
        let camera = shown.camera.expect("the scene's eye");
        let view = play.scene.view_at(second).unwrap().expect("a view");
        camera.position.distance(view.camera().position) < 1e-6
    }

    /// **A played scene shows each frame at its own second of picture**:
    /// from the first frame drawn, its view and its instant, held at its
    /// end; paused it holds, and moved along it shows that second.
    #[test]
    fn a_played_scene_shows_each_frame_at_its_second() {
        let mut play = played(SPANS);
        let wall = 1_000.0;
        let first = play.at(wall);
        assert_eq!(first.shown_s, 0.0);
        assert!(eye_at(&play, &first, 0.0), "{first:?}");
        let noon = 1_782_043_200.0;
        assert_eq!(first.instant, Some(noon));
        let at_ten = play.at(wall + 10.0);
        assert_eq!(at_ten.shown_s, 10.0);
        assert!(eye_at(&play, &at_ten, 10.0), "{at_ten:?}");
        assert!(!eye_at(&play, &at_ten, 0.0), "the eye moved");
        // Past its end it holds its last second, and asks for no frame.
        let after = play.at(wall + 30.0);
        assert_eq!(after.shown_s, 10.0);
        assert!(after.camera.is_none(), "the eye is the person's again");
        assert!(!play.moves());

        // Moved along, paused: that second, once; then it holds.
        play.ask(
            SceneAsk {
                playing: Some(false),
                at_s: Some(5.0),
            },
            wall + 31.0,
        );
        assert!(play.moves(), "the eye is still to be put");
        let paused = play.at(wall + 40.0);
        assert_eq!(paused.shown_s, 5.0);
        assert!(eye_at(&play, &paused, 5.0), "put once where it was moved");
        assert!(
            play.at(wall + 41.0).camera.is_none(),
            "and left to the person"
        );
        assert!(!play.moves());
        // Played again, from where it was held.
        play.ask(
            SceneAsk {
                playing: Some(true),
                at_s: None,
            },
            wall + 50.0,
        );
        assert!(play.moves());
        assert_eq!(play.at(wall + 52.0).shown_s, 7.0);
    }

    /// A keyed clock with a still camera: the instant is the scene's, the
    /// eye the person's.
    #[test]
    fn a_keyed_clock_sets_the_instant_and_leaves_the_eye() {
        let mut play = played(
            "scene: 0\ntime:\n  at: \"2026-06-21T12:00:00Z\"\n  pace: { keys: [[0, 0], [10, 600]] }\n",
        );
        let first = play.at(500.0);
        assert!(first.camera.is_none());
        let later = play.at(510.0);
        assert_eq!(later.instant, Some(1_782_043_200.0 + 600.0));
        assert!(play.moves(), "no length: it runs on");
    }
}
