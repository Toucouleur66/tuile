// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The `trail` and `text` layers of a compiled scene: what each draws at an
//! instant, in places and seconds. How a line and a text are drawn on a
//! picture is the engine's; which part of the line, which words and when
//! are said here, once, for a window and a film alike.
//!
//! A trail reads the scene's clock: it goes as far as its timed line has.
//! An event of `visible` lasts a time of the picture. Its instants are
//! found when the scene is compiled, so what is drawn at a shown second
//! never depends on what was drawn before it, and playing back or starting
//! midway draws the same.

use crate::brought::Colour;
use crate::camera::{self, Clocks, Place, Stop, Timed};
use crate::compile::ResolvedScene;
use crate::define::NamedPlace;
use crate::define::{Definitions, Ref};
use crate::document::{Chapters, Document};
use crate::path::Path;
use crate::source::{Field, Layer, LayerKind, Part, Provider, Stalk, TextOf, Visible};

/// A time of the film: from one shown second, up to and without another.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Window {
    pub from_s: f64,
    pub to_s: f64,
}

impl Window {
    /// How far the window has come in at `shown_s`, from 0 to 1: rising
    /// over `fade_s` from `from_s`, falling over the `fade_s` before `to_s`,
    /// whole between; nothing outside it. A `fade_s` of 0 is a cut.
    pub fn weight(&self, shown_s: f64, fade_s: f64) -> f64 {
        if !(self.from_s..self.to_s).contains(&shown_s) {
            return 0.0;
        }
        if fade_s <= 0.0 {
            return 1.0;
        }
        let rising = (shown_s - self.from_s) / fade_s;
        let falling = (self.to_s - shown_s) / fade_s;
        rising.min(falling).clamp(0.0, 1.0)
    }
}

/// When a layer is shown; `None` is throughout.
type Shown = Option<Vec<Window>>;

fn shown_at(shown: &Shown, shown_s: f64) -> bool {
    match shown {
        None => true,
        Some(windows) => windows
            .iter()
            .any(|w| (w.from_s..w.to_s).contains(&shown_s)),
    }
}

/// A route, drawn as it is travelled.
#[derive(Debug, Clone, PartialEq)]
pub struct Trail {
    /// The layer's name.
    pub name: String,
    /// The timed line, no reference left in it.
    pub series: Timed,
    /// Thousandths of the picture's height.
    pub width_ln: f64,
    pub colour: Colour,
    pub shown: Shown,
}

impl Trail {
    /// The places the trail goes through at an instant: the line from its
    /// start to where its series is. `None` when it is not shown, or has
    /// not left its start.
    pub fn at(&self, clocks: &Clocks) -> Option<Vec<Place>> {
        if !shown_at(&self.shown, clocks.shown_s) {
            return None;
        }
        let timed = &self.series.timed;
        let metres = timed.metres_at(clocks);
        (metres > 0.0)
            .then(|| timed.of.line().map(|line| line.up_to(metres)))
            .flatten()
    }
}

/// Words at a place.
#[derive(Debug, Clone, PartialEq)]
pub struct Text {
    /// The layer's name.
    pub name: String,
    pub at: Place,
    /// What is written; never empty.
    pub words: String,
    /// The second line, under the first, at [`UNDER_SIZE`] of its size;
    /// `None` when there is none, or nothing to write in it.
    pub under: Option<String>,
    /// The em, in thousandths of the picture's height.
    pub size_ln: f64,
    pub colour: Colour,
    /// The line from the place up to the words.
    pub stalk: Option<Stalk>,
    pub shown: Shown,
}

/// The size of a text's second line, `under`, against its first.
pub const UNDER_SIZE: f64 = 0.75;

/// What `of` writes at `place`; `None` when a field it reads is missing.
fn written(of: &TextOf, place: &NamedPlace) -> Option<String> {
    let field = |field: Field| match field {
        Field::Name => place.name.clone(),
        Field::AltitudeM => Some(altitude(place)),
    };
    let words = match of {
        TextOf::Words(words) => words.clone(),
        TextOf::Get(get) => field(get.get)?,
        TextOf::Parts(parts) => parts
            .iter()
            .map(|part| match part {
                Part::Words(words) => Some(words.clone()),
                Part::Get(get) => field(get.get),
            })
            .collect::<Option<String>>()?,
    };
    (!words.trim().is_empty()).then_some(words)
}

/// A place's height above the sea, the EGM96 geoid, to the metre: `3100 m`.
fn altitude(place: &NamedPlace) -> String {
    let geoid = tuile_geoid::WorldGeoid::exact(place.lon, place.lat);
    format!("{:.0} m", place.height_m - geoid)
}

impl Text {
    /// Whether it is on the picture at `shown_s` seconds of it, on the
    /// authored clock ([`ResolvedScene::authored_s`]).
    pub fn shown_at(&self, shown_s: f64) -> bool {
        shown_at(&self.shown, shown_s)
    }
}

/// The windows each of the scene's imagery layers is shown in, in the
/// order of [`ResolvedScene::imagery`].
pub(crate) fn imagery_windows(
    scene: &ResolvedScene,
    definitions: &Definitions,
    chapters: &Chapters,
) -> Vec<Shown> {
    let read = Reading {
        scene,
        definitions,
        chapters,
    };
    scene
        .imagery
        .iter()
        .map(|layer| read.imagery(layer))
        .collect()
}

/// The trails and the texts of a valid document. A text with nothing to
/// write — a place that has no name, words that are none — is no text.
pub(crate) fn compiled(
    scene: &ResolvedScene,
    document: &Document,
    definitions: &Definitions,
    chapters: &Chapters,
) -> (Vec<Trail>, Vec<Text>) {
    let read = Reading {
        scene,
        definitions,
        chapters,
    };
    let drawn = |kind: LayerKind| {
        document
            .layers
            .iter()
            .flatten()
            .filter(move |layer| layer.kind == kind && layer.drawn())
    };
    (
        drawn(LayerKind::Trail)
            .filter_map(|layer| read.trail(layer))
            .collect(),
        drawn(LayerKind::Text)
            .filter_map(|layer| read.text(layer))
            .collect(),
    )
}

struct Reading<'a> {
    scene: &'a ResolvedScene,
    definitions: &'a Definitions,
    chapters: &'a Chapters,
}

fn reference(layer: &Layer) -> Option<Ref> {
    match &layer.from {
        Some(Provider::Ref(name)) => Some(Ref { name: name.clone() }),
        _ => None,
    }
}

impl Reading<'_> {
    fn trail(&self, layer: &Layer) -> Option<Trail> {
        let series = self
            .definitions
            .series(&reference(layer)?, &Path::root())
            .ok()?;
        Some(Trail {
            name: layer.name.clone(),
            series: series.clone(),
            width_ln: layer.width_ln?,
            colour: layer.colour.clone()?,
            shown: self.shown(layer, None),
        })
    }

    fn text(&self, layer: &Layer) -> Option<Text> {
        let place = self
            .definitions
            .place(&reference(layer)?, &Path::root())
            .ok()?;
        let words = written(layer.text.as_ref()?, place)?;
        Some(Text {
            name: layer.name.clone(),
            at: place.place(),
            words,
            under: layer.under.as_ref().and_then(|under| written(under, place)),
            size_ln: layer.size_ln?,
            colour: layer.colour.clone()?,
            stalk: layer.stalk,
            shown: self.shown(layer, Some(place.place())),
        })
    }

    /// The windows an imagery layer is shown in; `None` throughout.
    pub(crate) fn imagery(&self, layer: &Layer) -> Shown {
        self.shown(layer, None)
    }

    fn shown(&self, layer: &Layer, at: Option<Place>) -> Shown {
        let lasting = |for_s: f64| {
            move |from_s: f64| Window {
                from_s,
                to_s: from_s + for_s,
            }
        };
        match (layer.visible.as_ref()?, at) {
            (Visible::Always(_), _) => None,
            (Visible::From(during), _) => Some(
                during
                    .from
                    .shown_s(self.chapters, &Path::root())
                    .into_iter()
                    .map(lasting(during.for_s))
                    .collect(),
            ),
            (Visible::Near(near), Some(at)) => {
                let series = self.definitions.series(&near.near, &Path::root()).ok()?;
                Some(
                    self.arrivals(series, at, near.within_m)
                        .into_iter()
                        .map(lasting(near.for_s))
                        .collect(),
                )
            }
            (Visible::Near(_), None) => None,
        }
    }

    /// The shown seconds at which `series` comes within `within_m` metres
    /// of `at`: once for each time it does, the first picture among them
    /// when it is there from the start.
    fn arrivals(&self, series: &Timed, at: Place, within_m: f64) -> Vec<f64> {
        entries(series, at, within_m)
            .into_iter()
            .filter_map(|metres| self.authored_at(series, metres))
            .collect()
    }

    /// The first authored second at which the series is `metres` along
    /// its line: on the shown clock for a progress written there, through
    /// the scene's clock for stops.
    fn authored_at(&self, series: &Timed, metres: f64) -> Option<f64> {
        if let Some((along, unit)) = series.timed.shown_along() {
            return camera::first_reaching(along, metres / unit);
        }
        let scene_s = self.scene_s_at(series, metres)?;
        self.scene.authored_reaching(scene_s)
    }

    /// The first scene second at which the series is `metres` along its
    /// line, or past it; `None` when it never is.
    fn scene_s_at(&self, series: &Timed, metres: f64) -> Option<f64> {
        let at_unix = self.scene.at_unix();
        let length = series.timed.of.length_m();
        let stops: Vec<(f64, f64)> = series
            .timed
            .stops
            .iter()
            .filter_map(|Stop(along, when)| {
                Some((when.seconds_after(at_unix)?, along.metres(length)))
            })
            .collect();
        let (t0, m0) = *stops.first()?;
        if metres <= m0 {
            // Where it stands before its first stop: there from the start.
            return Some(t0.min(0.0));
        }
        stops.windows(2).find_map(|pair| {
            let [(t0, m0), (t1, m1)] = pair else {
                return None;
            };
            (*m1 >= metres && m1 > m0).then(|| t0 + (t1 - t0) * (metres - m0) / (m1 - m0))
        })
    }
}

/// The metres along the series' line at which it comes within `within_m`
/// of `at`, on the map: both places are taken down to the ellipsoid, so a
/// summit is near the path that passes under it.
fn entries(series: &Timed, at: Place, within_m: f64) -> Vec<f64> {
    let on_the_map = |place: Place| {
        camera::ecef(Place {
            height_m: 0.0,
            ..place
        })
    };
    let centre = on_the_map(at);
    let Some(line) = series.timed.of.line() else {
        return Vec::new();
    };
    let points: Vec<(f64, glam::DVec3)> = line
        .distances()
        .into_iter()
        .zip(&line.line)
        .map(|(along, [lon, lat, _])| {
            let place = Place {
                lon: *lon,
                lat: *lat,
                height_m: 0.0,
            };
            (along, on_the_map(place) - centre)
        })
        .collect();
    let mut entries = Vec::new();
    if points
        .first()
        .is_some_and(|(_, from)| from.length() <= within_m)
    {
        entries.push(0.0);
    }
    for pair in points.windows(2) {
        let [(along_a, a), (along_b, b)] = pair else {
            continue;
        };
        if a.length() <= within_m {
            continue;
        }
        // Where |a + (b − a)·s| falls to `within_m`: the first root.
        let way = *b - *a;
        let (qa, qb, qc) = (
            way.length_squared(),
            a.dot(way),
            a.length_squared() - within_m * within_m,
        );
        let inside = qb * qb - qa * qc;
        if qa > 0.0 && inside >= 0.0 {
            let s = (-qb - inside.sqrt()) / qa;
            if (0.0..=1.0).contains(&s) {
                entries.push(along_a + (along_b - along_a) * s);
            }
        }
    }
    entries
}
