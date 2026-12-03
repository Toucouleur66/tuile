// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The coast: the procedural sea as a budgeted resource, over the sea's
//! edge of the world (`world::COAST_X`). The host draws the sea
//! (`Sim::coastal`): the need carries each tile's water, the budget orders
//! the seas of the drapes over it, the network answers an order at once
//! (it reads nothing) and the GPU acknowledges its estimate. Every step
//! checks the sea's invariants (`Sim::check_seas`); these scenarios add
//! what a run of them must show.

use tuile_budget::{Class, Decisions, Micros, Pressure, ResourceId, Source, Thermal};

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
    // Derived again: an order kept decoded through the strain is
    // delivered without being ordered again.
    let delivered = |d: &Decisions| {
        d.deliver
            .iter()
            .filter(|(r, _)| matches!(r, ResourceId::Sea { .. }))
            .count()
    };
    assert!(
        back.iter()
            .map(|d| seas_started(d) + delivered(d))
            .sum::<usize>()
            > 0,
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

/// Backward over the coast, fast: from 20 km out at sea, 800 m up and
/// looking west, the camera flies east and up — 30 km and 8 km in two
/// seconds — over the shore and inland, and starts again, 22 passes.
fn backward(t: f64) -> Camera {
    let p = t % 2.0;
    Camera {
        x: COAST_X - 20_000.0 + 15_000.0 * p,
        h: 800.0 + 4_000.0 * p,
        ..shore()
    }
}

/// **coastal-backward-passes**: fast backward moves over the coast, the
/// device at rest (no memory signal, cool). The seas churn neither way:
/// an order waiting decoded for its room is never swept before it is
/// derived and ordered again (the order holds no decoded bytes), and a sea
/// whose room was taken waits before it is delivered again
/// (`BudgetConfig::sea_yield`), rather than filling the room the next step to be
/// taken again. Each sea is ordered about once and derived at most once a
/// pass, about once on the whole; nothing is shed. And no sea waits for
/// that: from its order to its first copy drawable, the seas are ready no
/// later than on main (b934bf37, measured on this scenario): the median
/// over every order, one never ready counted as never, and how many are
/// ready within four seconds.
#[test]
fn coastal_backward_passes() {
    use std::collections::BTreeMap;
    use tuile_budget::score::{Reason, Side};
    use tuile_budget::ResourceState;
    const SECS: u64 = 44;
    const PASSES: u32 = 22;
    // Main's order-to-ready median over every order (`None`: never) and
    // its seas ready within 4 s, per profile.
    for (profile, main_median, main_within) in [
        (Profile::desktop(), Some(4_050_000), 186),
        (Profile::handheld(), Some(466_000), 75),
        (Profile::handheld_low(), None, 38),
    ] {
        let name = profile.name;
        let mut sim = coastal(profile);
        let mut ordered: BTreeMap<ResourceId, u32> = BTreeMap::new();
        let mut derived: BTreeMap<ResourceId, u32> = BTreeMap::new();
        // The seas ordered and not yet drawable, since their first order;
        // the times from order to drawable of the others.
        let mut waiting: BTreeMap<ResourceId, Micros> = BTreeMap::new();
        let mut ready: Vec<u64> = Vec::new();
        let (mut swept, mut shed) = (0u32, 0u32);
        while sim.now < Micros::from_secs(SECS) {
            let (t, at) = (sim.now.0 as f64 / 1e6, sim.now);
            let d = sim.step(backward(t)).1;
            seas_started(&d);
            let seas = |r: &&ResourceId| matches!(r, ResourceId::Sea { .. });
            for r in d.start.iter().map(|s| &s.resource).filter(seas) {
                if !ordered.contains_key(r) {
                    waiting.insert(*r, at);
                }
                *ordered.entry(*r).or_default() += 1;
            }
            for r in d.deliver.iter().map(|(r, _)| r).filter(seas) {
                *derived.entry(*r).or_default() += 1;
            }
            swept += d
                .scores
                .iter()
                .filter(|e| e.class == Class::Sea)
                .filter(|e| e.side == Side::Decoded && e.reason == Reason::Sweep)
                .count() as u32;
            shed += u32::from(sim.budget.sheds_optional());
            let budget = &sim.budget;
            let now = sim.now;
            waiting.retain(|r, t0| {
                let drawable = budget
                    .resource(*r)
                    .is_some_and(|v| v.state == ResourceState::Drawable);
                if drawable {
                    ready.push(now.0 - t0.0);
                }
                !drawable
            });
        }
        let seas = ordered.len() as u32;
        let most = |m: &BTreeMap<ResourceId, u32>| m.values().max().copied().unwrap_or(0);
        let total = |m: &BTreeMap<ResourceId, u32>| m.values().sum::<u32>();
        ready.sort_unstable();
        let at = |v: &[u64], q: usize| v.get(v.len().saturating_sub(1) * q / 100).copied();
        let mut every: Vec<u64> = ready.clone();
        every.extend(waiting.keys().map(|_| u64::MAX));
        every.sort_unstable();
        let median = at(&every, 50).filter(|&m| m != u64::MAX);
        let within = ready.iter().filter(|&&l| l <= 4_000_000).count();
        let summary = format!(
            "{name}: {seas} seas, {} orders (most {}), {} derivations (most {}), \
             {swept} orders swept, {shed} steps shed; ready {} (median {:?} µs, \
             p90 {:?} µs, {within} within 4 s), median over every order {median:?} µs, \
             never ready {}",
            total(&ordered),
            most(&ordered),
            total(&derived),
            most(&derived),
            ready.len(),
            at(&ready, 50),
            at(&ready, 90),
            waiting.len(),
        );
        assert!(seas > 50, "{summary}: seas along the coast");
        assert_eq!(swept, 0, "{summary}: an order swept from the decoded tier");
        assert!(
            most(&ordered) <= 2,
            "{summary}: a sea ordered again and again"
        );
        assert!(
            most(&derived) <= PASSES / 2 && 2 * total(&derived) <= 3 * seas,
            "{summary}: seas derived over and over"
        );
        assert_eq!(shed, 0, "{summary}: shed with no strain");
        let later = match (median, main_median) {
            (Some(m), Some(main)) => m > main,
            (None, Some(_)) => true,
            (_, None) => false,
        };
        assert!(
            !later && within >= main_within,
            "{summary}: the seas wait longer than on main"
        );
    }
}

/// **coastal-backward-far**: backward passes farther and higher, 60 km
/// and 16 km in three seconds on the phone, 90 km and 24 km in two on the
/// small one: the drapes the camera leaves are evicted the step their seas
/// are delivered. A sea withdrawn with its drape the step it is delivered
/// is neither delivered nor planned — the executor checks every step that
/// it uploads nothing the budget does not count (I16) and nothing it was
/// not handed.
#[test]
fn coastal_backward_far() {
    for (profile, km, secs) in [
        (Profile::handheld(), 60.0, 3.0),
        (Profile::handheld_low(), 90.0, 2.0),
    ] {
        let mut sim = coastal(profile);
        let far = move |t: f64| {
            let p = (t % secs) / secs;
            Camera {
                x: COAST_X - 20_000.0 + km * 1_000.0 * p,
                h: 800.0 + km * 800.0 / 3.0 * p,
                ..shore()
            }
        };
        let ds = run(&mut sim, 30.0, &far);
        assert!(ds.iter().map(seas_started).sum::<usize>() > 0);
    }
}
