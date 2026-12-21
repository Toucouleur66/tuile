// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The budget board as text rows, for a surface with no pixels to draw it in
//! (a terminal).
//!
//! The numbers are the published [`BudgetSignals`] — the ones the board
//! ([`crate::budget_board`]) and the tables are drawn from — and the
//! judgements are the board's own ([`gauge`], [`LevelCell`], [`compressing`]):
//! nothing is counted a second time. Only the layout differs: lines of at
//! most `cols` characters, bars of `#` and `.` with `|` at the target and `!`
//! at the hard limit.
//!
//! Four views: the classes against their limits, the levels, the loads and
//! the drawn tiles, and the compression.

use tuile_core::budget::{BudgetSignals, CancelReason, Class, Role, LEVELS};

use crate::budget_board::{class_deficit, compressing, gauge, LevelCell};

/// A view's name and its lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BudgetView {
    pub name: &'static str,
    pub lines: Vec<String>,
}

/// The legend of every view: what its marks mean, in the help.
pub const LEGEND: [&str; 4] = [
    "classes: bar # held, | the target, ! the hard limit; ok, watch (near the target) or ALERT (over it)",
    "levels: per level of each class, tiles on the GPU, MiB, decoded tiles, drawn/selected, under need; fly and queue as need/prefetch; F is the floor, ! a level under its need",
    "loads: loads in flight and queued, cancels, evictions and releases (and per second), tiles drawn exact/held/fallback, ground holes, the decision's time and work",
    "compression: per class, what is held against what crosses, the encoder's reservation, the encode lane and its deferrals",
];

/// The classes, with the names a person reads.
const CLASSES: [(Class, &str); 3] = [
    (Class::TerrainMesh, "terrain"),
    (Class::Drape, "imagery"),
    (Class::Tiles3dMesh, "3D Tiles"),
];

fn mib(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / (1024.0 * 1024.0))
}

/// `a` per second over `secs`, from the counter's two readings.
fn per_second(now: u64, before: u64, secs: f64) -> f64 {
    if secs <= 0.0 {
        0.0
    } else {
        now.saturating_sub(before) as f64 / secs
    }
}

/// A bar `width` characters wide: `#` up to `value`, `|` where `target` is,
/// `!` where `hard` is, the scale ending at the largest of the three (a
/// limit that is not one — `u64::MAX` — leaves it out).
pub fn bar(value: u64, target: u64, hard: u64, width: usize) -> String {
    let hard = (hard != u64::MAX).then_some(hard);
    let top = value.max(target).max(hard.unwrap_or(0)).max(1) as f64;
    let at = |v: u64| (((v as f64 / top) * width as f64) as usize).min(width.saturating_sub(1));
    let filled = ((value as f64 / top) * width as f64).round() as usize;
    let mut cells: Vec<char> = (0..width)
        .map(|n| if n < filled { '#' } else { '.' })
        .collect();
    if target > 0 && width > 0 {
        cells[at(target)] = '|';
    }
    if let Some(hard) = hard {
        if width > 0 {
            cells[at(hard)] = '!';
        }
    }
    cells.into_iter().collect()
}

/// The text of `s`, as lines of at most `cols` characters, in four views.
/// `before` is an earlier reading and the seconds since, for the rates.
pub fn views(
    s: &BudgetSignals,
    before: Option<(&BudgetSignals, f64)>,
    cols: usize,
) -> Vec<BudgetView> {
    let mut views = vec![
        BudgetView {
            name: "classes",
            lines: classes(s, cols),
        },
        BudgetView {
            name: "levels",
            lines: levels(s),
        },
        BudgetView {
            name: "loads",
            lines: loads(s, before),
        },
        BudgetView {
            name: "compression",
            lines: compression(s),
        },
    ];
    for view in &mut views {
        for line in &mut view.lines {
            if line.chars().count() > cols {
                *line = line
                    .chars()
                    .take(cols.saturating_sub(1))
                    .collect::<String>()
                    + "…";
            }
        }
    }
    views
}

/// One line for the exit report: what is held against what the budget
/// allows, the pressure, the loads.
pub fn summary(s: &BudgetSignals) -> String {
    let held: u64 = s.bytes.iter().map(|(_, [d, t])| d + t).sum();
    let target: u64 = s.target_bytes.iter().map(|(_, t)| t).sum();
    let flight: u32 = s.in_flight.iter().map(|(_, n)| n).sum();
    let evicted: u64 = s
        .evictions_total
        .iter()
        .map(|(_, e)| e.iter().sum::<u64>())
        .sum();
    format!(
        "budget: GPU {} of {} MiB target, {} in flight, {} evicted, {} lost, pressure {}",
        mib(held),
        mib(target),
        flight,
        evicted,
        s.lost_tiles,
        pressure(s),
    )
}

fn pressure(s: &BudgetSignals) -> &'static str {
    ["normal", "warning", "critical", "background"]
        .get(usize::from(s.pressure_level))
        .copied()
        .unwrap_or("?")
}

fn classes(s: &BudgetSignals, cols: usize) -> Vec<String> {
    let mut lines = vec![format!(
        "pressure {} · thermal {} · SSE scale {:.2} · spec {}{}",
        pressure(s),
        s.thermal_level,
        f64::from(s.sse_scale_milli) / 1000.0,
        s.spec.label(),
        if s.spec_overridden { " (override)" } else { "" },
    )];
    let width = cols.saturating_sub(34).clamp(10, 40);
    for (c, name) in CLASSES {
        let [drawable, transit] = s.bytes[c];
        let held = drawable + transit;
        if c == Class::Tiles3dMesh && held == 0 && s.levels_seen[c] == 0 {
            continue;
        }
        let (target, hard) = (s.target_bytes[c], s.hard_limit_bytes[c]);
        let severity = gauge(held, s.protected_bytes[c], target, hard);
        lines.push(format!(
            "{name:<8} {} {}/{} MiB {}",
            bar(held, target, hard, width),
            mib(held),
            mib(target),
            severity.word(),
        ));
        if hard != u64::MAX || s.protected_bytes[c] > 0 {
            lines.push(format!(
                "         hard {} · protected {} · in transit {} MiB",
                if hard == u64::MAX {
                    "none".to_owned()
                } else {
                    format!("{} MiB", mib(hard))
                },
                mib(s.protected_bytes[c]),
                mib(transit),
            ));
        }
    }
    lines.push(format!(
        "decoded tier {} MiB (reserved {}) · local reads {} · store misses {} · network avoided {} MiB",
        mib(s.decoded_bytes),
        mib(s.decoded_reserved_bytes),
        s.local_reads,
        s.store_misses_total,
        mib(s.network_bytes_avoided_total),
    ));
    lines
}

fn levels(s: &BudgetSignals) -> Vec<String> {
    let mut lines = Vec::new();
    for (c, name) in CLASSES {
        let seen = s.levels_seen[c] | s.bytes_levels[c];
        if seen == 0 {
            continue;
        }
        lines.push(format!(
            "{name}: level  gpu    MiB  dec  drawn/sel  under  fly n/p  queue n/p"
        ));
        for l in (0..LEVELS).filter(|l| seen & (1 << l) != 0) {
            let cell = LevelCell::of(s, c, l);
            let floor = s.floor_level.is_some_and(|f| l as u32 <= f);
            lines.push(format!(
                "  {l:>2}{} {:>7} {:>6} {:>4} {:>6}/{:<4} {:>5}{}  {:>3}/{:<3}   {:>3}/{:<3}",
                if floor { 'F' } else { ' ' },
                cell.gpu,
                if cell.bytes == 0 {
                    "·".to_owned()
                } else {
                    mib(cell.bytes)
                },
                cell.decoded,
                cell.drawn,
                cell.selected,
                cell.under,
                if cell.under > 0 { '!' } else { ' ' },
                cell.in_flight[0],
                cell.in_flight[1],
                cell.queued[0],
                cell.queued[1],
            ));
        }
    }
    if lines.is_empty() {
        lines.push("no level has held anything yet".to_owned());
    }
    lines
}

fn loads(s: &BudgetSignals, before: Option<(&BudgetSignals, f64)>) -> Vec<String> {
    let secs = before.map_or(0.0, |(_, secs)| secs);
    let old = before.map(|(b, _)| b);
    let total = |f: fn(&BudgetSignals) -> u64| (f(s), old.map_or(0, f));
    let rate = |(now, then): (u64, u64)| per_second(now, then, secs);
    let flight: u32 = s.in_flight.iter().map(|(_, n)| n).sum();
    let queued: u32 = CLASSES
        .iter()
        .map(|(c, _)| s.levels.queued[*c].iter().map(|[a, b]| a + b).sum::<u32>())
        .sum();
    let evictions = total(|b| {
        b.evictions_total
            .iter()
            .map(|(_, e)| e.iter().sum::<u64>())
            .sum()
    });
    let releases = total(|b| b.releases_total.iter().map(|(_, n)| n).sum());
    let cancels = total(|b| b.cancels_total.iter().sum());
    let cancel_words: Vec<String> = CancelReason::ALL
        .iter()
        .map(|r| format!("{} {}", s.cancels_total[r.index()], r.label()))
        .collect();
    let drawn: Vec<String> = Role::ALL
        .iter()
        .map(|r| format!("{} {}", s.drawn_tiles[r.index()], r.label()))
        .collect();
    let stand_ins: u32 = CLASSES
        .iter()
        .map(|(c, _)| {
            (0..LEVELS)
                .map(|l| LevelCell::of(s, *c, l).stand_ins())
                .sum::<u32>()
        })
        .sum();
    let failed: u64 = s
        .failures_total
        .iter()
        .map(|(_, f)| f.iter().sum::<u64>())
        .sum();
    let d = &s.decide_micros;
    vec![
        format!(
            "in flight {flight} (+{} local) · queued {queued} · request heap {} · completions {}",
            s.local_reads,
            s.request_heap_entries,
            s.completions_total,
        ),
        format!(
            "cancels {} ({}) · {:.1}/s · failures {failed}",
            cancels.0,
            cancel_words.join(", "),
            rate(cancels),
        ),
        format!(
            "evictions {} ({:.1}/s) · releases {} ({:.1}/s) · thrash {} · rereads {}",
            evictions.0,
            rate(evictions),
            releases.0,
            rate(releases),
            s.thrash_total,
            s.rereads_total,
        ),
        format!(
            "drawn: {} · stand-ins {stand_ins} · missing: {} lost, {} bare · under need {} mesh, {} imagery",
            drawn.join(", "),
            s.lost_tiles,
            s.bare_items,
            class_deficit(s, Class::TerrainMesh),
            class_deficit(s, Class::Drape),
        ),
        format!(
            "decide mean {:.2} ms over {} steps, peak {:.2} ms · work {} this step, {} in all",
            d.sum as f64 / d.count.max(1) as f64 / 1000.0,
            d.count,
            s.decide_peak_micros as f64 / 1000.0,
            s.decide_work,
            s.decide_work_total,
        ),
        format!(
            "pressure {} · thermal {} · SSE scale {:.2} · floor {}",
            pressure(s),
            s.thermal_level,
            f64::from(s.sse_scale_milli) / 1000.0,
            match (s.floor_in, s.floor_level) {
                (_, None) => "none".to_owned(),
                (true, Some(l)) => format!("in, levels up to {l}"),
                (false, Some(l)) => format!("not in yet, levels up to {l}"),
            },
        ),
    ]
}

fn compression(s: &BudgetSignals) -> Vec<String> {
    if !compressing(s) {
        return vec!["Compression: none, imagery crosses and is held as it is".to_owned()];
    }
    let mut lines = Vec::new();
    for (c, name) in CLASSES {
        let [drawable, transit] = s.bytes[c];
        let (transient, transfer, reserved, fell) = (
            s.transient_bytes[c],
            s.transfer_bytes[c],
            s.reserved_bytes[c],
            s.encode_fallbacks_total[c],
        );
        if c != Class::Drape && transient + reserved + fell == 0 {
            continue;
        }
        lines.push(format!(
            "{name}: held {} MiB · crossing {} MiB, +{} MiB until encoded · reserved {} MiB · fallbacks {fell}",
            mib(drawable + transit),
            mib(transfer),
            mib(transient),
            mib(reserved),
        ));
    }
    let lane = if s.encode_share_blocks == u64::MAX {
        "no encode lane".to_owned()
    } else {
        format!(
            "lane {} blocks a frame, carry {}",
            s.encode_share_blocks, s.encode_carry_blocks
        )
    };
    lines.push(format!(
        "encodes: last frame {} tiles, {} blocks, {:.2} ms GPU · {lane}",
        s.frame_encoded_tiles,
        s.frame_encode_blocks,
        s.frame_encode_gpu_micros as f64 / 1000.0,
    ));
    lines.push(format!(
        "deferred: last frame {} by bytes, {} by encodes · {} / {} in all · decoded tier reserved {} MiB",
        s.frame_deferred[0],
        s.frame_deferred[1],
        s.upload_deferred_total[0],
        s.upload_deferred_total[1],
        mib(s.decoded_reserved_bytes),
    ));
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A bar shows what is held, the target and the hard limit, in its own
    /// width, and leaves out a limit that is none.
    #[test]
    fn a_bar_marks_the_target_and_the_hard_limit() {
        assert_eq!(bar(50, 80, 100, 10), "#####...|!");
        assert_eq!(bar(0, 0, u64::MAX, 4), "....");
        assert_eq!(bar(50, 50, u64::MAX, 8).chars().count(), 8);
        // Over the hard limit, the bar still fits its width.
        assert_eq!(bar(300, 80, 100, 10).chars().count(), 10);
    }

    /// Every view's lines fit the columns given, and the four views are
    /// there even with no signal but the defaults.
    #[test]
    fn every_line_fits_its_columns() {
        let s = BudgetSignals::default();
        for cols in [40, 80, 120] {
            let all = views(&s, None, cols);
            assert_eq!(all.len(), 4);
            for view in &all {
                assert!(!view.lines.is_empty(), "{}", view.name);
                for line in &view.lines {
                    assert!(line.chars().count() <= cols, "{cols}: {line}");
                }
            }
        }
    }

    /// The rates are the counters' difference over the seconds between the
    /// two readings, and nothing before there is a second reading.
    #[test]
    fn a_rate_is_a_difference_over_the_seconds() {
        assert!((per_second(30, 10, 2.0) - 10.0).abs() < 1e-9);
        assert_eq!(per_second(30, 10, 0.0), 0.0);
        assert_eq!(per_second(5, 10, 1.0), 0.0);
    }

    /// A class over its target says ALERT, near it says watch.
    #[test]
    fn a_class_over_its_target_is_an_alert() {
        let mut s = BudgetSignals::default();
        s.bytes[Class::TerrainMesh] = [120 << 20, 0];
        s.target_bytes[Class::TerrainMesh] = 100 << 20;
        s.hard_limit_bytes[Class::TerrainMesh] = 200 << 20;
        let lines = classes(&s, 80);
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with("terrain") && l.ends_with("ALERT")),
            "{lines:?}"
        );
    }
}
