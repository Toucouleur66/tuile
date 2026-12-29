// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! An author's camera: a module that implements `pose-signal` (section 5b,
//! road 3), named in `define` and used by the camera.
//!
//! ```yaml
//! define:
//!   walk: { timed: { of: { line: [[6.2, 45.8, 500], [6.21, 45.8, 600]] }, stops: [[0, 0], [1, 100]] } }
//!   rig:
//!     module: { from: { url: "https://example.org/rig.wasm" }, digest: "sha256:…",
//!               implements: pose-signal, params: { passages: data, back_m: number } }
//! camera:
//!   use: rig
//!   with: { passages: [{ at: 0.2, ease: smooth }], back_m: 400 }
//!   inputs: { subject: { ref: walk } }
//!   until: 24
//! time: { at: "2026-06-21T06:00:00Z", pace: { use: rig } }
//! ```
//!
//! The laws of such a camera are the author's: this crate names none. It
//! hands the module what the document gives it — its arguments, the inputs
//! it names as written, the frame grid — once ([`PoseSignalFactory::init`]),
//! then asks it for the picture at any shown second ([`PoseSignal::at`]):
//! random access, so a film's parts are rendered apart and a page seeks.
//! What it returns is the pose itself — the Earth-centred eye, line of
//! sight and up — so that nothing is lost to angles; places it names (a
//! mark a host draws); and, when `time.pace` is `{ use }` it, the scene's
//! instant.
//!
//! **Who runs it.** The document declares the module by its digest, the
//! SHA-256 of its bytes; the host runs it. A host that links Rust registers
//! a native implementation under the digest ([`Signals`]); a host that runs
//! modules registers the runner of the module's bytes the same way. A
//! compiled scene whose camera is a module has no view until it was made
//! ready ([`ResolvedScene::with_signals`]): refused, never drawn without.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use glam::DVec3;
use serde_json::{Map, Value};

use crate::brought::ParamType;
use crate::brought::{is_digest, Colour, Interface, Module};
use crate::camera::{self, Line, LineSource, Place, TimedArgs};
use crate::compile::ResolvedScene;
use crate::decode::{refuse, Result};
use crate::define::{Definition, Definitions, Ref};
use crate::error::ErrorKind;
use crate::extension::Argument;
use crate::path::Path;
use crate::view::NotGiven;

/// What a module is given once, before it is asked for any picture.
#[derive(Debug, Clone, PartialEq)]
pub struct SignalInit {
    /// `camera.with`, as written: every number a real, no null.
    pub params: Map<String, Value>,
    /// `camera.inputs`, each what it names in `define`.
    pub inputs: BTreeMap<String, SignalInput>,
    /// Pictures a second of the film the host makes.
    pub frame_rate: f64,
    /// Pictures of the film, [`frame_count`]: picture `i` at
    /// `i / frame_rate` shown seconds.
    pub frame_count: u64,
    /// `camera.until`: the film's length, shown seconds.
    pub length_s: f64,
    /// `time.chapters`, in shown seconds.
    pub chapters: BTreeMap<String, f64>,
    /// `time.at` as Unix seconds; `None` for a live scene.
    pub at_unix: Option<f64>,
}

/// An input a module reads: a definition of `define`, as written.
#[derive(Debug, Clone, PartialEq)]
pub enum SignalInput {
    /// A line: its points, `[lon, lat, height_m]`, as authored.
    Line { points: Vec<[f64; 3]> },
    /// A timed line: its line's points as authored, and how it is timed,
    /// as written ([`TimedArgs::metres_at`] and [`TimedArgs::place_at`]
    /// read it).
    Timed {
        points: Vec<[f64; 3]>,
        timed: TimedArgs,
    },
    /// A place: `[lon, lat, height_m]`.
    Place([f64; 3]),
}

/// The pose of a picture: the eye and its frame, Earth-centred, metres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SignalPose {
    pub eye_ecef: [f64; 3],
    /// The line of sight; normalised by the reader.
    pub forward: [f64; 3],
    /// The picture's up; made square to the line of sight by the reader.
    pub up: [f64; 3],
    /// The vertical field of view, degrees.
    pub fovy_deg: f64,
}

/// What a module gives for one picture.
#[derive(Debug, Clone, PartialEq)]
pub struct SignalFrame {
    pub pose: SignalPose,
    /// Places it names, `[lon, lat, height_m]`: a mark a host draws.
    pub places: BTreeMap<String, [f64; 3]>,
    /// The scene's instant, Unix seconds, read when `time.pace` is
    /// `{ use }` this module.
    pub at_unix: Option<f64>,
}

/// A module made ready: the picture at any shown second.
pub trait PoseSignal: Send + Sync {
    /// The picture at `shown_s`. At `i / frame_rate` it is picture `i`
    /// exactly; between pictures, the module's choice. A picture it fails
    /// to give is refused, with why: never drawn from a guess.
    fn at(&self, shown_s: f64) -> std::result::Result<SignalFrame, String>;
}

/// A module's implementation, as a host registers it under its digest.
pub trait PoseSignalFactory: Send + Sync {
    /// The module made ready for one scene; a refusal says why.
    fn init(&self, init: &SignalInit) -> std::result::Result<Box<dyn PoseSignal>, String>;
}

/// The implementations a host offers, by the digest of the module each
/// stands for.
#[derive(Clone, Default)]
pub struct Signals {
    by_digest: BTreeMap<String, Arc<dyn PoseSignalFactory>>,
}

impl fmt::Debug for Signals {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self.by_digest.keys()).finish()
    }
}

impl Signals {
    /// These, and `factory` for the module of `digest`.
    pub fn with(mut self, digest: &str, factory: Arc<dyn PoseSignalFactory>) -> Self {
        self.by_digest.insert(digest.to_owned(), factory);
        self
    }

    /// The implementation of the module of `digest`, when it is offered.
    pub fn get(&self, digest: &str) -> Option<&Arc<dyn PoseSignalFactory>> {
        self.by_digest.get(digest)
    }
}

/// Why a scene's module was not made ready.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SignalRefused {
    #[error("the camera's module {digest} is not one this host offers")]
    NotOffered { digest: String },
    #[error("the camera's module {digest} refused the scene: {why}")]
    Refused { digest: String, why: String },
}

/// A camera that is an author's module, compiled.
#[derive(Clone)]
pub struct SignalCamera {
    /// Its name in `define`.
    pub name: String,
    pub module: Module,
    pub init: SignalInit,
    /// Whether `time.pace` is `{ use }` this module.
    pub sets_the_clock: bool,
    running: Option<Arc<dyn PoseSignal>>,
}

impl fmt::Debug for SignalCamera {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SignalCamera")
            .field("name", &self.name)
            .field("digest", &self.module.digest)
            .field("running", &self.running.is_some())
            .finish()
    }
}

impl PartialEq for SignalCamera {
    fn eq(&self, other: &Self) -> bool {
        let running = match (&self.running, &other.running) {
            (None, None) => true,
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        };
        running
            && self.name == other.name
            && self.module == other.module
            && self.init == other.init
            && self.sets_the_clock == other.sets_the_clock
    }
}

impl SignalCamera {
    pub(crate) fn new(
        name: String,
        module: Module,
        init: SignalInit,
        sets_the_clock: bool,
    ) -> Self {
        Self {
            name,
            module,
            init,
            sets_the_clock,
            running: None,
        }
    }

    /// The module's picture at `shown_s`, once it was made ready.
    pub fn frame(&self, shown_s: f64) -> std::result::Result<SignalFrame, NotGiven> {
        let digest = || self.module.digest.clone();
        let running = self
            .running
            .as_ref()
            .ok_or_else(|| NotGiven::Module { digest: digest() })?;
        running.at(shown_s).map_err(|why| NotGiven::ModuleFailed {
            digest: digest(),
            shown_s,
            why,
        })
    }

    /// Whether it was made ready.
    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }
}

/// The pictures of a film `length_s` long at `frame_rate`: picture `i` at
/// `i / frame_rate`, the last on the film's end.
pub fn frame_count(length_s: f64, frame_rate: f64) -> u64 {
    (length_s * frame_rate).round().max(0.0) as u64 + 1
}

/// What `define` holds under the name of a camera's `use`: a module that
/// implements `pose-signal`.
pub(crate) fn camera_module<'d>(
    definitions: &'d Definitions,
    name: &str,
    path: &Path,
) -> Result<&'d Module> {
    match definitions.get(name) {
        Some(Definition::Module(declared)) => Ok(&declared.module),
        Some(other) => refuse(
            path,
            ErrorKind::WrongReference {
                name: name.to_owned(),
                expected: "a module",
                found: other.kind(),
            },
        ),
        None => refuse(
            path,
            ErrorKind::UnknownReference {
                name: name.to_owned(),
                known: definitions.names(),
            },
        ),
    }
}

/// A module declared in `define`: its digest written as one, and an
/// interface this version runs.
pub(crate) fn check_module(module: &Module, path: &Path) -> Result<()> {
    if !is_digest(&module.digest) {
        return refuse(
            &path.key("digest"),
            ErrorKind::BadDigest {
                text: module.digest.clone(),
            },
        );
    }
    if module.implements != Interface::PoseSignal {
        return refuse(
            &path.key("implements"),
            ErrorKind::NotInThisVersion {
                what: format!(
                    "a module of `define` that implements `{}`",
                    module.implements.name()
                ),
            },
        );
    }
    Ok(())
}

/// `camera.with`: each argument for a declared parameter, of its type.
pub(crate) fn check_arguments(
    module: &Module,
    with: &BTreeMap<String, Argument>,
    path: &Path,
) -> Result<()> {
    for (name, argument) in with {
        let at = path.key(name);
        argument.check(&at)?;
        let Some(declared) = module.params.get(name) else {
            return refuse(&at, ErrorKind::UnknownParameter { name: name.clone() });
        };
        let wrong = |expected| {
            refuse(
                &at,
                ErrorKind::ParameterType {
                    name: name.clone(),
                    expected,
                },
            )
        };
        match (declared, &argument.0) {
            (ParamType::Number | ParamType::Angle, Value::Number(_))
            | (ParamType::Bool, Value::Bool(_))
            | (ParamType::Text, Value::String(_))
            | (ParamType::Data, _) => {}
            (ParamType::Number | ParamType::Angle, _) => return wrong("a number"),
            (ParamType::Bool, _) => return wrong("a boolean"),
            (ParamType::Text, _) => return wrong("a string"),
            (ParamType::Colour, value) => {
                let colour: Colour = crate::decode::read(value, &at)?;
                colour.check(&at)?;
            }
            (ParamType::Point | ParamType::Pose, _) => {
                return refuse(
                    &at,
                    ErrorKind::NotInThisVersion {
                        what: "a module's argument that is a point or a pose".to_owned(),
                    },
                )
            }
        }
    }
    Ok(())
}

/// What an input names, as a module is given it.
pub(crate) fn input(
    definitions: &Definitions,
    reference: &Ref,
    path: &Path,
) -> Result<SignalInput> {
    match definitions.get(&reference.name) {
        Some(Definition::Line(line)) => Ok(SignalInput::Line {
            points: line.line.clone(),
        }),
        Some(Definition::Timed(timed)) => {
            let points = match &timed.timed.of {
                LineSource::Line(Line { line }) => line.clone(),
                // Read with its line put in place of the name.
                LineSource::Ref(_) => Vec::new(),
            };
            Ok(SignalInput::Timed {
                points,
                timed: timed.timed.clone(),
            })
        }
        Some(Definition::Place(place)) => {
            Ok(SignalInput::Place([place.lon, place.lat, place.height_m]))
        }
        Some(other) => refuse(
            &path.key("ref"),
            ErrorKind::WrongReference {
                name: reference.name.clone(),
                expected: "a line, a timed line or a place",
                found: other.kind(),
            },
        ),
        None => refuse(
            &path.key("ref"),
            ErrorKind::UnknownReference {
                name: reference.name.clone(),
                known: definitions.names(),
            },
        ),
    }
}

impl ResolvedScene {
    /// The module the camera is, when it is one: what a host must offer
    /// ([`ResolvedScene::with_signals`]).
    pub fn signal_wanted(&self) -> Option<&Module> {
        self.signal.as_ref().map(|signal| &signal.module)
    }

    /// The scene with its camera's module made ready by the host's
    /// implementation, for a film of `frame_rate` pictures a second. A
    /// scene whose camera is no module is returned as it is.
    pub fn with_signals(
        &self,
        signals: &Signals,
        frame_rate: f64,
    ) -> std::result::Result<ResolvedScene, SignalRefused> {
        let Some(signal) = &self.signal else {
            return Ok(self.clone());
        };
        let digest = signal.module.digest.clone();
        let Some(factory) = signals.get(&digest) else {
            return Err(SignalRefused::NotOffered { digest });
        };
        let mut init = signal.init.clone();
        init.frame_rate = frame_rate;
        init.frame_count = frame_count(init.length_s, frame_rate);
        let running = factory.init(&init).map_err(|why| SignalRefused::Refused {
            digest: digest.clone(),
            why,
        })?;
        let mut scene = self.clone();
        scene.signal = Some(SignalCamera {
            init,
            running: Some(Arc::from(running)),
            ..signal.clone()
        });
        Ok(scene)
    }

    /// A place the camera's module names at `shown_s`: a mark to draw.
    pub fn signal_place(&self, name: &str, shown_s: f64) -> Option<Place> {
        let frame = self.signal.as_ref()?.frame(shown_s).ok()?;
        let [lon, lat, height_m] = *frame.places.get(name)?;
        Some(Place { lon, lat, height_m })
    }
}

/// `v` as a unit vector: as given when it is one already, so that a
/// module's unit line of sight is taken to the bit (normalising it again
/// can move its last bit), normalised otherwise.
fn unit(v: DVec3) -> DVec3 {
    if (v.length_squared() - 1.0).abs() <= 4.0 * f64::EPSILON {
        v
    } else {
        v.normalize_or_zero()
    }
}

/// A module's pose as a view: the eye's place, the heading and pitch of
/// its line of sight in the eye's level, and the frame as given.
pub(crate) fn view_of(pose: &SignalPose) -> crate::View {
    let eye = DVec3::from_array(pose.eye_ecef);
    let forward = unit(DVec3::from_array(pose.forward));
    let up = DVec3::from_array(pose.up);
    // Square to the line of sight, as a camera's up is.
    let up = (up - forward * up.dot(forward)).normalize_or_zero();
    let place = camera::place(eye);
    let (east, north, level_up) = camera::level(place);
    let (e, n, u) = (forward.dot(east), forward.dot(north), forward.dot(level_up));
    crate::View {
        eye: place,
        heading_deg: libm::atan2(e, n).to_degrees(),
        pitch_deg: libm::atan2(-u, libm::hypot(e, n)).to_degrees(),
        field_deg: Some(pose.fovy_deg),
        exact: Some(crate::view::Exact {
            eye_ecef: eye,
            forward,
            up,
        }),
    }
}

impl ResolvedScene {
    /// Scene seconds after `time.at` at `shown_s`, as the camera's module
    /// gives the instant; the shown clock's own until it was made ready.
    pub(crate) fn signal_scene_s(&self, shown_s: f64) -> f64 {
        let frame = self
            .signal
            .as_ref()
            .and_then(|signal| signal.frame(shown_s).ok());
        match (frame.and_then(|frame| frame.at_unix), self.at_unix()) {
            (Some(instant), Some(at)) => instant - at,
            _ => shown_s,
        }
    }

    /// The first shown second at which the module's clock reaches
    /// `scene_s`, halved down to two neighbouring doubles; `None` when it
    /// never does within the film. A module's clock is taken never to go
    /// back.
    pub(crate) fn signal_reaching(&self, scene_s: f64) -> Option<f64> {
        let (mut low, mut high) = (0.0, self.signal.as_ref()?.init.length_s);
        if self.signal_scene_s(high) < scene_s {
            return None;
        }
        loop {
            let middle = low + (high - low) / 2.0;
            if middle <= low || middle >= high {
                return Some(high);
            }
            if self.signal_scene_s(middle) >= scene_s {
                high = middle;
            } else {
                low = middle;
            }
        }
    }
}
