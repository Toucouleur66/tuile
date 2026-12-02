// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The procedural sea as a budgeted resource: the vocabulary it is built on.
//! Nothing here wants a sea yet; each test pins down a piece the later
//! decisions will read, and that it leaves every existing order as it was.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::collections::BTreeSet;

use tuile_budget::{LayerId, ResourceId, TileId};

/// A few resources of `t`, of every kind — mesh, drapes, seas — and at the
/// ends of their ranges.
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
            let drape = ResourceId::drape(t, layer, level);
            out.push(drape);
            out.extend(ResourceId::sea_of(drape));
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

mod class {
    use tuile_budget::config::SEA_CEILING_PERCENT;
    use tuile_budget::{Budget, BudgetConfig, Bytes, Class, PerClass};

    /// **The sea is a class of its own, last**: index 4, after the four of
    /// before, whose indices (hashed by the digest) are unchanged. It is
    /// not ground, and it is the one optional class.
    #[test]
    fn the_sea_is_the_fifth_class_optional_and_not_ground() {
        assert_eq!(Class::ALL.len(), 5);
        for (i, c) in Class::ALL.iter().enumerate() {
            assert_eq!(c.index(), i, "{c:?} out of its slot");
        }
        assert_eq!(
            Class::ALL.map(Class::index),
            [0, 1, 2, 3, 4],
            "the four classes of before keep their indices"
        );
        assert_eq!(Class::Sea.index(), 4);
        assert!(!Class::Sea.is_ground());
        let optional: Vec<Class> = Class::ALL.into_iter().filter(|c| c.is_optional()).collect();
        assert_eq!(optional, [Class::Sea]);
        let mut p = PerClass::splat(0u32);
        p[Class::Sea] = 7;
        assert_eq!(p.0[4], 7);
        assert_eq!(p.iter().last(), Some((Class::Sea, 7)));
    }

    /// **A viewer's sea shares the scene's pool, from nothing to a fifth of
    /// the ground**: no floor, a ceiling of [`SEA_CEILING_PERCENT`] of the
    /// ground's figure, target and overflow by the same 70 % / 15 % as the
    /// other classes, four loads in flight. The other classes' numbers are
    /// those of before.
    #[test]
    fn an_interactive_sea_is_a_pool_member_with_no_floor() {
        for total in [Bytes::mib(512), Bytes::gib(2), Bytes::gib(8)] {
            let c = BudgetConfig::interactive(total);
            let ground = total.scaled(82, 100);
            let hard = ground.scaled(SEA_CEILING_PERCENT, 100);
            assert_eq!(SEA_CEILING_PERCENT, 20);
            assert!(c.pool.holds(Class::Sea));
            assert_eq!(c.pool.floor_percent[Class::Sea], 0);
            assert_eq!(c.hard_limit[Class::Sea], hard);
            assert_eq!(c.target[Class::Sea], hard.scaled(70, 100));
            assert_eq!(c.overflow[Class::Sea], hard.scaled(15, 100));
            assert_eq!(c.max_in_flight[Class::Sea], 4);
            assert_eq!(c.reserved[Class::Sea], Bytes::ZERO);
            assert_eq!(c.hard_limit[Class::TerrainMesh], ground.scaled(60, 100));
            assert_eq!(c.hard_limit[Class::Drape], ground.scaled(75, 100));
            assert_eq!(c.max_in_flight.0[..4], [16, 16, 16, 4]);
            assert!(Budget::new(c).is_ok());
        }
    }

    /// A batch's sea is unbounded like every class of a batch, eight loads
    /// in flight.
    #[test]
    fn a_batch_sea_is_unbounded() {
        let c = BudgetConfig::batch();
        assert_eq!(c.target[Class::Sea], Bytes::MAX);
        assert_eq!(c.hard_limit[Class::Sea], Bytes::MAX);
        assert_eq!(c.max_in_flight[Class::Sea], 8);
        assert!(!c.pool.holds(Class::Sea));
        assert!(Budget::new(c).is_ok());
    }
}

mod derived {
    use tuile_budget::spec::DERIVED_RESTORE;
    use tuile_budget::{Band, Class, Micros, Source, SpecKind, Specification, Tier};

    /// **A derivation is a tier of its own, between a decoded copy and a
    /// store**: no read, no decode, no upload, a GPU pass. The tiers of
    /// before keep their order.
    #[test]
    fn the_derived_tier_lies_between_decoded_and_stored() {
        assert!(Tier::Gpu < Tier::Decoded);
        assert!(Tier::Decoded < Tier::Derived);
        assert!(Tier::Derived < Tier::Stored);
        assert!(Tier::Stored < Tier::Remote);
    }

    /// The derived source is the third, after the two of before, whose
    /// indices (hashed by the digest) are unchanged.
    #[test]
    fn the_derived_source_is_appended() {
        assert_eq!(
            Source::ALL,
            [Source::Local, Source::Network, Source::Derived]
        );
        assert_eq!(
            Source::ALL.map(Source::index),
            [0, 1, 2],
            "local and network keep their indices"
        );
        assert_eq!(Source::Derived.label(), "derived");
    }

    /// **Every specification restores a derivation at about a
    /// millisecond**, a query states it and reads it back, and an override
    /// of it is read.
    #[test]
    fn every_specification_prices_a_derivation() {
        assert_eq!(DERIVED_RESTORE, Micros::from_millis(1));
        for kind in SpecKind::ALL {
            let s = Specification::of_kind(kind);
            let r = s.params.restore;
            assert_eq!(r.derived, DERIVED_RESTORE, "{kind:?}");
            assert_eq!(r.of(Tier::Derived), r.derived);
            assert!(r.of(Tier::Decoded) > Micros::ZERO);
            let q = s.to_query();
            assert!(q.contains("&restore_derived_ms=1&"), "{q}");
            assert_eq!(Specification::from_query(&q).unwrap(), s, "{kind:?}");
        }
        let s = Specification::from_query("spec=interactive&restore_derived_ms=7").unwrap();
        assert_eq!(s.params.restore.derived, Micros::from_millis(7));
        assert_eq!(s.params.restore.of(Tier::Derived), Micros::from_millis(7));
    }

    /// An optional class's band is its own, below the fine, at any level.
    #[test]
    fn a_sea_is_in_the_optional_band() {
        let s = Specification::interactive();
        for level in [0, 1, 2, 5, 9, 20] {
            assert_eq!(s.band(Class::Sea, level, Some(2)), Band::Optional);
        }
        assert_eq!(s.band(Class::Drape, 1, Some(2)), Band::Floor);
        assert!(
            Band::Floor < Band::Coarse && Band::Coarse < Band::Fine && Band::Fine < Band::Optional
        );
    }
}

mod sea {
    use tuile_budget::cost::{sea_cost, SEA_SIDE, SEA_SIDE_COARSE, SEA_SIDE_OPEN};
    use tuile_budget::{Bytes, Decisions, LayerId, ResourceId, TileId};

    /// **A drape's sea is named by its drape**: the one goes to the other
    /// and back; nothing else has a sea, or is derived from a drape.
    #[test]
    fn a_sea_and_its_drape_name_each_other() {
        let t = TileId(42);
        let drape = ResourceId::drape(t, LayerId(1).substitute(), 13);
        let sea = ResourceId::sea_of(drape).unwrap();
        assert_eq!(
            sea,
            ResourceId::Sea {
                tile: t,
                layer: LayerId(1).substitute(),
                level: 13
            }
        );
        assert_eq!(sea.sea_drape(), Some(drape));
        assert_eq!(sea.tile(), t);
        assert_eq!(sea.layer(), None, "a sea is no layer's imagery");
        assert_eq!(ResourceId::sea_of(ResourceId::Mesh(t)), None);
        assert_eq!(ResourceId::sea_of(sea), None);
        assert_eq!(drape.sea_drape(), None);
        assert_eq!(ResourceId::Mesh(t).sea_drape(), None);
    }

    /// **The sea is the last kind of resource**: after every mesh and every
    /// drape of every tile, so the order of those of before, the final
    /// tie-break of every decision, is unchanged.
    #[test]
    fn a_sea_sorts_after_every_mesh_and_drape() {
        let least = ResourceId::Sea {
            tile: TileId(0),
            layer: LayerId(0),
            level: 0,
        };
        let top_drape = ResourceId::drape(TileId(u64::MAX), LayerId(u16::MAX), u32::MAX);
        assert!(ResourceId::Mesh(TileId(u64::MAX)) < least);
        assert!(top_drape < least);
        assert_eq!(
            ResourceId::last_of(TileId(5)),
            ResourceId::Sea {
                tile: TileId(5),
                layer: LayerId(u16::MAX),
                level: u32::MAX
            }
        );
    }

    /// The digest tells a sea from its drape: a decision about the one is
    /// not one about the other.
    #[test]
    fn the_digest_tells_a_sea_from_its_drape() {
        let drape = ResourceId::drape(TileId(9), LayerId(0), 4);
        let of = |r: ResourceId| {
            let mut d = Decisions::default();
            d.evict.push(r);
            d.digest()
        };
        assert_ne!(of(drape), of(ResourceId::sea_of(drape).unwrap()));
        assert_eq!(of(drape), of(drape));
    }

    /// **A sea costs its texture and as much again while it is derived**:
    /// RGBA8, one level, nothing staged or crossing, the blocks of its side
    /// for the encode lane.
    #[test]
    fn a_sea_costs_its_side_squared() {
        assert_eq!((SEA_SIDE, SEA_SIDE_COARSE, SEA_SIDE_OPEN), (512, 256, 64));
        for (side, bytes, blocks) in [
            (SEA_SIDE, 1_048_576, 16_384),
            (SEA_SIDE_COARSE, 262_144, 4_096),
            (SEA_SIDE_OPEN, 16_384, 256),
        ] {
            let c = sea_cost(side);
            assert_eq!(c.gpu, Bytes(bytes), "{side}");
            assert_eq!(c.transient, Bytes(bytes), "{side}: the baked scratch");
            assert_eq!(c.staging, Bytes::ZERO);
            assert_eq!(c.transfer, Bytes::ZERO);
            assert_eq!(c.encode_blocks, blocks);
            assert_eq!(c.compresses_to(), None);
            assert!(!c.is_identity());
            assert!(!c.is_fallback(Bytes(bytes)), "{side}: exactly the estimate");
        }
    }
}
