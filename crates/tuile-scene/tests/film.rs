// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A whole film from one document: what is named once and read by several,
//! spans in sequence, the eye's clearance, the route and the names. Each
//! form read, refused at its node, and measured.

#![allow(clippy::unwrap_used, clippy::panic)]

use tuile_scene::camera;
use tuile_scene::compile::ResolvedScene;
use tuile_scene::{from_json, from_yaml, Document, ErrorKind, Place, View};

const FILM: &str = include_str!("shared/film.json");

fn film() -> ResolvedScene {
    from_json(FILM).unwrap_or_else(|e| panic!("{e}")).compile()
}

/// The film with `from` replaced by `to`, which must be in it.
fn film_with(from: &str, to: &str) -> Result<Document, tuile_scene::SceneError> {
    let compact: serde_json::Value = serde_json::from_str(FILM).unwrap();
    let text = tuile_scene::write::canonical(&compact);
    assert!(text.contains(from), "the film holds {from}\n{text}");
    from_json(&text.replace(from, to))
}

fn document(body: &str) -> Document {
    from_yaml(&format!("scene: 0\n{body}")).unwrap_or_else(|e| panic!("{e}\n{body}"))
}

fn scene(body: &str) -> ResolvedScene {
    document(body).compile()
}

/// Each body is refused at its node, by its name.
fn refused(cases: &[(String, &str, &str)]) {
    for (body, at, code) in cases {
        let e = from_yaml(&format!("scene: 0\n{body}")).expect_err(body);
        assert_eq!(e.path.pointer(), *at, "{body}\n{e}");
        assert_eq!(e.kind.code(), *code, "{body}\n{e}");
    }
}

fn view(scene: &ResolvedScene, shown_s: f64) -> View {
    scene.view_at(shown_s).unwrap().unwrap()
}

/// Metres between two eyes.
fn apart(a: &View, b: &View) -> f64 {
    camera::ecef(a.eye).distance(camera::ecef(b.eye))
}

/// Degrees between two lines of sight.
fn turned(a: &View, b: &View) -> f64 {
    a.forward()
        .dot(b.forward())
        .clamp(-1.0, 1.0)
        .acos()
        .to_degrees()
}

// ── What is named once ──────────────────────────────────────────────────

const WALK: &str = "\
define:
  route: { line: [[6.20, 45.80, 500], [6.21, 45.80, 600], [6.21, 45.81, 700]] }
  walk: { timed: { of: { ref: route }, stops: [[0, 0], [1, 100]] } }
  peak: { lon: 6.21, lat: 45.80, height_m: 1500, name: Peak }
  hut: { lon: 6.205, lat: 45.80, height_m: 550 }
";

const FOLLOW_WALK: &str =
    "follow: { subject: { ref: walk }, heading_deg: 70, pitch_deg: 30, distance_m: 900 }";

/// A reference is what it names: the same views as the same thing written
/// in place, bit for bit, though the documents are two and so are their
/// digests.
#[test]
fn a_reference_is_what_it_names() {
    let named = document(&format!("{WALK}camera: {{ {FOLLOW_WALK} }}\n"));
    let in_place = document(
        "camera: { follow: { subject: { timed: { of: { line: [[6.20, 45.80, 500], [6.21, 45.80, 600], [6.21, 45.81, 700]] }, \
         stops: [[0, 0], [1, 100]] } }, heading_deg: 70, pitch_deg: 30, distance_m: 900 } }\n",
    );
    assert_ne!(named.digest(), in_place.digest());
    let (a, b) = (named.compile(), in_place.compile());
    for n in 0..=110 {
        assert_eq!(a.view_at(f64::from(n)), b.view_at(f64::from(n)), "at {n}");
    }
    // A place, read as an eye and as the point an offset starts from.
    let eye = scene(&format!(
        "{WALK}camera: {{ pose: {{ eye: {{ ref: hut }}, heading_deg: 0, pitch_deg: 5 }} }}\n"
    ));
    assert_eq!(
        view(&eye, 3.0).eye,
        Place {
            lon: 6.205,
            lat: 45.80,
            height_m: 550.0
        }
    );
    // And the document keeps its references as written.
    assert!(named
        .to_canonical_json()
        .contains(r#""subject":{"ref":"walk"}"#));
    assert_eq!(from_yaml(&named.to_yaml()).unwrap(), named);
}

#[test]
fn a_reference_is_refused_where_it_is_written() {
    let pose = |eye: &str| {
        format!("{WALK}camera: {{ pose: {{ eye: {eye}, heading_deg: 0, pitch_deg: 5 }} }}\n")
    };
    refused(&[
        (
            pose("{ ref: lake }"),
            "/camera/pose/eye/ref",
            "unknown-reference",
        ),
        (
            pose("{ ref: route }"),
            "/camera/pose/eye/ref",
            "wrong-reference",
        ),
        (
            pose("{ ref: walk, lon: 6 }"),
            "/camera/pose/eye",
            "not-an-expression",
        ),
        (
            pose("{ ref: 3 }"),
            "/camera/pose/eye/ref",
            "number-for-string",
        ),
        (
            WALK.replace("{ ref: route }", "{ ref: peak }"),
            "/define/walk/timed/of/ref",
            "wrong-reference",
        ),
        // A timed line that reads itself reads no line: nothing goes round.
        (
            WALK.replace("{ ref: route }", "{ ref: walk }"),
            "/define/walk/timed/of/ref",
            "wrong-reference",
        ),
        // Checked where it is defined, though nothing reads it.
        (
            WALK.replace("[1, 100]", "[1.5, 100]"),
            "/define/walk/timed/stops/1/0",
            "out-of-range",
        ),
        (
            WALK.replace("lat: 45.80, height_m: 550", "lat: 95, height_m: 550"),
            "/define/hut/lat",
            "out-of-range",
        ),
        (
            "define: { flight: { source: { gives: series } } }\n".to_owned(),
            "/define/flight/source",
            "not-in-this-version",
        ),
        (
            "define: { \"a b\": { lon: 0, lat: 0, height_m: 0 } }\n".to_owned(),
            "/define/a b",
            "bad-identifier",
        ),
        (
            "look: { contrast: { ref: walk } }\n".to_owned(),
            "/look/contrast/ref",
            "operator-not-here",
        ),
    ]);
}

// ── The course ──────────────────────────────────────────────────────────

/// A corner: due east, then due north. The heading is the way travelled,
/// turns through the corner without a jump over the metres stated, and
/// jumps at it when none are.
#[test]
fn a_course_is_the_way_travelled() {
    let course = |over: &str| {
        scene(&format!(
            "{WALK}camera: {{ follow: {{ subject: {{ ref: walk }}, pitch_deg: 30, distance_m: 900, \
             heading_deg: {{ course: {{ of: {{ ref: walk }}{over} }} }} }} }}\n"
        ))
    };
    let heading = |s: &ResolvedScene, t: f64| view(s, t).heading_deg;
    // 776 m east, then 1111 m north, in 100 s: the corner at about 41 s.
    let gentle = course(", over_m: 300");
    assert!((heading(&gentle, 10.0) - 90.0).abs() < 0.1);
    assert!(heading(&gentle, 90.0).abs() < 0.1);
    let step = |s: &ResolvedScene| {
        (0..1000)
            .map(|n| f64::from(n) / 10.0)
            .map(|t| (heading(s, t + 0.1) - heading(s, t)).abs())
            .fold(0.0, f64::max)
    };
    // 90° over 300 m at 19 m/s: under 2° in a tenth of a second.
    assert!(step(&gentle) < 2.0, "{}", step(&gentle));
    assert!(step(&course("")) > 80.0, "{}", step(&course("")));
    refused(&[
        (
            format!("{WALK}camera: {{ pose: {{ eye: {{ ref: hut }}, pitch_deg: 5, heading_deg: {{ course: {{ of: {{ ref: hut }} }} }} }} }}\n"),
            "/camera/pose/heading_deg/course/of",
            "not-in-this-version",
        ),
        (
            format!("{WALK}camera: {{ pose: {{ eye: {{ ref: hut }}, pitch_deg: 5, heading_deg: {{ course: {{ of: {{ ref: walk }}, over_m: 0 }} }} }} }}\n"),
            "/camera/pose/heading_deg/course/over_m",
            "out-of-range",
        ),
    ]);
}

// ── Spans ───────────────────────────────────────────────────────────────

fn spans(rest: &str) -> String {
    format!(
        "time: {{ chapters: {{ turn: 10, end: 30 }} }}\n{WALK}camera:\n  then:\n    \
         - {{ {FOLLOW_WALK}, until: turn }}\n    \
         - {{ follow: {{ subject: {{ ref: walk }}, heading_deg: {{ turn: {{ rate_deg_s: 8 }} }}, pitch_deg: 50, distance_m: 400 }}, until: end }}\n{rest}"
    )
}

/// Each span has its own seconds, cut or blended; the last one's end is
/// the film's length and the view holds past it.
#[test]
fn spans_follow_each_other() {
    let s = scene(&spans(""));
    let first = scene(&format!("{WALK}camera: {{ {FOLLOW_WALK} }}\n"));
    let second = scene(&format!(
        "{WALK}camera: {{ follow: {{ subject: {{ ref: walk }}, heading_deg: {{ turn: {{ from_deg: 70, start_s: 10, rate_deg_s: 8 }} }}, pitch_deg: 50, distance_m: 400 }} }}\n"
    ));
    assert_eq!(s.length_s(), Some(30.0));
    for t in [0.0, 5.0, 9.999] {
        assert_eq!(s.view_at(t), first.view_at(t), "at {t}");
    }
    for t in [10.0, 17.0, 30.0] {
        assert_eq!(s.view_at(t), second.view_at(t), "at {t}");
    }
    assert_eq!(s.view_at(300.0), s.view_at(30.0));
    assert_eq!(first.length_s(), None);
}

/// A turn that says no origin turns on from the heading the span before
/// ended with: no swing, whatever that heading was.
#[test]
fn a_turn_goes_on_from_where_the_last_span_ended() {
    for heading in [
        "70",
        "{ keys: [[0, 10], [10, 200]] }",
        "{ course: { of: { ref: walk }, over_m: 200 } }",
    ] {
        let s =
            scene(&spans("").replacen("heading_deg: 70", &format!("heading_deg: {heading}"), 1));
        let (before, after) = (view(&s, 10.0 - 1e-6), view(&s, 10.0));
        let swing = (after.heading_deg - before.heading_deg + 180.0).rem_euclid(360.0) - 180.0;
        // The two eyes stand at two distances: their verticals differ by
        // under 0.01°, and nothing else does.
        assert!(swing.abs() < 0.02, "{heading}: {swing}");
        // From there at its rate, 8° a second.
        let turned = view(&s, 20.0).heading_deg - after.heading_deg;
        assert!((turned - 80.0).abs() < 0.02, "{heading}: {turned}");
    }
}

/// Over `blend_s` the view leaves the first span at its speed and joins the
/// second at the second's, with no jump at either end, and never nearer the
/// subject than the nearer of the two.
#[test]
fn a_blend_hands_over_without_a_jump() {
    let cut = scene(&spans(""));
    let s = scene(&spans("  blend_s: 2\n"));
    assert!(
        apart(&view(&cut, 9.999), &view(&cut, 10.0)) > 400.0,
        "the cut"
    );
    // Exactly the first at the start and the second at the end.
    assert_eq!(s.view_at(9.9), cut.view_at(9.9));
    let first = scene(&format!("{WALK}camera: {{ {FOLLOW_WALK} }}\n"));
    assert_eq!(s.view_at(10.0), first.view_at(10.0));
    assert_eq!(s.view_at(12.0), cut.view_at(12.0));
    let h = 1e-3;
    let speed = |t: f64| apart(&view(&s, t), &view(&s, t + h)) / h;
    for t in [10.0, 12.0] {
        let (before, after) = (speed(t - h), speed(t));
        assert!(
            (before - after).abs() < 3.0,
            "at {t}: {before} vs {after} m/s"
        );
    }
    let mut previous = view(&s, 9.9);
    for n in 0..=230 {
        let now = view(&s, 9.9 + f64::from(n) / 100.0);
        assert!(apart(&previous, &now) < 12.0 && turned(&previous, &now) < 1.0);
        let subject = s.camera.as_ref().unwrap().spans()[1];
        let camera::Span::Follow(follow) = subject.span else {
            panic!("a follow")
        };
        let place = follow
            .subject
            .place_at(&s.clocks(9.9 + f64::from(n) / 100.0));
        let away = camera::ecef(now.eye).distance(camera::ecef(place));
        assert!((399.9..=900.1).contains(&away), "{away} m from its subject");
        previous = now;
    }
}

/// Two poses a third of the way round the Earth: the eye goes over the
/// ground, not through it.
#[test]
fn a_blend_never_takes_the_chord() {
    let pose = |lon: f64, until: &str| {
        format!("- {{ pose: {{ eye: {{ lon: {lon}, lat: 0, height_m: 5000 }}, heading_deg: 350, pitch_deg: 10 }}{until} }}")
    };
    let s = scene(&format!(
        "camera:\n  then:\n    {}\n    {}\n  blend_s: 10\n",
        pose(0.0, ", until: 5"),
        pose(120.0, "").replace("350", "10"),
    ));
    for n in 0..=100 {
        let v = view(&s, 5.0 + f64::from(n) / 10.0);
        assert!((v.eye.height_m - 5000.0).abs() < 1e-3, "{}", v.eye.height_m);
        // The short way through north, 350° to 370°.
        let heading = (v.heading_deg + 180.0).rem_euclid(360.0) - 180.0;
        assert!((-10.001..=10.001).contains(&heading), "{heading}");
    }
    assert!((view(&s, 10.0).eye.lon - 60.0).abs() < 1e-9);
}

#[test]
fn spans_are_refused_at_their_nodes() {
    let one = |then: &str| format!("{WALK}camera: {{ then: {then} }}\n");
    refused(&[
        (one("[]"), "/camera/then", "wrong-type"),
        (one("[{ until: 3 }]"), "/camera/then/0", "missing"),
        (
            one(&format!("[{{ {FOLLOW_WALK} }}, {{ {FOLLOW_WALK} }}]")),
            "/camera/then/0",
            "missing",
        ),
        (
            one(&format!("[{{ {FOLLOW_WALK}, until: 5 }}, {{ {FOLLOW_WALK}, until: 5 }}]")),
            "/camera/then/1/until",
            "keys-out-of-order",
        ),
        (
            one(&format!("[{{ {FOLLOW_WALK}, until: {{ tap: go }} }}]")),
            "/camera/then/0/until/tap",
            "not-in-this-version",
        ),
        (
            one(&format!("[{{ {FOLLOW_WALK}, hand: orbit }}]")),
            "/camera/then/0/hand",
            "not-in-this-version",
        ),
        // No span before it to have left a heading.
        (
            one("[{ follow: { subject: { ref: walk }, heading_deg: { turn: { rate_deg_s: 8 } }, pitch_deg: 5, distance_m: 9 } }]"),
            "/camera/then/0/follow/heading_deg/turn",
            "missing",
        ),
        (spans("").replace("until: turn", "until: launch"), "/camera/then/0/until", "unknown-chapter"),
        (spans("").replace("turn: 10", "turn: -1"), "/time/chapters/turn", "out-of-range"),
        (
            spans("").replace("turn: 10", "turn: \"2026-06-21T06:30:00Z\""),
            "/time/chapters/turn",
            "not-in-this-version",
        ),
        (spans("  blend_s: 21\n"), "/camera/blend_s", "out-of-range"),
        (
            format!("{WALK}camera: {{ {FOLLOW_WALK}, blend_s: 2 }}\n"),
            "/camera/blend_s",
            "missing",
        ),
        (spans(&format!("  {FOLLOW_WALK}\n")), "/camera/then", "conflict"),
        (spans("  clear: { clearance_m: -1, level: 12 }\n"), "/camera/clear/clearance_m", "out-of-range"),
        (spans("  clear: { clearance_m: 60 }\n"), "/camera/clear", "missing"),
        (spans("  clear: { clearance_m: 60, level: 31 }\n"), "/camera/clear/level", "out-of-range"),
        (spans("  clear: { clearance_m: 60, level: 12, smooth_s: 0 }\n"), "/camera/clear/smooth_s", "out-of-range"),
        (spans("  clear: { clearance_m: 60, level: 12, lead_s: 2 }\n"), "/camera/clear/lead_s", "not-in-this-version"),
        // A path with no end has no ground to read beforehand.
        (
            format!("{WALK}camera: {{ {FOLLOW_WALK}, clear: {{ clearance_m: 60, level: 12 }} }}\n"),
            "/camera/clear",
            "not-in-this-version",
        ),
    ]);
}

// ── The clearance ───────────────────────────────────────────────────────

/// A follow of the walk for its hundred seconds, held clear of the ground.
fn cleared(rest: &str) -> ResolvedScene {
    scene(&format!(
        "{WALK}camera:\n  then: [{{ {FOLLOW_WALK}, until: 100 }}]\n  clear: {{ clearance_m: 60, level: 12{rest} }}\n"
    ))
}

/// Ridges across both legs of the walk, a kilometre apart: some eyes are
/// under them, some not.
fn ridges(lon: f64, lat: f64) -> f64 {
    700.0 + 600.0 * ((lon - 6.19 + lat - 45.79) * 500.0).sin()
}

/// The scene over a ground read where it asks.
fn over(scene: ResolvedScene, ground: &dyn Fn(f64, f64) -> f64) -> ResolvedScene {
    let wanted = scene.ground_wanted().unwrap();
    let heights: Vec<_> = wanted
        .places
        .iter()
        .map(|[lon, lat]| Some(ground(*lon, *lat)))
        .collect();
    scene.over_ground(&heights).unwrap()
}

/// Never under the ground and its clearance, wherever the instant falls
/// between two of the path's steps; never lowered; its gaze kept; and never a
/// step from one instant to the next.
#[test]
fn the_eye_clears_the_ground() {
    for smooth in ["", ", smooth_s: 2"] {
        let asked = cleared(smooth);
        assert_eq!(asked.ground_wanted().unwrap().level, 12);
        // The same camera with no clearance.
        let mut plain = asked.clone();
        plain.camera.as_mut().unwrap().clear = None;
        let s = over(asked, &ridges);
        assert_eq!(s.ground_wanted(), None);
        let (mut raised, mut left) = (0, 0);
        let mut previous: Option<(f64, f64)> = None;
        for n in 0..=20_000 {
            let t = f64::from(n) / 200.0;
            let (a, b) = (view(&plain, t), view(&s, t));
            assert_eq!((b.eye.lon, b.eye.lat), (a.eye.lon, a.eye.lat));
            assert!(b.eye.height_m >= a.eye.height_m, "{t}: lowered");
            // Two steps are at most 19 m apart: 600 m of a sine a kilometre
            // long rises by 1.1 m at most over the chord between them.
            let above = b.eye.height_m - ridges(b.eye.lon, b.eye.lat);
            assert!(above >= 60.0 - 1.2, "{t}: {above} m over the ground");
            if b == a {
                left += 1;
            } else {
                let camera = s.camera.as_ref().unwrap();
                let camera::Span::Follow(follow) = camera.spans()[0].span else {
                    panic!("a follow")
                };
                let place = follow.subject.place_at(&s.clocks(t));
                let to = (camera::ecef(place) - camera::ecef(b.eye)).normalize();
                assert!(b.forward().dot(to) > 1.0 - 1e-12, "{t}: off its subject");
                raised += 1;
            }
            // The slope of a ridge is 3.9 at most, and the walk's speed
            // 19 m/s: 0.4 m in a two-hundredth of a second.
            let lift = b.eye.height_m - a.eye.height_m;
            if let Some((height, was)) = previous {
                assert!((b.eye.height_m - height).abs() < 0.6, "{t}: a step");
                assert!((lift - was).abs() < 0.6, "{t}: a step of the raise");
            }
            previous = Some((b.eye.height_m, lift));
        }
        assert!(raised > 2_000, "{raised} raised");
        // A smooth curve leaves its floor before the ridge and never quite
        // comes back to it; the bare one is the eye's own path between two.
        assert!(!smooth.is_empty() || left > 200, "{left} left as they were");
    }
}

/// Smoothed, the raise turns gently where the bare one has a corner.
#[test]
fn a_smoothed_clearance_has_no_corner() {
    // The largest change of vertical speed over a twentieth of a second.
    let corner = |s: &ResolvedScene| {
        let lift = |n: i32| view(s, f64::from(n) / 20.0).eye.height_m;
        (1..1999)
            .map(|n| (lift(n + 1) - 2.0 * lift(n) + lift(n - 1)).abs() * 20.0)
            .fold(0.0, f64::max)
    };
    let bare = corner(&over(cleared(""), &ridges));
    let smooth = corner(&over(cleared(", smooth_s: 2"), &ridges));
    assert!(smooth < bare / 3.0, "{smooth} m/s against {bare} m/s");
}

/// At a cut each side has the clearance of its own eye: the raise of one
/// span does not run into the other's.
#[test]
fn a_cut_is_a_cut_of_the_clearance_too() {
    let two = |blend: &str| {
        scene(&format!(
            "{WALK}camera:\n  then:\n    \
             - {{ pose: {{ eye: {{ lon: 6.2, lat: 45.8, height_m: 1000 }}, heading_deg: 0, pitch_deg: 5 }}, until: 5 }}\n    \
             - {{ pose: {{ eye: {{ lon: 6.3, lat: 45.8, height_m: 1000 }}, heading_deg: 0, pitch_deg: 5 }}, until: 9 }}\n  \
             clear: {{ clearance_m: 60, level: 12, smooth_s: 1 }}\n{blend}"
        ))
    };
    // A wall east of 6.25°.
    let wall = |lon: f64, _: f64| if lon < 6.25 { 0.0 } else { 2_000.0 };
    let s = over(two(""), &wall);
    assert_eq!(view(&s, 4.999_999).eye.height_m, 1_000.0);
    assert!((view(&s, 5.0).eye.height_m - 2_060.0).abs() < 1e-9);
    // Joined by a blend, it is one path: the eye is up before the wall.
    let s = over(two("  blend_s: 2\n"), &wall);
    assert!(view(&s, 5.0).eye.height_m > 1_000.0);
    for n in 0..=900 {
        let v = view(&s, f64::from(n) / 100.0);
        assert!(v.eye.lon < 6.25 || v.eye.height_m >= 2_060.0 - 1e-6);
    }
}

/// The path asks for ground four times or more for each of the relief's posts,
/// and for none under an eye above every summit.
#[test]
fn the_ground_is_asked_for_along_the_path() {
    let wanted = cleared("").ground_wanted().unwrap();
    // A level-12 tile is 4.9 km of a side, 64 posts to it.
    for pair in wanted.places.windows(2) {
        let on_the_map = |[lon, lat]: [f64; 2]| {
            camera::ecef(Place {
                lon,
                lat,
                height_m: 0.0,
            })
        };
        assert!(on_the_map(pair[0]).distance(on_the_map(pair[1])) <= 19.2);
    }
    assert!(wanted.places.len() < 200, "{}", wanted.places.len());
    let high = scene(
        "camera:\n  then: [{ pose: { eye: { lon: 0, lat: 0, height_m: 20000 }, heading_deg: 0, pitch_deg: 5 }, until: 5 }]\n  \
         clear: { clearance_m: 60, level: 12 }\n",
    );
    assert_eq!(high.ground_wanted().unwrap().places, Vec::<[f64; 2]>::new());
    let eye = view(&high.over_ground(&[]).unwrap(), 1.0).eye;
    assert_eq!(eye.height_m, 20_000.0);
    // No clearance, no ground asked.
    assert_eq!(
        scene(&format!("{WALK}camera: {{ {FOLLOW_WALK} }}\n")).ground_wanted(),
        None
    );
}

/// A camera that states a clearance has no view before its ground was given:
/// an error that names it, at every instant, and never the view without it.
#[test]
fn no_view_is_given_without_its_clearance() {
    let s = cleared("");
    for t in [0.0, 50.0, 100.0, 1e6] {
        let e = s.view_at(t).unwrap_err();
        assert!(e.to_string().starts_with("/camera/clear: "), "{e}");
    }
    let s = over(s, &ridges);
    assert!(s.view_at(50.0).unwrap().is_some());
    // The film's own camera states one.
    assert!(film().view_at(12.0).is_err());
}

/// Ground the source did not give is said, by the instant and the place.
#[test]
fn unknown_ground_is_refused() {
    let s = cleared("");
    let places = s.ground_wanted().unwrap().places;
    let mut heights = vec![Some(500.0); places.len()];
    heights[7] = None;
    let e = s.clone().over_ground(&heights).unwrap_err();
    assert_eq!([e.lon, e.lat], places[7]);
    assert!(e.shown_s > 0.0 && e.shown_s < 100.0);
    assert!(s.over_ground(&heights[..7]).is_err(), "too few");
}

// ── The route and the names ─────────────────────────────────────────────

fn layer(rest: &str) -> String {
    format!("time: {{ pace: 2, chapters: {{ late: 30 }} }}\n{WALK}layers:\n  - {{ {rest} }}\n")
}

const TRAIL: &str = "name: way, kind: trail, from: { ref: walk }, width_ln: 4, colour: \"#f2c14e\"";
const TEXT: &str =
    "name: names, kind: text, from: { ref: peak }, text: { get: name }, size_ln: 32, colour: \"#ffffff\"";

/// The route is drawn as far as its subject is, through every point passed,
/// and its length only grows.
#[test]
fn a_trail_goes_as_far_as_its_series() {
    let s = scene(&layer(TRAIL));
    let [trail] = s.trails.as_slice() else {
        panic!("one trail")
    };
    let line = trail.series.timed.of.line().unwrap();
    assert_eq!(trail.at(&s.clocks(0.0)), None, "nothing travelled yet");
    let length = |t: f64| {
        let places = trail.at(&s.clocks(t)).unwrap();
        let points: Vec<_> = places.iter().map(|p| camera::ecef(*p)).collect();
        points.windows(2).map(|p| p[0].distance(p[1])).sum::<f64>()
    };
    // Two scene seconds a shown one: the whole line in fifty.
    for t in [1.0, 10.0, 25.0, 40.0, 49.0] {
        let expected = line.length_m() * t / 50.0;
        assert!((length(t) - expected).abs() < 1e-6, "at {t}");
    }
    assert!((length(80.0) - line.length_m()).abs() < 1e-6);
    assert_eq!(
        trail.at(&s.clocks(80.0)).unwrap().len(),
        3,
        "no point twice"
    );
}

/// A caption lasts its seconds of picture from when the walk comes near,
/// whatever the pace, and is found from any instant without playing to it.
#[test]
fn a_name_is_shown_as_the_walk_passes() {
    for pace in ["1", "2", "20"] {
        let s = scene(
            &layer(&format!(
                "{TEXT}, visible: {{ near: {{ ref: walk }}, within_m: 100, for_s: 3 }}"
            ))
            .replace("pace: 2", &format!("pace: {pace}")),
        );
        let [text] = s.texts.as_slice() else {
            panic!("one text")
        };
        assert_eq!(text.words, "Peak");
        let shown: Vec<f64> = (0..20_000)
            .map(|n| f64::from(n) / 100.0)
            .filter(|t| text.shown_at(*t))
            .collect();
        let (first, last) = (shown[0], shown[shown.len() - 1]);
        assert!((last - first - 3.0).abs() < 0.021, "{first} to {last}");
        // Where the walk is then: 100 m from the peak on the map, which its
        // 900 m above the path do not count for.
        let walk = &s.trails;
        assert!(walk.is_empty());
        let camera::Track::Timed(series) = walk_of(&s) else {
            panic!("a series")
        };
        let place = series.timed.place_at(s.scene_s(first), None);
        let on_the_map = |lon, lat| {
            camera::ecef(Place {
                lon,
                lat,
                height_m: 0.0,
            })
        };
        let away = on_the_map(place.lon, place.lat).distance(on_the_map(6.21, 45.80));
        // A hundredth of a second at the fastest pace is 4 m.
        assert!((95.0..=100.01).contains(&away), "{away} m");
    }
}

/// The walk of [`WALK`], read through a camera that follows it.
fn walk_of(_: &ResolvedScene) -> camera::Track {
    let s = scene(&format!("{WALK}camera: {{ {FOLLOW_WALK} }}\n"));
    s.camera.unwrap().follow.unwrap().subject
}

/// A walk that comes back past a place names it twice.
#[test]
fn a_name_is_shown_each_time() {
    let there_and_back = layer(&format!(
        "{TEXT}, visible: {{ near: {{ ref: walk }}, within_m: 50, for_s: 1 }}"
    ))
    .replace(
        "[6.21, 45.81, 700]",
        "[6.22, 45.80, 700], [6.20, 45.80, 500]",
    );
    let s = scene(&there_and_back);
    let times: Vec<bool> = (0..6000)
        .map(|n| s.texts[0].shown_at(f64::from(n) / 100.0))
        .collect();
    let shown = times.windows(2).filter(|w| !w[0] && w[1]).count();
    assert_eq!(shown, 2);
}

/// A name is the author's to give or not. No text layer, no caption; a
/// place without a name is a place everywhere, and a layer that reads the
/// name it has not writes nothing; and a text that says nothing of when it
/// is shown is shown throughout.
#[test]
fn a_name_is_never_required_and_never_made_up() {
    // No `text` layer.
    let s = scene(&layer(TRAIL));
    assert!(s.texts.is_empty());
    // A place with no name: an eye, a gaze, the place a text stands at.
    let unnamed = TEXT.replace("ref: peak", "ref: hut");
    for visible in [
        "",
        ", visible: true",
        ", visible: { near: { ref: walk }, within_m: 100, for_s: 3 }",
        ", visible: { from: late, for_s: 3 }",
    ] {
        let read = document(&layer(&format!("{unnamed}{visible}")));
        assert!(read.compile().texts.is_empty(), "{visible}");
        read.validate().unwrap();
    }
    assert!(scene(&layer(TEXT).replace("name: Peak", "name: \"\""))
        .texts
        .is_empty());
    let s = scene(&format!(
        "{WALK}camera: {{ follow: {{ subject: {{ ref: hut }}, heading_deg: 0, pitch_deg: 5, distance_m: 90, look_at: {{ ref: hut }} }} }}\n"
    ));
    assert!(s.view_at(0.0).unwrap().is_some());
    // The whole film reads the same without its pass's name.
    let film = film_with(r#","name":"The pass""#, "").unwrap().compile();
    assert!(film.texts.is_empty());
    assert_eq!(film.trails, self::film().trails);
    assert_eq!(
        view(&over(film, &ridges), 12.0),
        view(&over(self::film(), &ridges), 12.0)
    );
    // `visible` left out: the whole film; so with `true`, and never with
    // `false`.
    for (visible, shown) in [
        ("", true),
        (", visible: true", true),
        (", visible: false", false),
    ] {
        let s = scene(&layer(&format!("{TEXT}{visible}")));
        assert_eq!(s.texts.len(), usize::from(shown), "{visible}");
        for t in [0.0, 25.0, 1e6] {
            assert_eq!(s.texts.iter().any(|x| x.shown_at(t)), shown, "{visible}");
        }
    }
}

#[test]
fn a_layer_appears_at_a_chapter() {
    for body in [TRAIL, TEXT] {
        let s = scene(&layer(&format!(
            "{body}, visible: {{ from: late, for_s: 3 }}"
        )));
        let shown = |t: f64| {
            s.texts.iter().any(|x| x.shown_at(t))
                || s.trails.iter().any(|x| x.at(&s.clocks(t)).is_some())
        };
        assert_eq!(
            [29.99, 30.0, 32.99, 33.0].map(shown),
            [false, true, true, false],
            "{body}"
        );
    }
}

#[test]
fn marks_are_refused_at_their_nodes() {
    let without = |body: &str, key: &str| layer(&body.replace(key, ""));
    refused(&[
        (without(TRAIL, ", width_ln: 4"), "/layers/0", "missing"),
        (
            without(TRAIL, ", colour: \"#f2c14e\""),
            "/layers/0",
            "missing",
        ),
        (without(TEXT, ", size_ln: 32"), "/layers/0", "missing"),
        (
            without(TEXT, ", text: { get: name }"),
            "/layers/0",
            "missing",
        ),
        (
            layer(&TRAIL.replace("ref: walk", "ref: route")),
            "/layers/0/from/ref",
            "wrong-reference",
        ),
        (
            layer(&TEXT.replace("ref: peak", "ref: walk")),
            "/layers/0/from/ref",
            "wrong-reference",
        ),
        (
            layer(&TRAIL.replace("ref: walk", "catalogue: x")),
            "/layers/0/from",
            "not-in-this-version",
        ),
        (
            layer(&TRAIL.replace("width_ln: 4", "width_ln: 0")),
            "/layers/0/width_ln",
            "out-of-range",
        ),
        (
            layer(&TRAIL.replace("width_ln", "width_px")),
            "/layers/0/width_px",
            "not-in-this-version",
        ),
        (
            layer(&TRAIL.replace("width_ln: 4", "width_ln: 4, size_ln: 4")),
            "/layers/0/size_ln",
            "not-for-this-kind",
        ),
        (
            layer(&TEXT.replace("get: name", "get: height")),
            "/layers/0/text/get",
            "unknown-word",
        ),
        (
            layer(&format!(
                "{TRAIL}, visible: {{ near: {{ ref: walk }}, within_m: 9, for_s: 3 }}"
            )),
            "/layers/0/visible/near",
            "not-for-this-kind",
        ),
        (
            layer(&format!(
                "{TEXT}, visible: {{ near: {{ ref: peak }}, within_m: 9, for_s: 3 }}"
            )),
            "/layers/0/visible/near/ref",
            "wrong-reference",
        ),
        (
            layer(&format!(
                "{TEXT}, visible: {{ near: {{ ref: walk }}, for_s: 3 }}"
            )),
            "/layers/0/visible",
            "missing",
        ),
        (
            layer(&format!("{TEXT}, visible: {{ from: dawn, for_s: 3 }}")),
            "/layers/0/visible/from",
            "unknown-chapter",
        ),
        (
            layer(&format!("{TEXT}, visible: {{ from: late, for_s: 0 }}")),
            "/layers/0/visible/for_s",
            "out-of-range",
        ),
        (
            layer(
                "name: a, kind: tileset, from: { catalogue: a }, visible: { from: late, for_s: 3 }",
            ),
            "/layers/0/visible",
            "not-in-this-version",
        ),
        (
            layer("name: a, kind: tileset, from: { ref: walk }"),
            "/layers/0/from/ref",
            "not-in-this-version",
        ),
    ]);
}

// ── An ending that comes to rest ────────────────────────────────────────

/// Ten authored seconds of an eye gliding east, an hour a minute.
const GLIDE: &str = "time: { at: \"2026-06-21T12:00:00Z\", pace: 60 }\ncamera:\n  then:\n    \
     - pose: { eye: { keys: [[0, { lon: 6.2, lat: 45.9, height_m: 3000 }], [10, { lon: 6.3, lat: 45.9, height_m: 3000 }]] }, heading_deg: 90, pitch_deg: 20 }\n      \
       until: 10\n";

fn settled(settle_s: &str) -> String {
    GLIDE.replace("pace: 60 }", &format!("pace: 60, settle_s: {settle_s} }}"))
}

/// `time.settle_s`: the last four shown seconds cover two authored ones,
/// slowing at one constant rate to a standstill on the last picture, and
/// the camera and the scene's clock — the Sun's — slow together.
#[test]
fn an_ending_comes_to_rest() {
    let plain = scene(GLIDE);
    let s = scene(&settled("4"));
    assert_eq!(plain.length_s(), Some(10.0));
    assert_eq!(s.length_s(), Some(12.0), "two seconds longer");
    // The same film until the slowing starts, at the eighth second.
    for t in [0.0, 3.0, 7.999] {
        assert_eq!(s.view_at(t), plain.view_at(t), "at {t}");
        assert_eq!(s.scene_s(t), plain.scene_s(t), "at {t}");
    }
    // It ends where the film without it ends, and holds there.
    assert_eq!(s.view_at(12.0), plain.view_at(10.0));
    assert_eq!(s.view_at(20.0), plain.view_at(10.0));
    assert_eq!(s.scene_s(12.0), plain.scene_s(10.0));
    // One clock for everything: the view and the instant at each shown
    // second are those of the authored second it shows.
    for n in 0..=1200 {
        let t = f64::from(n) / 100.0;
        let authored = s.authored_s(t);
        assert_eq!(s.view_at(t), plain.view_at(authored), "at {t}");
        assert_eq!(s.scene_s(t), plain.scene_s(authored), "at {t}");
        assert_eq!(s.clocks(t), plain.clocks(authored), "at {t}");
    }
    // Slowing at one rate: each tenth of a second covers less than the one
    // before, by the same amount, from a whole tenth to almost nothing.
    let covered =
        |n: u32| s.authored_s(f64::from(n + 1) / 10.0) - s.authored_s(f64::from(n) / 10.0);
    assert!((covered(80) - 0.09875).abs() < 1e-12, "{}", covered(80));
    for n in 80..119 {
        let less = covered(n) - covered(n + 1);
        assert!((less - 0.0025).abs() < 1e-12, "at {n}: {less}");
    }
    assert!((covered(119) - 0.00125).abs() < 1e-12, "{}", covered(119));
    let step = |t: f64| apart(&view(&s, t), &view(&s, t + 0.1));
    assert!(
        step(11.9) < step(5.0) / 50.0,
        "{} {}",
        step(11.9),
        step(5.0)
    );
    // The instant back to the shown second: half way through the slowing.
    let shown = s.shown_s(plain.scene_s(9.0)).unwrap();
    assert!(
        (shown - (8.0 + 4.0 * (1.0 - 0.5f64.sqrt()))).abs() < 1e-12,
        "{shown}"
    );
    assert!((s.scene_s(shown) - 540.0).abs() < 1e-9);
    assert_eq!(s.shown_s(plain.scene_s(10.0) + 1.0), None, "past the end");
}

/// An ending that comes to rest needs the film's end, and starts within
/// the film.
#[test]
fn an_ending_that_comes_to_rest_is_refused_where_it_cannot_be() {
    refused(&[
        (
            "time: { settle_s: 4 }\n".to_owned(),
            "/time/settle_s",
            "not-in-this-version",
        ),
        (
            "time: { settle_s: 4 }\ncamera: { pose: { eye: { lon: 6, lat: 45, height_m: 900 }, heading_deg: 0, pitch_deg: 10 } }\n".to_owned(),
            "/time/settle_s",
            "not-in-this-version",
        ),
        (settled("0"), "/time/settle_s", "out-of-range"),
        (settled("-2"), "/time/settle_s", "out-of-range"),
        (settled("21"), "/time/settle_s", "out-of-range"),
    ]);
    assert_eq!(
        scene(&settled("20")).length_s(),
        Some(20.0),
        "from the first picture"
    );
}

// ── The film ────────────────────────────────────────────────────────────

/// The whole of it: 24 s, no jump of the eye or of the gaze at 50 pictures
/// a second, the turn going on from the course, the pass's name for three
/// seconds between the second and the third passages, and the walk's dwells
/// under a clock that goes on.
#[test]
fn the_film_plays() {
    let s = film();
    assert_eq!(s.length_s(), Some(24.0));
    // Hills under it: rolling, 300 m high, on the way up of the walk.
    let hills = |lon: f64, lat: f64| {
        900.0 + 5_000.0 * (lon - 6.2) + 300.0 * (lon * 700.0).sin() * (lat * 900.0).cos()
    };
    let s = over(s, &hills);
    let at = |t: f64| view(&s, t);
    let mut previous = at(0.0);
    for n in 1..=1200 {
        let now = at(f64::from(n) / 50.0);
        // The eye's fastest is drawing back at the end, some 400 m/s.
        assert!(
            apart(&previous, &now) < 12.0,
            "picture {n}: {} m",
            apart(&previous, &now)
        );
        assert!(
            turned(&previous, &now) < 1.0,
            "picture {n}: {}°",
            turned(&previous, &now)
        );
        previous = now;
    }
    // From the course, eight degrees a second for ten.
    let turn = at(24.0).heading_deg - at(16.0).heading_deg;
    assert!((turn - 64.0).abs() < 0.1, "{turn}");
    let course = view(&s, 14.0).heading_deg;
    assert!((70.0..=90.0).contains(&course), "east-north-east: {course}");
    let [name] = s.texts.as_slice() else {
        panic!("one name")
    };
    let shown: Vec<f64> = (0..2400)
        .map(|n| f64::from(n) / 100.0)
        .filter(|t| name.shown_at(*t))
        .collect();
    assert!((shown.len() as f64 / 100.0 - 3.0).abs() < 0.011);
    assert!(shown[0] > 8.0 && shown[0] < 14.0, "{}", shown[0]);
    // The dwell at the third passage: the trail stands, the sun moves.
    let trail = &s.trails[0];
    let (a, b) = (s.clocks(14.0), s.clocks(15.0));
    assert!(b.scene_s > a.scene_s + 300.0);
    assert_eq!(trail.at(&a), trail.at(&b));
}

/// Compiling reads nothing but the document: the same, whenever.
#[test]
fn the_film_compiles_alike_from_both_notations() {
    let document = from_json(FILM).unwrap();
    let yaml = from_yaml(&document.to_yaml()).unwrap();
    assert_eq!(yaml, document);
    assert_eq!(yaml.compile(), document.compile());
    // A name that is not there is a refusal, not a blank.
    let e = film_with(r#""subject":{"ref":"walk"}"#, r#""subject":{"ref":"run"}"#).unwrap_err();
    assert_eq!(
        e.kind,
        ErrorKind::UnknownReference {
            name: "run".into(),
            known: vec!["pass".into(), "route".into(), "walk".into()],
        }
    );
}

/// The views, to the bit: a pack holds these poses, so the film
/// baked here and the one baked on another system must be one film. The
/// platforms' own sines and arctangents differ in the last place; these bits
/// are the scene's own, recorded once.
#[test]
fn a_films_views_have_the_same_bits_everywhere() {
    let film = film();
    let places = film.ground_wanted().unwrap().places.len();
    let film = film.over_ground(&vec![Some(1_500.0); places]).unwrap();
    // In a follow, in the blend between two spans, in a turn, near the end.
    let seen: Vec<[u64; 5]> = [0.37, 5.3, 9.1, 14.6, 17.9, 23.2]
        .map(|t| {
            let View {
                eye,
                heading_deg,
                pitch_deg,
                ..
            } = view(&film, t);
            [eye.lon, eye.lat, eye.height_m, heading_deg, pitch_deg].map(f64::to_bits)
        })
        .to_vec();
    assert_eq!(seen, RECORDED, "{seen:#x?}");
}

const RECORDED: [[u64; 5]; 6] = [
    [
        0x4018c5a54347575f,
        0x4046ead7ce085b6d,
        0x4098614f402b2603,
        0x40536ae668457260,
        0x4044d1406982eb6c,
    ],
    [
        0x4018d5634b7cd9ef,
        0x4046eb30c055ddad,
        0x409ab9a2ac13bc33,
        0x4053e6cc28facee6,
        0x40460f041eede0f8,
    ],
    [
        0x4018e47fa9e3a68d,
        0x4046eb66fad20d5b,
        0x409ed5b384712900,
        0x40543cdbf78b0c74,
        0x40485a958ba7ed53,
    ],
    [
        0x4018f421e3c7d6b7,
        0x4046eba2ff49af30,
        0x40a13a2f2545df7f,
        0x4052f6300a01065a,
        0x4052305ba36747f8,
    ],
    [
        0x4018f0f6fb51bb9b,
        0x4046ec169ed1074e,
        0x40a50a5be2311e9c,
        0x405a8051575db955,
        0x404d007324bd5350,
    ],
    [
        0x4018fdfe962c331c,
        0x4046ee8d8d3eb8e2,
        0x40a8f4b02dce41b4,
        0x40628cd2aae89f47,
        0x403fc2f7e209b327,
    ],
];
