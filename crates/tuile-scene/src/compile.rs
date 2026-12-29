// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A document compiled: every default filled, every choice made, ready for
//! an engine to read.
//!
//! Every default is the engine's current value, read from the engine where
//! it is a public constant (`tuile_atmosphere::params`, `SkyLook::default`)
//! and otherwise written once here with a test that ties it to the engine
//! (the presets' turbidities, the look's contrast and saturation). Where
//! the engine has no value — the haze, the towns' glow, the refraction's
//! numbers on this commit — the compiled value says so ([`None`]) rather
//! than inventing one.
//!
//! Order of overrides, last wins (the calibration's §6.4): the defaults,
//! then the preset (`use`), then the plain numbers (`clarity`).

use tuile_atmosphere::params;
use tuile_atmosphere::SkyLook;

use crate::atmosphere::{Air, Atmosphere, Haze, Preset, Towns};
use crate::brought::Brought;
use crate::camera::Camera;
use crate::clearance::Lift;
use crate::document::{At, Document, Pace};
use crate::expr::Expr;
use crate::extension::ExtensionLayer;
use crate::look::{Exposure, GroundLight, WhiteBalance};
use crate::marks::{Text, Trail};
use crate::path::Path;
use crate::signal::SignalCamera;
use crate::sky::{Body, Direction, Ephemeris, Sun, Switch};
use crate::source::{Ground, Layer, LayerKind};

/// The turbidity of `AtmosphereParams::clear` (`tuile-atmosphere`,
/// `params.rs`): after rain. The engine has no constant for it; a test holds
/// the two equal.
pub const CLEAR_PRESET_TURBIDITY: f64 = 1.3;
/// The turbidity of `AtmosphereParams::hazy` (`params.rs`): a hazy summer's
/// day. A test holds it equal to the engine's.
pub const HAZY_PRESET_TURBIDITY: f64 = 4.0;
/// The look's contrast and saturation by default: the engine's tuning
/// defaults (`tuning.rs`, `LOOK_CONTRAST` and `LOOK_SATURATION`, "1.0").
pub const DEFAULT_CONTRAST: f64 = 1.0;
pub const DEFAULT_SATURATION: f64 = 1.0;
/// The pace when `time` states none: one scene second for each shown
/// second, real time. Not a tuning: the identity of the two clocks.
pub const REAL_TIME_PACE: f64 = 1.0;

/// A compiled scene.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedScene {
    /// The scene's date at the first picture.
    pub at: At,
    /// How the scene's clock follows the authored one.
    pub pace: ResolvedPace,
    /// The ending that comes to rest (`time.settle_s`); `None` when the
    /// authored clock is the shown one throughout.
    pub settle: Option<Settle>,
    /// The camera, its expressions as written: read at an instant by
    /// [`ResolvedScene::view_at`]. `None` leaves the eye to the host, which
    /// opens on its own view.
    pub camera: Option<Camera>,
    /// The relief; `None` is the host's own.
    pub ground: Option<Ground>,
    /// The imagery layers, bottom first; empty is the host's own pictures.
    /// The first drawn is the ground; each above it is laid over those
    /// under it at its opacity ([`ResolvedScene::imagery_opacity`]).
    pub imagery: Vec<Layer>,
    /// The windows of the film each imagery layer is shown in, as its
    /// `visible` places them; `None` throughout.
    pub(crate) imagery_windows: Vec<Option<Vec<crate::marks::Window>>>,
    /// The 3D Tiles tilesets, in order.
    pub tilesets: Vec<Layer>,
    /// The routes drawn as they are travelled, in order
    /// ([`Trail::at`]).
    pub trails: Vec<Trail>,
    /// The names drawn at places, in order: those there is something to
    /// write for.
    pub texts: Vec<Text>,
    /// The uses of a host's extensions, in order
    /// ([`ResolvedScene::uses`]).
    pub extensions: Vec<ExtensionLayer>,
    pub sky: ResolvedSky,
    pub atmosphere: ResolvedAtmosphere,
    pub look: ResolvedLook,
    /// How far the eye is raised over its ground, once it was given
    /// ([`ResolvedScene::over_ground`]).
    pub(crate) lift: Option<Lift>,
    /// The camera, when it is an author's module ([`crate::signal`]):
    /// it gives the views once a host made it ready
    /// ([`ResolvedScene::with_signals`]).
    pub signal: Option<SignalCamera>,
}

/// The pace, compiled.
#[derive(Debug, Clone, PartialEq)]
pub enum ResolvedPace {
    /// Scene seconds for each shown second.
    Rate(f64),
    /// Scene seconds after `time.at` at each shown second, the dates of the
    /// document counted from `time.at`.
    Clock(Expr<f64>),
    /// The instants the camera's module gives, counted from `time.at`.
    Signal,
}

/// The ending that comes to rest: from `from_s` on, the authored clock
/// slows at one constant rate, from the shown clock's speed to a standstill
/// `for_s` shown seconds later, on the film's last picture. Before
/// `from_s` the two clocks are one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Settle {
    /// The shown second the slowing starts at: the film's authored length
    /// less half of `for_s`.
    pub from_s: f64,
    /// The shown seconds it lasts, `time.settle_s`.
    pub for_s: f64,
}

impl Settle {
    /// The ending of a film `length_s` authored seconds long that settles
    /// over `for_s` shown seconds.
    pub fn of(length_s: f64, for_s: f64) -> Self {
        Self {
            from_s: length_s - for_s / 2.0,
            for_s,
        }
    }

    /// The authored second at `shown_s`: it runs at the shown clock's speed
    /// until `from_s`, then slows linearly to a stop, and holds after.
    pub fn authored_s(&self, shown_s: f64) -> f64 {
        let into = (shown_s - self.from_s).min(self.for_s);
        if into <= 0.0 {
            return shown_s;
        }
        self.from_s + into - into * into / (2.0 * self.for_s)
    }

    /// The first shown second at which the authored clock reaches
    /// `authored_s`; `None` past the film's end, which it never reaches.
    pub fn shown_s(&self, authored_s: f64) -> Option<f64> {
        let into = authored_s - self.from_s;
        if into <= 0.0 {
            return Some(authored_s);
        }
        if into > self.for_s / 2.0 {
            return None;
        }
        let left = (1.0 - 2.0 * into / self.for_s).max(0.0);
        Some(self.from_s + self.for_s * (1.0 - left.sqrt()))
    }
}

impl ResolvedScene {
    /// How much of the imagery layer `index` ([`Self::imagery`]) is laid
    /// over those under it at `shown_s` seconds of picture, from 0 to 1:
    /// its `opacity`, times how far its `visible` window has come in (its
    /// `fade_s`), both read on the authored clock. A layer not drawn is 0;
    /// one with no `opacity` and no window is 1, as is the ground.
    pub fn imagery_opacity(&self, index: usize, shown_s: f64) -> f64 {
        let Some(layer) = self.imagery.get(index).filter(|layer| layer.drawn()) else {
            return 0.0;
        };
        let windows = self.imagery_windows.get(index).and_then(Option::as_deref);
        layer.opacity_at(self.authored_s(shown_s), windows)
    }

    /// Whether the imagery layer `index` is laid at one opacity throughout:
    /// no keys in its `opacity`, no window in its `visible`. A host that
    /// mixes layers only at a fixed opacity reads it so.
    pub fn imagery_opacity_is_constant(&self, index: usize) -> bool {
        let Some(layer) = self.imagery.get(index) else {
            return true;
        };
        let keyed = layer.opacity.as_ref().is_some_and(|o| o.depends_on_time());
        let windowed = self.imagery_windows.get(index).is_some_and(Option::is_some);
        !keyed && !windowed
    }

    /// `time.at` as Unix seconds; `None` for a live scene.
    pub fn at_unix(&self) -> Option<f64> {
        match &self.at {
            At::Instant { unix_seconds, .. } => Some(*unix_seconds),
            At::Now => None,
        }
    }

    /// The authored second at `shown_s` seconds of picture: the clock
    /// every second of the document is written on. It is the shown one,
    /// but in an ending that comes to rest ([`Settle`]).
    pub fn authored_s(&self, shown_s: f64) -> f64 {
        self.settle
            .map_or(shown_s, |settle| settle.authored_s(shown_s))
    }

    /// Scene seconds after `time.at` at `shown_s` seconds of picture.
    pub fn scene_s(&self, shown_s: f64) -> f64 {
        self.pace_at(self.authored_s(shown_s))
    }

    /// Scene seconds after `time.at` at `authored_s` authored seconds.
    pub(crate) fn pace_at(&self, authored_s: f64) -> f64 {
        match &self.pace {
            ResolvedPace::Rate(rate) => rate * authored_s,
            ResolvedPace::Clock(clock) => clock.at(authored_s),
            ResolvedPace::Signal => self.signal_scene_s(authored_s),
        }
    }

    /// The first shown second, from the first picture on, at which the
    /// scene's clock reaches `scene_s`; `None` when it never does.
    pub fn shown_s(&self, scene_s: f64) -> Option<f64> {
        let authored_s = self.authored_reaching(scene_s)?;
        match &self.settle {
            None => Some(authored_s),
            Some(settle) => settle.shown_s(authored_s),
        }
    }

    /// The first authored second, from the first picture on, at which the
    /// scene's clock reaches `scene_s`; `None` when it never does.
    pub(crate) fn authored_reaching(&self, scene_s: f64) -> Option<f64> {
        if self.pace_at(0.0) >= scene_s {
            return Some(0.0);
        }
        match &self.pace {
            ResolvedPace::Rate(rate) => (*rate > 0.0).then(|| scene_s / rate),
            ResolvedPace::Signal => self.signal_reaching(scene_s),
            ResolvedPace::Clock(clock) => {
                let times = clock.times();
                let after = times
                    .iter()
                    .position(|t| *t > 0.0 && clock.at(*t) >= scene_s)?;
                let reached = |t: &f64| clock.at(*t) >= scene_s;
                let mut low = after
                    .checked_sub(1)
                    .and_then(|before| times.get(before).copied())
                    .unwrap_or(0.0)
                    .max(0.0);
                let mut high = *times.get(after)?;
                // The clock never goes back, whatever its ease: halved down
                // to two neighbouring doubles.
                loop {
                    let middle = low + (high - low) / 2.0;
                    if middle <= low || middle >= high {
                        return Some(high);
                    }
                    if reached(&middle) {
                        high = middle;
                    } else {
                        low = middle;
                    }
                }
            }
        }
    }
}

/// The Sun as compiled.
#[derive(Debug, Clone, PartialEq)]
pub enum ResolvedSun {
    Real,
    Off,
    Fixed(Direction),
}

/// The sky, every choice made.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedSky {
    pub sun: ResolvedSun,
    pub moon: Ephemeris,
    pub stars: Switch,
    pub bodies: Vec<Body>,
    pub backdrop: Option<Brought>,
}

/// The shipped medium, every number filled: `[medium.*]` of the calibrated
/// defaults' schema. A document sets only the aerosols' amount, through its
/// preset and `clarity`; the rest are the engine's defaults.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedMedium {
    pub rayleigh_scattering_per_m: Expr<[f64; 3]>,
    pub rayleigh_scale_height_m: Expr<f64>,
    /// The aerosols' amount as a turbidity, the engine's unit for it
    /// (`AtmosphereParams::with_turbidity`).
    pub aerosol_turbidity: Expr<f64>,
    pub aerosol_scale_height_m: Expr<f64>,
    pub aerosol_single_scattering_albedo: Expr<f64>,
    pub aerosol_anisotropy: Expr<f64>,
    pub ozone_absorption_per_m: Expr<[f64; 3]>,
    pub ozone_centre_m: Expr<f64>,
    pub ozone_half_width_m: Expr<f64>,
}

/// What the air is made of.
#[derive(Debug, Clone, PartialEq)]
pub enum Composition {
    /// The engine's model, with these numbers.
    Shipped(Box<ResolvedMedium>),
    /// The author's composition (`atmosphere.medium`).
    BroughtMedium(Brought),
    /// The author's whole air (`atmosphere.air`).
    BroughtAir(Brought),
}

/// An air, every choice made.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedAir {
    /// The preset the numbers started from, if one was named.
    pub preset: Option<Preset>,
    pub composition: Composition,
    /// `[planet]`.
    pub thickness_m: Expr<f64>,
    pub ground_albedo: Expr<f64>,
    /// `off` by default: the engine on this commit does not refract
    /// (`tuile-atmosphere`, `sun.rs`: "Not modelled: refraction").
    pub refraction: Switch,
    /// `on` by default: the engine fades and tints distant ground
    /// (`aerial.rs`).
    pub aerial_perspective: Switch,
    /// As written; the engine has no layer of haze with a top.
    pub haze: Option<Haze>,
    /// As written; `None` is the engine's own night lights.
    pub towns: Option<Towns>,
}

/// The atmosphere, compiled.
#[derive(Debug, Clone, PartialEq)]
pub enum ResolvedAtmosphere {
    Off,
    Air(Box<ResolvedAir>),
}

/// The exposure, compiled.
#[derive(Debug, Clone, PartialEq)]
pub enum ResolvedExposure {
    /// The engine's own.
    Auto,
    /// Stops of the look's, on the shown clock.
    Stops(Expr<f64>),
}

/// The look, every default filled. Its expressions read the shown clock.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedLook {
    pub exposure: ResolvedExposure,
    /// Stops over what the camera meters.
    pub compensation_ev: Expr<f64>,
    pub contrast: Expr<f64>,
    pub saturation: Expr<f64>,
    /// Linear gains; daylight is the engine's default
    /// (`SkyLook::default().white_balance`).
    pub white_balance: [f64; 3],
    /// How photographs are shaded; `None` lights them as a reflectance.
    pub photo_shade: Option<tuile_atmosphere::PhotoShade>,
    pub ground: GroundLight,
}

/// Compile a document. The document is taken as valid: one read by
/// [`crate::from_json`], [`crate::from_yaml`] or [`Document::from_value`],
/// or built in code and passed through [`Document::validate`].
pub fn compile(document: &Document) -> ResolvedScene {
    let at = document
        .time
        .as_ref()
        .and_then(|t| t.at.clone())
        .unwrap_or(At::Now);
    let pace = resolve_pace(document);
    // A valid document's references all resolve; one built in code and not
    // validated keeps what it wrote, and draws nothing for it.
    let root = Path::root();
    let definitions = document.definitions(&root).unwrap_or_default();
    let chapters = document.chapters();
    let camera = document.camera.as_ref().map(|camera| {
        camera
            .resolved(&definitions, &chapters, &root)
            .unwrap_or_else(|_| camera.clone())
    });
    let mut scene = ResolvedScene {
        at,
        pace,
        settle: None,
        camera: None,
        ground: document.ground.clone(),
        imagery: layers_of(document, LayerKind::Imagery),
        imagery_windows: Vec::new(),
        tilesets: layers_of(document, LayerKind::Tileset),
        sky: resolve_sky(document),
        atmosphere: match &document.atmosphere {
            Some(Atmosphere::Off(_)) => ResolvedAtmosphere::Off,
            Some(Atmosphere::Air(air)) => ResolvedAtmosphere::Air(Box::new(resolve_air(air))),
            None => ResolvedAtmosphere::Air(Box::new(resolve_air(&Air::default()))),
        },
        look: resolve_look(document),
        lift: None,
        signal: signal_of(document, &definitions, camera.as_ref(), &chapters),
        trails: Vec::new(),
        texts: Vec::new(),
        extensions: extensions_of(document, &definitions),
    };
    scene.camera = camera.map(|camera| scene.with_turns_begun(&camera));
    scene.settle = document
        .time
        .as_ref()
        .and_then(|time| time.settle_s)
        .zip(scene.authored_length_s())
        .map(|(for_s, length_s)| Settle::of(length_s, for_s));
    (scene.trails, scene.texts) = crate::marks::compiled(&scene, document, &definitions, &chapters);
    scene.imagery_windows = crate::marks::imagery_windows(&scene, &definitions, &chapters);
    scene
}

/// The pace: a rate, or the clock's keys with their dates counted from
/// `time.at`. A valid document's dates can be counted.
fn resolve_pace(document: &Document) -> ResolvedPace {
    let Some(time) = &document.time else {
        return ResolvedPace::Rate(REAL_TIME_PACE);
    };
    match &time.pace {
        None => ResolvedPace::Rate(REAL_TIME_PACE),
        Some(Pace::Rate(rate)) => ResolvedPace::Rate(*rate),
        Some(Pace::Signal(_)) => ResolvedPace::Signal,
        Some(pace) => match pace.clock(&crate::path::Path::root(), time.at_unix()) {
            Ok(Some(clock)) => ResolvedPace::Clock(clock),
            // Refused by validation; a document built in code and not
            // validated runs in real time rather than on a broken clock.
            Ok(None) | Err(_) => ResolvedPace::Rate(REAL_TIME_PACE),
        },
    }
}

/// The camera's module, with what it is given: a valid document's `use`
/// names one, and each of its inputs a line, a timed line or a place.
fn signal_of(
    document: &Document,
    definitions: &crate::define::Definitions,
    camera: Option<&Camera>,
    chapters: &crate::document::Chapters,
) -> Option<SignalCamera> {
    let camera = camera?;
    let name = camera.use_.as_deref()?;
    let root = Path::root();
    let module = crate::signal::camera_module(definitions, name, &root).ok()?;
    let inputs = camera
        .inputs
        .iter()
        .filter_map(|(input, reference)| {
            let read = crate::signal::input(definitions, reference, &root).ok()?;
            Some((input.clone(), read))
        })
        .collect();
    let params = camera
        .with
        .iter()
        .map(|(name, argument)| (name.clone(), argument.0.clone()))
        .collect();
    let length_s = camera.length_s().unwrap_or(0.0);
    let sets_the_clock = matches!(
        document.time.as_ref().and_then(|time| time.pace.as_ref()),
        Some(Pace::Signal(_))
    );
    let init = crate::signal::SignalInit {
        params,
        inputs,
        frame_rate: 0.0,
        frame_count: 0,
        length_s,
        chapters: chapters.clone(),
        at_unix: document.time.as_ref().and_then(|time| time.at_unix()),
    };
    Some(SignalCamera::new(
        name.to_owned(),
        module.clone(),
        init,
        sets_the_clock,
    ))
}

/// The extension layers, each with its declaration. A valid document's
/// `use` all name one; one that does not is left out.
fn extensions_of(
    document: &Document,
    definitions: &crate::define::Definitions,
) -> Vec<ExtensionLayer> {
    let root = Path::root();
    document
        .layers
        .iter()
        .flatten()
        .enumerate()
        .filter(|(_, layer)| layer.kind == LayerKind::Extension)
        .filter_map(|(i, layer)| {
            let name = layer.use_.as_deref()?;
            let declared = definitions.extension(name, &root).ok()?;
            Some(ExtensionLayer {
                name: layer.name.clone(),
                extension: declared.extension.clone(),
                with: layer.with.clone().unwrap_or_default(),
                drawn: layer.drawn(),
                at: root.key("layers").index(i),
                declared_at: root.key("define").key(name).key("extension"),
            })
        })
        .collect()
}

/// The document's layers of `kind`, in their order.
fn layers_of(document: &Document, kind: LayerKind) -> Vec<Layer> {
    document
        .layers
        .iter()
        .flatten()
        .filter(|layer| layer.kind == kind)
        .cloned()
        .collect()
}

fn resolve_sky(document: &Document) -> ResolvedSky {
    let sky = document.sky.clone().unwrap_or_default();
    let sun = match &sky.sun {
        None | Some(Sun::Ephemeris(Ephemeris::Real)) => ResolvedSun::Real,
        Some(Sun::Ephemeris(Ephemeris::Off)) => ResolvedSun::Off,
        Some(Sun::Fixed(direction)) => ResolvedSun::Fixed(direction.clone()),
    };
    // A document that sets the Sun by hand keeps a Moon only if it sets
    // that too (section 7).
    let moon = sky.moon.unwrap_or(match sun {
        ResolvedSun::Real => Ephemeris::Real,
        ResolvedSun::Off | ResolvedSun::Fixed(_) => Ephemeris::Off,
    });
    // A backdrop replaces the stars.
    let stars = sky.stars.unwrap_or(if sky.backdrop.is_some() {
        Switch::Off
    } else {
        Switch::On
    });
    ResolvedSky {
        sun,
        moon,
        stars,
        bodies: sky.bodies,
        backdrop: sky.backdrop,
    }
}

/// The turbidity for a clarity: 1 is the clear preset's, 0 the hazy one's,
/// linear between — so keys of clarity are keys of turbidity, exactly.
fn turbidity_of_clarity(clarity: f64) -> f64 {
    clarity * CLEAR_PRESET_TURBIDITY + (1.0 - clarity) * HAZY_PRESET_TURBIDITY
}

fn resolve_medium(air: &Air) -> ResolvedMedium {
    let preset_turbidity = match air.preset {
        None => params::CLEAR_TURBIDITY,
        Some(Preset::Clear) => CLEAR_PRESET_TURBIDITY,
        Some(Preset::Hazy) => HAZY_PRESET_TURBIDITY,
    };
    let aerosol_turbidity = match &air.clarity {
        Some(clarity) => clarity.map_numbers(&turbidity_of_clarity),
        None => Expr::constant(preset_turbidity),
    };
    ResolvedMedium {
        rayleigh_scattering_per_m: Expr::constant(params::RAYLEIGH_SCATTERING),
        rayleigh_scale_height_m: Expr::constant(params::RAYLEIGH_SCALE_HEIGHT),
        aerosol_turbidity,
        aerosol_scale_height_m: Expr::constant(params::MIE_SCALE_HEIGHT),
        aerosol_single_scattering_albedo: Expr::constant(params::MIE_SINGLE_SCATTERING_ALBEDO),
        aerosol_anisotropy: Expr::constant(params::MIE_ANISOTROPY),
        ozone_absorption_per_m: Expr::constant(params::OZONE_ABSORPTION),
        ozone_centre_m: Expr::constant(params::OZONE_CENTRE),
        ozone_half_width_m: Expr::constant(params::OZONE_HALF_WIDTH),
    }
}

/// Compile an air.
pub(crate) fn resolve_air(air: &Air) -> ResolvedAir {
    let composition = match (&air.air, &air.medium) {
        (Some(whole), _) => Composition::BroughtAir(whole.clone()),
        (None, Some(medium)) => Composition::BroughtMedium(medium.clone()),
        (None, None) => Composition::Shipped(Box::new(resolve_medium(air))),
    };
    ResolvedAir {
        preset: air.preset,
        composition,
        thickness_m: Expr::constant(params::ATMOSPHERE_THICKNESS),
        ground_albedo: Expr::constant(params::GROUND_ALBEDO),
        refraction: air.refraction.unwrap_or(Switch::Off),
        aerial_perspective: air.aerial_perspective.unwrap_or(Switch::On),
        haze: air.haze.clone(),
        towns: air.towns.clone(),
    }
}

fn resolve_look(document: &Document) -> ResolvedLook {
    let look = document.look.clone().unwrap_or_default();
    let daylight = SkyLook::default().white_balance.map(f64::from);
    ResolvedLook {
        exposure: match look.exposure_ev {
            None | Some(Exposure::Auto(_)) => ResolvedExposure::Auto,
            Some(Exposure::Stops(stops)) => ResolvedExposure::Stops(stops),
        },
        compensation_ev: look.compensation_ev.unwrap_or_else(|| Expr::constant(0.0)),
        contrast: look
            .contrast
            .unwrap_or_else(|| Expr::constant(DEFAULT_CONTRAST)),
        saturation: look
            .saturation
            .unwrap_or_else(|| Expr::constant(DEFAULT_SATURATION)),
        white_balance: match look.white_balance {
            None | Some(WhiteBalance::Daylight(_)) => daylight,
            Some(WhiteBalance::Gains(gains)) => gains,
        },
        photo_shade: look.photo_shade.map(|shade| shade.resolved()),
        ground: look.ground.unwrap_or(GroundLight::Lit),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tuile_atmosphere::tuning;
    use tuile_atmosphere::AtmosphereParams;

    #[test]
    fn the_presets_are_the_engines() {
        // Bit for bit: what the engine's constructors make is what the
        // preset's turbidity makes from the defaults.
        assert_eq!(
            AtmosphereParams::default().with_turbidity(CLEAR_PRESET_TURBIDITY),
            AtmosphereParams::clear()
        );
        assert_eq!(
            AtmosphereParams::default().with_turbidity(HAZY_PRESET_TURBIDITY),
            AtmosphereParams::hazy()
        );
    }

    #[test]
    fn the_looks_defaults_are_the_engines_tuning_defaults() {
        assert_eq!(
            tuning::LOOK_CONTRAST.default.parse::<f64>(),
            Ok(DEFAULT_CONTRAST)
        );
        assert_eq!(
            tuning::LOOK_SATURATION.default.parse::<f64>(),
            Ok(DEFAULT_SATURATION)
        );
    }

    #[test]
    fn clarity_runs_from_the_hazy_preset_to_the_clear_one() {
        assert_eq!(turbidity_of_clarity(1.0), CLEAR_PRESET_TURBIDITY);
        assert_eq!(turbidity_of_clarity(0.0), HAZY_PRESET_TURBIDITY);
    }
}
