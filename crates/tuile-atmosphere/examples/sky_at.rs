// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The sky the CPU model expects along a few lines of sight, as a display
//! shows it under the default look metered on level ground at the eye: the
//! model's radiance, the frame's linear luminance before and after the
//! roll-off of highlights (`look::displayed`, the shader's twin) and the
//! sRGB code values — what a picture of that sky should read, pixel for
//! pixel, before any renderer draws it.
//!
//! cargo run -p tuile-atmosphere --example sky_at -- \
//!     <lon> <lat> <height over the LUT's ground, m> <sun az> <sun el> <view heading> <el>...
//!
//! Angles in degrees; azimuths and the heading clockwise from north.

use glam::DVec3;
use tuile_atmosphere::hillaire::Moment;
use tuile_atmosphere::look::{displayed, luminance};
use tuile_atmosphere::{LutAtmosphere, SkyLook};
use tuile_core::geo::{enu_frame, Geodetic};

fn local(az: f64, el: f64) -> DVec3 {
    let (a, e) = (az.to_radians(), el.to_radians());
    DVec3::new(a.sin() * e.cos(), a.cos() * e.cos(), e.sin())
}

fn srgb(v: f64) -> f64 {
    let v = v.clamp(0.0, 1.0);
    255.0
        * if v <= 0.003_130_8 {
            12.92 * v
        } else {
            1.055 * v.powf(1.0 / 2.4) - 0.055
        }
}

fn main() {
    let a: Vec<f64> = std::env::args()
        .skip(1)
        .map(|s| s.parse().expect("a number"))
        .collect();
    assert!(
        a.len() >= 7,
        "lon lat height sun-azimuth sun-elevation heading, then one elevation or more"
    );
    let (lon, lat, height, sun_az, sun_el, heading) = (a[0], a[1], a[2], a[3], a[4], a[5]);
    let air = LutAtmosphere::today();
    let look = SkyLook::default();
    let at = Geodetic {
        lon: lon.to_radians(),
        lat: lat.to_radians(),
        height,
    };
    let enu = enu_frame(at);
    let s = local(sun_az, sun_el);
    let to_sun = enu.x_axis * s.x + enu.y_axis * s.y + enu.z_axis * s.z;
    let light = air.light(
        &LutAtmosphere::today(),
        at,
        Moment {
            to_sun_ecef: to_sun,
            moon: None,
            compensation_ev: 0.0,
        },
        &[],
        look.calibration,
    );
    let k = f64::from(look.exposure_scale(&light));
    let white = look.white_balance_under(&light);
    let to_linear = light.illuminance.map(|v| f64::from(v) * k);
    let floor = light.floor.map(|v| f64::from(v) * k);
    println!(
        "exposure scale {k:.4e}, illuminance {:?}, white {white:?}, knee {}",
        light.illuminance, look.highlight_knee
    );
    for el in &a[6..] {
        let dir = local(heading, *el);
        let m = air.sky_radiance(height, dir, s);
        let lin = [0, 1, 2].map(|c| m[c] * to_linear[c] + floor[c]);
        let shown = displayed(lin, white, look.highlight_knee);
        println!(
            "view {heading}° at {el}°: model {m:.4?} linear Y {:.4} shown linear Y {:.4} sRGB {:.0},{:.0},{:.0}",
            luminance(lin),
            luminance(shown),
            srgb(shown[0]),
            srgb(shown[1]),
            srgb(shown[2])
        );
    }
}
