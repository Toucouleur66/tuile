// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The view a selection lands in.
//!
//! A selection is a round trip older than the camera it is drawn for: the
//! tiles it chose are the ones the eye saw when it was asked. Under a fast
//! move close to the ground, what came in at the edge since is ground nobody
//! chose — no tile, and no ancestor standing in for one, for the draw set
//! does not list it — and the globe's flat backdrop shows there.
//!
//! So the ground is chosen for two views at once, the present one and the one
//! the answer will be drawn in: the camera carried on by one round trip, at
//! the pace of the last one. The traversal selects their union, as it does
//! for two eyes. Nothing here is a setting:
//!
//! - the round trip is measured, from a generation sent to its selection
//!   read, the latest sample;
//! - the motion is the camera's own over that same time, whatever it is made
//!   of. A pan has no angular speed and is the case that shows the most: a
//!   margin of angle worked out from the turn alone would leave it bare;
//! - at rest there is no second view, and the selection is what it was.

use std::collections::VecDeque;
use std::time::Duration;

use glam::{DMat3, DQuat, DVec3};
use tuile_camera::GlobeCamera;
use tuile_core::geo::{ecef_to_geodetic, geodetic_to_ecef, Geodetic, WGS84_A};
use web_time::Instant;

/// What is known of the round trip and of the camera's way over the last one.
#[derive(Debug, Default)]
pub(super) struct Landing {
    /// The generations sent and not answered, oldest first.
    sent: VecDeque<(u64, Instant)>,
    /// How long the last selection read took from its views.
    round_trip: Option<Duration>,
    /// The camera at each frame, back to the last one a round trip old.
    way: VecDeque<(Instant, GlobeCamera)>,
}

impl Landing {
    /// Views went out as `generation`. One that does not follow the last is a
    /// new session's, which never answers the old one's.
    pub(super) fn sent(&mut self, generation: u64, now: Instant) {
        if self
            .sent
            .back()
            .is_some_and(|(last, _)| generation <= *last)
        {
            self.sent.clear();
        }
        self.sent.push_back((generation, now));
    }

    /// The draw set answers `generation`: the round trip of the latest views
    /// it covers. The server answers the latest of a burst, so the ones
    /// before it are answered with it.
    pub(super) fn answered(&mut self, generation: u64, now: Instant) {
        while let Some((asked, at)) = self.sent.front().copied() {
            if asked > generation {
                break;
            }
            self.round_trip = Some(now.saturating_duration_since(at));
            self.sent.pop_front();
        }
    }

    /// The frame's camera, `height` metres above the ground, and where it
    /// will be when the selection asked for now lands. `None` when nothing
    /// says it will be elsewhere: at rest, before a first round trip, or
    /// after a cut, which is no motion.
    pub(super) fn of(
        &mut self,
        camera: &GlobeCamera,
        height: f64,
        now: Instant,
    ) -> Option<GlobeCamera> {
        if self
            .way
            .back()
            .is_some_and(|(_, last)| is_a_cut(last, camera, height))
        {
            self.way.clear();
        }
        self.way.push_back((now, *camera));
        let round_trip = self.round_trip?;
        // The camera a round trip ago: the last one at least that old. Over
        // that time and not between two frames: a hand's events do not come
        // one a frame, and half the frames of a steady drag do not move.
        let old = |at: Instant| now.saturating_duration_since(at) >= round_trip;
        while self.way.get(1).is_some_and(|(at, _)| old(*at)) {
            self.way.pop_front();
        }
        let (at, before) = self.way.front()?;
        let elapsed = now.saturating_duration_since(*at).as_secs_f64();
        if elapsed <= 0.0 {
            return None;
        }
        carried_on(before, camera, height, round_trip.as_secs_f64() / elapsed)
    }
}

/// Whether the eye went further in one frame than it sees: the views share no
/// ground, and the way between them was not travelled.
fn is_a_cut(from: &GlobeCamera, to: &GlobeCamera, height: f64) -> bool {
    let h = height.max(0.0);
    let horizon = (h * (2.0 * WGS84_A + h)).sqrt();
    // An eye on the ground sees a few metres of it: a step is no cut.
    from.position.distance(to.position) > horizon.max(1_000.0)
}

/// `to` carried on by `times` the way from `from` to it. The turn goes on as
/// a turn. The height over the ground goes on by its ratio, as a zoom does:
/// a dive is carried closer to the ground, never through it.
fn carried_on(
    from: &GlobeCamera,
    to: &GlobeCamera,
    height: f64,
    times: f64,
) -> Option<GlobeCamera> {
    let basis = |c: &GlobeCamera| {
        let right = c.direction.cross(c.up).normalize_or_zero();
        DQuat::from_mat3(&DMat3::from_cols(right, c.up, -c.direction)).normalize()
    };
    let moved = to.position - from.position;
    if moved == DVec3::ZERO && from.direction == to.direction && from.up == to.up {
        return None;
    }
    let (q0, q1) = (basis(from), basis(to));
    let turn = q1 * q0.inverse();
    // The short way round: a quaternion and its opposite are one turn.
    let turn = if turn.w < 0.0 { -turn } else { turn };
    let turn = DQuat::from_scaled_axis(turn.to_scaled_axis() * times);

    let mut place = ecef_to_geodetic(to.position + moved * times);
    let ground = ecef_to_geodetic(to.position).height - height;
    let before = ecef_to_geodetic(from.position).height - ground;
    place.height = if height > 0.0 && before > 0.0 {
        ground + height * (height / before).powf(times)
    } else {
        ground + height
    };
    let camera = GlobeCamera {
        position: geodetic_to_ecef(Geodetic { ..place }),
        direction: (turn * to.direction).normalize(),
        up: (turn * to.up).normalize(),
        fovy: to.fovy,
    };
    (camera.position.is_finite() && camera.direction.is_finite() && camera.up.is_finite())
        .then_some(camera)
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::DVec2;

    const FRAME: Duration = Duration::from_millis(16);
    const ROUND_TRIP: Duration = Duration::from_millis(112);

    /// An eye `height` over the ellipsoid, `north` metres north of a place in
    /// the Alps, looking north `down` degrees under the horizon.
    fn eye(north: f64, height: f64, down: f64) -> GlobeCamera {
        let lat = 45.5f64.to_radians() + north / 6_367_000.0;
        let lon = 6.8f64.to_radians();
        let position = geodetic_to_ecef(Geodetic { lon, lat, height });
        let up = DVec3::new(lat.cos() * lon.cos(), lat.cos() * lon.sin(), lat.sin());
        let ahead = DVec3::new(-lat.sin() * lon.cos(), -lat.sin() * lon.sin(), lat.cos());
        let (s, c) = down.to_radians().sin_cos();
        GlobeCamera {
            position,
            direction: ahead * c - up * s,
            up: ahead * s + up * c,
            fovy: 50f64.to_radians(),
        }
    }

    /// A session whose selections take [`ROUND_TRIP`], its camera at
    /// `at(seconds)`: what the last frame says of the landing, and when.
    fn session(
        frames: u32,
        height: f64,
        at: impl Fn(f64) -> GlobeCamera,
    ) -> (Option<GlobeCamera>, f64) {
        let start = Instant::now();
        let mut landing = Landing::default();
        let mut last = (None, 0.0);
        let late = (ROUND_TRIP.as_millis() / FRAME.as_millis()) as u32;
        for k in 0..frames {
            let now = start + FRAME * k;
            let t = (FRAME * k).as_secs_f64();
            if k >= late {
                landing.answered(u64::from(k - late), now);
            }
            last = (landing.of(&at(t), height, now), t);
            landing.sent(u64::from(k), now);
        }
        last
    }

    /// Nothing moves, nothing more is asked for.
    #[test]
    fn at_rest_there_is_one_view() {
        assert!(session(40, 90.0, |_| eye(0.0, 90.0, 14.0)).0.is_none());
    }

    /// A motion that ended is forgotten after a round trip.
    #[test]
    fn a_stop_ends_it() {
        let stop = 0.3;
        let at = |t: f64| eye(2_000.0 * t.min(stop), 90.0, 14.0);
        assert!(session(18, 90.0, at).0.is_some());
        assert!(session(40, 90.0, at).0.is_none());
    }

    /// A pan close to the ground, the heading and the pitch never changing:
    /// the view chosen for is the one the selection is drawn in, though the
    /// hand's events come every third frame.
    #[test]
    fn a_pan_is_carried_on_to_where_the_selection_lands() {
        let event = FRAME.as_secs_f64() * 3.0;
        let at = |t: f64| eye(2_000.0 * (t / event + 1.0e-6).floor() * event, 90.0, 14.0);
        for frames in 30..36 {
            let (landing, t) = session(frames, 90.0, at);
            let landing = landing.expect("it moves");
            let there = at(t + ROUND_TRIP.as_secs_f64());
            // Within what one event moves.
            let off = landing.position.distance(there.position);
            assert!(off <= 2_000.0 * event * 1.01, "{off} m off");
            assert!(landing.direction.angle_between(there.direction) < 1.0e-3);
        }
    }

    /// The defect: in a slide along the ground, ground in the picture the
    /// selection is drawn in was in no view it was made for, margin of the
    /// culling included. With the landing view, all of it is.
    #[test]
    fn a_fast_slide_brings_in_no_ground_that_was_not_chosen_for() {
        let size = DVec2::new(1440.0, 760.0);
        // Backwards, which brings the ground in from under the eye.
        let at = |t: f64| eye(-2_000.0 * t, 90.0, 14.0);
        let (landing, t) = session(30, 90.0, at);
        let now = at(t).view_state(size);
        let landing = landing.expect("it moves").view_state(size);
        let drawn = at(t + ROUND_TRIP.as_secs_f64());
        let right = drawn.direction.cross(drawn.up).normalize();
        let tan = (drawn.fovy / 2.0).tan();
        let holds = |view: &tuile_core::traversal::ViewState, p: DVec3| {
            view.frustum().intersects_sphere(&tuile_core::math::Sphere {
                center: p,
                radius: 0.01,
            })
        };
        let (mut seen, mut missed, mut missed_by_both) = (0, 0, 0);
        for i in -9..=9 {
            for j in -9..=9 {
                let (x, y) = (f64::from(i) / 9.0, f64::from(j) / 9.0);
                let ray =
                    (drawn.direction + right * (x * tan * size.x / size.y) + drawn.up * (y * tan))
                        .normalize();
                let Some(p) = tuile_core::unchosen::globe_hit(drawn.position, ray) else {
                    continue;
                };
                seen += 1;
                missed += usize::from(!holds(&now, p));
                missed_by_both += usize::from(!holds(&now, p) && !holds(&landing, p));
            }
        }
        assert!(seen > 100, "{seen}");
        assert!(missed > seen / 10, "the slide shows nothing: {missed}");
        assert_eq!(missed_by_both, 0, "of {seen}, {missed} without");
    }

    /// A turn goes on as a turn.
    #[test]
    fn a_turn_is_carried_on() {
        let at = |t: f64| {
            let c = eye(0.0, 500.0, 20.0);
            let turn = DQuat::from_axis_angle(c.position.normalize(), 1.5 * t);
            GlobeCamera {
                direction: turn * c.direction,
                up: turn * c.up,
                ..c
            }
        };
        let (landing, t) = session(30, 500.0, at);
        let landing = landing.expect("it turns");
        let there = at(t + ROUND_TRIP.as_secs_f64());
        assert!(landing.direction.angle_between(there.direction) < 1.0e-6);
        assert!(landing.up.angle_between(there.up) < 1.0e-6);
        assert!(landing.position.distance(there.position) < 1.0e-3);
    }

    /// A dive, however fast, is never carried through the ground.
    #[test]
    fn a_dive_stays_over_the_ground() {
        let height = |t: f64| (4_000.0 - 8_000.0 * t).max(20.0);
        let t = FRAME.as_secs_f64() * 29.0;
        let (landing, _) = session(30, height(t), |t| eye(0.0, height(t), 60.0));
        let landing = ecef_to_geodetic(landing.expect("it moves").position).height;
        assert!(landing > 0.0 && landing < height(t), "{landing}");
    }

    /// A session begun again counts its generations from one: its answers are
    /// timed, not waited for behind the old session's.
    #[test]
    fn a_new_session_is_timed_from_its_own_views() {
        let start = Instant::now();
        let mut landing = Landing::default();
        (90..99).for_each(|g| landing.sent(g, start));
        let again = start + Duration::from_secs(5);
        landing.sent(1, again);
        landing.answered(1, again + ROUND_TRIP);
        assert_eq!(landing.round_trip, Some(ROUND_TRIP));
    }

    /// A cut is no motion: nothing is chosen beyond the place gone to.
    #[test]
    fn a_cut_is_not_carried_on() {
        let at = |t: f64| eye(if t < 0.4 { 0.0 } else { 900_000.0 }, 2_000.0, 30.0);
        for frames in 24..34 {
            assert!(session(frames, 2_000.0, at).0.is_none(), "{frames}");
        }
    }
}
