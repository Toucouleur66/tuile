// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! `hole_missing` (`docs/23-flight-bench.md` §5): an aux pixel where no
//! ground was drawn (`/aux/ids` R = 0) although the pixel's ray from the
//! camera meets the ellipsoid. A ray that misses it is sky, not a hole.

use super::read::{Camera, IdsPlane};

/// WGS 84, metres.
const A: f64 = 6_378_137.0;
const B: f64 = 6_356_752.314_245_179;

/// A frame's flagged pixels and the regions they make.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Flagged {
    pub pixels: u64,
    pub total: u64,
    /// Separate regions, 8-connected.
    pub events: u64,
    /// The largest region's aux pixels; 0 when nothing is flagged.
    pub largest: u64,
    /// Flag per pixel, rows top first.
    pub mask: Vec<bool>,
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn scale(a: [f64; 3], k: f64) -> [f64; 3] {
    [a[0] * k, a[1] * k, a[2] * k]
}

fn add(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn unit(a: [f64; 3]) -> [f64; 3] {
    let n = dot(a, a).sqrt();
    if n > 0.0 {
        scale(a, 1.0 / n)
    } else {
        a
    }
}

/// Whether the ray from `origin` along `dir` meets the ellipsoid ahead.
pub fn meets_ellipsoid(origin: [f64; 3], dir: [f64; 3]) -> bool {
    let p = [origin[0] / A, origin[1] / A, origin[2] / B];
    let d = [dir[0] / A, dir[1] / A, dir[2] / B];
    let (a, b, c) = (dot(d, d), 2.0 * dot(p, d), dot(p, p) - 1.0);
    let disc = b * b - 4.0 * a * c;
    if disc < 0.0 || a == 0.0 {
        return false;
    }
    let far = (-b + disc.sqrt()) / (2.0 * a);
    far > 0.0
}

/// The ray through the centre of aux pixel `(x, y)` of a `width × height`
/// plane, for `camera`.
pub fn ray(camera: &Camera, x: u32, y: u32, width: u32, height: u32) -> [f64; 3] {
    let forward = unit(camera.direction);
    let up = unit(add(camera.up, scale(forward, -dot(forward, camera.up))));
    let right = unit(cross(forward, up));
    let half = (camera.fovy / 2.0).tan();
    let aspect = f64::from(width) / f64::from(height.max(1));
    let nx = (f64::from(x) + 0.5) / f64::from(width) * 2.0 - 1.0;
    let ny = 1.0 - (f64::from(y) + 0.5) / f64::from(height) * 2.0;
    unit(add(
        forward,
        add(scale(right, nx * half * aspect), scale(up, ny * half)),
    ))
}

/// The connected regions of `mask` (8-connectivity): their count and the
/// largest one's size.
pub fn regions(mask: &[bool], width: u32, height: u32) -> (u64, u64) {
    let (w, h) = (width as usize, height as usize);
    let mut seen = vec![false; mask.len()];
    let (mut count, mut largest) = (0u64, 0u64);
    let mut stack = Vec::new();
    for start in 0..mask.len().min(w * h) {
        if !mask[start] || seen[start] {
            continue;
        }
        count += 1;
        let mut size = 0u64;
        seen[start] = true;
        stack.push(start);
        while let Some(at) = stack.pop() {
            size += 1;
            let (x, y) = ((at % w) as i64, (at / w) as i64);
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let (nx, ny) = (x + dx, y + dy);
                    if nx < 0 || ny < 0 || nx >= w as i64 || ny >= h as i64 {
                        continue;
                    }
                    let n = ny as usize * w + nx as usize;
                    if mask[n] && !seen[n] {
                        seen[n] = true;
                        stack.push(n);
                    }
                }
            }
        }
        largest = largest.max(size);
    }
    (count, largest)
}

/// `hole_missing` on one frame's plane, seen by `camera`.
pub fn missing(plane: &IdsPlane, camera: &Camera) -> Flagged {
    let (w, h) = (plane.width, plane.height);
    let mut mask = vec![false; plane.pixels.len()];
    for y in 0..h {
        for x in 0..w {
            let at = (y * w + x) as usize;
            if plane.pixels.get(at).is_some_and(|p| p.0 == 0)
                && meets_ellipsoid(camera.position, ray(camera, x, y, w, h))
            {
                mask[at] = true;
            }
        }
    }
    let pixels = mask.iter().filter(|m| **m).count() as u64;
    let (events, largest) = regions(&mask, w, h);
    Flagged {
        pixels,
        total: u64::from(w) * u64::from(h),
        events,
        largest,
        mask,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A camera 1 km over the equator at 0°E, looking east along the
    /// horizon: the lower half of the picture sees the ground, the upper
    /// half the sky.
    pub(crate) fn level_camera() -> Camera {
        Camera {
            step: 0,
            hold: 1,
            position: [A + 1000.0, 0.0, 0.0],
            direction: [0.0, 1.0, 0.0],
            up: [1.0, 0.0, 0.0],
            fovy: 0.8,
        }
    }

    #[test]
    fn a_ray_down_meets_the_ground_and_a_ray_up_does_not() {
        let origin = [A + 1000.0, 0.0, 0.0];
        assert!(meets_ellipsoid(origin, [-1.0, 0.0, 0.0]));
        assert!(!meets_ellipsoid(origin, [1.0, 0.0, 0.0]));
        assert!(!meets_ellipsoid(origin, unit([0.2, 1.0, 0.0])));
        assert!(meets_ellipsoid(origin, unit([-0.2, 1.0, 0.0])));
    }

    #[test]
    fn the_top_row_looks_up_and_the_bottom_row_down() {
        let c = level_camera();
        let top = ray(&c, 4, 0, 8, 6);
        let bottom = ray(&c, 4, 5, 8, 6);
        assert!(top[0] > 0.0 && bottom[0] < 0.0, "{top:?} {bottom:?}");
        let left = ray(&c, 0, 3, 8, 6);
        let right = ray(&c, 7, 3, 8, 6);
        assert!((left[2] + right[2]).abs() < 1e-12 && left[2] != 0.0);
    }

    #[test]
    fn regions_join_at_corners() {
        // x . .
        // . x .
        // . . . x
        let (w, h) = (4, 3);
        let mut mask = vec![false; 12];
        for at in [0, 5, 11] {
            mask[at] = true;
        }
        assert_eq!(regions(&mask, w, h), (2, 2));
        assert_eq!(regions(&[false; 12], w, h), (0, 0));
    }

    /// Nothing drawn over the sky is no hole; nothing drawn over the ground
    /// is.
    #[test]
    fn a_hole_is_flagged_where_the_ground_should_be_and_the_sky_is_not() {
        let (w, h) = (8u32, 6u32);
        let mut pixels = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let ground = y >= h / 2;
                let hole = ground && (2..4).contains(&x) && (4..6).contains(&y);
                pixels.push((u32::from(ground && !hole), 0));
            }
        }
        let plane = IdsPlane {
            frame: 0,
            width: w,
            height: h,
            pixels,
        };
        let flagged = missing(&plane, &level_camera());
        assert_eq!((flagged.pixels, flagged.events, flagged.largest), (4, 1, 4));
        assert_eq!(flagged.total, 48);
    }
}
