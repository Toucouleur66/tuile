// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The poses beyond the present one, as the budget reads them
//! (`docs/explorations/budget-preload-by-expected-value.md` §7bis, D4–D8):
//! the geometry that turns a pose into its wants, each tile with the
//! probability that the pose draws it and when.
//!
//! - [`Source`]: where a pose comes from — the present view (protected, its
//!   own pass, never delayed by anything here), a predicted pose (an
//!   instant, a spread, a weight) or an exact path's (an instant, certain).
//! - [`p_in_view`]: the probability that a predicted pose's field holds a
//!   tile, its spread taken as independent errors per channel (the product
//!   of the marginal integrals over the tile's angular interval, Zou et al.,
//!   arXiv 1906.08575), in f64, quantised once by the caller.
//! - [`reachable_floor`]: the reachable floor's synthetic pose (D8): the
//!   ground the fastest gesture the envelope allows can uncover before a
//!   load started now lands, listed at most `G` levels under its need.
//!
//! Everything here is geometry and floats, outside the decider: the budget
//! reads only what [`tuile_budget::PoseWants`] carries, quantised.

use glam::DVec3;

use crate::budget::{Micros, CERTAIN};
use crate::math::BoundingVolume;
use crate::source::{TileId, TileTree};
use crate::traversal::{ViewState, SSE_NEAR_DEPTH};

/// One standard deviation per channel of a predicted pose, in the frame of
/// the present pose: ground east and north (m), the log of the height, the
/// heading and the pitch (rad) — the camera's motion model's five channels
/// (`docs/explorations/camera-forecast-trait.md` §1.2). All zero: exact.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Spread {
    pub east_m: f32,
    pub north_m: f32,
    pub log_height: f32,
    pub heading_rad: f32,
    pub pitch_rad: f32,
}

impl Spread {
    /// Whether it says nothing is uncertain.
    pub fn is_exact(&self) -> bool {
        [
            self.east_m,
            self.north_m,
            self.log_height,
            self.heading_rad,
            self.pitch_rad,
        ]
        .iter()
        .all(|v| !v.is_finite() || *v <= 0.0)
    }

    /// The angular spread, radians, a height `h` above the ground: heading
    /// and pitch with the ground's spread brought to an angle at the
    /// nearest distance there is, the height (an upper bound).
    pub fn angular(&self, h: f64) -> f64 {
        let ground = f64::from(self.east_m).hypot(f64::from(self.north_m)) / h.max(1.0);
        let (y, p) = (f64::from(self.heading_rad), f64::from(self.pitch_rad));
        (y * y + p * p + ground * ground).sqrt()
    }
}

/// The gesture a predicted pose stands for, from the present camera: the
/// motion the forecast carries on (its mean), or one of the moves a hand
/// can make — a zoom in or out, a turn, a tilt, a pan — at an amplitude
/// (`tuile_camera::predict`'s fan). Each move's pose sees other levels
/// than the drawn one: a zoom out the coarser ground, a zoom in the
/// finer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Motion {
    /// The forecast's mean: the motion under way carried on.
    #[default]
    Mean,
    ZoomIn,
    ZoomOut,
    TurnLeft,
    TurnRight,
    TiltUp,
    TiltDown,
    PanForward,
    PanBack,
    PanLeft,
    PanRight,
    /// The camera held where it is: the present pose at a later instant.
    Hold,
    /// Several moves at once (the forecast's `a+b`).
    Combo,
}

impl Motion {
    /// Every motion, in order.
    pub const ALL: [Motion; 13] = [
        Motion::Mean,
        Motion::ZoomIn,
        Motion::ZoomOut,
        Motion::TurnLeft,
        Motion::TurnRight,
        Motion::TiltUp,
        Motion::TiltDown,
        Motion::PanForward,
        Motion::PanBack,
        Motion::PanLeft,
        Motion::PanRight,
        Motion::Hold,
        Motion::Combo,
    ];

    /// Its label in a report.
    pub fn label(self) -> &'static str {
        match self {
            Motion::Mean => "mean",
            Motion::ZoomIn => "zoom_in",
            Motion::ZoomOut => "zoom_out",
            Motion::TurnLeft => "turn_left",
            Motion::TurnRight => "turn_right",
            Motion::TiltUp => "tilt_up",
            Motion::TiltDown => "tilt_down",
            Motion::PanForward => "pan_forward",
            Motion::PanBack => "pan_back",
            Motion::PanLeft => "pan_left",
            Motion::PanRight => "pan_right",
            Motion::Hold => "hold",
            Motion::Combo => "combo",
        }
    }

    /// Its code on a wire.
    pub fn code(self) -> u8 {
        match self {
            Motion::Mean => 0,
            Motion::ZoomIn => 1,
            Motion::ZoomOut => 2,
            Motion::TurnLeft => 3,
            Motion::TurnRight => 4,
            Motion::TiltUp => 5,
            Motion::TiltDown => 6,
            Motion::PanForward => 7,
            Motion::PanBack => 8,
            Motion::PanLeft => 9,
            Motion::PanRight => 10,
            Motion::Hold => 11,
            Motion::Combo => 12,
        }
    }

    /// The motion of a forecast's label: one of [`Motion::label`]'s, a
    /// combination (`a+b`) as [`Motion::Combo`], anything else the mean.
    pub fn of_label(label: &str) -> Motion {
        if label.contains('+') {
            return Motion::Combo;
        }
        Motion::ALL
            .into_iter()
            .find(|m| m.label() == label)
            .unwrap_or_default()
    }

    /// The motion of a wire code; an unknown code is the mean.
    pub fn of_code(c: u8) -> Motion {
        Motion::ALL
            .into_iter()
            .find(|m| m.code() == c)
            .unwrap_or_default()
    }
}

/// Where a pose comes from (D4).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Source {
    /// The view displayed now: protected — its pass is separate and first,
    /// its wants are never delayed, evicted or coarsened by a candidate.
    Present,
    /// A pose the camera's forecast predicts, due `at` from now: the
    /// gesture it stands for and that gesture's amplitude (log-height for
    /// a zoom, radians for a turn or a tilt), its spread, and its weight,
    /// thousandths: how likely that gesture is from the present camera,
    /// given how it moves.
    Predicted {
        at: Micros,
        motion: Motion,
        amplitude: f32,
        spread: Spread,
        weight_permille: u16,
    },
    /// A pose of an exact path (a film's frame, a glide, a replay), due
    /// `at` from now: certain, no spread, nothing speculated.
    Exact { at: Micros },
}

/// How many standard deviations a predicted pose's frustum is widened by:
/// `Φ⁻¹(1 − p_min)` for the specification's value floor `p_min` = 1 %
/// (a tile under it would be let go as soon as it landed, law 7).
pub const SPREAD_Z: f64 = 2.326;

/// A predicted pose as the present view's one pass carries it
/// ([`crate::traversal::traverse_ahead`]): its mean `view`, its field
/// widened by [`SPREAD_Z`] deviations of its angular spread, `height`
/// above the ground.
pub fn envelope(view: &ViewState, spread: &Spread, height: f64) -> crate::traversal::Envelope {
    let widen = SPREAD_Z * spread.angular(height.max(1.0));
    crate::traversal::Envelope {
        view: *view,
        widen_rad: if widen.is_finite() {
            widen.max(0.0)
        } else {
            0.0
        },
    }
}

/// The standard normal's distribution function.
fn phi(x: f64) -> f64 {
    0.5 * libm::erfc(-x / std::f64::consts::SQRT_2)
}

/// The probability that an error of standard deviation `s` around `delta`
/// lands within `[−a, a]`.
fn within(a: f64, delta: f64, s: f64) -> f64 {
    if s <= 0.0 || !s.is_finite() {
        return if delta.abs() <= a { 1.0 } else { 0.0 };
    }
    (phi((a - delta) / s) - phi((-a - delta) / s)).clamp(0.0, 1.0)
}

/// The probability that `view`, its pose uncertain by `spread`, holds
/// `volume` in its field (§2.3 of the design): the product of the marginal
/// probabilities in heading and in pitch that the tile's angular interval
/// meets the screen's, each a difference of the normal's distribution.
/// `height` is the eye's height above the ground (the ground spread's
/// lever). Linearised to first order; a volume the eye is inside is
/// always in view.
pub fn p_in_view(view: &ViewState, spread: &Spread, volume: &BoundingVolume, height: f64) -> f64 {
    let (centre, radius) = volume.bounding_sphere();
    Field::of(view, spread, height).p(centre, radius)
}

/// A pose's field as [`p_in_view`] reads it, what does not depend on the
/// tile computed once: its frame, its half angles, its spreads.
#[derive(Clone, Copy, Debug)]
pub struct Field {
    eye: DVec3,
    f: DVec3,
    r: DVec3,
    u: DVec3,
    /// The frame is degenerate: every tile is in view.
    flat: bool,
    hh: f64,
    vh: f64,
    ground: f64,
    heading: f64,
    pitch: f64,
    sigma_h: f64,
}

impl Field {
    /// `view`'s field, uncertain by `spread`, `height` above the ground.
    pub fn of(view: &ViewState, spread: &Spread, height: f64) -> Field {
        let f = view.direction();
        let r = f.cross(view.up()).normalize_or_zero();
        let u = r.cross(f).normalize_or_zero();
        let (hh, vh) = view.half_angles();
        Field {
            eye: view.position(),
            f,
            r,
            u,
            flat: r == DVec3::ZERO || u == DVec3::ZERO,
            hh,
            vh,
            ground: f64::from(spread.east_m).hypot(f64::from(spread.north_m)),
            heading: f64::from(spread.heading_rad),
            pitch: f64::from(spread.pitch_rad),
            sigma_h: height.max(1.0) * f64::from(spread.log_height),
        }
    }

    /// The probability it holds the sphere of `centre` and `radius`.
    pub fn p(&self, centre: DVec3, radius: f64) -> f64 {
        let to = centre - self.eye;
        let d = to.length();
        if d <= radius || d <= 1e-9 || self.flat {
            return 1.0;
        }
        let (x, y, z) = (to.dot(self.r), to.dot(self.u), to.dot(self.f));
        let yaw = libm::atan2(x, z);
        let pitch = libm::atan2(y, x.hypot(z));
        let alpha = libm::asin((radius / d).min(1.0));
        let s_yaw = (self.heading.powi(2) + (self.ground / d).powi(2)).sqrt();
        let s_pitch = (self.pitch.powi(2) + (self.sigma_h * libm::cos(pitch) / d).powi(2)).sqrt();
        within(self.hh + alpha, yaw, s_yaw) * within(self.vh + alpha, pitch, s_pitch)
    }
}

/// A probability as the budget reads it: [`CERTAIN`] units, rounded.
pub fn quantised(p: f64) -> u16 {
    let p = if p.is_finite() {
        p.clamp(0.0, 1.0)
    } else {
        0.0
    };
    // In range by the clamp.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let q = (p * f64::from(CERTAIN)).round() as u16;
    q
}

/// A predicted pose as its wants are read: its mean view, its spread, its
/// weight, when it is due.
#[derive(Clone, Copy, Debug)]
pub struct PredictedPose {
    pub view: ViewState,
    pub spread: Spread,
    pub weight_permille: u16,
    pub due: Micros,
}

/// The predicted poses' wants, from what the present pass listed for their
/// envelopes ([`crate::traversal::AheadNeeds`]; bit `k`, `poses[k]`): each
/// tile pose `k` lists, due when it is, with its weight times the chance
/// its field holds the tile ([`p_in_view`], on the volume the pass priced
/// it on), quantised; a tile of no chance is not listed.
///
/// In one sweep of the tiles, each pose's field prepared once; the tiles
/// listed on one volume (a chosen tile's children, on their parent's) are
/// priced once a pose.
pub fn predicted_wants(
    needs: &crate::traversal::AheadNeeds,
    poses: &[PredictedPose],
) -> Vec<Vec<(TileId, u16, Micros)>> {
    let poses = &poses[..poses.len().min(crate::traversal::MAX_AHEAD_VIEWS)];
    let fields: Vec<(Field, f64)> = poses
        .iter()
        .map(|p| {
            let height = crate::geo::ecef_to_geodetic(p.view.position()).height;
            (
                Field::of(&p.view, &p.spread, height),
                f64::from(p.weight_permille.min(1_000)) / 1_000.0,
            )
        })
        .collect();
    let all = if poses.len() >= 64 {
        u64::MAX
    } else {
        (1u64 << poses.len()) - 1
    };
    let mut wants: Vec<Vec<(TileId, u16, Micros)>> = vec![Vec::new(); poses.len()];
    // The last volume priced, and each pose's quantised chance on it.
    let mut last: Option<TileId> = None;
    let mut priced = vec![None::<u16>; poses.len()];
    for t in &needs.tiles {
        let mut bits = t.envelopes & all;
        if bits == 0 {
            continue;
        }
        if last != Some(t.on) {
            last = Some(t.on);
            priced.fill(None);
        }
        let mut sphere = None;
        while bits != 0 {
            let k = bits.trailing_zeros() as usize;
            bits &= bits - 1;
            let q = *priced[k].get_or_insert_with(|| {
                let (centre, radius) = *sphere.get_or_insert_with(|| t.volume.bounding_sphere());
                let (field, weight) = &fields[k];
                quantised(weight * field.p(centre, radius))
            });
            if q > 0 {
                wants[k].push((t.tile, q, poses[k].due));
            }
        }
    }
    wants
}

/// What the reachable floor is listed for
/// (`docs/explorations/budget-preload-by-expected-value.md` §2.2 b).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reachable {
    /// `G`: how many levels under its need the uncovered ground may be.
    pub gap_levels: u32,
    /// `v_pan · T_exp`, metres: how far the fastest pan carries the eye
    /// before a load started at its start lands.
    pub reach_m: f64,
    /// `n`: the finest level the present view draws the ground at; no
    /// level finer is listed (a zoom in is the forecast's).
    pub need_level: u32,
    /// The pinned floor's last level: what is always there, not listed.
    pub floor_level: Option<u32>,
    /// The walk's bound, tiles visited; past it the walk is dropped whole.
    pub max_visits: u32,
    /// How many tiles the device has room to keep ahead of the view
    /// (`Budget::reach_room`): the list stops there, the tiles whose
    /// absence would show most first.
    pub max_tiles: u32,
}

/// A tile the reachable floor's walk has yet to list: `key` is how many
/// times over the threshold the least of its ancestors' errors is — the
/// largest `2^G` it is still listed under. The heap gives the largest key
/// first; at equal keys the coarser tile, then the smaller id.
struct Next {
    key: f64,
    level: u32,
    tile: TileId,
}

impl Ord for Next {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        self.key
            .total_cmp(&o.key)
            .then(o.level.cmp(&self.level))
            .then(o.tile.cmp(&self.tile))
    }
}

impl PartialOrd for Next {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}

impl PartialEq for Next {
    fn eq(&self, o: &Self) -> bool {
        self.cmp(o) == std::cmp::Ordering::Equal
    }
}

impl Eq for Next {}

/// The reachable floor's tiles (§2.2 b, D8): every ground tile of a level
/// between the pinned floor and the present need `n` that some pose
/// within the envelope — the eye carried `reach_m` over the ground, any
/// heading, any pitch — wants at least `G` levels coarser than its need.
/// It is the traversal's own refinement rule, isotropic (rotations are
/// free), the distance shortened by the reach and the threshold raised
/// `2^G` times: a tile's children are listed when its error at
/// `max(d − reach, near)` exceeds `τ · 2^G`. Whatever pose the gesture
/// reaches then finds the ground under it at most `G` levels under its
/// need. A tile whose volume is a guess (`TileTree::volume_guess`) is
/// priced at its least error, as the traversal prices it: nothing waits for
/// an ancestor to land.
///
/// The list is no longer than the device has room for (`max_tiles`). It is
/// then the same list under a larger gap: the tiles are taken in the order
/// of the largest `2^G` each is still listed under — how many times its
/// ancestors' errors exceed the threshold, the least of them — so the room
/// ends at one gap for every pose of the envelope, the smallest the device
/// can hold, and not at a level. With room for exactly the list of a gap
/// `G' > G`, it is that list.
///
/// Returns the tiles in that order (a tile after its ancestors), whether
/// the bound on visits cut the walk (then nothing is to be used of it),
/// and the gap the list ends at, in levels: `G` with room for all of it,
/// more where the room ended it sooner.
pub fn reachable_floor(
    tree: &dyn TileTree,
    view: &ViewState,
    tau: f64,
    r: &Reachable,
) -> (Vec<TileId>, bool, f64) {
    listed_within(tree, view, tau, r, &|t| {
        tree.mesh_class(t).is_ground().then_some(r.need_level)
    })
}

/// The camera's reach ([`tuile_budget::NeedSet::reach`]): what some pose
/// within the envelope — the eye carried `reach_m` over the ground, any
/// heading, any pitch — draws at its own level, of every source of the
/// scene the view draws. The reachable floor's rule at no gap and with no
/// bound of room, each source refined no finer than the present view
/// draws it (`finest`, by tile; `None`: a source the view draws nothing
/// of, not listed) — a zoom in is the forecast's. The pinned floor is not
/// listed: it is always there.
///
/// Returns the tiles, a tile after its ancestors, and whether the bound on
/// visits cut the walk (then nothing is to be used of it).
pub fn within_reach(
    tree: &dyn TileTree,
    view: &ViewState,
    tau: f64,
    reach_m: f64,
    floor_level: Option<u32>,
    max_visits: u32,
    finest: &dyn Fn(TileId) -> Option<u32>,
) -> (Vec<TileId>, bool) {
    let whole = Reachable {
        gap_levels: 0,
        reach_m,
        need_level: 0,
        floor_level,
        max_visits,
        max_tiles: u32::MAX,
    };
    let (tiles, cut, _) = listed_within(tree, view, tau, &whole, finest);
    (tiles, cut)
}

/// The walk of [`reachable_floor`] and [`within_reach`]: the tiles of the
/// sources `finest` lists, each no finer than the level it gives.
fn listed_within(
    tree: &dyn TileTree,
    view: &ViewState,
    tau: f64,
    r: &Reachable,
    finest: &dyn Fn(TileId) -> Option<u32>,
) -> (Vec<TileId>, bool, f64) {
    let mut out = Vec::new();
    let mut heap: std::collections::BinaryHeap<Next> = tree
        .roots()
        .into_iter()
        .filter(|t| finest(*t).is_some())
        .map(|t| Next {
            key: f64::INFINITY,
            level: tree.level(t),
            tile: t,
        })
        .collect();
    let coarser = f64::from(1u32 << r.gap_levels.min(16));
    let eye = view.position();
    let room = r.max_tiles as usize;
    let mut gap = f64::from(r.gap_levels);
    let mut visits = 0u32;
    while let Some(Next {
        key,
        level,
        tile: t,
    }) = heap.pop()
    {
        visits = visits.saturating_add(1);
        if visits > r.max_visits {
            return (Vec::new(), true, gap);
        }
        let props = tree.properties(t);
        // The pinned floor is the ground's: always there, not listed.
        let pinned = tree.mesh_class(t).is_ground() && r.floor_level.is_some_and(|p| level <= p);
        if props.has_content && !pinned {
            if out.len() >= room {
                // Every tile left is listed under no larger a gap.
                gap = key.log2().clamp(gap, 31.0);
                break;
            }
            out.push(t);
        }
        if finest(t).is_none_or(|n| level >= n) {
            continue;
        }
        // A guessed volume on its least error (`TileTree::volume_guess`):
        // listed past where the ground under the guess is too coarse
        // whatever it turns out to be, without waiting for it to land.
        let guess = tree.volume_guess(t).unwrap_or(0.0);
        let d =
            (props.bounding_volume.distance_to_point(eye) - r.reach_m + guess).max(SSE_NEAR_DEPTH);
        let sse = view.screen_space_error(props.geometric_error, d);
        let over = sse / (tau * tree.sse_factor(t));
        if over > coarser {
            let key = key.min(over);
            heap.extend(
                tree.children(t)
                    .into_iter()
                    .filter(|c| finest(*c).is_some())
                    .map(|c| Next {
                        key,
                        level: tree.level(c),
                        tile: c,
                    }),
            );
        }
    }
    (out, false, gap)
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::DVec2;

    fn view() -> ViewState {
        ViewState::perspective(
            DVec3::ZERO,
            DVec3::NEG_Z,
            DVec3::Y,
            DVec2::new(1920.0, 1080.0),
            60f64.to_radians(),
        )
    }

    fn ball(at: DVec3, radius: f64) -> BoundingVolume {
        BoundingVolume::Sphere(crate::math::Sphere { center: at, radius })
    }

    /// A flat quadtree of side 2²⁰ m in the plane `z = 0`, level `l`'s
    /// tiles `2²⁰⁻ˡ` m wide, their geometric error a 64th of their side.
    struct Plane;

    const SIDE: f64 = 1_048_576.0;

    fn id(l: u32, x: u64, y: u64) -> TileId {
        TileId(u64::from(l) << 48 | x << 24 | y)
    }

    fn coord(t: TileId) -> (u32, u64, u64) {
        ((t.0 >> 48) as u32, (t.0 >> 24) & 0xff_ffff, t.0 & 0xff_ffff)
    }

    impl TileTree for Plane {
        fn roots(&self) -> Vec<TileId> {
            vec![id(0, 0, 0)]
        }
        fn children(&self, t: TileId) -> Vec<TileId> {
            let (l, x, y) = coord(t);
            if l >= 20 {
                return Vec::new();
            }
            (0..4)
                .map(|k| id(l + 1, 2 * x + (k & 1), 2 * y + (k >> 1)))
                .collect()
        }
        fn parent(&self, t: TileId) -> Option<TileId> {
            let (l, x, y) = coord(t);
            (l > 0).then(|| id(l - 1, x / 2, y / 2))
        }
        fn level(&self, t: TileId) -> u32 {
            coord(t).0
        }
        fn properties(&self, t: TileId) -> crate::source::TileProperties {
            let (l, x, y) = coord(t);
            let w = SIDE / f64::from(1u32 << l);
            let c = DVec3::new((x as f64 + 0.5) * w, (y as f64 + 0.5) * w, 0.0);
            crate::source::TileProperties {
                bounding_volume: ball(c, w * std::f64::consts::FRAC_1_SQRT_2),
                geometric_error: w / 64.0,
                refine: crate::source::Refine::Replace,
                has_content: true,
            }
        }
    }

    fn above(h: f64) -> ViewState {
        ViewState::perspective(
            DVec3::new(SIDE / 2.0 + 1.0, SIDE / 2.0 + 1.0, h),
            DVec3::NEG_Z,
            DVec3::Y,
            DVec2::new(1920.0, 1080.0),
            60f64.to_radians(),
        )
    }

    fn walk(reach_m: f64, gap: u32, max_visits: u32) -> (Vec<TileId>, bool) {
        walk_in(reach_m, gap, max_visits, u32::MAX)
    }

    /// [`walk`], on a device with room for `max_tiles`.
    fn walk_in(reach_m: f64, gap: u32, max_visits: u32, max_tiles: u32) -> (Vec<TileId>, bool) {
        let r = Reachable {
            gap_levels: gap,
            reach_m,
            need_level: 14,
            floor_level: Some(2),
            max_visits,
            max_tiles,
        };
        let (tiles, cut, _) = reachable_floor(&Plane, &above(2_000.0), 2.0, &r);
        (tiles, cut)
    }

    /// The gap the list ends at, with room for `max_tiles`.
    fn gap_in(max_tiles: u32) -> f64 {
        let r = Reachable {
            gap_levels: 1,
            reach_m: 6_000.0,
            need_level: 14,
            floor_level: Some(2),
            max_visits: 100_000,
            max_tiles,
        };
        reachable_floor(&Plane, &above(2_000.0), 2.0, &r).2
    }

    /// The reachable floor is no longer than the device has room for, and
    /// the room ends at one gap for every pose, not at a level: with room
    /// for exactly a larger gap's list it is that list, between two gaps'
    /// it lies between them, a tile is never listed without its listed
    /// ancestors, more room lists every tile less room did, and none lists
    /// nothing. Red with the list left whole, and with the levels taken
    /// whole, coarsest first.
    #[test]
    fn the_reachable_floor_stops_at_the_gap_the_room_allows() {
        let set =
            |v: &[TileId]| -> std::collections::BTreeSet<TileId> { v.iter().copied().collect() };
        let whole = walk(6_000.0, 1, 100_000).0;
        let gap2 = walk(6_000.0, 2, 100_000).0;
        let gap3 = walk(6_000.0, 3, 100_000).0;
        assert!(gap3.len() < gap2.len() && gap2.len() < whole.len());
        let cut = |room: usize| walk_in(6_000.0, 1, 100_000, room as u32).0;
        assert_eq!(
            set(&cut(gap2.len())),
            set(&gap2),
            "the room of gap 2 lists gap 2"
        );
        assert_eq!(
            set(&cut(gap3.len())),
            set(&gap3),
            "the room of gap 3 lists gap 3"
        );
        assert_eq!(set(&cut(whole.len())), set(&whole));
        assert_eq!(
            set(&cut(usize::MAX >> 40)),
            set(&whole),
            "room to spare lists no more"
        );
        let between = set(&cut((gap2.len() + gap3.len()) / 2));
        assert!(set(&gap3).is_subset(&between) && between.is_subset(&set(&gap2)));
        let mut last = std::collections::BTreeSet::new();
        for room in [
            0,
            1,
            7,
            gap3.len() / 2,
            gap3.len() + 5,
            gap2.len() + 11,
            whole.len() - 1,
        ] {
            let listed = cut(room);
            assert_eq!(listed.len(), room, "the room is used, and no more");
            for (i, t) in listed.iter().enumerate() {
                let (l, x, y) = coord(*t);
                if l > 3 {
                    let parent = id(l - 1, x / 2, y / 2);
                    assert!(
                        listed[..i].contains(&parent),
                        "a tile listed before its parent"
                    );
                }
            }
            let listed = set(&listed);
            assert!(last.is_subset(&listed), "more room dropped a tile");
            last = listed;
        }
        // The gap it reports: the specification's with room for all, and
        // between two gaps' lists, between the two.
        assert_eq!(gap_in(u32::MAX), 1.0);
        let mid = gap_in(((gap2.len() + gap3.len()) / 2) as u32);
        assert!((2.0..=3.0).contains(&mid), "{mid} levels");
        assert!(gap_in((gap3.len() / 2) as u32) >= 3.0);
    }

    /// [`Plane`] twice: the ground, and a tileset of its own source (tag 1,
    /// its meshes 3D Tiles') laid over it.
    struct Scene;

    fn tileset(t: TileId) -> TileId {
        t.with_tag(1)
    }

    impl TileTree for Scene {
        fn roots(&self) -> Vec<TileId> {
            vec![id(0, 0, 0), tileset(id(0, 0, 0))]
        }
        fn children(&self, t: TileId) -> Vec<TileId> {
            let children = Plane.children(t.payload());
            children.into_iter().map(|c| c.with_tag(t.tag())).collect()
        }
        fn parent(&self, t: TileId) -> Option<TileId> {
            Plane.parent(t.payload()).map(|p| p.with_tag(t.tag()))
        }
        fn level(&self, t: TileId) -> u32 {
            Plane.level(t.payload())
        }
        fn properties(&self, t: TileId) -> crate::source::TileProperties {
            Plane.properties(t.payload())
        }
        fn mesh_class(&self, t: TileId) -> crate::budget::Class {
            match t.tag() {
                0 => crate::budget::Class::TerrainMesh,
                _ => crate::budget::Class::Tiles3dMesh,
            }
        }
    }

    /// The camera's reach lists every source the view draws, each no finer
    /// than the view draws it: the ground as the reachable floor's rule
    /// lists it at no gap; a tileset beside it, its coarse tiles too (the
    /// pinned floor is the ground's); and nothing of a source the view
    /// draws nothing of. Red with the ground alone walked, with the floor
    /// held against every source, and with one level for all of them.
    #[test]
    fn the_reach_lists_every_source_the_view_draws() {
        let set =
            |v: Vec<TileId>| -> std::collections::BTreeSet<TileId> { v.into_iter().collect() };
        let reach = |city: Option<u32>| {
            let (tiles, cut) = within_reach(
                &Scene,
                &above(2_000.0),
                2.0,
                6_000.0,
                Some(2),
                1_000_000,
                &|t| match t.tag() {
                    0 => Some(14),
                    _ => city,
                },
            );
            assert!(!cut);
            set(tiles)
        };
        let ground = set(reachable_floor(
            &Plane,
            &above(2_000.0),
            2.0,
            &Reachable {
                gap_levels: 0,
                reach_m: 6_000.0,
                need_level: 14,
                floor_level: Some(2),
                max_visits: 1_000_000,
                max_tiles: u32::MAX,
            },
        )
        .0);
        assert!(!ground.is_empty());
        assert_eq!(
            reach(None),
            ground,
            "the ground alone, as its floor lists it"
        );
        let both = reach(Some(9));
        let (of_ground, of_city): (Vec<TileId>, Vec<TileId>) =
            both.iter().copied().partition(|t| t.tag() == 0);
        assert_eq!(set(of_ground), ground, "the ground is listed as before");
        let levels: Vec<u32> = of_city.iter().map(|t| coord(t.payload()).0).collect();
        assert_eq!(levels.iter().min(), Some(&0), "the tileset from its root");
        assert_eq!(
            levels.iter().max(),
            Some(&9),
            "no finer than the view draws it"
        );
        // What the same poses draw of it: the ground's own tiles of those
        // levels, the pinned ones too.
        for t in &of_city {
            let l = coord(t.payload()).0;
            assert!(
                l <= 2 || ground.contains(&t.payload()),
                "{t:?} out of the reach"
            );
        }
        assert_eq!(
            of_city.iter().filter(|t| coord(t.payload()).0 > 2).count(),
            ground.iter().filter(|t| coord(**t).0 <= 9).count(),
            "every tile of the reach, of both sources"
        );
    }

    /// The reachable floor (D8): above the pinned floor and never finer
    /// than the present need; a farther reach uncovers more ground (every
    /// tile the shorter one lists, and more); a larger gap lists it
    /// coarser (fewer tiles); cut at its bound, nothing is used of it.
    #[test]
    fn the_reachable_floor_follows_the_envelope_and_its_bound() {
        let (near, cut) = walk(0.0, 1, 100_000);
        assert!(!cut && !near.is_empty());
        for t in &near {
            let l = coord(*t).0;
            assert!(l > 2 && l <= 14, "level {l} listed");
        }
        let (far, _) = walk(6_000.0, 1, 100_000);
        let far_set: std::collections::BTreeSet<TileId> = far.iter().copied().collect();
        assert!(
            near.iter().all(|t| far_set.contains(t)),
            "a farther reach dropped a tile"
        );
        assert!(far.len() > near.len(), "{} vs {}", far.len(), near.len());
        let (coarse, _) = walk(6_000.0, 3, 100_000);
        assert!(
            coarse.len() < far.len(),
            "{} vs {}",
            coarse.len(),
            far.len()
        );
        // A larger gap stops refining sooner: every tile it lists, the
        // smaller one lists too (under the eye both reach the need's level).
        assert!(
            coarse.iter().all(|t| far_set.contains(t)),
            "a larger gap listed a tile the smaller did not"
        );
        assert_eq!(walk(6_000.0, 1, 10), (Vec::new(), true));
    }

    /// A pose's wants are the tiles its own bit marks, each at its weight
    /// times the chance its field holds it: a tile out of an exact pose's
    /// field is not listed, one of another pose's bit neither; tiles listed
    /// on one volume are priced alike, a tile on its own volume apart.
    #[test]
    fn a_pose_wants_the_tiles_of_its_own_bit_at_their_chance() {
        use crate::traversal::{AheadNeeds, AheadTile};
        let tile = |id: u64, on: u64, envelopes: u64, at: DVec3| AheadTile {
            tile: TileId(id),
            on: TileId(on),
            frames: 0,
            envelopes,
            volume: ball(at, 10.0),
        };
        let ahead = DVec3::new(0.0, 0.0, -1_000.0);
        let aside = DVec3::new(300.0, 0.0, -1_000.0);
        let behind = DVec3::new(0.0, 0.0, 1_000.0);
        let needs = AheadNeeds {
            tiles: vec![
                tile(1, 9, 0b01, ahead),
                tile(2, 2, 0b10, ahead),
                tile(3, 9, 0b11, ahead),
                tile(4, 4, 0b01, behind),
                tile(5, 5, 0b10, aside),
            ],
            ..AheadNeeds::default()
        };
        let due = Micros(500_000);
        let pose = |w: u16, spread: Spread| PredictedPose {
            view: view(),
            spread,
            weight_permille: w,
            due,
        };
        let spread = Spread {
            heading_rad: 0.2,
            ..Spread::default()
        };
        let wants = predicted_wants(&needs, &[pose(500, Spread::default()), pose(1000, spread)]);
        let half = quantised(0.5);
        assert_eq!(
            wants[0],
            vec![(TileId(1), half, due), (TileId(3), half, due)]
        );
        let on = |at: DVec3| quantised(p_in_view(&view(), &spread, &ball(at, 10.0), 0.0));
        assert!(on(aside) < on(ahead));
        assert_eq!(
            wants[1],
            vec![
                (TileId(2), on(ahead), due),
                (TileId(3), on(ahead), due),
                (TileId(5), on(aside), due)
            ]
        );
    }

    /// Exact, the probability is the field's indicator; a spread makes the
    /// edge soft, a tile dead ahead likelier than one at the edge, one
    /// behind all but impossible.
    #[test]
    fn the_field_s_probability_follows_the_spread() {
        let v = view();
        let ahead = ball(DVec3::new(0.0, 0.0, -1_000.0), 10.0);
        let edge = ball(DVec3::new(1_100.0, 0.0, -1_000.0), 10.0);
        let behind = ball(DVec3::new(0.0, 0.0, 1_000.0), 10.0);
        let exact = Spread::default();
        assert_eq!(p_in_view(&v, &exact, &ahead, 100.0), 1.0);
        assert_eq!(p_in_view(&v, &exact, &behind, 100.0), 0.0);
        let s = Spread {
            heading_rad: 0.3,
            pitch_rad: 0.1,
            ..Spread::default()
        };
        let (a, e, b) = (
            p_in_view(&v, &s, &ahead, 100.0),
            p_in_view(&v, &s, &edge, 100.0),
            p_in_view(&v, &s, &behind, 100.0),
        );
        assert!(a > e && e > b, "{a} {e} {b}");
        assert!(e > 0.05 && e < 0.95, "{e}: soft at the edge");
        assert!(b < 1e-6, "{b}");
    }
}
