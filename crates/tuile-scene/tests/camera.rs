// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The camera's forms: each read, refused at its node, and evaluated into
//! the view a camera takes, measured. And every document written before
//! them keeps its meaning.

#![allow(clippy::unwrap_used, clippy::panic)]

use tuile_scene::camera::{self, Clocks};
use tuile_scene::compile::ResolvedScene;
use tuile_scene::{from_json, from_yaml, ErrorKind, Place, ResolvedPace, SceneError, View};

fn scene(body: &str) -> ResolvedScene {
    from_yaml(&format!("scene: 0\n{body}"))
        .unwrap_or_else(|e| panic!("{e}"))
        .compile()
}

fn refused(body: &str) -> SceneError {
    from_yaml(&format!("scene: 0\n{body}")).unwrap_err()
}

fn view(scene: &ResolvedScene, shown_s: f64) -> View {
    scene.view_at(shown_s).unwrap().unwrap()
}

const EYE: &str = "{ lon: 6.8872, lat: 45.8790, height_m: 4050 }";

// ── Validation: what reads, what is refused, and where ───────────────────

#[test]
fn every_new_form_reads() {
    let documents = [
        // #754 (1), (3): pose fields as expressions, keys that pass.
        format!(
            "camera:\n  pose:\n    eye: {EYE}\n    heading_deg: 120\n    \
             pitch_deg: {{ keys: [[0, 6, pass], [10, 9, pass], [20, 11]] }}\n"
        ),
        // #716 (3), (5), (6): a turn, a field over time, an ease per key.
        format!(
            "camera:\n  pose:\n    eye: {EYE}\n    \
             heading_deg: {{ turn: {{ from_deg: 120, turns: 1.5, over_s: 20 }} }}\n    \
             pitch_deg: 8\n  field_deg: {{ keys: [[0, 50, smooth], [14, 45, step], [24, 55]] }}\n"
        ),
        // #716 (4): a turn from where the heading is.
        format!(
            "camera:\n  pose:\n    eye: {EYE}\n    \
             heading_deg: {{ turn: {{ from_deg: {{ keys: [[0, 90], [14, 140]] }}, start_s: 14, rate_deg_s: 8 }} }}\n    \
             pitch_deg: 8\n"
        ),
        // #754 (4), #716 (1), (2): a follow, a timed line, a gaze, a keyed pace.
        FLYOVER.to_owned(),
    ];
    for text in documents {
        let document = from_yaml(&format!("scene: 0\n{text}")).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            from_json(&document.to_canonical_json()).unwrap(),
            document,
            "{text}"
        );
        assert_eq!(from_yaml(&document.to_yaml()).unwrap(), document, "{text}");
        document.validate().unwrap();
    }
}

/// The case of the keyed flyover: a line timed by stops with a dwell, a
/// clock stated as dates and eased, a follow with a gaze above the subject.
const FLYOVER: &str = "\
time:
  at: \"2026-06-21T06:30:00+02:00\"
  pace: { keys: [[0, 0, pass], [8, \"2026-06-21T07:30:00+02:00\", pass],
                 [14, \"2026-06-21T09:00:00+02:00\", pass], [24, \"2026-06-21T11:00:00+02:00\"]] }
camera:
  follow:
    subject:
      timed:
        of: { line: [[6.208, 45.837, 494], [6.230, 45.840, 1100], [6.265, 45.845, 1685]] }
        stops:
          - [0, \"2026-06-21T06:30:00+02:00\"]
          - [0.45, \"2026-06-21T07:30:00+02:00\"]
          - [0.45, \"2026-06-21T07:52:30+02:00\"]
          - [1, \"2026-06-21T11:00:00+02:00\"]
    heading_deg: { turn: { from_deg: 70, start_s: 14, rate_deg_s: 8 } }
    pitch_deg: { keys: [[0, 26.6, pass], [8, 29.1, pass], [14, 71.6, pass], [24, 31.0]] }
    distance_m: { keys: [[0, 1342, pass], [8, 1030, pass], [14, 949, pass], [24, 2915]] }
    look_at: { offset: { of: subject, up_m: 210 } }
  field_deg: { keys: [[0, 50], [8, 50, smooth], [14, 45, smooth], [24, 55]] }
";

fn pose_with(field: &str, value: &str) -> String {
    let mut lines = vec![
        format!("    eye: {EYE}"),
        "    heading_deg: 0".to_owned(),
        "    pitch_deg: 0".to_owned(),
    ];
    match lines.iter_mut().find(|l| l.trim_start().starts_with(field)) {
        Some(line) => *line = format!("    {field}: {value}"),
        None => lines.push(format!("    {field}: {value}")),
    }
    format!("camera:\n  pose:\n{}\n", lines.join("\n"))
}

const FOLLOW: &str =
    "camera:\n  follow:\n    subject: { lon: 6.2, lat: 45.8, height_m: 1000 }\n    \
                      heading_deg: 0\n    pitch_deg: 30\n    distance_m: 1000\n";

/// A refused document, the node of its refusal, and what the refusal is.
type Case<At> = (String, At, fn(&ErrorKind) -> bool);

/// Each refusal, at the node that says it.
#[test]
fn each_form_is_refused_at_its_node() {
    let cases: &[Case<&str>] = &[
        (
            format!("{FOLLOW}  pose:\n    eye: {EYE}\n    heading_deg: 0\n    pitch_deg: 0\n"),
            "/camera/follow",
            |k| matches!(k, ErrorKind::Conflict { .. }),
        ),
        (
            pose_with("pitch_deg", "{ keys: [[0, 6, pass], [10, 9, glide]] }"),
            "/camera/pose/pitch_deg/keys/1/2",
            |k| matches!(k, ErrorKind::UnknownWord { .. }),
        ),
        (
            pose_with("pitch_deg", "{ keys: [[0, 95, pass], [10, 9]] }"),
            "/camera/pose/pitch_deg/keys/0/1",
            |k| matches!(k, ErrorKind::OutOfRange { .. }),
        ),
        (
            pose_with("eye", "{ keys: [[0, { lon: 6, lat: 45, height_m: 0 }], [5, { lon: 6, lat: 95, height_m: 0 }]] }"),
            "/camera/pose/eye/keys/1/1/lat",
            |k| matches!(k, ErrorKind::OutOfRange { .. }),
        ),
        (
            pose_with("heading_deg", "{ turn: { rate_deg_s: 8 } }"),
            "/camera/pose/heading_deg/turn",
            // No span before it to have left a heading.
            |k| *k == ErrorKind::Missing { field: "from_deg" },
        ),
        (
            pose_with("heading_deg", "{ turn: { from_deg: 0, rate_deg_s: 8, turns: 1 } }"),
            "/camera/pose/heading_deg/turn/turns",
            |k| matches!(k, ErrorKind::Conflict { .. }),
        ),
        (
            pose_with("heading_deg", "{ turn: { from_deg: 0, turns: 1 } }"),
            "/camera/pose/heading_deg/turn",
            |k| *k == ErrorKind::Missing { field: "over_s" },
        ),
        (
            pose_with("heading_deg", "{ turn: { from_deg: 0, turns: 1, over_s: 0 } }"),
            "/camera/pose/heading_deg/turn/over_s",
            |k| matches!(k, ErrorKind::OutOfRange { .. }),
        ),
        (
            pose_with("heading_deg", "{ turn: { from_deg: 0, rate_deg_s: 1 }, keys: [[0, 1]] }"),
            "/camera/pose/heading_deg",
            |k| matches!(k, ErrorKind::NotAnExpression { count: 2 }),
        ),
        (
            pose_with("pitch_deg", "{ turn: { from_deg: 0, rate_deg_s: 1 } }"),
            "/camera/pose/pitch_deg/turn",
            |k| matches!(k, ErrorKind::OperatorNotHere { .. }),
        ),
        (
            pose_with("heading_deg", "{ timed: {} }"),
            "/camera/pose/heading_deg/timed",
            |k| matches!(k, ErrorKind::OperatorNotHere { .. }),
        ),
        (
            pose_with("eye", "{ offset: { of: subject } }"),
            "/camera/pose/eye/offset",
            |k| matches!(k, ErrorKind::OperatorNotHere { .. }),
        ),
        (
            pose_with("field_deg", "50"),
            "/camera/pose/field_deg",
            |k| matches!(k, ErrorKind::UnknownField { .. }),
        ),
        (
            format!("{FOLLOW}  field_deg: 180\n"),
            "/camera/field_deg",
            |k| matches!(k, ErrorKind::OutOfRange { .. }),
        ),
        (
            format!("{FOLLOW}  field_deg: {{ keys: [[0, 50], [5, 0]] }}\n"),
            "/camera/field_deg/keys/1/1",
            |k| matches!(k, ErrorKind::OutOfRange { .. }),
        ),
        (
            FOLLOW.replace("distance_m: 1000", "distance_m: 0"),
            "/camera/follow/distance_m",
            |k| matches!(k, ErrorKind::OutOfRange { .. }),
        ),
        (
            format!("{FOLLOW}    look_at: {{ offset: {{ of: subject, east_m: 5, ahead_m: 10 }} }}\n"),
            "/camera/follow/look_at/offset/ahead_m",
            |k| matches!(k, ErrorKind::Conflict { .. }),
        ),
        (
            format!("{FOLLOW}    look_at: {{ offset: {{ of: eye, up_m: 10 }} }}\n"),
            "/camera/follow/look_at/offset/of",
            |k| matches!(k, ErrorKind::UnknownWord { .. }),
        ),
        (
            format!("{FOLLOW}    look_at: {{ offset: {{ of: subject, back_m: 10 }} }}\n"),
            "/camera/follow/look_at/offset/back_m",
            |k| matches!(k, ErrorKind::UnknownField { .. }),
        ),
    ];
    for (body, at, kind) in cases {
        let e = refused(body);
        assert_eq!(e.path.pointer(), *at, "{body}\n{e}");
        assert!(kind(&e.kind), "{body}\n{e}");
    }
}

fn timed(stops: &str, extra: &str) -> String {
    format!(
        "time:\n  at: \"2026-06-21T06:30:00+02:00\"\ncamera:\n  follow:\n    subject:\n      timed:\n        \
         of: {{ line: [[6.20, 45.80, 500], [6.21, 45.80, 600]] }}\n        stops: {stops}\n{extra}    \
         heading_deg: 0\n    pitch_deg: 30\n    distance_m: 1000\n"
    )
}

#[test]
fn a_timed_line_is_refused_at_its_node() {
    let at = "/camera/follow/subject/timed";
    let cases: &[Case<String>] = &[
        (
            timed("[[0, 0], [0.5, 60], [0.4, 120]]", ""),
            format!("{at}/stops/2/0"),
            |k| matches!(k, ErrorKind::GoesBack { .. }),
        ),
        (
            timed("[[0, 60], [0.5, 60]]", ""),
            format!("{at}/stops/1/1"),
            |k| matches!(k, ErrorKind::KeysOutOfOrder { .. }),
        ),
        (
            timed("[[0, 0], [1.2, 60]]", ""),
            format!("{at}/stops/1/0"),
            |k| matches!(k, ErrorKind::OutOfRange { .. }),
        ),
        (
            timed("[[0, 0], [{ along_m: 5000 }, 60]]", ""),
            format!("{at}/stops/1/0/along_m"),
            |k| matches!(k, ErrorKind::OutOfRange { .. }),
        ),
        (
            timed("[[0, 0], [1, 60]]", "        law: tobler\n"),
            format!("{at}/law"),
            |k| matches!(k, ErrorKind::NotInThisVersion { .. }),
        ),
        (
            timed("[[0, now], [1, 60]]", ""),
            format!("{at}/stops/0/1"),
            |k| matches!(k, ErrorKind::BadInstant { .. }),
        ),
        // An empty list is no stop: the line is timed by nothing, as one
        // that states neither `stops` nor `along`.
        (timed("[]", ""), at.to_owned(), |k| {
            matches!(k, ErrorKind::Missing { field: "stops" })
        }),
        (
            timed("[[0, 0], [1, 60]]", "").replace("[6.21, 45.80, 600]", "[6.21, 45.80]"),
            format!("{at}/of/line/1"),
            |k| matches!(k, ErrorKind::NotInThisVersion { .. }),
        ),
        (
            timed("[[0, 0], [1, 60]]", "").replace(", [6.21, 45.80, 600]", ""),
            format!("{at}/of/line"),
            |k| matches!(k, ErrorKind::WrongType { .. }),
        ),
        (
            timed("[[0, 0], [1, 60]]", "").replace("of: {", "of: { heights: ground,"),
            format!("{at}/of/heights"),
            |k| matches!(k, ErrorKind::NotInThisVersion { .. }),
        ),
    ];
    for (body, at, kind) in cases {
        let e = refused(body);
        assert_eq!(e.path.pointer(), *at, "{body}\n{e}");
        assert!(kind(&e.kind), "{body}\n{e}");
    }
    // A date with no date to count from.
    let e = refused(
        &timed("[[0, \"2026-06-21T06:30:00+02:00\"], [1, 60]]", "")
            .replace("  at: \"2026-06-21T06:30:00+02:00\"\n", "  at: now\n"),
    );
    assert_eq!(e.path.pointer(), format!("{at}/stops/0/1"));
    assert_eq!(e.kind, ErrorKind::NeedsInstant);
}

#[test]
fn a_keyed_pace_is_refused_at_its_node() {
    let e = refused("time:\n  pace: { keys: [[0, 0], [8, \"2026-06-21T07:30:00+02:00\"]] }\n");
    assert_eq!(e.path.pointer(), "/time/pace/keys/1/1");
    assert_eq!(e.kind, ErrorKind::NeedsInstant);
    let e = refused("time:\n  pace: { keys: [[0, 60], [8, 600]] }\n");
    assert_eq!(e.path.pointer(), "/time/pace");
    assert!(matches!(e.kind, ErrorKind::OutOfRange { .. }), "{e}");
    let e = refused(
        "time:\n  at: \"2026-06-21T06:30:00+02:00\"\n  \
         pace: { keys: [[0, 0], [8, \"2026-06-21T06:00:00+02:00\"]] }\n",
    );
    assert_eq!(e.path.pointer(), "/time/pace/keys/1/1");
    assert!(matches!(e.kind, ErrorKind::GoesBack { .. }), "{e}");
    let e = refused("time:\n  pace: { keys: [[0, 0], [8, 60, drift]] }\n");
    assert_eq!(e.path.pointer(), "/time/pace/keys/1/2");
    assert!(matches!(e.kind, ErrorKind::UnknownWord { .. }), "{e}");
}

// ── Evaluation, measured ────────────────────────────────────────────────

/// #754 (1): a pitch keyed to pass. The speed is the same on both sides of
/// an inner key (within what a difference over 1 ms tells: the curve's
/// second derivative times the step, under 0.01°/s here), the value is
/// monotone between neighbours, and it never overshoots them.
#[test]
fn a_passing_pitch_keeps_its_speed_and_its_bounds() {
    let s = scene(&pose_with(
        "pitch_deg",
        "{ keys: [[0, 6, pass], [5, 8, pass], [10, 9, pass], [15, 4, pass], [20, 3]] }",
    ));
    let pitch = |t: f64| view(&s, t).pitch_deg;
    let h = 1e-3;
    for t in [5.0, 15.0] {
        let (before, after) = ((pitch(t) - pitch(t - h)) / h, (pitch(t + h) - pitch(t)) / h);
        assert!((before - after).abs() < 0.01, "at {t}: {before} vs {after}");
        assert!(before.abs() > 0.05, "at {t} it moves: {before}");
    }
    for [(t0, v0), (t1, v1)] in [
        [(0.0, 6.0_f64), (5.0, 8.0)],
        [(5.0, 8.0), (10.0, 9.0)],
        [(10.0, 9.0), (15.0, 4.0)],
        [(15.0, 4.0), (20.0, 3.0)],
    ] {
        let mut previous = v0;
        for n in 0..=500 {
            let t = t0 + (t1 - t0) * f64::from(n) / 500.0;
            let v = pitch(t);
            assert!((v0.min(v1)..=v0.max(v1)).contains(&v), "{v} at {t}");
            assert!((v - previous) * (v1 - v0) >= -1e-12, "turns back at {t}");
            previous = v;
        }
    }
}

/// #716 (3): one turn and a half is 540°, unwrapped, at a constant rate,
/// then held.
#[test]
fn a_turn_goes_round_more_than_once() {
    let s = scene(&pose_with(
        "heading_deg",
        "{ turn: { from_deg: 120, turns: 1.5, over_s: 20 } }",
    ));
    let heading = |t: f64| view(&s, t).heading_deg;
    assert_eq!(heading(0.0), 120.0);
    assert_eq!(heading(20.0) - heading(0.0), 540.0);
    assert_eq!(heading(10.0), 120.0 + 270.0);
    assert_eq!(heading(60.0), 660.0);
    // Never folded back: every step forward is the rate's.
    for n in 0..200 {
        let t = f64::from(n) / 10.0;
        let step = heading(t + 0.1) - heading(t);
        assert!((step - 2.7).abs() < 1e-9, "at {t}: {step}");
    }
    // Counter-clockwise when the rate is negative.
    let s = scene(&pose_with(
        "heading_deg",
        "{ turn: { from_deg: 10, rate_deg_s: -8 } }",
    ));
    assert_eq!(view(&s, 5.0).heading_deg, -30.0);
}

/// #716 (4): a turn from where the heading is — the heading follows its
/// keys until the turn starts, then turns from there: one movement, no
/// swing to a stated bearing.
#[test]
fn a_turn_starts_from_where_the_heading_is() {
    let s = scene(&pose_with(
        "heading_deg",
        "{ turn: { from_deg: { keys: [[0, 90], [10, 140]] }, start_s: 14, rate_deg_s: 8 } }",
    ));
    let heading = |t: f64| view(&s, t).heading_deg;
    assert_eq!(heading(5.0), 115.0);
    assert_eq!(heading(12.0), 140.0);
    assert_eq!(heading(14.0), 140.0);
    assert_eq!(heading(16.5), 160.0);
    // Continuous at the start.
    assert!((heading(14.0 + 1e-9) - heading(14.0 - 1e-9)).abs() < 1e-6);
}

/// #754 (3): the eye, the heading and the pitch move each by its own
/// expression.
#[test]
fn a_poses_fields_move_independently() {
    let s = scene(
        "camera:\n  pose:\n    \
         eye: { keys: [[0, { lon: 6.0, lat: 45.0, height_m: 1000 }], [10, { lon: 6.1, lat: 45.0, height_m: 3000 }]] }\n    \
         heading_deg: { keys: [[20, 0], [30, 90]] }\n    pitch_deg: 12\n",
    );
    let (a, b, c) = (view(&s, 0.0), view(&s, 5.0), view(&s, 25.0));
    // Over the first ten seconds only the eye moves.
    assert_eq!((a.heading_deg, a.pitch_deg), (b.heading_deg, b.pitch_deg));
    assert!((b.eye.lon - 6.05).abs() < 1e-12 && (b.eye.height_m - 2000.0).abs() < 1e-9);
    assert_eq!(b.eye.lat, 45.0);
    // From the twentieth only the heading.
    assert_eq!(c.eye, view(&s, 10.0).eye);
    assert_eq!(c.heading_deg, 45.0);
    assert_eq!(c.pitch_deg, 12.0);
}

/// #754 (3): keys of places cross the antimeridian the short way.
#[test]
fn keys_of_places_take_the_short_way_round() {
    let s = scene(
        "camera:\n  pose:\n    \
         eye: { keys: [[0, { lon: 179, lat: 0, height_m: 0 }], [10, { lon: -179, lat: 0, height_m: 0 }]] }\n    \
         heading_deg: 0\n    pitch_deg: 0\n",
    );
    let lon = view(&s, 5.0).eye.lon;
    assert!((lon.abs() - 180.0).abs() < 1e-9, "{lon}");
    assert!((view(&s, 2.5).eye.lon - 179.5).abs() < 1e-9);
}

/// #716 (5): the field, eased per key, reaches the view.
#[test]
fn the_field_of_view_moves_with_its_keys() {
    let s = scene(&format!(
        "{FOLLOW}  field_deg: {{ keys: [[0, 50, smooth], [10, 40, step], [20, 60]] }}\n"
    ));
    let field = |t: f64| view(&s, t).field_deg.unwrap();
    assert_eq!(field(0.0), 50.0);
    assert_eq!(field(5.0), 45.0);
    // Smooth: at rest at both keys.
    assert!((field(0.001) - 50.0).abs() < 1e-4);
    assert!((field(9.999) - 40.0).abs() < 1e-4);
    // Step: held, then cut.
    assert_eq!(field(19.999), 40.0);
    assert_eq!(field(20.0), 60.0);
    assert_eq!(view(&scene(FOLLOW), 0.0).field_deg, None);
}

/// #754 (4): the eye stands `distance_m` from the subject, back along the
/// heading, up at the pitch; its line of sight is the stated heading and
/// pitch, within the angle between the two places' verticals (1 km over
/// the Earth's radius, 0.009°).
#[test]
fn follow_puts_the_eye_behind_the_subject() {
    let s = scene(
        "camera:\n  follow:\n    subject: { lon: 6.2, lat: 45.8, height_m: 1000 }\n    \
         heading_deg: 250\n    pitch_deg: 21\n    distance_m: 1030\n",
    );
    let v = view(&s, 0.0);
    let subject = Place {
        lon: 6.2,
        lat: 45.8,
        height_m: 1000.0,
    };
    let distance = camera::ecef(v.eye).distance(camera::ecef(subject));
    assert!((distance - 1030.0).abs() < 1e-6, "{distance}");
    assert!((v.heading_deg - 250.0).abs() < 0.02, "{}", v.heading_deg);
    assert!((v.pitch_deg - 21.0).abs() < 0.02, "{}", v.pitch_deg);
    // The eye is above the subject by about distance × sin(pitch).
    let rise = v.eye.height_m - 1000.0;
    assert!(
        (rise - 1030.0 * 21f64.to_radians().sin()).abs() < 1.0,
        "{rise}"
    );
    // The line of sight goes through the subject.
    let to_subject = (camera::ecef(subject) - camera::ecef(v.eye)).normalize();
    assert!(v.forward().dot(to_subject) > 1.0 - 1e-12);
}

/// #754 (4): a gaze above the subject leaves the eye where it was, bit for
/// bit, and only lifts the line of sight onto the offset point.
#[test]
fn a_gaze_leaves_the_eye_where_it_was() {
    let plain = scene(FOLLOW);
    let gazing = scene(&format!(
        "{FOLLOW}    look_at: {{ offset: {{ of: subject, up_m: 210 }} }}\n"
    ));
    let (a, b) = (view(&plain, 0.0), view(&gazing, 0.0));
    assert_eq!(a.eye, b.eye);
    assert!(
        b.pitch_deg < a.pitch_deg - 5.0,
        "{} vs {}",
        b.pitch_deg,
        a.pitch_deg
    );
    assert!((b.heading_deg - a.heading_deg).abs() < 1e-6);
    let subject = Place {
        lon: 6.2,
        lat: 45.8,
        height_m: 1000.0,
    };
    let (_, _, up) = camera::level(subject);
    let target = camera::ecef(subject) + up * 210.0;
    let to_target = (target - camera::ecef(b.eye)).normalize();
    assert!(b.forward().dot(to_target) > 1.0 - 1e-12);
}

/// The two frames of an offset: with the heading due north, `ahead_m` is
/// `north_m` and `right_m` is `east_m`.
#[test]
fn an_offsets_two_frames_agree_when_the_heading_is_north() {
    let look = |offset: &str| {
        view(
            &scene(&format!(
                "{FOLLOW}    look_at: {{ offset: {{ of: subject, {offset} }} }}\n"
            )),
            0.0,
        )
    };
    let (turned, level) = (
        look("ahead_m: 300, right_m: -40"),
        look("north_m: 300, east_m: -40"),
    );
    assert!((turned.heading_deg - level.heading_deg).abs() < 1e-9);
    assert!((turned.pitch_deg - level.pitch_deg).abs() < 1e-9);
    // A gaze at a place of its own.
    let fixed = view(
        &scene(&format!(
            "{FOLLOW}    look_at: {{ lon: 6.2, lat: 45.81, height_m: 1000 }}\n"
        )),
        0.0,
    );
    assert!(fixed.heading_deg.abs() < 0.5, "{}", fixed.heading_deg);
}

/// #716 (1): the subject is at each stop's place at its date, stands still
/// through a dwell while the world's clock runs, and moves at a constant
/// speed along the line between stops.
#[test]
fn a_timed_line_keeps_its_stops() {
    let s = scene(FLYOVER);
    let Some(camera) = &s.camera else {
        panic!("a camera")
    };
    let follow = camera.follow.as_ref().unwrap();
    let tuile_scene::Track::Timed(timed) = &follow.subject else {
        panic!("a timed subject")
    };
    let line = &timed.timed.of;
    let length = line.length_m();
    let at = s.at_unix();
    let on_the_scene = |scene_s: f64| Clocks {
        shown_s: 0.0,
        scene_s,
        at_unix: at,
    };
    let metres = |scene_s: f64| timed.timed.metres_at(&on_the_scene(scene_s));
    assert_eq!(metres(0.0), 0.0);
    assert!((metres(3600.0) - 0.45 * length).abs() < 1e-9);
    // The dwell, 07:30 to 07:52:30: still.
    assert_eq!(metres(3600.0), metres(3600.0 + 1350.0));
    assert_eq!(metres(4000.0), metres(3600.0));
    // Then a constant speed to the end at 11:00.
    let (t0, t1) = (4950.0, 16200.0);
    let speed = (length - 0.45 * length) / (t1 - t0);
    for scene_s in [6000.0, 9000.0, 12000.0] {
        let expected = 0.45 * length + speed * (scene_s - t0);
        assert!((metres(scene_s) - expected).abs() < 1e-6);
    }
    assert!((metres(16200.0) - length).abs() < 1e-9);
    assert!((metres(99999.0) - length).abs() < 1e-9);
    // The places at the ends are the line's first and last points.
    let start = timed.timed.place_at(&on_the_scene(0.0));
    assert!((start.lon - 6.208).abs() < 1e-9 && (start.height_m - 494.0).abs() < 1e-6);
    let end = timed.timed.place_at(&on_the_scene(20000.0));
    assert!((end.lon - 6.265).abs() < 1e-9 && (end.height_m - 1685.0).abs() < 1e-6);
}

/// #716 (2): a pace stated as dates is the scene's clock at each shown
/// second; eased to pass it never runs backwards, and the subject on the
/// timed line follows it.
#[test]
fn a_pace_stated_as_dates_is_the_scenes_clock() {
    let s = scene(FLYOVER);
    assert!(matches!(s.pace, ResolvedPace::Clock(_)));
    assert_eq!(s.scene_s(0.0), 0.0);
    assert_eq!(s.scene_s(8.0), 3600.0);
    assert_eq!(s.scene_s(14.0), 9000.0);
    assert_eq!(s.scene_s(24.0), 16200.0);
    let mut previous = 0.0;
    for n in 0..=2400 {
        let shown_s = f64::from(n) / 100.0;
        let scene_s = s.scene_s(shown_s);
        assert!(scene_s >= previous, "runs back at {shown_s}");
        previous = scene_s;
    }
    // The subject at the 8th shown second is the stop of 07:30.
    let Clocks { scene_s, .. } = s.clocks(8.0);
    assert_eq!(scene_s, 3600.0);
    let eye_at = |t: f64| view(&s, t).eye;
    assert_ne!(eye_at(0.0), eye_at(8.0));
}

/// The flyover as a whole: the eye stays clear of its subject and the
/// heading turns on from the 14th second.
#[test]
fn the_flyover_plays() {
    let s = scene(FLYOVER);
    for n in 0..=240 {
        let t = f64::from(n) / 10.0;
        let v = view(&s, t);
        assert!(v.eye.height_m.is_finite() && v.heading_deg.is_finite());
        assert!(v.field_deg.unwrap() > 0.0);
    }
    let (a, b) = (view(&s, 14.0), view(&s, 24.0));
    assert!(
        (b.heading_deg - a.heading_deg - 80.0).abs() < 0.5,
        "{} {}",
        a.heading_deg,
        b.heading_deg
    );
}

// ── Version 0 keeps its meaning ─────────────────────────────────────────

/// Every document written before these forms: the examples and the shared
/// documents of every surface.
const VERSION_0: [&str; 18] = [
    include_str!("examples/brought.yaml"),
    include_str!("examples/catalogue.yaml"),
    include_str!("examples/diagram.yaml"),
    include_str!("examples/evening.json"),
    include_str!("examples/evening.yaml"),
    include_str!("examples/tilesets.yaml"),
    include_str!("examples/view.json"),
    include_str!("examples/view.yaml"),
    include_str!("shared/authoring.json"),
    include_str!("shared/bodies.json"),
    include_str!("shared/diagram.json"),
    include_str!("shared/empty.json"),
    include_str!("shared/evening.json"),
    include_str!("shared/tilesets.json"),
    include_str!("shared/view.json"),
    "scene: 0\nsky:\n  sun: { azimuth_deg: { keys: [[0, 350], [60, 10]] }, elevation_deg: 8 }\n",
    "scene: 0\nlook:\n  exposure_ev: { keys: [[0, 0.4], [6, -0.3], [9, 0.1]] }\n",
    "scene: 0\natmosphere:\n  clarity: { keys: [[0, 0.2], [3600, 0.9]] }\n",
];

/// Each reads; its canonical form is the canonical writing of its own tree,
/// so its digest is what it was; its pace is the number it states; its eye
/// is the pose it states, bit for bit, at every instant; and every keyed
/// number moves linearly — at a key its value, between two keys `a + (b −
/// a) · s` to the last bit, as version 0 defines it.
#[test]
fn version_0_documents_keep_their_meaning() {
    for text in VERSION_0 {
        let document = if text.trim_start().starts_with('{') {
            from_json(text)
        } else {
            from_yaml(text)
        }
        .unwrap_or_else(|e| panic!("{e}\n{text}"));
        let tree = if text.trim_start().starts_with('{') {
            tuile_scene::read::read_json(text)
        } else {
            tuile_scene::read::read_yaml(text)
        }
        .unwrap();
        assert_eq!(
            document.to_canonical_json(),
            tuile_scene::write::canonical(&tree),
            "{text}"
        );
        let s = document.compile();
        let stated = tree
            .pointer("/time/pace")
            .and_then(serde_json::Value::as_f64);
        assert_eq!(s.pace, ResolvedPace::Rate(stated.unwrap_or(1.0)), "{text}");
        match tree.pointer("/camera/pose") {
            None => assert_eq!(s.view_at(0.0), Ok(None)),
            Some(pose) => {
                let n = |p: &str| pose.pointer(p).and_then(serde_json::Value::as_f64).unwrap();
                for shown_s in [0.0, 0.5, 30.0, 86_400.0] {
                    assert_eq!(
                        s.view_at(shown_s),
                        Ok(Some(View {
                            eye: Place {
                                lon: n("/eye/lon"),
                                lat: n("/eye/lat"),
                                height_m: n("/eye/height_m"),
                            },
                            heading_deg: n("/heading_deg"),
                            pitch_deg: n("/pitch_deg"),
                            field_deg: None,
                            exact: None,
                        }))
                    );
                }
            }
        }
        for keys in keyed_numbers(&tree) {
            linear_to_the_bit(&s, &keys, text);
        }
    }
}

/// Every `keys` of the tree whose values are numbers, with its node.
fn keyed_numbers(tree: &serde_json::Value) -> Vec<(String, Vec<(f64, f64)>)> {
    fn walk(value: &serde_json::Value, at: String, into: &mut Vec<(String, Vec<(f64, f64)>)>) {
        match value {
            serde_json::Value::Object(entries) => {
                if let Some(serde_json::Value::Array(keys)) = entries.get("keys") {
                    let pairs: Option<Vec<(f64, f64)>> = keys
                        .iter()
                        .map(|k| Some((k.as_array()?.first()?.as_f64()?, k.get(1)?.as_f64()?)))
                        .collect();
                    if let Some(pairs) = pairs {
                        into.push((at.clone(), pairs));
                    }
                }
                for (key, item) in entries {
                    walk(item, format!("{at}/{key}"), into);
                }
            }
            serde_json::Value::Array(items) => {
                for (i, item) in items.iter().enumerate() {
                    walk(item, format!("{at}/{i}"), into);
                }
            }
            _ => {}
        }
    }
    let mut found = Vec::new();
    walk(tree, String::new(), &mut found);
    found
}

/// The keys at `at`, read through the compiled scene where it carries them
/// as written, against the linear meaning.
fn linear_to_the_bit(s: &ResolvedScene, (at, pairs): &(String, Vec<(f64, f64)>), text: &str) {
    let read: Box<dyn Fn(f64) -> f64> = match at.as_str() {
        "/look/contrast" => Box::new(|t| s.look.contrast.at(t)),
        "/look/saturation" => Box::new(|t| s.look.saturation.at(t)),
        "/look/exposure_ev" => match &s.look.exposure {
            tuile_scene::compile::ResolvedExposure::Stops(e) => Box::new(move |t| e.at(t)),
            tuile_scene::compile::ResolvedExposure::Auto => panic!("{at}"),
        },
        "/sky/sun/azimuth_deg" | "/sky/sun/elevation_deg" => match &s.sky.sun {
            tuile_scene::compile::ResolvedSun::Fixed(d) if at.ends_with("azimuth_deg") => {
                Box::new(move |t| d.azimuth_deg.at(t).0)
            }
            tuile_scene::compile::ResolvedSun::Fixed(d) => Box::new(move |t| d.elevation_deg.at(t)),
            _ => panic!("{at}"),
        },
        // Read through a map (clarity to turbidity) or a module's
        // arguments: not carried as written.
        _ => return,
    };
    let angle = at.ends_with("azimuth_deg");
    for (i, (t, v)) in pairs.iter().enumerate() {
        assert_eq!(read(*t), *v, "{at} at key {i}\n{text}");
        if let Some((t1, v1)) = pairs.get(i + 1) {
            for share in [0.25, 0.5, 0.75] {
                let between = t + (t1 - t) * share;
                // The share the instant is of the stretch, as read back.
                let share = (between - t) / (t1 - t);
                let turn = if angle {
                    (v1 - v + 180.0).rem_euclid(360.0) - 180.0
                } else {
                    v1 - v
                };
                let expected = v + turn * share;
                assert_eq!(read(between), expected, "{at} at {share} after key {i}");
            }
        }
    }
}

/// **A host reads where a stop is along its line in metres**, whichever
/// way the document writes it: a share of the line's length, or metres
/// from its start.
#[test]
fn a_stop_is_read_in_metres_along_its_line() {
    use tuile_scene::camera::{Along, AlongMetres};
    assert_eq!(Along::Share(0.25).metres(400.0), 100.0);
    assert_eq!(Along::Share(1.0).metres(400.0), 400.0);
    let written = Along::Metres(AlongMetres { along_m: 30.0 });
    assert_eq!(written.metres(400.0), 30.0);
}
