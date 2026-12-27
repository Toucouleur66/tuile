// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The procedural sea: the viewer's setting, **off by default**, and the sea
//! the viewer states itself when it is on.
//!
//! Off, water is the imagery as it is. On, and where no host states a sea of
//! its own ([`crate::HostFrame::sea`], which always wins), the application
//! states one ([`OwnSea`]): waves drawn where the terrain's water mask says
//! there is water, about an anchor that follows the eye. A terrain without a
//! water mask draws none, and the person is told so ([`SeaShown`]).
//!
//! Every viewer reads the setting the same way, as `crate::lighting`: what
//! was said for this session (`--sea`, a page's `sea` option, the phone's
//! settings page), else the person's last choice (the menu,
//! `tuile://view?sea=on`), else off.
//!
//! # Where the waves are anchored
//!
//! The waves are laid on the plane that touches the globe at the anchor, so
//! the anchor has to follow an eye that crosses the globe; and moving it
//! moves every crest. The rule is one sentence: **the anchor and the clock
//! move only while the waves' strength is 0** — when the water is one flat
//! sheet that shows neither ([`tuile_sea::SeaField::strength`]).
//!
//! - High up, a pixel spans more than half the longest wave and no wave can
//!   be resolved: the strength is 0 and the anchor glides to the point under
//!   the eye. It is a continuous function of the eye's height alone.
//! - Low down, the anchor stays where it is while the eye flies [`REACH`]
//!   metres from it. Then the sea falls calm for a couple of seconds — the
//!   strength eased to 0 — the anchor glides under the eye, and the waves
//!   rise again.
//! - A jump further than the eye could see is another picture, and the
//!   anchor is simply put where the eye landed.
//!
//! # When it moves
//!
//! The time runs only while waves can be seen: a watery tile in view, near
//! enough for a pixel to resolve its longest wave. Otherwise the field stays
//! exactly as it was, the picture's inputs with it, and the viewer rests.

use glam::DVec3;
use tuile_core::geo::{ecef_to_geodetic, geodetic_to_ecef, Geodetic};
use tuile_sea::{SeaField, WaveTable};

/// How far the eye flies from the anchor, metres, before the sea falls calm
/// to be anchored under it again. At this distance the plane the waves are
/// laid on is within half a degree of the globe.
const REACH: f64 = 50_000.0;
/// How near the anchor has to be brought before the waves rise again, metres.
const NEAR: f64 = REACH / 10.0;
/// The time a calm falls in, and lifts in, seconds.
const LULL_S: f64 = 1.0;
/// The time constant of the anchor's glide, seconds.
const GLIDE_S: f64 = 0.4;
/// The time after which a calm is made to start the clock again, seconds:
/// what the shader's single precision carries without showing.
const LONGEST_S: f64 = 4.0 * 3600.0;
/// The most one frame moves the time by, seconds: an application back from
/// the background does not owe the hours it was away.
const STEP_S: f64 = 1.0;

/// The person's choice: the sea drawn or not, and its state.
///
/// Said as `on` or `off`, with the state after it where it is not the
/// default: `on,swell=3,wind=240`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sea {
    pub drawn: bool,
    /// The sea state, above 0 (calm) to 6 (heavy).
    pub swell: f64,
    /// The bearing the waves travel towards, degrees clockwise from north.
    pub wind_bearing_deg: f64,
}

impl Default for Sea {
    /// Off; and once on, the field's own moderate sea ([`SeaField::at`]).
    fn default() -> Self {
        let field = SeaField::at(DVec3::Z);
        Self {
            drawn: false,
            swell: field.swell,
            wind_bearing_deg: field.wind_bearing_deg,
        }
    }
}

impl Sea {
    pub const ON: &'static str = "on";
    pub const OFF: &'static str = "off";

    /// `on` or `off` — and `1`/`0`, `true`/`false`, `yes`/`no`, a phone's
    /// settings switch keeping a boolean — then `,swell=<above 0 to 6>` and
    /// `,wind=<degrees>`, each optional. Anything else is the sentence that
    /// says what it takes.
    pub fn named(text: &str) -> Result<Self, String> {
        let text = text.trim().to_ascii_lowercase();
        let mut parts = text.split(',').map(str::trim);
        let drawn = match parts.next().unwrap_or_default() {
            "on" | "1" | "true" | "yes" => true,
            "off" | "0" | "false" | "no" => false,
            _ => return Err(format!("sea is on or off, not {text:?}")),
        };
        parts.try_fold(
            Self {
                drawn,
                ..Self::default()
            },
            Self::with,
        )
    }

    /// The same with one `key=value` of the state said.
    fn with(self, part: &str) -> Result<Self, String> {
        let (key, value) = part.split_once('=').unwrap_or((part, ""));
        let number = value.trim().parse::<f64>().ok().filter(|n| n.is_finite());
        match (key.trim(), number) {
            ("swell", Some(swell)) if swell > 0.0 && swell <= 6.0 => Ok(Self { swell, ..self }),
            ("swell", _) => Err(format!("sea swell is above 0 and at most 6, not {value:?}")),
            ("wind", Some(bearing)) => Ok(Self {
                wind_bearing_deg: bearing.rem_euclid(360.0),
                ..self
            }),
            ("wind", _) => Err(format!("sea wind is a bearing in degrees, not {value:?}")),
            _ => Err(format!("sea takes swell= and wind= after on, not {part:?}")),
        }
    }

    /// What [`Sea::named`] reads back: `on`, `off`, and the state where it is
    /// not the default.
    pub fn name(self) -> String {
        let default = Self::default();
        let mut name = if self.drawn { Self::ON } else { Self::OFF }.to_owned();
        if self.swell != default.swell {
            name.push_str(&format!(",swell={}", self.swell));
        }
        if self.wind_bearing_deg != default.wind_bearing_deg {
            name.push_str(&format!(",wind={}", self.wind_bearing_deg));
        }
        name
    }

    pub fn is_on(self) -> bool {
        self.drawn
    }

    /// The same sea, drawn or not: what a switch turns.
    pub fn turned(self, drawn: bool) -> Self {
        Self { drawn, ..self }
    }
}

/// The sea a session opens with: what was said for it, else what the person
/// last chose (`kept`), else off.
pub(crate) fn chosen(said: Option<Sea>, kept: impl FnOnce() -> Option<Sea>) -> Sea {
    said.or_else(kept).unwrap_or_default()
}

/// What there is of the sea, for a person: a viewer's status line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeaShown {
    Off,
    On,
    /// On, and nothing to draw: the terrain says nowhere what is water.
    NoWaterMask,
}

/// What is said when the sea is on over a terrain without a water mask.
pub(crate) const NO_WATER_MASK: &str =
    "the procedural sea is not available here: this terrain has no water mask";

/// What the ground last drawn says of water.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct Water {
    /// How near the eye the nearest water in view may be, metres; `None`
    /// with none in view.
    pub nearest: Option<f64>,
    /// Whether any tile drawn came with a water mask; `None` with no tile
    /// drawn to say.
    pub stated: Option<bool>,
}

/// Whether the terrain drawn states where the water is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mask {
    /// Nothing is drawn yet that could say, or not all of it.
    Unknown,
    Stated,
    Absent,
}

impl Mask {
    /// What the picture says (`stated`, [`Water::stated`]). Absent only once
    /// everything the view asked for is there (`whole`).
    pub(crate) fn of(stated: Option<bool>, whole: bool) -> Self {
        match stated {
            Some(true) => Self::Stated,
            Some(false) if whole => Self::Absent,
            _ => Self::Unknown,
        }
    }
}

/// The nearest a watery tile in view may be, metres: `tiles` as spheres from
/// the eye, those within `half_angle` (radians) of `forward`, and no nearer
/// than `above`, the eye's height over the water. A bound from below: the
/// water itself may be further, never nearer.
pub(crate) fn water_ahead(
    tiles: impl Iterator<Item = (DVec3, f64)>,
    forward: DVec3,
    half_angle: f64,
    above: f64,
) -> Option<f64> {
    tiles
        .filter(|(centre, radius)| in_view(*centre, *radius, forward, half_angle))
        .map(|(centre, radius)| (centre.length() - radius).max(above).max(0.0))
        .min_by(f64::total_cmp)
}

/// Whether a sphere seen from the origin meets the cone about `forward`.
fn in_view(centre: DVec3, radius: f64, forward: DVec3, half_angle: f64) -> bool {
    let away = centre.length();
    if away <= radius {
        return true;
    }
    let off = (centre.dot(forward) / away).clamp(-1.0, 1.0).acos();
    off <= half_angle + (radius / away).asin()
}

/// The eye as a frame has it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Eye {
    /// ECEF.
    pub position: DVec3,
    /// What a pixel covers a metre away, metres.
    pub pixel: f64,
}

impl Eye {
    pub(crate) fn of(camera: &tuile_camera::GlobeCamera, height_px: f64) -> Self {
        Self {
            position: camera.position,
            pixel: 2.0 * (camera.fovy * 0.5).tan() / height_px.max(1.0),
        }
    }
}

/// How much of waves of `longest` metres a pixel of `footprint` metres
/// shows: all under a seventh of it, none from half of it — the band the
/// shader fades each train over (`sea_surface`).
fn resolved(footprint: f64, longest: f64) -> f64 {
    ease((longest - 2.0 * footprint) / (5.0 * footprint.max(1e-9)))
}

/// A smooth 0 to 1.
fn ease(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The point of the ellipsoid under `position`.
fn under(position: DVec3) -> DVec3 {
    let place = ecef_to_geodetic(position);
    geodetic_to_ecef(Geodetic {
        height: 0.0,
        ..place
    })
}

/// The sea the viewer states where no host does.
#[derive(Debug, Clone)]
pub(crate) struct OwnSea {
    field: SeaField,
    /// The longest wave of its state, metres.
    longest: f64,
    /// How far the waves have risen from a calm, 0 to 1.
    risen: f64,
    /// Whether it is falling calm, or calm, for the anchor to move.
    lull: bool,
    /// The eye a frame ago.
    eye: DVec3,
    /// The person was told there is no water mask here.
    told: bool,
}

impl OwnSea {
    /// The sea `chosen`, first shown to `eye`.
    pub(crate) fn new(chosen: Sea, eye: Eye) -> Self {
        let field = SeaField {
            swell: chosen.swell,
            wind_bearing_deg: chosen.wind_bearing_deg,
            ..SeaField::at(under(eye.position))
        };
        let longest = WaveTable::build(field.swell, field.wind_bearing_deg).longest();
        let mut sea = Self {
            field,
            longest,
            risen: 1.0,
            lull: false,
            eye: eye.position,
            told: false,
        };
        sea.field.strength = sea.strength_at(eye);
        sea
    }

    pub(crate) fn field(&self) -> &SeaField {
        &self.field
    }

    /// The next frame, `dt` seconds on, seen from `eye`; `water`, how near
    /// water was in the picture before it.
    pub(crate) fn step(&mut self, dt: f64, eye: Eye, water: Option<f64>) {
        let dt = dt.clamp(0.0, STEP_S);
        if self.waves_seen(eye, water) {
            self.field.time += dt;
        }
        let under_eye = under(eye.position);
        if self.is_cut(eye.position) {
            self.field.anchor = under_eye;
            self.risen = 1.0;
        } else if self.field.strength == 0.0 {
            self.bring_the_anchor(under_eye, dt);
        }
        self.eye = eye.position;
        self.turn_the_lull(under_eye);
        let way = if self.lull { -1.0 } else { 1.0 };
        self.risen = (self.risen + way * dt / LULL_S).clamp(0.0, 1.0);
        self.field.strength = self.strength_at(eye);
    }

    /// Whether a wave of this sea can be seen moving: the water near enough
    /// for a pixel to resolve the longest.
    pub(crate) fn waves_seen(&self, eye: Eye, water: Option<f64>) -> bool {
        self.field.strength > 0.0 && water.is_some_and(|away| away * eye.pixel < 0.5 * self.longest)
    }

    /// How much of the waves is shown: what the eye's height resolves of
    /// them, and what a calm leaves.
    fn strength_at(&self, eye: Eye) -> f64 {
        let height = ecef_to_geodetic(eye.position).height.max(0.0);
        resolved(height * eye.pixel, self.longest) * ease(self.risen)
    }

    /// Whether the eye was put somewhere else rather than moved: further
    /// than anything on screen, in one frame.
    fn is_cut(&self, eye: DVec3) -> bool {
        let height = ecef_to_geodetic(eye).height.max(0.0);
        eye.distance(self.eye) > REACH.max(2.0 * height)
    }

    /// Glides the anchor to the point under the eye, and starts the clock
    /// again: nothing of either shows while the strength is 0.
    fn bring_the_anchor(&mut self, under_eye: DVec3, dt: f64) {
        let way = under_eye - self.field.anchor;
        self.field.time = 0.0;
        self.field.anchor = if way.length() < 1.0 {
            under_eye
        } else {
            under(self.field.anchor + way * (1.0 - (-dt / GLIDE_S).exp()))
        };
    }

    /// Starts a calm once the anchor is left behind, or the clock has run
    /// long; ends it once the calm water has its anchor under the eye.
    fn turn_the_lull(&mut self, under_eye: DVec3) {
        let away = self.field.anchor.distance(under_eye);
        if away > REACH || self.field.time > LONGEST_S {
            self.lull = true;
        } else if self.field.strength == 0.0 && away <= NEAR {
            self.lull = false;
        }
    }

    /// Whether to tell the person there is no sea to draw: once, when the
    /// terrain drawn turns out to state no water.
    pub(crate) fn untold(&mut self, mask: Mask) -> bool {
        mask == Mask::Absent && !std::mem::replace(&mut self.told, true)
    }

    /// Towards the light the sea is drawn under while the ground is not lit
    /// (`crate::lighting`): the imagery as sampled is a clear day at any
    /// hour, and a sea lit by the hour's own sun would lie dark in it all
    /// night. A fixed height and bearing over the anchor.
    pub(crate) fn daylight(&self) -> DVec3 {
        const HEIGHT: f64 = 35.0;
        let [east, north, up] = self.field.frame();
        let (sin, cos) = HEIGHT.to_radians().sin_cos();
        up * sin - (east * 0.6 + north * 0.8) * cos
    }
}

/// The sea a frame draws: the host's where it states one, else the viewer's
/// own, else none.
pub(crate) fn drawn<'a>(
    host: Option<&'a SeaField>,
    own: Option<&'a OwnSea>,
) -> Option<&'a SeaField> {
    host.or_else(|| own.map(OwnSea::field))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A phone's picture: 2 556 pixels up, sixty degrees.
    const PIXEL: f64 = 4.5e-4;
    const FRAME: f64 = 1.0 / 60.0;

    /// The eye `east` metres along the equator, `height` up.
    fn eye(east: f64, height: f64) -> Eye {
        Eye {
            position: geodetic_to_ecef(Geodetic {
                lon: -0.5 + east / 6_378_137.0,
                lat: 0.0,
                height,
            }),
            pixel: PIXEL,
        }
    }

    fn on() -> Sea {
        Sea::default().turned(true)
    }

    /// **Off unless a person asks**, and what was said wins over the kept
    /// choice, the kept choice over the default.
    #[test]
    fn the_sea_is_off_then_kept_then_said() {
        assert!(!Sea::default().is_on());
        assert_eq!(chosen(None, || None), Sea::default());
        assert!(chosen(None, || Some(on())).is_on());
        assert!(!chosen(Some(Sea::default()), || Some(on())).is_on());
    }

    /// Everything a sea is named by reads back as itself.
    #[test]
    fn a_sea_is_read_as_it_is_written() {
        for (text, name) in [
            ("on", "on"),
            (" OFF ", "off"),
            ("1", "on"),
            ("on,swell=3,wind=-120", "on,swell=3,wind=240"),
            ("off,swell=0.5", "off,swell=0.5"),
        ] {
            let sea = Sea::named(text).expect(text);
            assert_eq!(sea.name(), name);
            assert_eq!(Sea::named(&sea.name()), Ok(sea));
        }
        for wrong in [
            "",
            "rough",
            "on,swell=0",
            "on,swell=9",
            "on,wind=x",
            "on,tide=2",
        ] {
            assert!(Sea::named(wrong).is_err(), "{wrong:?}");
        }
    }

    /// **The anchor and the clock move only while no wave shows**, over a
    /// long low flight of small steps: held to the bit over [`REACH`], and
    /// past it moved only between two frames of a flat sea — and the waves
    /// come back.
    #[test]
    fn a_long_low_flight_never_moves_the_anchor_under_a_visible_wave() {
        let mut sea = OwnSea::new(on(), eye(0.0, 400.0));
        assert_eq!(sea.field.strength, 1.0);
        let first = sea.field.anchor;
        let (mut moves, mut shown) = (0, 0);
        // 300 m/s: an airliner, 190 km in all.
        for i in 1..38_000 {
            let east = f64::from(i) * 300.0 * FRAME;
            let before = sea.field;
            sea.step(FRAME, eye(east, 400.0), Some(400.0));
            if sea.field.anchor != before.anchor || sea.field.time < before.time {
                assert_eq!(before.strength, 0.0, "moved under waves at {east} m");
                moves += 1;
            }
            if east < REACH - 100.0 {
                assert_eq!(sea.field.anchor, first, "at {east} m");
                assert_eq!(sea.field.strength, 1.0);
            }
            shown += u32::from(sea.field.strength == 1.0);
        }
        assert!(moves > 0, "the anchor follows in the end");
        assert!(
            under(sea.eye).distance(sea.field.anchor) <= REACH,
            "and stays within reach"
        );
        assert!(shown > 36_000, "calms are short: {shown} frames of waves");
    }

    /// No frame shows a step: the strength never moves by more than a calm's
    /// own pace, climbing out of sight of the waves and back down elsewhere.
    #[test]
    fn climbing_and_landing_elsewhere_is_smooth_and_anchored_there() {
        let mut sea = OwnSea::new(on(), eye(0.0, 500.0));
        let frames = 1_800;
        for i in 1..=frames {
            let t = f64::from(i) / f64::from(frames);
            // Up to 300 km and down again, 2 000 km further.
            let height = 500.0 + 300_000.0 * (std::f64::consts::PI * t).sin();
            let before = sea.field;
            sea.step(FRAME, eye(2.0e6 * ease(t), height), Some(height));
            let turned = (sea.field.strength - before.strength).abs();
            assert!(turned < 0.06, "a step of {turned} at {height} m");
            if sea.field.anchor != before.anchor {
                assert_eq!(before.strength, 0.0);
            }
        }
        for _ in 0..600 {
            sea.step(FRAME, eye(2.0e6, 500.0), Some(500.0));
        }
        assert_eq!(sea.field.strength, 1.0);
        assert!(under(sea.eye).distance(sea.field.anchor) <= REACH);
    }

    /// A jump across the globe is a new picture, waves and all.
    #[test]
    fn a_cut_puts_the_anchor_where_the_eye_landed() {
        let mut sea = OwnSea::new(on(), eye(0.0, 500.0));
        let there = eye(3.0e6, 500.0);
        sea.step(FRAME, there, Some(500.0));
        assert_eq!(sea.field.anchor, under(there.position));
        assert_eq!(sea.field.strength, 1.0);
    }

    /// **The sea moves while its waves can be seen, and rests otherwise**:
    /// no water in view, water too far for a pixel, or an eye too high leave
    /// the field exactly as it was, which is what lets the viewer rest.
    #[test]
    fn the_time_runs_only_while_waves_can_be_seen() {
        let moved = |height: f64, water: Option<f64>| {
            let at = eye(0.0, height);
            let mut sea = OwnSea::new(on(), at);
            sea.step(FRAME, at, water);
            let before = sea.field;
            sea.step(FRAME, at, water);
            assert_eq!(sea.waves_seen(at, water), sea.field != before);
            sea.field != before
        };
        assert!(moved(300.0, Some(300.0)), "a shore under the eye");
        assert!(moved(20_000.0, Some(20_000.0)), "the long swell from 20 km");
        assert!(!moved(300.0, None), "no water in view");
        assert!(!moved(300.0, Some(400_000.0)), "water at the horizon only");
        assert!(!moved(200_000.0, Some(200_000.0)), "too high for any wave");
        assert!(!moved(1.0e7, Some(1.0e7)), "the whole globe");
    }

    /// The clock is the frames', continuous, and what one frame adds is
    /// bounded: hours in the background are not owed.
    #[test]
    fn the_time_is_the_frames_and_never_leaps() {
        let at = eye(0.0, 300.0);
        let mut sea = OwnSea::new(on(), at);
        for _ in 0..60 {
            sea.step(FRAME, at, Some(300.0));
        }
        assert!((sea.field.time - 1.0).abs() < 1e-9);
        sea.step(7_200.0, at, Some(300.0));
        assert!((sea.field.time - 1.0 - STEP_S).abs() < 1e-9);
        // Run long, the clock starts again under a calm, not under waves.
        sea.field.time = LONGEST_S;
        for _ in 0..600 {
            let before = sea.field;
            sea.step(FRAME, at, Some(300.0));
            assert!(sea.field.time >= before.time || before.strength == 0.0);
        }
        assert!(sea.field.time < 60.0);
        assert_eq!(sea.field.strength, 1.0);
    }

    /// A host's sea is the one drawn, an empty one too; the viewer's own
    /// where it states none; and none with neither.
    #[test]
    fn a_hosts_sea_wins_over_the_viewers() {
        let own = OwnSea::new(on(), eye(0.0, 300.0));
        let hosts = SeaField {
            swell: 0.0,
            ..SeaField::at(DVec3::X * 6.4e6)
        };
        assert_eq!(drawn(Some(&hosts), Some(&own)), Some(&hosts));
        assert_eq!(drawn(None, Some(&own)), Some(&own.field));
        assert_eq!(drawn(None, None), None);
    }

    /// Water is in view when its tile meets the cone the eye sees, and is
    /// never said nearer than the eye is over it.
    #[test]
    fn water_behind_the_eye_is_not_in_view() {
        let ahead = (DVec3::X * 1_000.0, 100.0);
        let behind = (DVec3::X * -1_000.0, 100.0);
        let round = (DVec3::Y * 50.0, 200.0);
        let nearest =
            |tiles: &[(DVec3, f64)]| water_ahead(tiles.iter().copied(), DVec3::X, 0.5, 30.0);
        assert_eq!(nearest(&[ahead]), Some(900.0));
        assert_eq!(nearest(&[behind]), None);
        assert_eq!(nearest(&[ahead, behind, round]), Some(30.0));
        assert_eq!(nearest(&[]), None);
    }

    /// A terrain that never says where the water is is told of once, and
    /// only when everything asked for is there to say so.
    #[test]
    fn a_terrain_without_a_mask_is_told_of_once() {
        assert_eq!(Mask::of(None, true), Mask::Unknown);
        assert_eq!(Mask::of(Some(false), false), Mask::Unknown);
        assert_eq!(Mask::of(Some(true), false), Mask::Stated);
        assert_eq!(Mask::of(Some(false), true), Mask::Absent);
        let mut sea = OwnSea::new(on(), eye(0.0, 300.0));
        assert!(!sea.untold(Mask::Stated));
        assert!(sea.untold(Mask::Absent));
        assert!(!sea.untold(Mask::Absent));
    }
}
