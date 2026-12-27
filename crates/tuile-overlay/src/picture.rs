// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The picture a shape is made for, when its size is the picture's rather
//! than the ground's: a line so many pixels wide, letters so many tall.

use glam::DVec3;

/// A perspective picture: where it is taken from, and its size in pixels.
/// Positions are ECEF metres, directions unit vectors.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Picture {
    pub eye: DVec3,
    /// The line of sight, square to `up`.
    pub forward: DVec3,
    /// The way up the picture.
    pub up: DVec3,
    /// The vertical field of view, radians.
    pub fovy: f64,
    pub width_px: f64,
    pub height_px: f64,
}

impl Picture {
    /// The way right across the picture.
    pub fn right(&self) -> DVec3 {
        self.forward.cross(self.up).normalize_or(DVec3::X)
    }

    /// Metres a pixel covers at one metre before the eye.
    pub fn pixel(&self) -> f64 {
        2.0 * (self.fovy / 2.0).tan() / self.height_px.max(1.0)
    }

    /// Metres before the eye, along the line of sight.
    pub fn depth(&self, at: DVec3) -> f64 {
        (at - self.eye).dot(self.forward)
    }

    /// Where a point falls, in pixels right of the picture's middle and up
    /// from it; `None` behind the eye.
    pub fn project(&self, at: DVec3) -> Option<[f64; 2]> {
        let scale = self.depth(at) * self.pixel();
        let from = at - self.eye;
        (scale > 0.0).then(|| [from.dot(self.right()) / scale, from.dot(self.up) / scale])
    }

    /// Whether the picture shows the point.
    pub fn shows(&self, at: DVec3) -> bool {
        self.project(at)
            .is_some_and(|[x, y]| x.abs() <= self.width_px / 2.0 && y.abs() <= self.height_px / 2.0)
    }
}
