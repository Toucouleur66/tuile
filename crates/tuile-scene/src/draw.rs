// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A scene's picture at a shown second: the camera its view is, and the
//! shapes its `trail` and `text` layers are on that picture. The one
//! evaluation a window, a page and a film draw from; what each does with
//! the shapes is its own.

use tuile_camera::{GlobeCamera, DEFAULT_GLOBE_FOVY};
use tuile_overlay::ground::GroundedMesh;
use tuile_overlay::name::{facing, on_stalk, Letters, Stalk};
use tuile_overlay::route::{ribbons, Foot, Stroke};
use tuile_overlay::{OverlayMesh, Picture};

use crate::brought::Colour;
use crate::camera::{ecef, level, place, Place};
use crate::compile::ResolvedScene;
use crate::marks::{Text, Trail, UNDER_SIZE};
use crate::source::STALK_WIDTH_LN;
use crate::view::View;

/// The host's font: a line of text at an em of so many pixels.
pub type Typeset<'a> = &'a dyn Fn(&str, f32) -> Letters;

impl View {
    /// The camera this view is, with the engine's own field where the scene
    /// states none: the same in a window and in a film.
    pub fn camera(&self) -> GlobeCamera {
        if let Some(exact) = &self.exact {
            return GlobeCamera {
                position: exact.eye_ecef,
                direction: exact.forward,
                up: exact.up,
                fovy: self.field_deg.map_or(DEFAULT_GLOBE_FOVY, f64::to_radians),
            };
        }
        GlobeCamera::from_geodetic(
            self.eye.lat.to_radians(),
            self.eye.lon.to_radians(),
            self.eye.height_m,
            self.heading_deg.to_radians(),
            self.pitch_deg.to_radians(),
            self.field_deg.map_or(DEFAULT_GLOBE_FOVY, f64::to_radians),
        )
    }
}

/// The picture `camera` takes, `width_px` by `height_px`.
pub fn picture(camera: &GlobeCamera, [width_px, height_px]: [f64; 2]) -> Picture {
    Picture {
        eye: camera.position,
        forward: camera.direction,
        up: camera.up,
        fovy: camera.fovy,
        width_px,
        height_px,
    }
}

/// What a scene's layers draw on one picture, each under its layer's name.
/// A layer that draws nothing there is not in it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Marks {
    /// The routes, stated above the ground for the engine to place.
    pub routes: Vec<(String, Vec<GroundedMesh>)>,
    /// The names, facing the eye.
    pub names: Vec<(String, OverlayMesh)>,
}

impl ResolvedScene {
    /// The marks of the scene at `shown_s` seconds of picture.
    pub fn marks(&self, shown_s: f64, picture: &Picture, typeset: Typeset<'_>) -> Marks {
        let clocks = self.clocks(shown_s);
        let route = |trail: &Trail| {
            let meshes = ribbon(&trail.at(&clocks)?, trail, picture);
            (!meshes.is_empty()).then(|| (trail.name.clone(), meshes))
        };
        let name = |text: &Text| {
            let at = ecef(text.at);
            // Nothing is typeset for a place the picture does not show.
            if !text.shown_at(clocks.shown_s) || !picture.shows(at) {
                return None;
            }
            let em = pixels(text.size_ln, picture) as f32;
            let mut letters = typeset(&text.words, em);
            if let Some(under) = &text.under {
                letters = letters.over(&typeset(under, em * UNDER_SIZE as f32));
            }
            let colour = paint(&text.colour);
            let mesh = match text.stalk {
                None => facing(at, &letters, colour, picture)?,
                Some(stalk) => on_stalk(
                    at,
                    &letters,
                    colour,
                    picture,
                    Stalk {
                        length_px: pixels(stalk.length_ln, picture),
                        width_px: pixels(stalk.width_ln.unwrap_or(STALK_WIDTH_LN), picture),
                    },
                )?,
            };
            Some((text.name.clone(), mesh))
        };
        Marks {
            routes: self.trails.iter().filter_map(route).collect(),
            names: self.texts.iter().filter_map(name).collect(),
        }
    }
}

fn ribbon(places: &[Place], trail: &Trail, picture: &Picture) -> Vec<GroundedMesh> {
    let line: Vec<glam::DVec3> = places.iter().map(|p| ecef(*p)).collect();
    let under = |at: glam::DVec3| {
        let foot = Place {
            height_m: 0.0,
            ..place(at)
        };
        Foot {
            at: ecef(foot),
            up: level(foot).2,
        }
    };
    let stroke = Stroke {
        width_px: pixels(trail.width_ln, picture),
        colour: paint(&trail.colour),
    };
    ribbons(&line, &under, stroke, picture)
}

/// Lines, thousandths of the picture's height, in its pixels.
fn pixels(ln: f64, picture: &Picture) -> f64 {
    ln * picture.height_px / 1000.0
}

/// A colour as an overlay's vertex takes it: linear, premultiplied.
fn paint(colour: &Colour) -> [f32; 4] {
    let [r, g, b, a] = colour.linear();
    [r * a, g * a, b * a, a].map(|x| x as f32)
}
