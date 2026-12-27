// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! What an instance is told of a frame, and what it answers.

use std::collections::BTreeMap;

use glam::{DMat3, DVec3};
use tuile_overlay::ground::GroundedMesh;
use tuile_overlay::OverlayMesh;

use crate::{Params, Refusal, Rows, UniformWriter};

/// The time of a frame: the scene's, and the picture's. Never the wall's.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Clock {
    /// The scene's instant, seconds since 1970 (UTC).
    pub scene_s: f64,
    /// The instant the scene began at.
    pub scene_start_s: f64,
    /// Seconds of picture since the first one.
    pub shown_s: f64,
    /// Which picture this is, from the first one: a film's frame.
    pub frame: u32,
}

/// An eye.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    /// Where it is, Earth-centred metres.
    pub eye: DVec3,
    /// Its right, up and back, unit, Earth-centred.
    pub axes: DMat3,
    /// How far the picture's sides are off the axis, as tangents: left,
    /// right, bottom, top. Left and bottom are below zero.
    pub sides: [f64; 4],
    /// The picture, pixels.
    pub viewport: [u32; 2],
}

impl View {
    /// The line of sight through the picture's top left corner, and what a
    /// pixel to the right and one down add to it: not unit.
    pub fn rays(&self) -> [DVec3; 3] {
        let [left, right, bottom, top] = self.sides;
        let [w, h] = self.viewport.map(|side| f64::from(side.max(1)));
        [
            self.axes.x_axis * left + self.axes.y_axis * top - self.axes.z_axis,
            self.axes.x_axis * ((right - left) / w),
            self.axes.y_axis * ((bottom - top) / h),
        ]
    }

    /// The unit line of sight of the middle of pixel `x`, `y`.
    pub fn ray(&self, x: f64, y: f64) -> DVec3 {
        let [corner, right, down] = self.rays();
        (corner + right * (x + 0.5) + down * (y + 0.5)).normalize()
    }
}

/// The light the ground is lit by. How strong it is depends on the air and on
/// the exposure, which the GPU works out: a pass reads it in `tuile_frame`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Light {
    /// Towards the sun and the Moon, unit, Earth-centred: where they are, not
    /// where the air lifts them to. Zero for a Moon there is not.
    pub to_sun: DVec3,
    pub to_moon: DVec3,
}

/// The light of a scene with no physical atmosphere, which the CPU knows
/// whole: what a renderer hands [`crate::wgsl::FrameUniform`].
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Lit {
    pub sun: [f32; 3],
    pub moon: [f32; 3],
    /// What the sky gives level ground.
    pub sky: [f32; 3],
}

/// A frame, for one instance: all that what it draws may depend on.
pub struct FrameContext<'a> {
    pub clock: Clock,
    pub params: &'a Params,
    /// The frame's camera; of a pair of eyes, the one between them.
    pub camera: &'a View,
    /// The left eye and the right, where the frame has two.
    pub eyes: Option<&'a [View; 2]>,
    pub light: &'a Light,
    pub rows: &'a dyn Rows,
    /// 1 in a film; less where the host may give detail up for time.
    pub quality: f32,
}

/// What an instance writes in a frame.
pub struct FrameOut<'a> {
    pub geometry: GeometryOut<'a>,
    pub uniform: UniformWriter<'a>,
}

/// One named set of an instance's shapes.
#[derive(Debug, Clone, PartialEq)]
pub enum GeometrySet {
    /// Where they are stated.
    Placed(Vec<OverlayMesh>),
    /// Stood on the ground by the engine.
    Grounded(Vec<GroundedMesh>),
}

/// The sets an instance changes: one not named stays as it was.
#[derive(Debug)]
pub struct GeometryOut<'a> {
    changed: &'a mut BTreeMap<String, GeometrySet>,
}

impl<'a> GeometryOut<'a> {
    pub fn new(changed: &'a mut BTreeMap<String, GeometrySet>) -> Self {
        Self { changed }
    }

    pub fn set(&mut self, name: &str, shapes: GeometrySet) {
        self.changed.insert(name.to_owned(), shapes);
    }
}

/// Whether an instance has all it draws this frame from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Readiness {
    Ready,
    /// Not yet, and why. The viewer keeps what was last drawn, and says so.
    Waiting(&'static str),
}

impl Readiness {
    /// The rule of a film, which is exact: a frame an instance is not ready
    /// for is not drawn, it fails, with the instance's sentence.
    pub fn in_a_film(self, extension: &str, frame: u32) -> Result<(), Refusal> {
        match self {
            Self::Ready => Ok(()),
            Self::Waiting(why) => Err(Refusal(format!(
                "extension `{extension}` is not ready for frame {frame}: {why}"
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_film_fails_a_frame_an_instance_waits_on() {
        assert_eq!(Readiness::Ready.in_a_film("example.mist", 3), Ok(()));
        let why = Readiness::Waiting("its noise is not read").in_a_film("example.mist", 3);
        let why = why.expect_err("waiting").0;
        for part in ["example.mist", "frame 3", "its noise is not read"] {
            assert!(why.contains(part), "{why}");
        }
    }

    /// The rays of an eye off its axis meet the picture's sides where its
    /// projection has them.
    #[test]
    fn the_rays_reach_the_pictures_corners() {
        let view = View {
            eye: DVec3::ZERO,
            axes: DMat3::IDENTITY,
            sides: [-0.5, 0.7, -0.3, 0.4],
            viewport: [100, 50],
        };
        let at = |x, y| {
            let ray = view.ray(x, y);
            [ray.x / -ray.z, ray.y / -ray.z]
        };
        let near = |a: [f64; 2], b: [f64; 2]| (a[0] - b[0]).hypot(a[1] - b[1]) < 1e-12;
        assert!(near(at(-0.5, -0.5), [-0.5, 0.4]));
        assert!(near(at(99.5, 49.5), [0.7, -0.3]));
    }
}
