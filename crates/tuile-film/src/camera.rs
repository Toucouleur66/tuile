// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

use glam::{DVec3, Mat4, Vec3};
use tuile_pack::BakedView;

/// Near plane as a fraction of the camera's height over the ellipsoid — the
/// stage writer's default (`TUILE_CLIP_NEAR_FRACTION`), so a film framed the
/// same clips the same.
pub const NEAR_FRACTION: f64 = 0.05;

/// One frame's camera, **eye-relative**.
///
/// The eye stays in f64. Everything the GPU sees is relative to it: the view
/// matrix is a pure rotation and each tile is placed by `origin − eye`,
/// subtracted in f64 and only then narrowed. Precision is then best exactly
/// where the picture is — around the camera — whatever the film's extent.
///
/// The projection is reverse-Z with an infinite far plane. Depth precision
/// then no longer depends on a near/far ratio at all, which is what the
/// per-frame clipping range of the stage writer was working around.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameCamera {
    pub eye: DVec3,
    /// World (ECEF axes) to view, rotation only.
    pub view: Mat4,
    /// Reverse-Z, infinite far, right-handed, depth in `0..=1`.
    pub projection: Mat4,
    pub near: f32,
}

impl FrameCamera {
    /// The camera a frame was baked for, at the aspect of the target being
    /// rendered (which may be supersampled, never reshaped).
    pub fn of(view: &BakedView, aspect: f32) -> Self {
        let eye = DVec3::from_array(view.position);
        // `look_to_rh` takes the direction as given and builds the basis
        // from it: an unnormalised one scales the view matrix, and every ray
        // the resolve builds from its rows then misses its pixel.
        let rotation = glam::dcamera::rh::view::look_to_mat4(
            DVec3::ZERO,
            DVec3::from_array(view.direction).normalize(),
            DVec3::from_array(view.up),
        );
        let height = tuile_core::geo::ecef_to_geodetic(eye).height.max(10.0);
        let near = (NEAR_FRACTION * height).clamp(0.5, 100_000.0) as f32;
        Self {
            eye,
            view: rotation.as_mat4(),
            projection: glam::camera::rh::proj::directx::perspective_infinite_reverse(
                view.fovy_rad as f32,
                aspect,
                near,
            ),
            near,
        }
    }

    /// Where a point stored relative to `origin_ecef` is placed for this frame.
    pub fn offset(&self, origin_ecef: [f64; 3]) -> Vec3 {
        (DVec3::from_array(origin_ecef) - self.eye).as_vec3()
    }

    /// The eye's height over the ellipsoid, in metres.
    pub fn height(&self) -> f64 {
        tuile_core::geo::ecef_to_geodetic(self.eye).height
    }

    pub fn view_projection(&self) -> Mat4 {
        self.projection * self.view
    }

    /// This camera with its near plane at [`NEAR_FRACTION`] of `clearance`,
    /// the distance from the eye to the nearest surface drawn, when that is
    /// nearer than the plane its height gave: an eye a few metres over a
    /// surface laid on the ground (a 3D Tiles tileset) is far lower over
    /// it than over the ellipsoid, and a plane placed by the ellipsoid
    /// would cut the surface in front of the lens. Never nearer than
    /// [`NEAR_FLOOR`], never further than it was.
    pub fn nearer_for(self, clearance: f64) -> Self {
        let near = (NEAR_FRACTION * clearance).max(NEAR_FLOOR) as f32;
        if near >= self.near {
            return self;
        }
        // The lens the projection was made with: its focal on y, and the
        // aspect it divides x by.
        let focal = self.projection.y_axis.y;
        let aspect = focal / self.projection.x_axis.x;
        let fovy = 2.0 * (1.0 / focal).atan();
        Self {
            projection: glam::camera::rh::proj::directx::perspective_infinite_reverse(
                fovy, aspect, near,
            ),
            near,
            ..self
        }
    }
}

/// The nearest a near plane is brought to the eye, metres: an eye resting
/// on a surface has no clearance at all, and a plane at zero is no plane.
pub const NEAR_FLOOR: f64 = 0.01;

/// One mesh whose distance from the eye bounds the near plane: positions
/// relative to `origin_ecef`, triangles by `indices`, and the sphere that
/// holds them, its centre in ECEF.
#[derive(Debug, Clone, Copy)]
pub struct NearMesh<'a> {
    pub origin_ecef: DVec3,
    pub positions: &'a [[f32; 3]],
    pub indices: &'a [u32],
    pub centre: DVec3,
    pub radius: f64,
}

/// The distance from `eye` to the nearest triangle of `meshes`, metres;
/// `None` when they have none. Meshes are taken nearest sphere first, and
/// one whose sphere lies further than the nearest triangle found is not
/// looked into.
pub fn clearance<'a>(eye: DVec3, meshes: impl IntoIterator<Item = NearMesh<'a>>) -> Option<f64> {
    let mut meshes: Vec<(f64, NearMesh<'a>)> = meshes
        .into_iter()
        .map(|m| (((m.centre - eye).length() - m.radius).max(0.0), m))
        .collect();
    meshes.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut nearest: Option<f64> = None;
    for (sphere, mesh) in meshes {
        if nearest.is_some_and(|n| sphere > n) {
            break;
        }
        if let Some(d) = nearest_triangle(eye, &mesh) {
            nearest = Some(nearest.map_or(d, |n| n.min(d)));
        }
    }
    nearest
}

/// The distance from `eye` to the nearest of `mesh`'s triangles, worked
/// out about the mesh's own origin, where its coordinates are exact.
fn nearest_triangle(eye: DVec3, mesh: &NearMesh<'_>) -> Option<f64> {
    let at = eye - mesh.origin_ecef;
    let corner = |i: u32| {
        mesh.positions
            .get(i as usize)
            .map(|p| DVec3::new(f64::from(p[0]), f64::from(p[1]), f64::from(p[2])))
    };
    mesh.indices
        .as_chunks::<3>()
        .0
        .iter()
        .filter_map(|t| Some((corner(t[0])?, corner(t[1])?, corner(t[2])?)))
        .map(|(a, b, c)| (closest_on_triangle(at, a, b, c) - at).length())
        .min_by(f64::total_cmp)
}

/// The point of triangle `abc` closest to `p` (Ericson, *Real-Time
/// Collision Detection*, 5.1.5): by the region of the triangle's plane `p`
/// falls in — a corner, an edge, or the face.
fn closest_on_triangle(p: DVec3, a: DVec3, b: DVec3, c: DVec3) -> DVec3 {
    let (ab, ac, ap) = (b - a, c - a, p - a);
    let (d1, d2) = (ab.dot(ap), ac.dot(ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return a;
    }
    let bp = p - b;
    let (d3, d4) = (ab.dot(bp), ac.dot(bp));
    if d3 >= 0.0 && d4 <= d3 {
        return b;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        return a + ab * (d1 / (d1 - d3));
    }
    let cp = p - c;
    let (d5, d6) = (ab.dot(cp), ac.dot(cp));
    if d6 >= 0.0 && d5 <= d6 {
        return c;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        return a + ac * (d2 / (d2 - d6));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        return b + (c - b) * ((d4 - d3) / ((d4 - d3) + (d5 - d6)));
    }
    let denom = 1.0 / (va + vb + vc);
    a + ab * (vb * denom) + ac * (vc * denom)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn above_null_island(height: f64) -> BakedView {
        BakedView {
            position: [tuile_core::geo::WGS84_A + height, 0.0, 0.0],
            direction: [-1.0, 0.0, 0.0],
            up: [0.0, 0.0, 1.0],
            viewport_px: [1920.0, 1080.0],
            fovy_rad: 0.8,
        }
    }

    #[test]
    fn the_point_below_lands_mid_screen() {
        let cam = FrameCamera::of(&above_null_island(1000.0), 16.0 / 9.0);
        let ground = cam.offset([tuile_core::geo::WGS84_A, 0.0, 0.0]);
        let clip = cam.view_projection() * ground.extend(1.0);
        let ndc = clip.truncate() / clip.w;
        assert!(ndc.x.abs() < 1e-6 && ndc.y.abs() < 1e-6, "{ndc}");
        // Reverse-Z: in front of the camera, strictly between far (0) and near (1).
        assert!(ndc.z > 0.0 && ndc.z < 1.0, "{}", ndc.z);
    }

    #[test]
    fn up_is_up_on_screen() {
        let cam = FrameCamera::of(&above_null_island(1000.0), 1.0);
        // A point north of the nadir (ECEF +Z) must project to +Y.
        let north = cam.offset([tuile_core::geo::WGS84_A, 0.0, 100.0]);
        let clip = cam.view_projection() * north.extend(1.0);
        assert!(clip.y / clip.w > 0.0);
    }

    #[test]
    fn eye_relative_offsets_keep_centimetres_far_from_the_origin() {
        // A camera on the other side of the planet from where f32 ECEF would
        // still be exact: the offset of a point 1 cm away must survive.
        let cam = FrameCamera::of(&above_null_island(5.0), 1.0);
        let at = [tuile_core::geo::WGS84_A + 5.0 - 0.01, 0.0, 0.0];
        assert!((cam.offset(at).x + 0.01).abs() < 1e-6);
    }

    #[test]
    fn an_unnormalised_direction_gives_a_pure_rotation() {
        let mut v = above_null_island(1000.0);
        v.direction = [-3.0, 0.6, 0.3];
        let cam = FrameCamera::of(&v, 1.0);
        for row in 0..3 {
            let len = cam.view.row(row).truncate().length();
            assert!((len - 1.0).abs() < 1e-6, "row {row} has length {len}");
        }
    }

    /// A triangle 2 m under an eye at 198 m over the ellipsoid: the plane
    /// its height gives (9.9 m) would cut it; brought to a twentieth of the
    /// clearance, it does not. The lens is unchanged but for the plane.
    #[test]
    fn the_near_plane_comes_down_to_a_surface_under_the_eye() {
        let camera = FrameCamera::of(&above_null_island(198.0), 16.0 / 9.0);
        assert!((camera.near - 9.9).abs() < 1e-4, "{}", camera.near);
        let under = [[0.0f32, -50.0, -50.0], [0.0, 50.0, -50.0], [0.0, 0.0, 50.0]];
        let mesh = NearMesh {
            origin_ecef: DVec3::new(tuile_core::geo::WGS84_A + 196.0, 0.0, 0.0),
            positions: &under,
            indices: &[0, 1, 2],
            centre: DVec3::new(tuile_core::geo::WGS84_A + 196.0, 0.0, 0.0),
            radius: 71.0,
        };
        let clear = clearance(camera.eye, [mesh]).expect("a triangle");
        assert!((clear - 2.0).abs() < 1e-6, "{clear}");
        let nearer = camera.nearer_for(clear);
        assert!((nearer.near - 0.1).abs() < 1e-6, "{}", nearer.near);
        assert_eq!(nearer.view, camera.view);
        assert_eq!(nearer.projection.x_axis, camera.projection.x_axis);
        assert_eq!(nearer.projection.y_axis, camera.projection.y_axis);
        // A point 1 m in front of the lens is now in front of the plane.
        let ahead = nearer.offset([tuile_core::geo::WGS84_A + 197.0, 0.0, 0.0]);
        let clip = nearer.view_projection() * ahead.extend(1.0);
        assert!(clip.z / clip.w <= 1.0, "{}", clip.z / clip.w);
        // Further than the plane already is, nothing changes.
        assert_eq!(camera.nearer_for(1000.0), camera);
    }

    /// The nearest point may be a corner, an edge or the face; a mesh whose
    /// sphere is further than what was found is not the answer.
    #[test]
    fn the_clearance_is_to_the_nearest_triangle() {
        let tri = [[0.0f32, 0.0, 0.0], [10.0, 0.0, 0.0], [0.0, 10.0, 0.0]];
        let mesh = |origin: DVec3| NearMesh {
            origin_ecef: origin,
            positions: &tri,
            indices: &[0, 1, 2],
            centre: origin,
            radius: 15.0,
        };
        let at = |p: DVec3| clearance(p, [mesh(DVec3::ZERO)]).expect("one");
        assert!((at(DVec3::new(2.0, 2.0, 3.0)) - 3.0).abs() < 1e-9, "face");
        assert!(
            (at(DVec3::new(-3.0, -4.0, 0.0)) - 5.0).abs() < 1e-9,
            "corner"
        );
        assert!((at(DVec3::new(5.0, -2.0, 0.0)) - 2.0).abs() < 1e-9, "edge");
        let far = mesh(DVec3::new(1000.0, 0.0, 0.0));
        let both = clearance(DVec3::new(2.0, 2.0, 3.0), [far, mesh(DVec3::ZERO)]);
        assert_eq!(both, Some(at(DVec3::new(2.0, 2.0, 3.0))));
        assert_eq!(clearance(DVec3::ZERO, []), None);
    }

    #[test]
    fn near_follows_height() {
        assert_eq!(FrameCamera::of(&above_null_island(1.0), 1.0).near, 0.5);
        assert_eq!(
            FrameCamera::of(&above_null_island(10_000.0), 1.0).near,
            500.0
        );
    }
}
