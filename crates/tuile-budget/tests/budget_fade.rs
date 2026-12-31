// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The imagery crossfade, as the budget decides it
//! (`docs/explorations/imagery-crossfade.md`): when a drawn tile's drape
//! changes, the one it wore stays under the new one — in the draw set,
//! resident, kept from eviction — until the weight over it is 1; under
//! pressure it goes at once. The drape worn is always the one the step
//! chose: a fade never delays a drape.
//!
//! When the weight is 1 is the configuration's
//! (`BudgetConfig::imagery_fade_driver`). By the clock, the default
//! (`FadeDriver::Time`): the fade and the consumer's lag after the change,
//! wherever the camera is (law 4). By the camera (`FadeDriver::Scene`): the
//! scene's weight, read from the tile's texel footprint (law S1), and for
//! a picture that landed late its ramp too (law S3). Each test says which
//! driver it is about; the ones about both run under each.
//!
//! Which changes start a fade is the configuration's too
//! (`BudgetConfig::imagery_fade_start`, laws 13 and 14). The tests of laws
//! 1–12 and S1–S5 ask a fade of every change (`FadeStart::EVERY_CHANGE`):
//! they are about what a fade is once started. The tests of the default
//! rule are at the end.
//!
//! The rig's footprint for a level `L` sits at `λ = L − 0.15`
//! (`budget_common::footprint`): a tile that went from level 3 to level 4
//! is a third of the way through the band of level 4 (`λ` from 3.5 to
//! 4.5); one that went from level 1 to level 4 has its old picture far
//! past the band that would join it to the new one.

#![allow(clippy::unwrap_used, clippy::panic)]

use tuile_budget_fixtures as budget_common;

use budget_common::*;
use tuile_budget::{
    Bytes, Class, Decisions, FadeDriver, FadeDuring, FadeStart, LayerId, Micros, NeedSet, Pressure,
    Protection, ResourceId, TileId,
};

const RED: &str = "the imagery crossfade regressed";

/// Both drivers, for what holds under either.
const DRIVERS: [FadeDriver; 2] = [FadeDriver::Time, FadeDriver::Scene];

/// The viewer's configuration, its crossfade driven by `driver`, a fade
/// asked of every change.
fn config(driver: FadeDriver) -> tuile_budget::BudgetConfig {
    let mut cfg = Rig::interactive_config();
    cfg.imagery_fade_driver = driver;
    cfg.imagery_fade_start = FadeStart::EVERY_CHANGE;
    cfg
}

/// A viewer whose crossfade `driver` drives.
fn viewer(driver: FadeDriver) -> Rig {
    Rig::new(config(driver))
}

#[test]
fn the_clock_drives_the_crossfade_unless_the_host_says_otherwise() {
    assert_eq!(
        Rig::interactive_config().imagery_fade_driver,
        FadeDriver::Time
    );
    assert_eq!(
        tuile_budget::BudgetConfig::batch().imagery_fade_driver,
        FadeDriver::Time
    );
    let mut r = viewer(FadeDriver::Time);
    let k = t(5, 3, 3);
    let d = swap(&mut r, k);
    assert_eq!(d.draw.fade_driver, FadeDriver::Time, "it goes with the set");
    let d = swap(&mut viewer(FadeDriver::Scene), k);
    assert_eq!(d.draw.fade_driver, FadeDriver::Scene);
}

fn mesh(id: TileId) -> ResourceId {
    ResourceId::Mesh(id)
}

fn need(k: TileId, level: u32) -> NeedSet {
    NeedSet {
        drawn: vec![(k, draped(k, level))],
        ..NeedSet::new()
    }
}

/// The drapes under the base layer's of `k`'s item.
fn under(d: &Decisions, k: TileId) -> Vec<ResourceId> {
    d.draw
        .under(mesh(k), LayerId(0))
        .map(|u| u.resource)
        .collect()
}

fn worn(d: &Decisions, k: TileId) -> Option<ResourceId> {
    d.draw.get(mesh(k)).and_then(base_drape).map(|c| c.resource)
}

fn protection(r: &Rig, res: ResourceId) -> Option<Protection> {
    r.b.resource(res).and_then(|v| v.protected)
}

/// Settles `k` at level 3, then asks for level 4 and steps until the tile
/// wears it: returns the decisions of that step.
fn swap(r: &mut Rig, k: TileId) -> Decisions {
    swap_from(r, k, 3)
}

/// [`swap`], from level `from`.
fn swap_from(r: &mut Rig, k: TileId, from: u32) -> Decisions {
    let d = r.settle(&need(k, from), 60);
    assert_eq!(
        worn(&d, k),
        Some(dr(k, from)),
        "the tile wears level {from}"
    );
    assert!(under(&d, k).is_empty(), "nothing fades at rest");
    let n4 = need(k, 4);
    let mut d = r.step(&n4);
    for _ in 0..60 {
        if worn(&d, k) == Some(dr(k, 4)) {
            return d;
        }
        r.complete(&d);
        d = r.step(&n4);
    }
    panic!("the tile never wore level 4");
}

#[test]
fn a_duration_changed_while_a_fade_runs_is_the_fades_from_the_next_step() {
    let driver = FadeDriver::Time;
    let mut r = viewer(driver);
    let k = t(5, 3, 3);
    let cfg = config(driver);
    let d = swap_from(&mut r, k, 1);
    assert_eq!(under(&d, k), [dr(k, 1)]);
    assert_eq!(d.draw.fade, cfg.imagery_fade);
    // Twice as long: the running fade keeps its start and takes it.
    let longer = Micros(2 * cfg.imagery_fade.0);
    r.b.set_imagery_fade(longer);
    assert_eq!(r.b.config().imagery_fade, longer);
    let d = r.step(&need(k, 4));
    assert_eq!(under(&d, k), [dr(k, 1)], "{RED}: the fade goes on");
    assert_eq!(d.draw.fade, longer, "{RED}: the new duration is drawn");
    // A duration that never ends is not taken.
    r.b.set_imagery_fade(Micros::NEVER);
    assert_eq!(r.b.config().imagery_fade, longer);
    // Zero: the new picture is drawn whole at once (a ramp of no length),
    // and the old drape is let go once the lag is past.
    r.b.set_imagery_fade(Micros::ZERO);
    let d = r.step(&need(k, 4));
    assert_eq!(worn(&d, k), Some(dr(k, 4)));
    assert_eq!(d.draw.fade, Micros::ZERO, "{RED}: no ramp is drawn");
    r.now = r.now.plus(cfg.imagery_fade_lag).plus(Micros(1));
    let d = r.step(&need(k, 4));
    assert!(
        under(&d, k).is_empty(),
        "{RED}: the old drape is still held"
    );
    assert_eq!(d.stats.fading, 0);
}

#[test]
fn a_landing_past_its_band_stays_under_for_the_ramp_then_goes() {
    // Either driver: the scene's weight is 1 already, the ramp is all
    // there is.
    for driver in DRIVERS {
        a_landing_past_its_band(driver);
    }
}

fn a_landing_past_its_band(driver: FadeDriver) {
    let mut r = viewer(driver);
    let k = t(5, 3, 3);
    let cfg = config(driver);
    let hold = cfg.imagery_fade.plus(cfg.imagery_fade_lag);
    // Level 1 worn, level 4 asked and landing: the scene's weight is 1
    // already, the ramp alone brings it in.
    let d = swap_from(&mut r, k, 1);
    let k1 = dr(k, 1);
    // The step of the swap: the new drape on top, the old one under it.
    assert_eq!(worn(&d, k), Some(dr(k, 4)), "the drape chosen is worn");
    assert_eq!(under(&d, k), [k1], "{RED}: the old drape is under it");
    assert_eq!(d.draw.fade, cfg.imagery_fade, "the duration goes with it");
    assert_eq!(d.stats.fading, 1);
    assert_eq!(d.stats.fades_started, 1);
    assert_eq!(d.stats.fades_landed, 1, "it was waiting for its load");
    assert!(
        d.draw.under.iter().all(|u| u.landed),
        "{RED}: not drawn as a landing"
    );
    assert!(
        d.stats.fading_bytes > Bytes::ZERO,
        "the transient is counted"
    );
    assert!(
        !d.evict.contains(&k1),
        "{RED}: the drape under the fade is not evicted"
    );
    assert_eq!(protection(&r, k1), Some(Protection::Fading));
    // Kept from eviction, so counted with what cannot be evicted: the
    // protected bytes are everything the class holds, the old drape too.
    assert_eq!(
        d.stats.protected[Class::Drape],
        d.stats.gpu[Class::Drape],
        "{RED}: the drape under the fade is held and not counted protected"
    );
    let swapped = r.now.since(r.dt);
    // Held while the hold runs, the tile drawn all along.
    let n4 = need(k, 4);
    loop {
        let at = r.now;
        let d = r.step(&n4);
        assert_eq!(worn(&d, k), Some(dr(k, 4)));
        assert_eq!(d.stats.lost, 0, "the ground is never lost");
        if at < swapped.plus(hold) {
            assert_eq!(under(&d, k), [k1], "{RED}: let go early at {at:?}");
        } else {
            assert!(under(&d, k).is_empty(), "{RED}: still held at {at:?}");
            assert_eq!(d.stats.fading, 0);
            assert_eq!(d.stats.fading_bytes, Bytes::ZERO);
            assert_ne!(protection(&r, k1), Some(Protection::Fading));
            break;
        }
    }
}

#[test]
fn by_the_clock_a_blend_mid_band_is_let_go_at_the_hold_the_camera_still() {
    let mut r = viewer(FadeDriver::Time);
    let k = t(5, 3, 3);
    let cfg = config(FadeDriver::Time);
    let hold = cfg.imagery_fade.plus(cfg.imagery_fade_lag);
    // Level 3 to level 4: a third of the way through the band, where the
    // camera's driver holds both pictures for as long as it stays.
    let d = swap(&mut r, k);
    assert_eq!(under(&d, k), [dr(k, 3)], "{RED}: the old drape is under it");
    assert_eq!(d.stats.fades_ramping, 1, "a fade by the clock is work left");
    let swapped = r.now.since(r.dt);
    let n4 = need(k, 4);
    loop {
        let at = r.now;
        let d = r.step(&n4);
        assert_eq!(worn(&d, k), Some(dr(k, 4)));
        assert_eq!(d.stats.lost, 0, "the ground is never lost");
        if at < swapped.plus(hold) {
            assert_eq!(under(&d, k), [dr(k, 3)], "{RED}: let go early at {at:?}");
            assert_eq!(protection(&r, dr(k, 3)), Some(Protection::Fading));
        } else {
            assert!(
                under(&d, k).is_empty(),
                "{RED}: still held at {at:?}, the ramp over: the picture never sharpens at rest"
            );
            assert_eq!((d.stats.fading, d.stats.fades_ramping), (0, 0));
            assert_eq!(d.stats.fading_bytes, Bytes::ZERO);
            assert_ne!(protection(&r, dr(k, 3)), Some(Protection::Fading));
            break;
        }
    }
    // At rest for twenty holds more: nothing held, the chosen level worn.
    let end = r.now.plus(Micros(20 * hold.0));
    while r.now < end {
        let d = r.step(&n4);
        assert_eq!(worn(&d, k), Some(dr(k, 4)));
        assert!(d.draw.under.is_empty(), "{RED}: a stack at rest");
    }
}

#[test]
fn by_the_camera_a_blend_mid_band_is_held_for_as_long_as_the_camera_stays_and_goes_past_it() {
    let mut r = viewer(FadeDriver::Scene);
    let k = t(5, 3, 3);
    let cfg = Rig::interactive_config();
    let hold = cfg.imagery_fade.plus(cfg.imagery_fade_lag);
    // Level 3 to level 4: a third of the way through the band.
    let d = swap(&mut r, k);
    assert_eq!(under(&d, k), [dr(k, 3)], "{RED}: the old drape is under it");
    let ratio = d.draw.under[0].ratio;
    assert!(
        (ratio.log2() - (4.0 - 0.152)).abs() < 0.01,
        "the draw set carries the footprint: λ = {}",
        ratio.log2()
    );
    // The camera stays twenty holds: both pictures stay, protected.
    let n4 = need(k, 4);
    let end = r.now.plus(Micros(20 * hold.0));
    while r.now < end {
        let d = r.step(&n4);
        assert_eq!(worn(&d, k), Some(dr(k, 4)));
        assert_eq!(under(&d, k), [dr(k, 3)], "{RED}: let go, the camera still");
        assert!(d.stats.fading_bytes > Bytes::ZERO);
        assert_eq!(protection(&r, dr(k, 3)), Some(Protection::Fading));
    }
    // Back the way it came, inside level 4's band: the old picture is the
    // whole of it, still held.
    let back = need(k, 3);
    for _ in 0..10 {
        let d = r.step(&back);
        assert_eq!(worn(&d, k), Some(dr(k, 4)), "level 4 is kept going back");
        assert_eq!(under(&d, k), [dr(k, 3)], "{RED}: let go going back");
    }
    // On past the band: let go.
    let on = need(k, 5);
    let d = r.step(&on);
    assert!(
        under(&d, k).iter().all(|u| *u != dr(k, 3)),
        "{RED}: held past the band"
    );
}

#[test]
fn under_pressure_the_fade_gives_way_and_no_hole_is_made() {
    for driver in DRIVERS {
        under_pressure_no_fade_starts(driver);
    }
}

fn under_pressure_no_fade_starts(driver: FadeDriver) {
    let mut r = viewer(driver);
    let k = t(5, 3, 3);
    let d = r.settle(&need(k, 3), 60);
    assert_eq!(worn(&d, k), Some(dr(k, 3)));
    // The finer drape loaded and uploaded, then the platform presses.
    r.b.set_pressure(Pressure::Warning);
    let n4 = need(k, 4);
    let mut d = r.step(&n4);
    for _ in 0..60 {
        assert!(under(&d, k).is_empty(), "{RED}: a fade under pressure");
        assert!(d.draw.get(mesh(k)).is_some(), "the tile is drawn");
        assert_eq!(d.stats.fades_started, 0);
        if worn(&d, k) == Some(dr(k, 4)) {
            break;
        }
        r.complete(&d);
        d = r.step(&n4);
    }
    assert_eq!(worn(&d, k), Some(dr(k, 4)), "the jump, to the drape chosen");
}

/// The arena's firm marks — what the room of the view's own work reads in
/// the place of the fades' ramps — are the drapes a ramp holds, before,
/// during and after a fade: the audit compares them on every step (debug
/// builds), and the fade is seen to ramp, so the marks were put and taken
/// off.
#[test]
fn the_firm_marks_follow_the_ramps_before_during_and_after_a_fade() {
    let mut r = viewer(FadeDriver::Time);
    let k = t(5, 3, 3);
    let mut ramped = 0;
    let d = r.settle(&need(k, 3), 60);
    assert_eq!(d.stats.fades_ramping, 0);
    r.b.audit().unwrap();
    let n4 = need(k, 4);
    let mut d = r.step(&n4);
    for _ in 0..240 {
        r.b.audit().unwrap();
        ramped += u32::from(d.stats.fades_ramping > 0);
        r.load(&d);
        r.complete(&d);
        d = r.step(&n4);
    }
    r.b.audit().unwrap();
    assert!(ramped > 0, "the fade never ramped: no mark was put");
    assert_eq!(
        d.stats.fades_ramping, 0,
        "the ramp never ended: no mark was taken off"
    );
}

#[test]
fn pressure_during_a_fade_lets_the_old_drape_go_at_once() {
    for driver in DRIVERS {
        pressure_during_a_fade(driver);
    }
}

fn pressure_during_a_fade(driver: FadeDriver) {
    let mut r = viewer(driver);
    let k = t(5, 3, 3);
    let d = swap(&mut r, k);
    assert_eq!(under(&d, k), [dr(k, 3)]);
    r.b.set_pressure(Pressure::Critical);
    let d = r.step(&need(k, 4));
    assert!(under(&d, k).is_empty(), "{RED}: the fade did not give way");
    assert_eq!(d.stats.fades_yielded, 1);
    assert_eq!(
        worn(&d, k),
        Some(dr(k, 4)),
        "the tile still wears its drape"
    );
    assert_eq!(d.stats.lost, 0);
    assert_ne!(protection(&r, dr(k, 3)), Some(Protection::Fading));
}

#[test]
fn a_film_fades_as_the_viewer_does() {
    for driver in DRIVERS {
        let mut cfg = tuile_budget::BudgetConfig::batch();
        cfg.imagery_fade_driver = driver;
        cfg.imagery_fade_start = FadeStart::EVERY_CHANGE;
        cfg.pinned_level = None;
        let mut r = Rig::new(cfg);
        let k = t(5, 3, 3);
        let d = swap(&mut r, k);
        assert_eq!(worn(&d, k), Some(dr(k, 4)));
        assert_eq!(under(&d, k), [dr(k, 3)], "{RED}: one law in every mode");
    }
}

#[test]
fn the_same_steps_decide_the_same_fades() {
    let run = |driver: FadeDriver| {
        let mut r = viewer(driver);
        let k = t(5, 3, 3);
        let mut digests = vec![swap(&mut r, k).digest()];
        for _ in 0..30 {
            digests.push(r.step(&need(k, 4)).digest());
        }
        digests
    };
    for driver in DRIVERS {
        assert_eq!(run(driver), run(driver), "{driver:?}");
    }
    // The clock lets the old drape go where the camera holds it: not the
    // same decisions.
    assert_ne!(run(FadeDriver::Time), run(FadeDriver::Scene));
}

#[test]
fn no_fade_is_no_change_to_the_decisions() {
    // No ramp and no lag: a landing past its band is over in the step it
    // starts, and the draw set is the one of before. By the clock, so is
    // every fade, mid-band too.
    for (driver, from) in [
        (FadeDriver::Time, 1),
        (FadeDriver::Time, 3),
        (FadeDriver::Scene, 1),
    ] {
        let mut cfg = config(driver);
        cfg.imagery_fade = Micros::ZERO;
        cfg.imagery_fade_lag = Micros::ZERO;
        let mut r = Rig::new(cfg);
        let k = t(5, 3, 3);
        let d = swap_from(&mut r, k, from);
        assert!(under(&d, k).is_empty(), "nothing held without a hold");
    }
}

/// The drapes over the base layer's of `k`'s item, fading out: the
/// pictures of the meshes whose ground it took (law 11).
fn over(d: &Decisions, k: TileId) -> Vec<(ResourceId, tuile_budget::UvTransform)> {
    d.draw
        .under(mesh(k), LayerId(0))
        .filter(|u| u.over)
        .map(|u| (u.resource, u.uv))
        .collect()
}

/// Steps on `n` until `done` holds of the decisions, completing every load
/// and upload; the decisions of the step it first held.
fn until(r: &mut Rig, n: &NeedSet, done: impl Fn(&Decisions) -> bool) -> Decisions {
    let mut d = r.step(n);
    for _ in 0..120 {
        if done(&d) {
            return d;
        }
        r.complete(&d);
        d = r.step(n);
    }
    panic!("never reached");
}

#[test]
fn on_a_zoom_in_the_parents_picture_fades_out_over_its_children() {
    for driver in DRIVERS {
        a_zoom_in(driver);
    }
}

fn a_zoom_in(driver: FadeDriver) {
    let mut r = viewer(driver);
    let p = t(5, 3, 3);
    let kids = children(p);
    let d = r.settle(&need(p, 3), 60);
    assert_eq!(worn(&d, p), Some(dr(p, 3)));
    let n = drawn_draped(&kids, 4);
    let d = until(&mut r, &n, |d| !d.draw.draws(p));
    assert!(
        kids.iter().all(|k| d.draw.draws(*k)),
        "the children in place of the parent"
    );
    let mut handed = 0;
    for (i, k) in kids.iter().enumerate() {
        let wears_parent = worn(&d, *k) == Some(dr(p, 3));
        if wears_parent {
            continue;
        }
        // The child's quarter of the parent's drape, over its own.
        let (dx, dy) = ((i % 2) as f64, (i / 2) as f64);
        assert_eq!(
            over(&d, *k),
            [(
                dr(p, 3),
                tuile_budget::UvTransform {
                    scale: [0.5, 0.5],
                    offset: [0.5 * dx, 0.5 * dy],
                }
            )],
            "{RED}: {k:?} wears {:?} at once, its parent's picture gone",
            worn(&d, *k)
        );
        handed += 1;
    }
    assert!(handed > 0, "the children came with drapes of their own");
    assert_eq!(d.stats.fades_inherited, handed);
    assert_eq!(d.stats.meshes_swapped, 1);
    assert!(
        !d.evict.contains(&dr(p, 3)),
        "{RED}: the picture fading out is evicted"
    );
    assert_eq!(protection(&r, dr(p, 3)), Some(Protection::Fading));
    // The camera stays a third of the way through level 4's band for four
    // holds, the children drawn all along...
    let cfg = config(driver);
    let end = r
        .now
        .plus(Micros(4 * cfg.imagery_fade.plus(cfg.imagery_fade_lag).0));
    let mut d = r.step(&n);
    while r.now <= end {
        assert_eq!(d.stats.lost, 0);
        d = r.step(&n);
    }
    match driver {
        // ...by the clock the ramp is long over: every child wears its own
        // picture, whole (law 4).
        FadeDriver::Time => {
            assert!(
                d.draw.under.is_empty(),
                "{RED}: held past the ramp, the camera still"
            );
            assert_eq!(d.stats.fading, 0);
            assert_ne!(protection(&r, dr(p, 3)), Some(Protection::Fading));
        }
        // ...by the camera the parent's picture is held past the ramp (law
        // S1)...
        FadeDriver::Scene => assert!(
            kids.iter().any(|k| !over(&d, *k).is_empty()),
            "{RED}: let go, the camera still mid-band"
        ),
    }
    // ...and gone once the camera is past the band, under either.
    let on = drawn_draped(&kids, 5);
    let d = r.step(&on);
    assert!(
        kids.iter().all(|k| over(&d, *k).is_empty()),
        "{RED}: held past the band"
    );
}

#[test]
fn on_a_zoom_out_the_childrens_pictures_fade_out_over_their_parent() {
    for driver in DRIVERS {
        a_zoom_out(driver);
    }
}

fn a_zoom_out(driver: FadeDriver) {
    let mut r = viewer(driver);
    let p = t(5, 3, 3);
    let kids = children(p);
    let d = r.settle(&drawn_draped(&kids, 4), 60);
    assert!(kids.iter().all(|k| worn(&d, *k) == Some(dr(*k, 4))));
    let n = need(p, 3);
    let d = until(&mut r, &n, |d| {
        d.draw.draws(p) && kids.iter().all(|k| !d.draw.draws(*k))
    });
    assert_eq!(worn(&d, p), Some(dr(p, 3)));
    let mut got = over(&d, p);
    got.sort_by_key(|(r, _)| *r);
    let mut want: Vec<_> = kids
        .iter()
        .enumerate()
        .map(|(i, k)| {
            let (dx, dy) = ((i % 2) as f64, (i / 2) as f64);
            (
                dr(*k, 4),
                tuile_budget::UvTransform {
                    scale: [2.0, 2.0],
                    offset: [-dx, -dy],
                },
            )
        })
        .collect();
    want.sort_by_key(|(r, _)| *r);
    assert_eq!(
        got, want,
        "{RED}: the parent's drape at once, its children's pictures gone"
    );
    assert_eq!(d.stats.fades_inherited, 1);
    assert_eq!(d.stats.meshes_swapped, 4);
    for k in kids {
        assert!(
            !d.evict.contains(&dr(k, 4)),
            "{RED}: {k:?}'s picture evicted"
        );
    }
}

/// A coarse mesh standing in behind finer ones leaves the draw set once
/// the tile it stood for is drawn. A descendant of it that was drawn all
/// along, in its own drape, showed nothing of the stand-in's picture: it
/// takes no ground from it, whatever else changes its item that step.
#[test]
fn a_mesh_drawn_all_along_takes_no_picture_from_a_stand_in_that_leaves() {
    for driver in DRIVERS {
        a_stand_in_leaves(driver);
    }
}

fn a_stand_in_leaves(driver: FadeDriver) {
    let mut r = viewer(driver);
    let p = t(5, 3, 3);
    let kids = children(p);
    let (k0, k1) = (kids[0], kids[1]);
    // The parent, then one child alone in its place: both resident.
    let d = r.settle(&need(p, 3), 60);
    assert_eq!(worn(&d, p), Some(dr(p, 3)));
    let d = r.settle(&need(k0, 4), 60);
    assert_eq!(worn(&d, k0), Some(dr(k0, 4)));
    assert!(!d.draw.draws(p));
    // The view widens to a sibling not loaded yet: the parent stands in
    // for it, behind the child drawn all along. Nothing is completed, so
    // it stays so past every hold.
    let wide = |level: u32| NeedSet {
        drawn: vec![(k0, draped(k0, level)), (k1, draped(k1, 4))],
        ..NeedSet::new()
    };
    let cfg = config(driver);
    let end = r
        .now
        .plus(Micros(4 * cfg.imagery_fade.plus(cfg.imagery_fade_lag).0));
    let mut d = r.step(&wide(4));
    while r.now <= end {
        d = r.step(&wide(4));
    }
    assert!(d.draw.draws(p) && d.draw.draws(k0) && !d.draw.draws(k1));
    assert_eq!(worn(&d, k0), Some(dr(k0, 4)));
    // The sibling lands and the stand-in leaves, while the camera moves:
    // what the first child asks changes every step, and its item with it.
    let rest = r.now;
    let mut ask = 4;
    for _ in 0..120 {
        r.load_where(|x| x.tile() == k1);
        r.upload(&d);
        ask += 1;
        d = r.step(&wide(ask));
        if !d.draw.draws(p) {
            break;
        }
    }
    assert!(!d.draw.draws(p) && d.draw.draws(k1), "the sibling drawn");
    assert_eq!(worn(&d, k0), Some(dr(k0, 4)), "{:?}", d.draw.get(mesh(k0)));
    // By the camera a blend of the first zoom may still be held: what
    // counts is that no picture was put over it since.
    let since: Vec<ResourceId> = d
        .draw
        .under(mesh(k0), LayerId(0))
        .filter(|u| u.over && u.since >= rest)
        .map(|u| u.resource)
        .collect();
    assert_eq!(
        since,
        [],
        "{RED}: a tile drawn all along in its own drape wears the picture \
         of the stand-in that was behind it"
    );
}

/// A zoom-out under load: two children are held in their parent's place
/// while it loads, a coarser mesh standing in behind them for the rest of
/// its ground. When the parent is drawn, all three leave. The children
/// were in front of the stand-in, so their pictures are painted after
/// its own on the parent: the stand-in's never covers theirs.
#[test]
fn a_stand_ins_picture_is_handed_over_behind_the_held_tiles() {
    for driver in DRIVERS {
        held_tiles_and_a_stand_in(driver);
    }
}

fn held_tiles_and_a_stand_in(driver: FadeDriver) {
    let mut r = viewer(driver);
    let p = t(5, 3, 3);
    let g = parent(p).unwrap();
    let kids = children(p);
    let two = [kids[0], kids[1]];
    let d = r.settle(&need(g, 2), 60);
    assert_eq!(worn(&d, g), Some(dr(g, 2)));
    let d = r.settle(&drawn_draped(&two, 4), 60);
    assert!(two.iter().all(|k| worn(&d, *k) == Some(dr(*k, 4))));
    // The parent is asked and does not land: the two stay, the
    // grandparent behind them.
    let n = need(p, 3);
    let cfg = config(driver);
    let end = r
        .now
        .plus(Micros(4 * cfg.imagery_fade.plus(cfg.imagery_fade_lag).0));
    let mut d = r.step(&n);
    while r.now <= end {
        d = r.step(&n);
    }
    assert!(two.iter().all(|k| d.draw.draws(*k)) && d.draw.draws(g) && !d.draw.draws(p));
    let rest = r.now;
    r.load_where(|_| true);
    let d = until(&mut r, &n, |d| d.draw.draws(p));
    assert!(two.iter().all(|k| !d.draw.draws(*k)) && !d.draw.draws(g));
    let painted: Vec<ResourceId> = d
        .draw
        .under(mesh(p), LayerId(0))
        .filter(|u| u.over && u.since >= rest)
        .map(|u| u.resource)
        .collect();
    let at = |x: ResourceId| painted.iter().position(|y| *y == x);
    let behind = at(dr(g, 2)).expect("the stand-in's picture is handed over");
    for k in two {
        let front = at(dr(k, 4)).expect("a held tile's picture is handed over");
        assert!(
            behind < front,
            "{RED}: the stand-in's picture is painted over {k:?}'s: {painted:?}"
        );
    }
}

// The start rule (laws 13 and 14), as a host that sets nothing gets it.

/// Steps on `n` with nothing landing for `wait` — the camera at rest, its
/// pictures on their way — then lets every load and upload through until
/// `done` holds: the decisions of that step.
fn land_after(
    r: &mut Rig,
    n: &NeedSet,
    wait: Micros,
    done: impl Fn(&Decisions) -> bool,
) -> Decisions {
    let mut d = r.step(n);
    let end = r.now.plus(wait);
    while r.now < end {
        assert!(!done(&d), "nothing was to land yet");
        d = r.step(n);
    }
    r.load_where(|_| true);
    until(r, n, done)
}

#[test]
fn the_default_rule_goes_with_every_configuration() {
    for cfg in [
        Rig::interactive_config(),
        tuile_budget::BudgetConfig::batch(),
    ] {
        assert_eq!(cfg.imagery_fade_start, FadeStart::DEFAULT);
        assert_eq!(cfg.imagery_fade_start.during, FadeDuring::Retarget);
    }
}

#[test]
fn by_default_a_sharper_picture_landing_on_a_camera_at_rest_fades_in() {
    let mut r = Rig::interactive();
    let k = t(5, 3, 3);
    let d = r.settle(&need(k, 1), 60);
    assert_eq!(worn(&d, k), Some(dr(k, 1)));
    let rest = FadeStart::DEFAULT.rest.unwrap();
    let d = land_after(&mut r, &need(k, 4), Micros(2 * rest.0), |d| {
        worn(d, k) == Some(dr(k, 4))
    });
    assert_eq!(under(&d, k), [dr(k, 1)], "{RED}: a late landing pops");
    assert_eq!(
        (d.stats.fades_started, d.stats.fades_landed),
        (1, 1),
        "{RED}"
    );
    assert_eq!(d.stats.fades_spared, 0);
    assert_eq!(protection(&r, dr(k, 1)), Some(Protection::Fading));
}

#[test]
fn by_default_a_picture_landing_before_the_camera_is_at_rest_is_worn_at_once() {
    let mut r = Rig::interactive();
    let k = t(5, 3, 3);
    r.settle(&need(k, 1), 60);
    // It lands two steps after the need moved: no rest yet.
    let d = swap_from(&mut r, k, 1);
    assert_eq!(worn(&d, k), Some(dr(k, 4)), "never delayed");
    assert!(
        under(&d, k).is_empty(),
        "{RED}: a fade under a moving camera"
    );
    assert_eq!((d.stats.fades_started, d.stats.fades_spared), (0, 1));
    assert_eq!(d.stats.fading, 0);
    assert_ne!(protection(&r, dr(k, 1)), Some(Protection::Fading));
}

#[test]
fn by_default_a_level_that_follows_the_camera_never_fades() {
    // A tile whose level goes up and down with a hand that tilts: every
    // picture resident, the need moving at each step. Two levels apart,
    // past the level's own hysteresis.
    let mut r = Rig::interactive();
    let k = t(5, 3, 3);
    r.settle(&need(k, 5), 60);
    r.settle(&need(k, 3), 60);
    let (mut changed, mut most) = (0, 0);
    for i in 0..120 {
        let n = need(k, if i % 2 == 0 { 5 } else { 3 });
        let d = r.step(&n);
        r.complete(&d);
        changed += d.stats.drapes_changed;
        most = most.max(d.stats.fading);
        assert_eq!(d.stats.fades_started, 0, "{RED}: step {i}");
        assert!(d.draw.under.is_empty(), "{RED}: step {i}");
    }
    assert!(changed > 50, "the tile did change picture: {changed}");
    assert_eq!(most, 0);
    // Asked a fade of every change, the same hand keeps the tile in one.
    let mut r = viewer(FadeDriver::Time);
    r.settle(&need(k, 5), 60);
    r.settle(&need(k, 3), 60);
    let mut inside = 0;
    for i in 0..120 {
        let d = r.step(&need(k, if i % 2 == 0 { 5 } else { 3 }));
        r.complete(&d);
        inside += u32::from(!d.draw.under.is_empty());
    }
    assert!(inside > 100, "the measure sees the fades: {inside}");
}

#[test]
fn by_default_a_tile_is_in_one_fade_at_a_time() {
    let mut r = Rig::interactive();
    let k = t(5, 3, 3);
    r.settle(&need(k, 1), 60);
    let rest = FadeStart::DEFAULT.rest.unwrap();
    let d = land_after(&mut r, &need(k, 3), Micros(2 * rest.0), |d| {
        worn(d, k) == Some(dr(k, 3))
    });
    assert_eq!(under(&d, k), [dr(k, 1)]);
    let since = d.draw.under[0].since;
    // A sharper one still lands inside that fade: it takes its place.
    let d = until(&mut r, &need(k, 4), |d| worn(d, k) == Some(dr(k, 4)));
    assert_eq!(under(&d, k), [dr(k, 1)], "{RED}: a second fade on the tile");
    assert_eq!((d.stats.fades_started, d.stats.fades_joined), (0, 1));
    assert_eq!(d.draw.under[0].since, since, "the same ramp");
    assert_ne!(
        protection(&r, dr(k, 3)),
        Some(Protection::Fading),
        "the picture it replaced is let go"
    );
}

#[test]
fn by_default_a_zoom_hands_a_picture_over_only_at_rest() {
    let p = t(5, 3, 3);
    let kids = children(p);
    let n = drawn_draped(&kids, 4);
    // The children land as the need moves: their own pictures at once.
    let mut r = Rig::interactive();
    r.settle(&need(p, 3), 60);
    let d = until(&mut r, &n, |d| !d.draw.draws(p));
    assert!(
        kids.iter().all(|k| over(&d, *k).is_empty()),
        "{RED}: a coarser picture over a tile under a moving camera"
    );
    assert_eq!(d.stats.fades_inherited, 0);
    assert!(d.stats.fades_spared > 0);
    // They land on a camera at rest: over each, its parent's picture.
    let mut r = Rig::interactive();
    r.settle(&need(p, 3), 60);
    let rest = FadeStart::DEFAULT.rest.unwrap();
    let d = land_after(&mut r, &n, Micros(2 * rest.0), |d| !d.draw.draws(p));
    let handed = kids
        .iter()
        .filter(|k| over(&d, **k).iter().any(|(o, _)| *o == dr(p, 3)))
        .count();
    assert!(handed > 0, "{RED}: no picture handed over at rest");
    assert_eq!(d.stats.fades_inherited as usize, handed);
}

/// Steps `k` from level 1 to level 4 under needs `at(i)`, nothing landing
/// for twice the default rest, then everything: the decisions of the step
/// where `k` wears level 4.
fn land_under(r: &mut Rig, k: TileId, at: impl Fn(usize) -> NeedSet) -> Decisions {
    r.settle(&need(k, 1), 60);
    let rest = FadeStart::DEFAULT.rest.unwrap();
    let end = r.now.plus(Micros(2 * rest.0));
    let mut i = 0;
    let mut d = r.step(&at(i));
    while r.now < end {
        i += 1;
        d = r.step(&at(i));
    }
    r.load_where(|_| true);
    for _ in 0..120 {
        if worn(&d, k) == Some(dr(k, 4)) {
            return d;
        }
        r.complete(&d);
        i += 1;
        d = r.step(&at(i));
    }
    panic!("the tile never wore level 4");
}

#[test]
fn by_default_a_need_that_changes_without_the_camera_is_a_camera_at_rest() {
    // Another tile enters and leaves the need at every step, as when the
    // traversal refines over what arrives: the tile on screen is seen
    // from where it was.
    let mut r = Rig::interactive();
    let (k, j) = (t(5, 3, 3), t(5, 9, 9));
    let d = land_under(&mut r, k, |i| {
        let mut n = need(k, 4);
        if i % 2 == 0 {
            n.drawn.push((j, draped(j, 2)));
        }
        n
    });
    assert_eq!(under(&d, k), [dr(k, 1)], "{RED}: a landing at rest pops");
    assert_eq!(d.stats.fades_started, 1);
}

#[test]
fn by_default_a_tile_seen_from_elsewhere_is_a_camera_that_moves() {
    // The same level asked all along, the tile a metre further at every
    // step: the camera moves.
    let mut r = Rig::interactive();
    let k = t(5, 3, 3);
    let d = land_under(&mut r, k, |i| {
        let mut n = need(k, 4);
        n.drawn[0].1.distance += i as f32;
        n
    });
    assert!(
        under(&d, k).is_empty(),
        "{RED}: a fade under a moving camera"
    );
    assert_eq!((d.stats.fades_started, d.stats.fades_spared), (0, 1));
}
