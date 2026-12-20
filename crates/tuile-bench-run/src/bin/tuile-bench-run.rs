// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! `tuile-bench-run run <scenario-dir> <corridor-dir> <store-dir> [options]`
//!
//! One run of a scenario over a corridor (`docs/23-flight-bench.md`, L9),
//! left in the store as
//! `runs/<scenario>/<digest>/<engine-version>/<run-id>/session.mcap`. Prints
//! the run's key and its validity.
//!
//! `tuile-bench-run check <session.mcap>` checks a stored session in place
//! (lot L8): `/anomalies`, the summary and the manifest completed.
//!
//! Required:
//! - `--engine-version v<version>-<12 hex>` and `--commit <40 hex>`: the
//!   engine that runs, as the job that launched it knows it.
//! - `--readback-bytes-max <bytes>`: the readback buffer's bound, from the
//!   machine (§4); no default.
//!
//! Optional: `--work <dir>` (default: a directory beside the store,
//! `<store>/../work`), `--repetition <n>` (1), `--network <profile.toml>`
//! (the scenario's own `[network]`), `--seed <n>`, `--image <digest>`,
//! `--encoder auto|software|hardware` (auto), `--max-staged-bytes <n>`,
//! `--memory-bytes <n>`, `--max-steps <n>`.

use std::path::PathBuf;

use tuile_bench_run::runner::{self, Engine, RunOptions};
use tuile_bench_run::Encoder;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("run") => run(&args[1..]),
        Some("check") => check(&args[1..]),
        _ => Err(
            "usage: tuile-bench-run run <scenario-dir> <corridor-dir> <store-dir> \
             --engine-version <v> --commit <hash> --readback-bytes-max <bytes> [options]\n\
             \x20      tuile-bench-run check <session.mcap>"
                .to_owned(),
        ),
    };
    if let Err(e) = result {
        eprintln!("tuile-bench-run: {e}");
        std::process::exit(1);
    }
}

/// Checks a stored session in place: `/anomalies`, the summary and the
/// manifest completed. A run is checked when it is made; this is for a
/// session stored before the checker existed. A checked session is refused.
fn check(args: &[String]) -> Result<(), String> {
    let [path] = args else {
        return Err("check takes one session.mcap".to_owned());
    };
    let checked = tuile_bench_run::check::check_file(std::path::Path::new(path))?;
    println!(
        "valid: {}  reasons: {}  unevaluated: {}",
        checked.manifest["validity"]["valid"],
        checked.manifest["validity"]["reasons"],
        checked.manifest["checker"]["unevaluated"]
    );
    println!("{}", checked.summary);
    Ok(())
}

fn option(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

fn number<T: std::str::FromStr>(args: &[String], name: &str) -> Result<Option<T>, String> {
    option(args, name)
        .map(|v| {
            v.parse::<T>()
                .map_err(|_| format!("{name} {v} is not a number"))
        })
        .transpose()
}

fn required(args: &[String], name: &str) -> Result<String, String> {
    option(args, name).ok_or_else(|| format!("{name} is required"))
}

fn run(args: &[String]) -> Result<(), String> {
    let [scenario, corridor, store, ..] = args else {
        return Err("run takes a scenario directory, a corridor directory and a store".to_owned());
    };
    let store = PathBuf::from(store);
    let encoder = match option(args, "--encoder").as_deref() {
        None | Some("auto") => Encoder::Auto,
        Some("software") => Encoder::Software,
        Some("hardware") => Encoder::Hardware,
        Some(other) => {
            return Err(format!(
                "--encoder is auto, software or hardware, not {other}"
            ))
        }
    };
    let network = option(args, "--network")
        .map(|f| std::fs::read_to_string(&f).map_err(|e| format!("{f}: {e}")))
        .transpose()?;
    let work = option(args, "--work").map_or_else(
        || {
            store
                .parent()
                .map_or_else(|| PathBuf::from("work"), |p| p.join("work"))
        },
        PathBuf::from,
    );
    let options = RunOptions {
        scenario_dir: PathBuf::from(scenario),
        corridor_dir: PathBuf::from(corridor),
        store,
        work,
        engine: Engine {
            version: required(args, "--engine-version")?,
            commit: required(args, "--commit")?,
            image: option(args, "--image"),
        },
        repetition: number(args, "--repetition")?.unwrap_or(1),
        network,
        seed: number(args, "--seed")?,
        encoder,
        readback_bytes_max: number(args, "--readback-bytes-max")?
            .ok_or("--readback-bytes-max is required: the machine's bound, no default")?,
        max_staged_bytes: number(args, "--max-staged-bytes")?,
        memory_bytes: number(args, "--memory-bytes")?,
        max_steps: number(args, "--max-steps")?,
    };
    let stored = runner::run(&options)?;
    println!("{}", stored.key);
    println!(
        "valid: {}  reasons: {}  unevaluated: {}",
        stored.manifest["validity"]["valid"],
        stored.manifest["validity"]["reasons"],
        stored.manifest["validity"]["unevaluated"]
    );
    Ok(())
}
