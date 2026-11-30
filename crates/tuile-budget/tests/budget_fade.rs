// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The imagery crossfade, as the budget decides it
//! (`docs/explorations/imagery-crossfade.md`): when a drawn tile's drape
//! changes, the one it wore stays under the new one — in the draw set,
//! resident, kept from eviction — for the fade and the consumer's lag, then
//! goes; under pressure it goes at once. The drape worn is always the one
//! the step chose: a fade never delays a drape.

#![allow(clippy::unwrap_used, clippy::panic)]

mod budget_common;

use budget_common::*;
use tuile_budget::{
    Bytes, Class, Decisions, LayerId, Micros, NeedSet, Pressure, Protection, ResourceId, TileId,
};

const RED: &str = "the imagery crossfade regressed";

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
    let d = r.settle(&need(k, 3), 60);
    assert_eq!(worn(&d, k), Some(dr(k, 3)), "the tile wears level 3");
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
fn the_old_drape_stays_under_the_new_one_for_the_hold_then_goes() {
    let mut r = Rig::interactive();
    let k = t(5, 3, 3);
    let cfg = Rig::interactive_config();
    let hold = cfg.imagery_fade.plus(cfg.imagery_fade_lag);
    let d = swap(&mut r, k);
    // The step of the swap: the new drape on top, the old one under it.
    assert_eq!(worn(&d, k), Some(dr(k, 4)), "the drape chosen is worn");
    assert_eq!(under(&d, k), [dr(k, 3)], "{RED}: the old drape is under it");
    assert_eq!(d.draw.fade, cfg.imagery_fade, "the duration goes with it");
    assert_eq!(d.stats.fading, 1);
    assert_eq!(d.stats.fades_started, 1);
    assert!(
        d.stats.fading_bytes > Bytes::ZERO,
        "the transient is counted"
    );
    assert!(
        !d.evict.contains(&dr(k, 3)),
        "{RED}: the drape under the fade is not evicted"
    );
    assert_eq!(protection(&r, dr(k, 3)), Some(Protection::Fading));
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
            assert_eq!(under(&d, k), [dr(k, 3)], "{RED}: let go early at {at:?}");
        } else {
            assert!(under(&d, k).is_empty(), "{RED}: still held at {at:?}");
            assert_eq!(d.stats.fading, 0);
            assert_eq!(d.stats.fading_bytes, Bytes::ZERO);
            assert_ne!(protection(&r, dr(k, 3)), Some(Protection::Fading));
            break;
        }
    }
}

#[test]
fn under_pressure_the_fade_gives_way_and_no_hole_is_made() {
    let mut r = Rig::interactive();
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

#[test]
fn pressure_during_a_fade_lets_the_old_drape_go_at_once() {
    let mut r = Rig::interactive();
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
    let mut r = Rig::batch();
    let k = t(5, 3, 3);
    let d = swap(&mut r, k);
    assert_eq!(worn(&d, k), Some(dr(k, 4)));
    assert_eq!(under(&d, k), [dr(k, 3)], "{RED}: one law in every mode");
}

#[test]
fn the_same_steps_decide_the_same_fades() {
    let run = || {
        let mut r = Rig::interactive();
        let k = t(5, 3, 3);
        let mut digests = vec![swap(&mut r, k).digest()];
        for _ in 0..30 {
            digests.push(r.step(&need(k, 4)).digest());
        }
        digests
    };
    assert_eq!(run(), run());
}

#[test]
fn no_fade_is_no_change_to_the_decisions() {
    // No duration and no lag: a fade is over in the step it starts, and the
    // draw set is the one of before.
    let mut cfg = Rig::interactive_config();
    cfg.imagery_fade = Micros::ZERO;
    cfg.imagery_fade_lag = Micros::ZERO;
    let mut r = Rig::new(cfg);
    let k = t(5, 3, 3);
    let d = swap(&mut r, k);
    assert!(under(&d, k).is_empty(), "nothing held without a hold");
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
    let mut r = Rig::interactive();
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
    // Gone at the hold, the children drawn all along.
    let cfg = Rig::interactive_config();
    let end = r.now.plus(cfg.imagery_fade).plus(cfg.imagery_fade_lag);
    let mut d = r.step(&n);
    while r.now <= end {
        assert_eq!(d.stats.lost, 0);
        d = r.step(&n);
    }
    assert!(
        kids.iter().all(|k| over(&d, *k).is_empty()),
        "{RED}: held past the hold"
    );
}

#[test]
fn on_a_zoom_out_the_childrens_pictures_fade_out_over_their_parent() {
    let mut r = Rig::interactive();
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
