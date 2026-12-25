// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Aerial lifts over the globe: a document the session was started with
//! (`--aerialways`, a page's `aerialways`), stood on the ground the viewer
//! draws and drawn as one of its overlay layers.
//!
//! # The ground they stand on
//!
//! `HostFrame::ground_at` answers from the terrain's summary — the highest
//! point of the finest tile known — which keeps a camera out of a mountain
//! and floats a pylon over every valley. A pylon has to stand on the
//! triangles on screen, so with lifts the pump keeps each resident mesh's
//! content (`ContentPump::keep_contents`) and the lifts are stood on
//! `tuile_core::surface::Surface`: where a vertical line meets the finest
//! drawn tile. The surface is brought up to date twice a second at most,
//! and the lifts are stood again when it has changed; a line whose ground
//! is not known yet waits.
//!
//! # When they are made again
//!
//! A rope is a ribbon turned to the eye, at least a pixel and a bit wide at
//! its distance (`tuile_aerialways::mesh`), so the triangles are for one
//! eye. They are made again when the lifts were stood again, or when the eye
//! has moved by a five-hundredth of its distance to the nearest support: a
//! rope's width then never steps by an amount that shows from one picture of
//! a film to the next. A still eye costs nothing.

use glam::DVec3;
use tuile_aerialways::{Aerialways, Meshes, Placed, Style, View};
use tuile_core::surface::{Resident, Surface};

/// The overlay layer the lifts are drawn in: a name no host chooses by
/// chance.
pub(crate) const LAYER: &str = "tuile.aerialways";

/// How often the ground under the lifts is looked at again, at the most.
const GROUND_PERIOD: std::time::Duration = std::time::Duration::from_millis(500);
/// And no sooner than this many times what the last look took: over fine
/// relief a look takes most of a frame, and the globe is for more than lifts.
const REST: u32 = 20;

/// The share of its distance to the nearest support the eye may move before
/// the lifts are made again for it.
const MOVE_SHARE: f64 = 0.002;
/// And at least this far, metres: under it, nothing a pixel shows changes.
const LEAST_MOVE: f64 = 0.1;

/// How far beside a mesh a support still counts as over it, metres.
const BESIDE_M: f64 = 30.0;

/// The direction from the Earth's centre of a place on the ellipsoid.
fn up_at(lon: f64, lat: f64) -> DVec3 {
    let height = 0.0;
    tuile_core::geo::geodetic_to_ecef(tuile_core::geo::Geodetic { lon, lat, height }).normalize()
}

/// A session's lifts: the document, as it stands, and what is on screen.
pub(crate) struct Lifts {
    document: Aerialways,
    surface: Surface,
    /// The surface's version the lifts were last stood on.
    stood_on: Option<u64>,
    looked: Option<web_time::Instant>,
    /// What the last look took, the lifts stood again.
    took: std::time::Duration,
    placed: Placed,
    /// The eye and the pixel the triangles on screen were made for.
    made_for: Option<(DVec3, f64)>,
    meshes: Meshes,
    style: Style,
}

impl Lifts {
    pub(crate) fn new(document: Aerialways) -> Self {
        tracing::info!(
            lines = document.lines.len(),
            skipped = document.skipped,
            "aerialways read"
        );
        Self {
            document,
            surface: Surface::default(),
            stood_on: None,
            looked: None,
            took: std::time::Duration::ZERO,
            placed: Placed::default(),
            made_for: None,
            meshes: Meshes::default(),
            // The viewer draws no map of the sun: no flat twin to make.
            style: Style::default(),
        }
    }

    /// Says of a mesh whether a support may stand on it: the few whose
    /// triangles are kept. Every mesh on screen kept a second time was half
    /// of a page's heap.
    pub(crate) fn stands_on(&self) -> impl Fn(&tuile_core::DecodedTileContent) -> bool + 'static {
        let supports: Vec<DVec3> = self
            .document
            .lines
            .iter()
            .flat_map(|line| &line.supports)
            .filter(|s| s.ground.is_none())
            .map(|s| up_at(s.lon.to_radians(), s.lat.to_radians()))
            .collect();
        move |content| {
            // The mesh's sphere, seen from the Earth's centre: heights do not
            // count, a support being asked its ground's.
            let centre = content.meshes.iter().flat_map(|m| &m.positions).fold(
                None,
                |b: Option<(glam::Vec3, glam::Vec3)>, p| {
                    let p = glam::Vec3::from(*p);
                    Some(b.map_or((p, p), |(lo, hi)| (lo.min(p), hi.max(p))))
                },
            );
            let Some((lo, hi)) = centre else {
                return false;
            };
            let middle = content
                .transform_local
                .transform_point3((lo + hi) * 0.5)
                .as_dvec3()
                + content.local_origin_ecef;
            let scale = content.transform_local.x_axis.truncate().length();
            let reach = f64::from((hi - lo).length() * 0.5 * scale) + BESIDE_M;
            let away = middle.length();
            let up = middle / away;
            supports.iter().any(|s| s.distance(up) * away <= reach)
        }
    }

    /// Brings the lifts up to date for this frame: the ground under them
    /// from what `pump` holds and last drew, and the triangles for `eye`,
    /// whose pixel subtends `pixel_angle`. Sets [`LAYER`] in `layers` when
    /// they changed, and leaves it alone otherwise.
    pub(crate) fn frame(
        &mut self,
        pump: &tuile_wgpu::ContentPump,
        eye: DVec3,
        pixel_angle: f64,
        layers: &mut crate::frame_host::OverlayLayers,
    ) {
        let now = web_time::Instant::now();
        if self
            .looked
            .is_none_or(|at| now.duration_since(at) >= GROUND_PERIOD.max(self.took * REST))
        {
            self.looked = Some(now);
            let drawn: std::collections::HashSet<u64> =
                pump.drawn_tiles().iter().map(|t| t.0).collect();
            self.surface = self.surface.with(
                pump.resident_contents()
                    .map(|(tile, level, content)| Resident {
                        key: tile.0,
                        level,
                        content,
                        // Read off the vertices: a tileset's mesh is resident
                        // here too, and its handle is no terrain tile.
                        rect: None,
                    }),
                &drawn,
            );
        }
        let version = self.surface.version();
        // Stood again while some line still waits for its ground, or when
        // the ground changed under them.
        if self.stood_on != Some(version) {
            self.stood_on = Some(version);
            let surface = &self.surface;
            let placed = self.document.place(&mut |lon, lat| {
                let h = surface.height_at(lon, lat);
                h.level.map(|_| h.height)
            });
            if placed != self.placed {
                self.placed = placed;
                self.made_for = None;
            }
            self.took = now.elapsed();
        }
        let moved = self.made_for.is_none_or(|(at, pixel)| {
            let reach = (self.placed.nearest(at) * MOVE_SHARE).max(LEAST_MOVE);
            at.distance(eye) > reach || (pixel - pixel_angle).abs() > pixel * 0.002
        });
        if !moved {
            return;
        }
        self.made_for = Some((eye, pixel_angle));
        self.placed
            .draw(&View { eye, pixel_angle }, &self.style, &mut self.meshes);
        layers.set(LAYER, self.meshes.to_vec());
    }
}

/// Reads a document's text, saying in the log what is wrong with it. The
/// desktop's: a page's options carry the document's text and say what is
/// wrong with it to the page.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn read(text: &str, from: &str) -> Option<Aerialways> {
    match Aerialways::from_geojson(text) {
        Ok(document) => Some(document),
        Err(e) => {
            tracing::warn!("the aerialways at {from} are not drawn: {e}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A flat square of `side` metres centred on a place, at a height.
    fn square(lon: f64, lat: f64, height: f64, side: f32) -> tuile_core::DecodedTileContent {
        let h = side * 0.5;
        tuile_core::DecodedTileContent {
            local_origin_ecef: tuile_core::geo::geodetic_to_ecef(tuile_core::geo::Geodetic {
                lon: lon.to_radians(),
                lat: lat.to_radians(),
                height,
            }),
            meshes: vec![tuile_core::content::DecodedMesh {
                positions: vec![[-h, -h, 0.0], [h, -h, 0.0], [h, h, 0.0]],
                normals: None,
                uvs: None,
                indices: vec![0, 1, 2],
                material: tuile_core::content::MaterialDesc::default(),
            }],
            textures: Vec::new(),
            imagery: Vec::new(),
            shed: Vec::new(),
            apart: None,
            water: None,
            withheld_drape: None,
            copyright: None,
            transform_local: glam::Mat4::IDENTITY,
        }
    }

    /// Of the ground on screen, the meshes under a support alone are kept,
    /// whatever their height.
    #[test]
    fn the_ground_kept_is_the_ground_under_a_support() {
        let document = Aerialways::from_geojson(
            r#"{"type":"FeatureCollection","features":[{"type":"Feature",
               "properties":{"aerialway":"cable_car"},"geometry":{"type":"LineString",
               "coordinates":[[6.87,45.91],[6.887,45.879]]}}]}"#,
        )
        .unwrap();
        let wanted = Lifts::new(document).stands_on();
        assert!(wanted(&square(6.887, 45.879, 3_800.0, 150.0)));
        assert!(wanted(&square(6.87, 45.91, 1_000.0, 150.0)));
        // Between the two stations, and well beside them.
        assert!(!wanted(&square(6.8785, 45.8945, 2_300.0, 150.0)));
        assert!(!wanted(&square(6.90, 45.879, 3_500.0, 150.0)));
        let mut empty = square(6.887, 45.879, 3_800.0, 150.0);
        empty.meshes.clear();
        assert!(!wanted(&empty));
    }
}
