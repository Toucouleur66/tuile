// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The parameter search over a specification on the scenario catalogue
//! (`docs/explorations/budget-eviction-prefetch-spec.md` §9.3).
//!
//! ```text
//! cargo run --release -p tuile-budget-sim --bin tuile-budget-tune -- \
//!     --spec interactive --out videos/budget-tune [--quick] [--lag 30] \
//!     [--scenario aggressive-sequence]... [--devices desktop,phone,small-phone] \
//!     [--networks fast,slow,flaky] [--memory-mib 160,512,2048] [--seeds 6] \
//!     [--rest 20] [--grid margin=100,250,500]... [--cross] [--jobs 4]
//! ```
//!
//! Runs the default specification across the scenarios × devices × networks
//! × memories × seeds, then searches its parameters: each `--grid` names a
//! key of the specification's query ([`Specification::to_query`]) and the
//! values to try (without any, the margin, the horizon and the reachable
//! floor's gap). The search is by coordinate — one grid at a time, the best
//! value kept before the next — or, with `--cross`, every combination of the
//! grids from the default.
//!
//! A candidate is scored by the mean of `J` over the runs, each normalised
//! by the default's `J` on the same run; a hole or a broken invariant on any
//! run, any seed, any device makes it `∞`. One candidate is one
//! specification for every device and memory: nothing here tunes a device.
//! Beside the score, the report gives what `J` does not carry: refetches of
//! what was just evicted, what still starts, is released and is evicted once
//! the view has long stopped, cancels at rest, and the steps a needed load
//! waited while a preload flew.
//!
//! Writes `<out>/runs.parquet` (every run, a row per phase; rewritten after
//! each candidate) and `<out>/report.md`. Deterministic: the seeds are
//! `101, 102, …`, and a run depends on nothing but its inputs — the runs of
//! a candidate are played on `--jobs` threads and gathered in their order.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use tuile_budget::{SpecKind, Specification};
use tuile_budget_sim::catalogue::{named, scenarios, REST_SECONDS};
use tuile_budget_sim::{run_with, table, Device, Network, Options, Outcome, Scenario};

const SEED: u64 = 101;

struct Asked {
    spec: SpecKind,
    out: PathBuf,
    quick: bool,
    only: Vec<String>,
    lag: usize,
    seeds: u64,
    devices: Option<Vec<Device>>,
    networks: Option<Vec<Network>>,
    memories: Vec<u64>,
    rest: f64,
    grids: Vec<(String, Vec<u64>)>,
    cross: bool,
    jobs: usize,
}

/// A comma-separated list, each item read by `read`.
fn list<T>(v: &str, read: impl Fn(&str) -> Option<T>, what: &str) -> Result<Vec<T>, String> {
    v.split(',')
        .map(|x| read(x).ok_or(format!("unknown {what} {x}")))
        .collect()
}

fn read() -> Result<Asked, String> {
    let mut a = Asked {
        spec: SpecKind::Interactive,
        out: PathBuf::from("videos/budget-tune"),
        quick: false,
        only: Vec::new(),
        lag: 0,
        seeds: 1,
        devices: None,
        networks: None,
        memories: Vec::new(),
        rest: REST_SECONDS,
        grids: Vec::new(),
        cross: false,
        jobs: 4,
    };
    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        let mut value = |name: &str| it.next().ok_or(format!("{name} needs a value"));
        match flag.as_str() {
            "--quick" => a.quick = true,
            "--cross" => a.cross = true,
            "--spec" => {
                let v = value("--spec")?;
                a.spec = SpecKind::from_label(&v).ok_or(format!("unknown spec {v}"))?;
            }
            "--out" => a.out = PathBuf::from(value("--out")?),
            "--scenario" => a.only.push(value("--scenario")?),
            "--lag" => {
                a.lag = value("--lag")?
                    .parse()
                    .map_err(|_| "--lag is a number of steps")?
            }
            "--seeds" => {
                a.seeds = value("--seeds")?
                    .parse()
                    .ok()
                    .filter(|n| *n > 0)
                    .ok_or("--seeds is a number of seeds, 1 at least")?
            }
            "--jobs" => {
                a.jobs = value("--jobs")?
                    .parse()
                    .ok()
                    .filter(|n| *n > 0)
                    .ok_or("--jobs is a number of threads, 1 at least")?
            }
            "--rest" => {
                a.rest = value("--rest")?
                    .parse()
                    .ok()
                    .filter(|s: &f64| s.is_finite() && *s >= 0.0)
                    .ok_or("--rest is a number of seconds")?
            }
            "--devices" => {
                a.devices = Some(list(&value("--devices")?, Device::from_label, "device")?)
            }
            "--networks" => {
                a.networks = Some(list(&value("--networks")?, Network::from_label, "network")?)
            }
            "--memory-mib" => {
                a.memories = list(&value("--memory-mib")?, |x| x.parse().ok(), "memory")?
            }
            "--grid" => {
                let v = value("--grid")?;
                let (key, values) = v.split_once('=').ok_or("--grid is key=v1,v2,…")?;
                a.grids.push((
                    key.to_owned(),
                    list(values, |x| x.parse().ok(), "grid value")?,
                ));
            }
            _ => return Err(format!("unknown flag {flag}")),
        }
    }
    Ok(a)
}

/// One run to play.
#[derive(Clone, Copy)]
struct Play {
    scenario: Scenario,
    device: Device,
    network: Network,
    memory: Option<u64>,
    seed: u64,
}

/// The runs of `spec` over `plays`, in their order, on `jobs` threads.
fn sweep(spec: &Specification, plays: &[Play], options: &Options, jobs: usize) -> Vec<Outcome> {
    let next = AtomicUsize::new(0);
    let done: Mutex<Vec<Option<Outcome>>> = Mutex::new(vec![None; plays.len()]);
    std::thread::scope(|s| {
        for _ in 0..jobs.min(plays.len()).max(1) {
            s.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(p) = plays.get(i) else {
                    break;
                };
                let options = Options {
                    memory_mib: p.memory,
                    ..options.clone()
                };
                let o = run_with(&p.scenario, p.device, p.network, spec, p.seed, &options);
                done.lock().expect("no thread panicked holding it")[i] = Some(o);
            });
        }
    });
    done.into_inner()
        .expect("no thread panicked holding it")
        .into_iter()
        .map(|o| o.expect("every run played"))
        .collect()
}

/// `J / J_default` of each run, ∞ with a hole or a break.
fn ratios(runs: &[&Outcome], base: &[&Outcome]) -> Vec<f64> {
    runs.iter()
        .zip(base)
        .map(|(r, b)| {
            if !r.j.is_finite() {
                f64::INFINITY
            } else if b.j > 0.0 && b.j.is_finite() {
                r.j / b.j
            } else {
                1.0
            }
        })
        .collect()
}

/// The mean over runs of `J / J_default`, ∞ with a hole or a break.
fn normalised(runs: &[&Outcome], base: &[&Outcome]) -> f64 {
    let r = ratios(runs, base);
    r.iter().sum::<f64>() / r.len().max(1) as f64
}

/// `base`'s query with `key` set to `value`.
fn with(base: &Specification, key: &str, value: u64) -> Result<Specification, String> {
    Specification::from_query(&format!("{}&{key}={value}", base.to_query()))
        .map_err(|e| format!("{key}={value}: {e:?}"))
}

const HEADER: &str = "| mean J / J_default | worst | holes (tile·steps) | broken | refetched < 10 s | underdraped (tile·steps) | under need at the end: meshes / drapes / layers short | scale max / at the end | rest tail: starts | releases | evictions | work max | cancels at rest: out of need / unanswered / preempted | preloads started while a needed load of their class waited | steps over target | decide p99 (µs) |";
const RULE: &str = "|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|";

/// The cells of a table's line after its name: what `runs` scored against
/// `base`, summed over them.
fn cells(runs: &[&Outcome], base: &[&Outcome]) -> String {
    let r = ratios(runs, base);
    let mean = normalised(runs, base);
    let worst = r.iter().copied().fold(0.0_f64, f64::max);
    let sum = |f: &dyn Fn(&Outcome) -> u64| runs.iter().map(|o| f(o)).sum::<u64>();
    let most = |f: &dyn Fn(&Outcome) -> u64| runs.iter().map(|o| f(o)).max().unwrap_or(0);
    let p99 = runs
        .iter()
        .map(|o| o.measures.decide_us.0[1])
        .fold(0.0_f64, f64::max);
    format!(
        "| {mean:.4} | {worst:.3} | {} | {} | {} | {} | {} / {} / {} | {} / {} | {} | {} | {} | {} | {} / {} / {} | {} | {} | {p99:.0} |",
        sum(&|o| o.hole_tile_steps),
        runs.iter().filter(|o| o.broke.is_some()).count(),
        sum(&|o| o.thrash),
        sum(&|o| o.measures.underdraped_tile_steps),
        sum(&|o| u64::from(o.measures.under_at_end[0])),
        sum(&|o| u64::from(o.measures.under_at_end[1])),
        sum(&|o| u64::from(o.measures.under_at_end[2])),
        most(&|o| u64::from(o.measures.scale_max_milli)),
        most(&|o| u64::from(o.measures.scale_end_milli)),
        sum(&|o| o.measures.rest_tail_starts),
        sum(&|o| o.measures.rest_tail_releases),
        sum(&|o| o.measures.rest_tail_evictions),
        most(&|o| o.measures.rest_tail_work_max),
        sum(&|o| o.measures.cancels_at_rest[0]),
        sum(&|o| o.measures.cancels_at_rest[1]),
        sum(&|o| o.measures.cancels_at_rest[2]),
        sum(&|o| o.measures.preload_starts_over_needed),
        sum(&|o| o.measures.over_target_steps),
    )
}

fn main() {
    let asked = read().unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(2);
    });
    std::fs::create_dir_all(&asked.out).expect("the output directory");
    let set: Vec<Scenario> = if asked.only.is_empty() {
        let all = scenarios();
        if asked.quick {
            all.into_iter().take(4).collect()
        } else {
            all
        }
    } else {
        asked
            .only
            .iter()
            .map(|n| {
                named(n).unwrap_or_else(|| {
                    eprintln!("no scenario {n}");
                    std::process::exit(2);
                })
            })
            .collect()
    };
    let mut axes: Vec<(Device, Network)> = Vec::new();
    if asked.quick && asked.devices.is_none() && asked.networks.is_none() {
        axes.push((Device::Desktop, Network::Fast));
        axes.push((Device::Phone, Network::Slow));
    } else {
        let devices = asked.devices.clone().unwrap_or(Device::ALL.to_vec());
        let networks = asked.networks.clone().unwrap_or(Network::ALL.to_vec());
        for d in &devices {
            for n in &networks {
                axes.push((*d, *n));
            }
        }
    }
    let memories: Vec<Option<u64>> = if asked.memories.is_empty() {
        vec![None]
    } else {
        asked.memories.iter().map(|m| Some(*m)).collect()
    };
    let mut plays = Vec::new();
    for scenario in &set {
        for (device, network) in &axes {
            for memory in &memories {
                for k in 0..asked.seeds {
                    plays.push(Play {
                        scenario: *scenario,
                        device: *device,
                        network: *network,
                        memory: *memory,
                        seed: SEED + k,
                    });
                }
            }
        }
    }
    let options = Options {
        lag: asked.lag,
        rest_seconds: asked.rest,
        ..Options::default()
    };
    let default = Specification::of_kind(asked.spec);
    let started = std::time::Instant::now();
    let base = sweep(&default, &plays, &options, asked.jobs);
    eprintln!(
        "default: {} runs in {:.0} s",
        base.len(),
        started.elapsed().as_secs_f64()
    );
    let base_refs: Vec<&Outcome> = base.iter().collect();
    let runs_path = asked.out.join("runs.parquet");
    let mut all = base.clone();
    table::write(&runs_path, &all).expect("the runs table");
    let mut lines = vec![format!("| default {}", cells(&base_refs, &base_refs))];
    let grids: Vec<(String, Vec<u64>)> = if asked.grids.is_empty() {
        vec![
            ("margin".to_owned(), vec![100, 250, 500, 1_000]),
            ("horizon_ms".to_owned(), vec![500, 1_000, 2_000]),
            ("reach_gap".to_owned(), vec![0, 1, 2, 3]),
        ]
    } else {
        asked.grids.clone()
    };
    let valid = |r: Result<Specification, String>| -> Specification {
        r.unwrap_or_else(|e| {
            eprintln!("{e}");
            std::process::exit(2);
        })
    };
    // A candidate played and scored, its line and its runs kept.
    let mut play = |name: &str, cand: &Specification| -> f64 {
        let started = std::time::Instant::now();
        let runs = sweep(cand, &plays, &options, asked.jobs);
        let refs: Vec<&Outcome> = runs.iter().collect();
        let score = normalised(&refs, &base_refs);
        eprintln!(
            "{name}: {score:.4} in {:.0} s",
            started.elapsed().as_secs_f64()
        );
        lines.push(format!("| {name} {}", cells(&refs, &base_refs)));
        all.extend(runs.iter().cloned());
        table::write(&runs_path, &all).expect("the runs table");
        score
    };
    let mut best = (default.clone(), 1.0_f64);
    if asked.cross {
        // Every combination of the grids, from the default.
        let mut combos: Vec<(String, Specification)> = vec![(String::new(), default.clone())];
        for (key, values) in &grids {
            let mut next = Vec::new();
            for (name, spec) in &combos {
                for v in values {
                    let sep = if name.is_empty() { "" } else { " " };
                    next.push((format!("{name}{sep}{key}={v}"), valid(with(spec, key, *v))));
                }
            }
            combos = next;
        }
        for (name, cand) in combos {
            if cand == default {
                continue;
            }
            let score = play(&name, &cand);
            if score < best.1 {
                best = (cand, score);
            }
        }
    } else {
        // By coordinate: each grid from the best so far.
        for (key, values) in &grids {
            for v in values {
                let cand = valid(with(&best.0, key, *v));
                if cand == best.0 {
                    continue;
                }
                let score = play(&format!("{key}={v}"), &cand);
                if score < best.1 {
                    best = (cand, score);
                }
            }
        }
    }
    let mut report = format!(
        "# Parameter search, {} specification\n\nCatalogue version {}, {} scenarios × {} device·networks × {} memories × {} seeds ({SEED}…), \
         selection lag {} steps, {} s of rest. One specification per candidate, for every device.\n\n\
         ## Candidates\n\n| candidate {HEADER}\n|---{RULE}\n",
        asked.spec.label(),
        tuile_budget_sim::CATALOGUE_VERSION,
        set.len(),
        axes.len(),
        memories.len(),
        asked.seeds,
        asked.lag,
        asked.rest,
    );
    for l in &lines {
        report.push_str(l);
        report.push('\n');
    }
    report.push_str(&format!(
        "\nBest: `{}` at {:.4} of the default.\n\n## Default, per device, network and memory\n\n\
         | device | network | memory (MiB) {HEADER}\n|---|---|---{RULE}\n",
        best.0.to_query(),
        best.1
    ));
    for (device, network) in &axes {
        for memory in &memories {
            let of: Vec<&Outcome> = base
                .iter()
                .filter(|o| {
                    o.device == device.label()
                        && o.network == network.label()
                        && o.memory_mib == memory.unwrap_or(0)
                })
                .collect();
            report.push_str(&format!(
                "| {} | {} | {} {}\n",
                device.label(),
                network.label(),
                memory.map_or("own".to_owned(), |m| m.to_string()),
                cells(&of, &of),
            ));
        }
    }
    report.push_str(&format!(
        "\n## Default, per scenario and device (networks, memories and seeds summed)\n\n\
         | scenario | device {HEADER}\n|---|---{RULE}\n",
    ));
    let mut devices: Vec<Device> = Vec::new();
    for (device, _) in &axes {
        if !devices.contains(device) {
            devices.push(*device);
        }
    }
    for scenario in &set {
        for device in &devices {
            let of: Vec<&Outcome> = base
                .iter()
                .filter(|o| o.scenario == scenario.name && o.device == device.label())
                .collect();
            report.push_str(&format!(
                "| {} | {} {}\n",
                scenario.name,
                device.label(),
                cells(&of, &of),
            ));
        }
    }
    report.push_str(&format!(
        "\n## Default, per scenario and phase (seed {SEED})\n\n\
         | scenario | device | network | memory (MiB) | phase | holes | deficit (lvl·s) | bytes max | starts | wasted | settle (s) |\n|---|---|---|---|---|---|---|---|---|---|---|\n",
    ));
    for o in base.iter().filter(|o| o.seed == SEED) {
        for p in &o.phases {
            report.push_str(&format!(
                "| {} | {} | {} | {} | {} | {} | {:.1} | {} | {} | {} | {} |\n",
                o.scenario,
                o.device,
                o.network,
                if o.memory_mib == 0 {
                    "own".to_owned()
                } else {
                    o.memory_mib.to_string()
                },
                p.phase,
                p.hole_tile_steps,
                p.deficit_level_seconds,
                p.bytes_max,
                p.starts,
                p.wasted_starts,
                o.settle_seconds
                    .map_or("—".to_owned(), |s| format!("{s:.2}")),
            ));
        }
    }
    std::fs::write(asked.out.join("report.md"), report).expect("the report");
    println!("{}", asked.out.join("report.md").display());
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `--grid in_flight_drape=16,32,64,128` is a grid like any other: each
    /// value is a specification of its own, the drapes' network loads in
    /// flight set and every other class left on the profile's; a value the
    /// specification refuses stops the search.
    #[test]
    fn the_loads_in_flight_are_a_grid_key() {
        let base = Specification::interactive();
        for n in [16u32, 32, 64, 128] {
            let s =
                with(&base, "in_flight_drape", u64::from(n)).expect("a key of the specification");
            assert_eq!(s.params.max_in_flight[tuile_budget::Class::Drape], Some(n));
            assert_eq!(
                s.params.max_in_flight[tuile_budget::Class::TerrainMesh],
                None
            );
        }
        assert!(with(&base, "in_flight_drape", 0).is_err());
    }
}
