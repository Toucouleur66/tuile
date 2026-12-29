// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A name at a place: its letters in the plane of the picture, centred over
//! the place with its foot on it, or raised on a stalk that stands on it
//! ([`on_stalk`]). Never hidden: a name is there to be read, whatever relief
//! stands before its place.
//!
//! The letters come from the host as coverage ([`Letters`]): this crate has
//! no font.

use glam::DVec3;

use crate::picture::Picture;
use crate::{OverlayBlend, OverlayDepth, OverlayMesh};

/// A line of text as coverage, a byte a pixel, the top row first.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Letters {
    pub width: u32,
    pub height: u32,
    pub coverage: Vec<u8>,
}

impl Letters {
    /// These letters over `under`, each line centred on the wider: a name
    /// and the line written under it, as one block.
    pub fn over(&self, under: &Letters) -> Letters {
        let width = self.width.max(under.width);
        let mut coverage = vec![0u8; (width * (self.height + under.height)) as usize];
        let mut top = 0;
        for lines in [self, under] {
            let left = (width - lines.width) / 2;
            let rows = lines
                .coverage
                .chunks_exact(lines.width.max(1) as usize)
                .take(lines.height as usize);
            for (row, pixels) in (top..).zip(rows) {
                let start = (row * width + left) as usize;
                coverage[start..start + pixels.len()].copy_from_slice(pixels);
            }
            top += lines.height;
        }
        Letters {
            width,
            height: self.height + under.height,
            coverage,
        }
    }
}

/// A stalk under a name, in pixels of the picture.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stalk {
    /// How far above its place the name's foot stands.
    pub length_px: f64,
    pub width_px: f64,
}

/// The mesh of `letters` at `at`, one of their pixels to one of the
/// picture's; `None` where the picture does not show the place, or when
/// there is nothing to draw. `colour` is linear, premultiplied.
///
/// Overlays have a colour a vertex and no texture, so the letters are the
/// runs of equal coverage of their own pixels, each a rectangle.
pub fn facing(
    at: DVec3,
    letters: &Letters,
    colour: [f32; 4],
    picture: &Picture,
) -> Option<OverlayMesh> {
    lifted(at, letters, colour, picture, 0.0)
}

/// The mesh of `letters` raised on `stalk` above `at`: the stalk a
/// rectangle standing on the place, the letters centred over its top, both
/// in the plane of the picture and in `colour`. `None` as for [`facing`].
pub fn on_stalk(
    at: DVec3,
    letters: &Letters,
    colour: [f32; 4],
    picture: &Picture,
    stalk: Stalk,
) -> Option<OverlayMesh> {
    let mut mesh = lifted(at, letters, colour, picture, stalk.length_px)?;
    let pixel = picture.depth(at) * picture.pixel();
    let (right, up) = (picture.right() * pixel, picture.up * pixel);
    let half = stalk.width_px / 2.0;
    let first = mesh.positions.len() as u32;
    for (x, y) in [
        (-half, 0.0),
        (half, 0.0),
        (half, stalk.length_px),
        (-half, stalk.length_px),
    ] {
        mesh.positions
            .push((right * x + up * y).as_vec3().to_array());
        mesh.colors.push(colour);
    }
    mesh.indices
        .extend([0, 1, 2, 0, 2, 3].map(|corner| first + corner));
    Some(mesh)
}

/// [`facing`], its letters' foot `lift_px` pixels above the place.
fn lifted(
    at: DVec3,
    letters: &Letters,
    colour: [f32; 4],
    picture: &Picture,
    lift_px: f64,
) -> Option<OverlayMesh> {
    if !picture.shows(at) {
        return None;
    }
    let runs = runs(letters);
    if runs.is_empty() {
        return None;
    }
    let pixel = picture.depth(at) * picture.pixel();
    let (right, up) = (picture.right() * pixel, picture.up * pixel);
    let middle = f64::from(letters.width) / 2.0;
    let mut mesh = OverlayMesh {
        origin_ecef: at.to_array(),
        depth: OverlayDepth::Always,
        blend: OverlayBlend::Translucent,
        ..OverlayMesh::default()
    };
    for run in runs {
        let first = mesh.positions.len() as u32;
        let cover = f32::from(run.coverage) / 255.0;
        let top = f64::from(letters.height - run.row);
        for (x, y) in [
            (run.from, top - 1.0),
            (run.to, top - 1.0),
            (run.to, top),
            (run.from, top),
        ] {
            let offset = right * (f64::from(x) - middle) + up * (y + lift_px);
            mesh.positions.push(offset.as_vec3().to_array());
            mesh.colors.push(colour.map(|c| c * cover));
        }
        mesh.indices
            .extend([0, 1, 2, 0, 2, 3].map(|corner| first + corner));
    }
    Some(mesh)
}

/// Pixels of one row, from `from` up to and without `to`, of one coverage.
struct Run {
    row: u32,
    from: u32,
    to: u32,
    coverage: u8,
}

fn runs(letters: &Letters) -> Vec<Run> {
    let mut runs: Vec<Run> = Vec::new();
    let rows = letters
        .coverage
        .chunks_exact(letters.width.max(1) as usize)
        .take(letters.height as usize);
    for (row, pixels) in (0u32..).zip(rows) {
        for (x, coverage) in (0u32..).zip(pixels.iter().copied()) {
            if coverage == 0 {
                continue;
            }
            match runs.last_mut() {
                Some(run) if run.row == row && run.to == x && run.coverage == coverage => {
                    run.to += 1;
                }
                _ => runs.push(Run {
                    row,
                    from: x,
                    to: x + 1,
                    coverage,
                }),
            }
        }
    }
    runs
}
