// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The imagery crossfade on a zoom (`docs/explorations/imagery-crossfade.md`):
//! the zoom out to 200 km and back, counted step by step from the budget's
//! own statistics — the drapes replaced on a drawn mesh, the meshes whose
//! ground a parent or children took, and what faded of each — under each
//! driver of the crossfade (`BudgetConfig::imagery_fade_driver`), and what
//! is left of it once the camera is at rest: nothing by the clock, the
//! blends the scene holds by the camera.

use tuile_budget::{BudgetStats, Class, FadeDriver, FadeStart, Micros};

use super::scenarios::zoom;
use super::server::{Profile, Sim};

/// One phase of the run, summed.
#[derive(Clone, Copy, Debug, Default)]
struct Tally {
    steps: u32,
    changed: u32,
    switched: u32,
    started: u32,
    landed: u32,
    refused: u32,
    yielded: u32,
    swapped: u32,
    inherited: u32,
    fading_most: u32,
    over_target: u32,
    bytes_most: u64,
    fading_last: u32,
    bytes_last: u64,
}

impl Tally {
    fn add(&mut self, s: &BudgetStats) {
        self.steps += 1;
        self.changed += s.drapes_changed;
        self.switched += s.layers_switched;
        self.started += s.fades_started;
        self.landed += s.fades_landed;
        self.refused += s.fades_refused;
        self.yielded += s.fades_yielded;
        self.swapped += s.meshes_swapped;
        self.inherited += s.fades_inherited;
        self.fading_most = self.fading_most.max(s.fading);
        self.bytes_most = self.bytes_most.max(s.fading_bytes.0);
        self.fading_last = s.fading;
        self.bytes_last = s.fading_bytes.0;
        if s.gpu[Class::Drape] > s.target[Class::Drape] {
            self.over_target += 1;
        }
    }
}

/// The zoom's phases (`scenarios::zoom`): the approach, the climb to 200 km,
/// the hold, the descent, the rest.
const PHASES: [(&str, f64, f64); 5] = [
    ("approach", 0.0, 5.0),
    ("zoom out", 5.0, 10.0),
    ("hold", 10.0, 12.0),
    ("zoom in", 12.0, 17.0),
    ("rest", 17.0, 20.0),
];

fn tally(profile: Profile, seed: u64) -> Vec<(&'static str, Tally)> {
    let mut sim = Sim::new(profile, seed);
    sim.run(20.0, &zoom);
    PHASES
        .iter()
        .map(|&(name, from, to)| {
            let mut t = Tally::default();
            for l in &sim.log {
                let at = l.now.0 as f64 / 1e6;
                if at >= from && at < to {
                    t.add(&l.stats);
                }
            }
            (name, t)
        })
        .collect()
}

/// The zoom's tally, printed for the record, and held to the law: every
/// mesh whose ground went to its parent or its children while the budget
/// was not pressed hands its picture over to fade out (`fades_inherited`),
/// and the zoom does start fades in both directions. Under either driver,
/// where a fade is asked of every change (`FadeStart::EVERY_CHANGE`): by
/// default a moving camera starts none (`fade_start`).
#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "release only: cargo test --release -p tuile-budget --test budget_sim"
)]
fn a_zoom_fades_the_imagery_both_ways() {
    for (profile, seed, driver) in [
        (Profile::desktop(), 4, FadeDriver::Time),
        (Profile::handheld(), 4, FadeDriver::Time),
        (Profile::desktop(), 4, FadeDriver::Scene),
        (Profile::handheld(), 4, FadeDriver::Scene),
    ] {
        let name = profile.name;
        let lag = profile.dt.0 * profile.lag as u64;
        // A fade asked of every change: the zoom is the camera's own.
        let profile = profile.fading_from(FadeStart::EVERY_CHANGE);
        let phases = tally(profile.fading_by(driver), seed);
        eprintln!("profile {name}, fades driven by {driver:?}: consumer lag {lag} us");
        eprintln!(
            "{:<9} {:>5} {:>7} {:>8} {:>7} {:>7} {:>7} {:>7} {:>7} {:>9} {:>7} {:>6} {:>10} {:>6} {:>10}",
            "phase",
            "steps",
            "changed",
            "switched",
            "started",
            "landed",
            "refused",
            "yielded",
            "swapped",
            "inherited",
            "fading",
            "over",
            "bytes_most",
            "f_last",
            "bytes_last"
        );
        for (phase, t) in &phases {
            eprintln!(
                "{:<9} {:>5} {:>7} {:>8} {:>7} {:>7} {:>7} {:>7} {:>7} {:>9} {:>7} {:>6} {:>10} {:>6} {:>10}",
                phase,
                t.steps,
                t.changed,
                t.switched,
                t.started,
                t.landed,
                t.refused,
                t.yielded,
                t.swapped,
                t.inherited,
                t.fading_most,
                t.over_target,
                t.bytes_most,
                t.fading_last,
                t.bytes_last
            );
        }
        for (phase, t) in &phases {
            if *phase == "zoom out" || *phase == "zoom in" {
                assert!(t.swapped > 0, "{name} {phase}: no mesh swapped on a zoom");
                assert!(
                    t.inherited > 0,
                    "{name} {phase}: {} meshes swapped, none handed its picture over",
                    t.swapped
                );
            }
        }
    }
}

/// The zoom, then the camera still at where it ended until the budget has
/// nothing left to do, then three seconds more: the steps of that rest.
fn rest_after_the_zoom(profile: Profile, seed: u64) -> Vec<BudgetStats> {
    let mut sim = Sim::new(profile, seed);
    sim.run(17.0, &zoom);
    let rest = sim.run_to_rest(zoom(17.0), 30.0);
    sim.run(3.0, &|_| zoom(17.0));
    let stats: Vec<BudgetStats> = sim
        .log
        .iter()
        .filter(|l| l.now >= rest)
        .map(|l| l.stats.clone())
        .collect();
    assert!(stats.len() > 180, "three seconds of rest and more");
    stats
}

/// By the clock, the default: a camera at rest after a zoom holds no fade.
/// Every stack ended with its ramp, no drape is kept apart for one, and
/// every tile wears the imagery level its footprint asks, whole — none
/// left half way to it for as long as the camera stays. Red when a fade
/// outlives its ramp: the picture uneven and soft at rest, as measured on
/// a phone with the camera's driver.
#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "release only: cargo test --release -p tuile-budget --test budget_sim"
)]
fn by_the_clock_a_camera_at_rest_after_a_zoom_holds_no_fade() {
    for profile in [Profile::desktop(), Profile::handheld()] {
        let name = profile.name;
        assert_eq!(
            profile.budget.imagery_fade_driver,
            FadeDriver::Time,
            "{name}: the clock is what a host gets without asking"
        );
        assert!(
            profile.budget.imagery_fade > Micros::ZERO,
            "{name}: a fade with a ramp is what runs"
        );
        for (i, s) in rest_after_the_zoom(profile, 4).iter().enumerate() {
            assert_eq!(
                (s.fading, s.fading_bytes.0, s.fades_ramping),
                (0, 0, 0),
                "{name}: a fade held at rest, step {i}"
            );
            assert_eq!(
                (
                    s.deficit.imagery_under_tiles,
                    s.deficit.imagery_over_tiles,
                    s.underdraped
                ),
                (0, 0, 0),
                "{name}: a tile not at the level chosen for it at rest, step {i}"
            );
        }
    }
}

/// By the camera: the same rest holds the blends of the bands the camera
/// stopped in (law S2), for as long as it stays, and none of them is a
/// ramp still running.
#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "release only: cargo test --release -p tuile-budget --test budget_sim"
)]
fn by_the_camera_a_camera_at_rest_after_a_zoom_holds_its_blends() {
    for profile in [Profile::desktop(), Profile::handheld()] {
        let name = profile.name;
        let rest = rest_after_the_zoom(profile.fading_by(FadeDriver::Scene), 4);
        let first = rest.first().map(|s| s.fading);
        for (i, s) in rest.iter().enumerate() {
            assert!(
                s.fading > 0 && s.fading_bytes.0 > 0,
                "{name}: no blend held at rest, step {i}"
            );
            assert_eq!(s.fades_ramping, 0, "{name}: a ramp at rest, step {i}");
            assert_eq!(Some(s.fading), first, "{name}: the blends moved at rest");
        }
    }
}
