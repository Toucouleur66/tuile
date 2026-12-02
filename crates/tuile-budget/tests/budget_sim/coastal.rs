// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The coast: the procedural sea as a budgeted resource, over the sea's
//! edge of the world (`world::COAST_X`). The host draws the sea
//! (`Sim::coastal`): the need carries each tile's water, the budget orders
//! the seas of the drapes over it, the network answers an order at once
//! (it reads nothing) and the GPU acknowledges its estimate. Every step
//! checks the sea's invariants (`Sim::check_seas`); these scenarios add
//! what a run of them must show.

use tuile_budget::{Class, Decisions, Pressure, ResourceId, Source, Thermal};

use super::server::{Profile, Sim};
use super::world::{Camera, COAST_X};

/// A kilometre and a half inland, 2 km up, looking west out to sea and
/// 30° down: the shore under the eye, open water beyond.
fn shore() -> Camera {
    Camera {
        x: COAST_X + 1_500.0,
        y: 0.5 * super::world::SIDE,
        h: 2_000.0,
        heading: std::f64::consts::PI,
        pitch: 30f64.to_radians(),
    }
}

/// Along the coast, north, 100 m/s.
fn along(t: f64) -> Camera {
    Camera {
        y: shore().y + 100.0 * t,
        ..shore()
    }
}

fn coastal(profile: Profile) -> Sim {
    let mut sim = Sim::new(profile, 11);
    sim.coastal = true;
    sim
}

/// The seas a step started.
fn seas_started(d: &Decisions) -> usize {
    d.start
        .iter()
        .filter(|s| matches!(s.resource, ResourceId::Sea { .. }))
        .inspect(|s| {
            assert_eq!(s.source, Source::Derived, "a sea is derived");
            assert_eq!(s.class, Class::Sea);
        })
        .count()
}

/// The seas the step's draw set wears.
fn seas_worn(d: &Decisions) -> usize {
    d.draw
        .items
        .iter()
        .flat_map(|i| i.drapes.iter())
        .filter(|c| c.sea)
        .count()
}

/// Steps `secs` seconds of `script`, returning each step's decisions.
fn run(sim: &mut Sim, secs: f64, script: &dyn Fn(f64) -> Camera) -> Vec<Decisions> {
    let end = sim.now.0 as f64 / 1e6 + secs;
    let mut out = Vec::new();
    while (sim.now.0 as f64 / 1e6) < end {
        let t = sim.now.0 as f64 / 1e6;
        out.push(sim.step(script(t)).1);
    }
    out
}

/// **coastal-flight**: flying along the shore, the seas of the drapes over
/// the water are derived, worn and let go of as the view moves, every
/// step within the sea's invariants; the ground converges as it does
/// inland, seas or not.
#[test]
fn coastal_flight() {
    let mut sim = coastal(Profile::desktop());
    let ds = run(&mut sim, 12.0, &along);
    let started: usize = ds.iter().map(seas_started).sum();
    assert!(started > 0, "seas derived along the coast");
    let end = sim.now;
    let still = run(&mut sim, 6.0, &|_| along(12.0));
    assert!(seas_worn(still.last().unwrap()) > 0, "seas worn once still");
    assert!(sim.budget.ledger().gpu[Class::Sea].0 > 0);
    assert!(
        sim.converged_after(end).is_some(),
        "the view converges with its seas"
    );
}

/// **coastal-pressure-ramp**: a memory warning, then a critical one, shed
/// every sea — none started, none worn from the first step under them —
/// and the sweep lets them go before any drape; back to normal, the seas
/// come back.
#[test]
fn coastal_pressure_ramp() {
    let mut sim = coastal(Profile::handheld());
    run(&mut sim, 10.0, &|_| shore());
    assert!(sim.budget.ledger().gpu[Class::Sea].0 > 0, "seas held");
    for p in [Pressure::Warning, Pressure::Critical] {
        sim.pressure(p);
        for d in run(&mut sim, 3.0, &|_| shore()) {
            assert_eq!((seas_started(&d), seas_worn(&d)), (0, 0), "{p:?}");
        }
    }
    sim.pressure(Pressure::Normal);
    let back = run(&mut sim, 10.0, &|_| shore());
    assert!(
        back.iter().map(seas_started).sum::<usize>() > 0,
        "derived again"
    );
    assert!(seas_worn(back.last().unwrap()) > 0, "and worn");
}

/// **coastal-thermal**: a hot device sheds every sea, a cool one brings
/// them back; the level of detail the heat coarsens is never relaxed for
/// a sea (I-S4, every step).
#[test]
fn coastal_thermal() {
    let mut sim = coastal(Profile::desktop());
    run(&mut sim, 8.0, &|_| shore());
    assert!(seas_worn(&sim.step(shore()).1) > 0, "worn when cool");
    for t in [Thermal::Serious, Thermal::Critical] {
        sim.thermal(t);
        for d in run(&mut sim, 3.0, &|_| shore()) {
            assert_eq!((seas_started(&d), seas_worn(&d)), (0, 0), "{t:?}");
        }
    }
    sim.thermal(Thermal::Nominal);
    let back = run(&mut sim, 10.0, &|_| shore());
    assert!(seas_worn(back.last().unwrap()) > 0, "worn again");
}
