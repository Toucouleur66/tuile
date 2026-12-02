// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The air's grade (`SkyLook::air_ev`, `SkyLook::air_saturation`) reaches
//! the uniform the shaders read (`air_graded`), and leaves the air as it
//! is unless a host asks: a film's look and the default look carry one
//! for both. The veil over the ground takes the share of it the look
//! asks (`SkyLook::air_veil`), all of it by default.

#![cfg(feature = "wgpu")]

use tuile_atmosphere::gpu::AtmosphereUniform;
use tuile_atmosphere::hillaire::{metering, Moment};
use tuile_atmosphere::{AtmosphereFrame, AtmosphereParams, LutAtmosphere, SkyLook, Sun};
use tuile_core::geo::{enu_frame, geodetic_to_ecef, Geodetic};

/// 2026-06-21 12:00 UTC.
const NOON: f64 = 1_782_043_200.0;

fn uniform(look: &SkyLook) -> AtmosphereUniform {
    let ground = Geodetic {
        lon: 2.8_f64.to_radians(),
        lat: 42.5_f64.to_radians(),
        height: 0.0,
    };
    let eye = geodetic_to_ecef(Geodetic {
        height: 1_000.0,
        ..ground
    });
    let enu = enu_frame(ground);
    let (forward, up) = (enu.y_axis, enu.z_axis);
    let right = forward.cross(up).normalize();
    let half = (25f64).to_radians().tan();
    let metered = metering(
        eye,
        forward,
        right * half * 1.5,
        up * half,
        &AtmosphereFrame::at(ground),
        0.0,
    );
    let moment = Moment {
        to_sun_ecef: Sun::at_unix_seconds(NOON).direction_ecef,
        moon: None,
        compensation_ev: 0.0,
    };
    let model = LutAtmosphere::of(AtmosphereParams::default());
    let light = model.light(&model, ground, moment, &metered, look.calibration);
    AtmosphereUniform::new(
        &AtmosphereParams::default(),
        &light,
        eye,
        look.exposure_scale(&light),
        glam::DMat3::IDENTITY,
        look,
    )
    .seen_from(&light, eye)
}

#[test]
fn the_default_look_leaves_the_air_as_it_is() {
    let u = uniform(&SkyLook::default());
    assert_eq!(u.tuning[3], 1.0, "the air's gain");
    assert_eq!(u.discs[3], 1.0, "the air's saturation");
    assert_eq!(u.bodies[2], 1.0, "the veil grades as the sky");
}

#[test]
fn the_veil_takes_the_share_of_the_grade_the_look_asks() {
    for (asked, taken) in [(0.0, 0.0), (0.3, 0.3), (2.0, 1.0), (-1.0, 0.0)] {
        let look = SkyLook {
            air_ev: 2.0,
            air_veil: asked,
            ..SkyLook::default()
        };
        let u = uniform(&look);
        assert_eq!(u.bodies[2], taken, "{asked}");
        // The sky's grade stays whole.
        assert!((u.tuning[3] - 4.0).abs() < 1e-6);
    }
}

#[test]
fn the_air_is_raised_and_saturated_as_the_look_asks() {
    let look = SkyLook {
        air_ev: 1.5,
        air_saturation: 1.8,
        ..SkyLook::default()
    };
    let u = uniform(&look);
    assert!(
        (u.tuning[3] - 1.5f32.exp2()).abs() < 1e-6,
        "{}",
        u.tuning[3]
    );
    assert_eq!(u.discs[3], 1.8);
    // The ground's grade is not the air's: exposure and white are the
    // default look's.
    let d = uniform(&SkyLook::default());
    assert_eq!(u.grade, d.grade);
}

#[test]
fn a_negative_saturation_is_none() {
    let look = SkyLook {
        air_saturation: -1.0,
        ..SkyLook::default()
    };
    assert_eq!(uniform(&look).discs[3], 0.0);
}
