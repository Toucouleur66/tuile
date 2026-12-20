// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Where on the screen the ground reaches its level late, after a camera
//! motion: a measuring tool over the budget's simulation, which prints and
//! asserts nothing.
//!
//! # What it measures
//!
//! The simulated desktop (`Profile::desktop`: 60° across, 1920 × 1080)
//! comes close to the ground over the first five seconds, holds still until
//! [`MOVE_AT`], then makes one motion — a dolly out about the screen's
//! centre, a dolly in, or half a turn in place at 3 km — and rests. Every
//! step from the motion's end, 81 points of the screen (3 × 3 in each cell
//! of a 3 × 3 grid) are cast on the ground; at each, the finest drawn ground
//! mesh covering it gives the mesh level and the finest drape level it
//! wears. A point's target is what it wears at the run's last step, once
//! the view has settled.
//!
//! # How to read it
//!
//! Per cell (rows top, middle, bottom; columns left to right):
//!
//! - `settle`: the seconds after the motion until the cell's slowest point
//!   last stood under its target;
//! - `m` and `d`: the mesh and drape levels missing at the motion's end,
//!   mean per point;
//! - `up`: how many levels the point's mesh climbed after the motion, mean
//!   per point — one level at a time is a staircase the eye sees;
//! - `L m/d`: the target mesh and drape levels, the finest of the cell;
//! - the number of points of the cell that see the ground.
//!
//! Then, per row, the mesh and drape levels missing, mean per point, at
//! fixed times after the motion: a row that stays above the others is the
//! part of the screen the budget serves last.
//!
//! # Usage
//!
//! ```text
//! cargo run --release -p tuile-budget-sim --example screen_lag -- \
//!     <zoom-out|zoom-in|yaw> [--pitch 17] [--seed 101] [--rest 25] \
//!     [--dur 2] [--ratio 30] [--slots N] [--net measured|sim]
//! ```
//!
//! - `--pitch`: degrees below the horizon;
//! - `--dur`: the motion's seconds (1 for `yaw`, 2 otherwise);
//! - `--ratio`: how many times the height changes over a dolly;
//! - `--rest`: the seconds measured after the motion;
//! - `--slots`: the mesh and drape loads in flight; the desktop profile's
//!   own quota when absent;
//! - `--net`: `measured` (the default) replaces the simulated servers'
//!   times by those measured in a viewer session over the network, meshes
//!   about 0.26 s and drapes about 0.75 s on average; `sim` keeps the
//!   profile's.
//!
//! Neither server stalls in either case: the tool measures the budget's
//! order, not a network's failures.
//!
//! # What it does not cover
//!
//! One device (the desktop), one camera path per run and one seed: a
//! comparison of two specifications runs both with the same arguments. A
//! point that sees the sky counts in no cell.

use std::process::ExitCode;

use tuile_budget::{Decisions, ResourceId};
use tuile_budget_sim::{Camera, Profile, Sim, SIDE};

/// When the motion starts, seconds: after the approach (five seconds) and
/// time for the view to settle.
const MOVE_AT: f64 = 13.0;

/// The screen points per row and per column: 3 × 3 in each of 3 × 3 cells.
const N: usize = 9;

/// The fixed times after the motion at which the rows are compared,
/// seconds.
const AT: [f64; 7] = [0.0, 1.0, 2.0, 4.0, 8.0, 12.0, 16.0];

/// The measured service times of the `measured` network, milliseconds:
/// (meshes base, jitter), (drapes base, jitter).
const MEASURED_MS: ((f64, f64), (f64, f64)) = ((180.0, 80.0), (550.0, 200.0));

/// The camera's motion.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Motion {
    /// A dolly out about the screen's centre, the viewer's wheel.
    ZoomOut,
    /// A dolly in about the screen's centre.
    ZoomIn,
    /// Half a turn in place at 3 km.
    Yaw,
}

impl Motion {
    fn parse(s: &str) -> Option<Motion> {
        match s {
            "zoom-out" => Some(Motion::ZoomOut),
            "zoom-in" => Some(Motion::ZoomIn),
            "yaw" => Some(Motion::Yaw),
            _ => None,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Motion::ZoomOut => "zoom-out",
            Motion::ZoomIn => "zoom-in",
            Motion::Yaw => "yaw",
        }
    }
}

/// A run's arguments.
struct Args {
    motion: Motion,
    pitch: f64,
    seed: u64,
    rest: f64,
    dur: f64,
    ratio: f64,
    slots: Option<u32>,
    measured_net: bool,
}

fn value(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

fn number(args: &[String], name: &str, or: f64) -> f64 {
    value(args, name).and_then(|v| v.parse().ok()).unwrap_or(or)
}

impl Args {
    fn read() -> Option<Args> {
        let args: Vec<String> = std::env::args().collect();
        let motion = Motion::parse(args.get(1)?)?;
        let net = value(&args, "--net");
        let measured_net = match net.as_deref() {
            None | Some("measured") => true,
            Some("sim") => false,
            Some(_) => return None,
        };
        let dur = if motion == Motion::Yaw { 1.0 } else { 2.0 };
        Some(Args {
            motion,
            pitch: number(&args, "--pitch", 17.0).to_radians(),
            seed: number(&args, "--seed", 101.0) as u64,
            rest: number(&args, "--rest", 25.0),
            dur: number(&args, "--dur", dur),
            ratio: number(&args, "--ratio", 30.0),
            slots: value(&args, "--slots").and_then(|v| v.parse().ok()),
            measured_net,
        })
    }
}

fn looking_at(cx: f64, cy: f64, h: f64, p: f64, hd: f64) -> Camera {
    let back = h / p.tan();
    Camera {
        x: cx - back * hd.cos(),
        y: cy - back * hd.sin(),
        h,
        heading: hd,
        pitch: p,
    }
}

/// The camera at `t` seconds: the approach, the hold, the motion.
fn path(a: &Args, t: f64) -> Camera {
    let (cx, cy) = (0.6 * SIDE, 0.5 * SIDE);
    let near = (t / 5.0).min(1.0);
    let ax = cx - 20_000.0 * (1.0 - near);
    let k = ((t - MOVE_AT) / a.dur).clamp(0.0, 1.0);
    let (p, r) = (a.pitch, a.ratio);
    match a.motion {
        Motion::ZoomOut => looking_at(ax, cy, 2_000.0 * (r.log2() * k).exp2(), p, 0.0),
        Motion::ZoomIn => looking_at(ax, cy, 2_000.0 * r * (-(r.log2()) * k).exp2(), p, 0.0),
        Motion::Yaw => {
            let mut c = looking_at(ax, cy, 3_000.0, p, 0.0);
            c.heading = std::f64::consts::PI * k;
            c
        }
    }
}

/// The ground point under screen point `(sx, sy)` (−1…1, up positive), as
/// the simulation's desktop lens sees it (60° across, 1920 × 1080).
fn ground(cam: &Camera, sx: f64, sy: f64) -> Option<(f64, f64)> {
    let (hs, hc) = cam.heading.sin_cos();
    let (ps, pc) = cam.pitch.sin_cos();
    let forward = [pc * hc, pc * hs, -ps];
    let right = [hs, -hc, 0.0];
    let up = [hc * ps, hs * ps, pc];
    let tr = 30f64.to_radians().tan();
    let tu = tr * 1080.0 / 1920.0;
    let d: Vec<f64> = (0..3)
        .map(|i| forward[i] + sx * tr * right[i] + sy * tu * up[i])
        .collect();
    if d[2] >= -1e-6 {
        return None;
    }
    let t = cam.h / -d[2];
    Some((cam.x + t * d[0], cam.y + t * d[1]))
}

fn square(l: u32, x: u64, y: u64) -> [f64; 4] {
    let s = SIDE / f64::from(1u32 << l);
    [
        x as f64 * s,
        (x + 1) as f64 * s,
        y as f64 * s,
        (y + 1) as f64 * s,
    ]
}

/// The finest drawn ground mesh covering `(x, y)`: its level and the finest
/// drape it wears.
fn drawn_at(d: &Decisions, x: f64, y: f64) -> Option<(u32, u32)> {
    let mut best: Option<(u32, u32)> = None;
    for item in &d.draw.items {
        let ResourceId::Mesh(m) = item.mesh else {
            continue;
        };
        if m.tag() != 0 {
            continue;
        }
        let (l, tx, ty) = m.terrain_coord();
        let [x0, x1, y0, y1] = square(l, tx, ty);
        if x < x0 || x >= x1 || y < y0 || y >= y1 {
            continue;
        }
        let drape = item.drapes.iter().map(|c| c.level).max().unwrap_or(0);
        if best.is_none_or(|b| l > b.0) {
            best = Some((l, drape));
        }
    }
    best
}

/// The screen points: (row, column, sx, sy).
fn points() -> Vec<(usize, usize, f64, f64)> {
    let mut points = Vec::new();
    for r in 0..3 {
        for c in 0..3 {
            for i in 0..3 {
                for j in 0..3 {
                    let sx = -1.0 + (2.0 * (3 * c + j) as f64 + 1.0) / N as f64;
                    let sy = 1.0 - (2.0 * (3 * r + i) as f64 + 1.0) / N as f64;
                    points.push((r, c, sx, sy));
                }
            }
        }
    }
    points
}

/// What a cell's points did after the motion.
#[derive(Clone, Copy, Default)]
struct Cell {
    /// The slowest point's last second under its target.
    settle: f64,
    /// The mesh levels climbed after the motion, summed over the points.
    up: u32,
    /// The mesh levels missing at the motion's end, summed.
    mesh_missing: u32,
    /// The drape levels missing at the motion's end, summed.
    drape_missing: u32,
    /// The points that see the ground.
    points: u32,
    /// The finest target mesh level.
    mesh_target: u32,
    /// The finest target drape level.
    drape_target: u32,
}

/// Per step from the motion's end: its time after the motion, and per
/// point (mesh level, drape level).
struct Trail {
    times: Vec<f64>,
    levels: Vec<Vec<Option<(u32, u32)>>>,
}

fn run(a: &Args, points: &[(usize, usize, f64, f64)]) -> (Trail, Sim) {
    let mut profile = Profile::desktop();
    if let Some(n) = a.slots {
        profile.budget.max_in_flight[tuile_budget::Class::TerrainMesh] = n;
        profile.budget.max_in_flight[tuile_budget::Class::Drape] = n;
    }
    for s in [&mut profile.net.meshes, &mut profile.net.imagery] {
        s.stall_permille = 0;
    }
    if a.measured_net {
        let ((mb, mj), (ib, ij)) = MEASURED_MS;
        profile.net.meshes.base_ms = mb;
        profile.net.meshes.jitter_ms = mj;
        profile.net.imagery.base_ms = ib;
        profile.net.imagery.jitter_ms = ij;
    }
    let mut sim = Sim::new(profile, a.seed);
    let end = MOVE_AT + a.dur;
    let mut trail = Trail {
        times: Vec::new(),
        levels: Vec::new(),
    };
    loop {
        let t = sim.now.0 as f64 / 1e6;
        if t >= end + a.rest {
            break;
        }
        let cam = path(a, t);
        let (_need, d) = sim.step(cam);
        if t >= end {
            trail.times.push(t - end);
            trail.levels.push(
                points
                    .iter()
                    .map(|&(_, _, sx, sy)| {
                        ground(&cam, sx, sy).and_then(|(x, y)| drawn_at(&d, x, y))
                    })
                    .collect(),
            );
        }
    }
    (trail, sim)
}

fn cells(trail: &Trail, points: &[(usize, usize, f64, f64)]) -> [[Cell; 3]; 3] {
    let last = trail.levels.last().cloned().unwrap_or_default();
    let mut by_cell = [[Cell::default(); 3]; 3];
    for (k, &(r, c, _, _)) in points.iter().enumerate() {
        let Some((tm, td)) = last.get(k).copied().flatten() else {
            continue;
        };
        let mut settle = 0.0f64;
        let mut up = 0u32;
        let mut prev: Option<u32> = None;
        for (s, row) in trail.levels.iter().enumerate() {
            let now = row[k];
            if now.is_none_or(|(m, dl)| m < tm || dl < td) {
                settle = trail.times[s];
            }
            if let (Some(a), Some((m, _))) = (prev, now) {
                up += m.saturating_sub(a);
            }
            prev = now.map(|(m, _)| m).or(prev);
        }
        let (m0, d0) = trail.levels.first().and_then(|r| r[k]).unwrap_or((0, 0));
        let e = &mut by_cell[r][c];
        e.settle = e.settle.max(settle);
        e.up += up;
        e.mesh_missing += tm.saturating_sub(m0);
        e.drape_missing += td.saturating_sub(d0);
        e.points += 1;
        e.mesh_target = e.mesh_target.max(tm);
        e.drape_target = e.drape_target.max(td);
    }
    by_cell
}

/// Per row, the mesh and drape levels missing, mean per point, at each of
/// [`AT`].
fn rows_over_time(trail: &Trail, points: &[(usize, usize, f64, f64)]) -> String {
    let Some(last) = trail.levels.last() else {
        return String::new();
    };
    let mut line = String::new();
    for (r, name) in ["top", "middle", "bottom"].iter().enumerate() {
        let mut parts = Vec::new();
        for at in AT {
            let s = trail
                .times
                .iter()
                .position(|t| *t >= at)
                .unwrap_or(trail.times.len() - 1);
            let (mut sum, mut n) = (0u32, 0u32);
            for (k, &(pr, _, _, _)) in points.iter().enumerate() {
                if pr != r {
                    continue;
                }
                let Some((tm, td)) = last[k] else { continue };
                let (m, dl) = trail.levels[s][k].unwrap_or((0, 0));
                sum += tm.saturating_sub(m) + td.saturating_sub(dl);
                n += 1;
            }
            parts.push(format!("{:.1}", f64::from(sum) / f64::from(n.max(1))));
        }
        line.push_str(&format!("  {name} [{}]", parts.join(" ")));
    }
    line
}

fn main() -> ExitCode {
    let Some(a) = Args::read() else {
        eprintln!(
            "usage: screen_lag <zoom-out|zoom-in|yaw> [--pitch 17] [--seed 101] [--rest 25] \
             [--dur 2] [--ratio 30] [--slots N] [--net measured|sim]"
        );
        return ExitCode::from(2);
    };
    let points = points();
    let (trail, sim) = run(&a, &points);
    println!(
        "{} pitch {:.0}° seed {} slots {} ratio {} motion {MOVE_AT}-{} s",
        a.motion.label(),
        a.pitch.to_degrees(),
        a.seed,
        a.slots
            .map_or_else(|| "the profile's".to_string(), |n| n.to_string()),
        a.ratio,
        MOVE_AT + a.dur,
    );
    println!(
        "cell: settle (s, slowest point) | mesh levels missing at the motion's end (mean) | \
         drape levels missing (mean) | mesh levels climbed after (mean) | target mesh/drape \
         level (finest) | points"
    );
    for (r, row) in cells(&trail, &points).iter().enumerate() {
        let name = ["top", "middle", "bottom"][r];
        let shown: Vec<String> = row
            .iter()
            .map(|e| {
                let n = f64::from(e.points.max(1));
                format!(
                    "{:5.2} s m{:4.1} d{:4.1} up{:4.1} L{}/{} ({})",
                    e.settle,
                    f64::from(e.mesh_missing) / n,
                    f64::from(e.drape_missing) / n,
                    f64::from(e.up) / n,
                    e.mesh_target,
                    e.drape_target,
                    e.points
                )
            })
            .collect();
        println!("  {name:6}: {}", shown.join(" | "));
    }
    let at: Vec<String> = AT.iter().map(|t| format!("+{t}")).collect();
    println!(
        "levels missing (mesh + drape) by row, mean per point, at {} s:{}",
        at.join("/"),
        rows_over_time(&trail, &points)
    );
    println!(
        "network: {} starts, {} MiB",
        sim.net.network_starts,
        sim.net.network_bytes >> 20
    );
    ExitCode::SUCCESS
}
