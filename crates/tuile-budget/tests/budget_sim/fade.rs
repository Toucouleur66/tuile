// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The imagery crossfade on a zoom (`docs/explorations/imagery-crossfade.md`):
//! the zoom out to 200 km and back, counted step by step from the budget's
//! own statistics — the drapes replaced on a drawn mesh, the meshes whose
//! ground a parent or children took, and what faded of each.

use tuile_budget::{BudgetStats, Class};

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
/// and the zoom does start fades in both directions.
#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "release only: cargo test --release -p tuile-budget --test budget_sim"
)]
fn a_zoom_fades_the_imagery_both_ways() {
    for (profile, seed) in [(Profile::desktop(), 4), (Profile::handheld(), 4)] {
        let name = profile.name;
        let lag = profile.dt.0 * profile.lag as u64;
        let phases = tally(profile, seed);
        eprintln!("profile {name}: consumer lag {lag} us");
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
