// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The procedural sea as a budgeted resource: the vocabulary it is built on.
//! Nothing here wants a sea yet; each test pins down a piece the later
//! decisions will read, and that it leaves every existing order as it was.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::collections::BTreeSet;

use tuile_budget::{LayerId, ResourceId, TileId};

/// A few resources of `t`, of every kind and at the ends of their ranges.
fn resources_of(t: TileId) -> Vec<ResourceId> {
    let mut out = vec![ResourceId::Mesh(t)];
    for layer in [
        LayerId(0),
        LayerId(0).substitute(),
        LayerId(3),
        LayerId(0x7FFF),
        LayerId(0x7FFF).substitute(),
    ] {
        for level in [0, 7, u32::MAX] {
            out.push(ResourceId::drape(t, layer, level));
        }
    }
    out
}

/// **`last_of` is the greatest resource of its tile**: every resource of
/// `t` lies between its mesh and it, and a range over a map ordered by tile
/// first holds exactly `t`'s resources, none of its neighbours'.
#[test]
fn last_of_bounds_every_resource_of_its_tile() {
    let tiles = [TileId(0), TileId(41), TileId(42), TileId(u64::MAX)];
    for t in tiles {
        let last = ResourceId::last_of(t);
        assert_eq!(last.tile(), t);
        for r in resources_of(t) {
            assert!(
                ResourceId::Mesh(t) <= r && r <= last,
                "{r:?} out of {t:?}'s range"
            );
        }
    }
    let all: BTreeSet<(TileId, ResourceId)> = tiles
        .iter()
        .flat_map(|&t| resources_of(t).into_iter().map(move |r| (t, r)))
        .collect();
    for t in tiles {
        let lo = (t, ResourceId::Mesh(t));
        let hi = (t, ResourceId::last_of(t));
        let got: BTreeSet<ResourceId> = all.range(lo..=hi).map(|(_, r)| *r).collect();
        let want: BTreeSet<ResourceId> = resources_of(t).into_iter().collect();
        assert_eq!(got, want, "{t:?}'s range");
    }
}

/// The last resource of the last tile is the greatest resource of all: the
/// end of a range over every resource.
#[test]
fn last_of_the_last_tile_is_the_greatest_resource() {
    let top = ResourceId::last_of(TileId(u64::MAX));
    for t in [TileId(0), TileId(42), TileId(u64::MAX)] {
        for r in resources_of(t) {
            assert!(r <= top, "{r:?} above {top:?}");
        }
    }
}
