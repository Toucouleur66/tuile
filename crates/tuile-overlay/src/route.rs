// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A line laid over the ground as a ribbon, so many pixels wide on the
//! picture. The engine places it on the ground it draws; here it is stated
//! above that ground, by half its own width: two surfaces that never lie in
//! one plane.

use glam::DVec3;

use crate::ground::{GroundedMesh, HeightReference, Missing};
use crate::picture::Picture;
use crate::{OverlayBlend, OverlayDepth, OverlayMesh};

/// Widths of the ribbon between two of its points: close enough for it to
/// follow the ground at the scale it is seen at.
const STEP_WIDTHS: f64 = 4.0;
/// The most points a route is given on one picture. A longer one follows
/// the ground more loosely rather than cost the frame.
const MOST_POINTS: f64 = 2_000.0;

/// The ellipsoid under a point: the point's foot on it, and the vertical
/// there. This crate knows no ellipsoid; the host does.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Foot {
    pub at: DVec3,
    pub up: DVec3,
}

/// A line as it is drawn: how wide, in pixels of the picture, and in what
/// colour, linear and premultiplied.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stroke {
    pub width_px: f64,
    pub colour: [f32; 4],
}

/// A point of the ribbon's middle, on the ellipsoid under the route.
#[derive(Clone, Copy)]
struct Point {
    foot: Foot,
    /// Metres either side.
    half: f64,
    shown: bool,
}

/// The ribbons the line through `line` (ECEF metres) draws on `picture`: one
/// for each stretch of it the picture shows. What is out of the picture is
/// left out, and where the renderer draws no ground the ribbon is cut
/// ([`Missing::Cut`]): a line never keeps a picture from being made.
pub fn ribbons(
    line: &[DVec3],
    under: &dyn Fn(DVec3) -> Foot,
    stroke: Stroke,
    picture: &Picture,
) -> Vec<GroundedMesh> {
    let points = points(line, under, stroke.width_px, picture);
    let near = |i: usize| {
        let from = i.saturating_sub(1);
        points.iter().skip(from).take(i + 2 - from).any(|p| p.shown)
    };
    let mut meshes = Vec::new();
    let mut stretch: Vec<Point> = Vec::new();
    for (i, point) in points.iter().enumerate() {
        if near(i) {
            stretch.push(*point);
        } else {
            meshes.extend(ribbon(&stretch, stroke.colour));
            stretch.clear();
        }
    }
    meshes.extend(ribbon(&stretch, stroke.colour));
    meshes
}

/// The line's own points, and as many between them as its width there asks
/// for.
fn points(
    line: &[DVec3],
    under: &dyn Fn(DVec3) -> Foot,
    width_px: f64,
    picture: &Picture,
) -> Vec<Point> {
    // A width on the picture is one at the point's depth; beside the eye or
    // behind it, where there is none, a share of its distance.
    let half = |at: DVec3| {
        let depth = picture.depth(at).max(0.1 * picture.eye.distance(at));
        depth * picture.pixel() * width_px / 2.0
    };
    let point = |at: DVec3| Point {
        foot: under(at),
        half: half(at),
        shown: picture.shows(at),
    };
    let steps = |a: DVec3, b: DVec3| {
        let width = 2.0 * half(a).min(half(b));
        let steps = (a.distance(b) / (STEP_WIDTHS * width)).ceil();
        if steps.is_finite() {
            steps.max(1.0)
        } else {
            1.0
        }
    };
    let pairs = || line.iter().zip(line.iter().skip(1));
    let asked: f64 = pairs().map(|(a, b)| steps(*a, *b)).sum();
    let share = (MOST_POINTS / asked.max(1.0)).min(1.0);
    let mut points: Vec<Point> = line.first().map(|p| point(*p)).into_iter().collect();
    for (a, b) in pairs() {
        let n = (steps(*a, *b) * share).ceil().max(1.0) as u32;
        points.extend((1..=n).map(|i| {
            point(if i == n {
                *b
            } else {
                a.lerp(*b, f64::from(i) / f64::from(n))
            })
        }));
    }
    points
}

/// One stretch: two vertices a point, square to the way through it.
fn ribbon(points: &[Point], colour: [f32; 4]) -> Option<GroundedMesh> {
    if points.len() < 2 {
        return None;
    }
    let origin = points.first()?.foot.at;
    let mut positions = Vec::with_capacity(points.len() * 2);
    let mut across = DVec3::ZERO;
    for (i, point) in points.iter().enumerate() {
        let before = points.get(i.wrapping_sub(1)).unwrap_or(point).foot.at;
        let after = points.get(i + 1).unwrap_or(point).foot.at;
        // Through a point stood at, the way it had.
        across = (after - before)
            .cross(point.foot.up)
            .try_normalize()
            .unwrap_or(across);
        let middle = point.foot.at - origin + point.foot.up * point.half;
        for side in [-point.half, point.half] {
            positions.push((middle + across * side).as_vec3().to_array());
        }
    }
    let count = positions.len();
    let indices = (0..points.len() as u32 - 1)
        .flat_map(|i| {
            let a = 2 * i;
            [a, a + 1, a + 2, a + 2, a + 1, a + 3]
        })
        .collect();
    Some(GroundedMesh {
        mesh: OverlayMesh {
            origin_ecef: origin.to_array(),
            positions,
            colors: vec![colour; count],
            indices,
            depth: OverlayDepth::Terrain,
            blend: OverlayBlend::Translucent,
            ..OverlayMesh::default()
        },
        heights: vec![HeightReference::Ground; count],
        anchors: Vec::new(),
        missing: Missing::Cut,
    })
}
