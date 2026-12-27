// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The sun's view of a frame: the orthographic projection its shadow map
//! is drawn through, fitted to the ground the frame can show a shadow on.
//! Shared by every renderer that draws the sun's map — the film's and the
//! viewer's — so that both cut it on the same grid and reach as far.

use glam::{DVec3, Mat4, Vec3};

/// The sun's view of one frame: an orthographic projection down the sun's
/// rays over the ground the frame shows, as far as its shadows reach.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SunView {
    /// Eye-relative world to the map's clip space, depth 0 nearest the sun.
    pub view_proj: Mat4,
    /// A texel of the map on a plane facing the sun, in metres.
    pub texel: f32,
    /// How far from the eye shadows are drawn, in metres: past it the
    /// ground is lit, and they fade out towards it.
    pub reach: f32,
    /// From the map's near plane to its far one, down the sun's rays, in
    /// metres: what turns a difference of depth into a distance.
    pub depth: f32,
}

/// How many maps of the sun a viewer's frame draws, each over more ground
/// than the one before at the same number of texels ([`map_reaches`]).
pub const SUN_MAPS: usize = 3;

/// How far shadows reach for an eye `height` metres over the ground (the
/// viewer) or the ellipsoid (a film, which does not know its ground): this
/// many times its height, and four kilometres at the least. A film's
/// frame draws tiles all the way round the Earth, coarser with distance;
/// a map that held them all would spend a texel on kilometres of ground.
/// Shadows are drawn where they can be seen for what they are.
pub fn shadow_reach(height: f64) -> f64 {
    (16.0 * height).clamp(4_000.0, 400_000.0)
}

/// The depth the relief that casts is priced at for a viewer's map
/// ([`crate::traversal::Casting::priced_at`]), for an eye `height` metres
/// over its ground. A level changed by the eye's approach moves a ridge by
/// metres, and its shadow, under a low sun, by ten times that in one frame.
/// Held in steps, each twice as high, so that a climb
/// changes it at most once a doubling.
pub fn casters_priced_at(height: f64) -> f64 {
    let step = libm::floor(libm::log2((height / 2_000.0).max(1.0)));
    CASTERS_PRICED_AT_M * libm::exp2(step)
}

/// [`casters_priced_at`], near the ground.
const CASTERS_PRICED_AT_M: f64 = 12_000.0;

/// How far each of a frame's [`SUN_MAPS`] reaches, metres, nearest first,
/// about [`shadow_reach`] for an eye `height` metres over its ground: a
/// third of it, itself, and ten times it. One map over all of it is a few
/// metres a texel, and a summit's shadow is redrawn from other texels as the
/// sun moves; the nearest map is a few decimetres a texel where the picture
/// is looked at, and the farthest puts the shadow of a range on the next.
pub fn map_reaches(height: f64) -> [f64; SUN_MAPS] {
    let reach = shadow_reach(height);
    [reach / 3.0, reach, (10.0 * reach).min(400_000.0)]
}

/// How far from the eye, over its ground by `height`, the relief that casts
/// is selected for a viewer's maps: three times [`shadow_reach`], so that a
/// valley past the middle map is shaded by a range off screen too — but no
/// farther than casters are priced at near the ground ([`casters_priced_at`],
/// twelve kilometres) unless the middle map itself is. The ground to select grows as the square of the reach, and past that a view
/// from a kilometre up gave its budget to ridges nobody sees.
pub fn casters_reach(height: f64) -> f64 {
    let reach = shadow_reach(height);
    (3.0 * reach).min(reach.max(CASTERS_PRICED_AT_M))
}

/// How far up the sun's rays from the ground seen a viewer's casters are
/// selected, for an eye `height` metres over its ground: farther than
/// [`casters_reach`], which says where the shaded ground is. As far as ground
/// that stands `LOCAL_RELIEF_M` over the ground it shades reaches under the
/// lowest sun a sweep follows (`LOWEST_SWEPT_SINE`): forty kilometres. The
/// band swept is no wider for it, and it is priced by its distance
/// ([`caster_depth`]).
///
/// Under a lower sun the highest of ranges shades from farther still, and
/// that is not swept: two kilometres of relief are, down to 3°.
pub fn casters_sweep(height: f64) -> f64 {
    casters_reach(height).max(LOCAL_RELIEF_M / LOWEST_SWEPT_SINE)
}

/// What the greatest mountains stand over the valleys at their foot, metres:
/// Mont Blanc over Chamonix 3 800, and few on Earth more.
const LOCAL_RELIEF_M: f64 = 4_000.0;

/// The sine of the sun's elevation, 5.7°, under which its rays are swept no
/// farther: at the horizon they never leave the ground.
const LOWEST_SWEPT_SINE: f64 = 0.1;

/// The depth a caster `away` metres from the eye is priced at, for casters
/// priced at `at` ([`crate::traversal::Casting::priced_at`]).
///
/// What a ridge drawn too low lets the sun over by is an angle, its error
/// over its distance. Priced at its distance, every ridge would let by the
/// same — and change level, its shadow with it, each time the eye nears. So
/// it is priced at the next of three steps past its distance,
/// `CASTER_STEPS` apart about `at`: from a quarter of `at` on, no ridge
/// lets by more than that many times what the picture itself is off by, and
/// a ridge changes level twice at the most from the horizon to the eye.
pub fn caster_depth(at: f64, away: f64) -> f64 {
    if away <= at / CASTER_STEPS {
        at / CASTER_STEPS
    } else if away <= at {
        at
    } else {
        at * CASTER_STEPS
    }
}

/// Two levels of a tree whose tiles halve their error at each.
const CASTER_STEPS: f64 = 4.0;

/// The relief a shadow can be cast from, metres: the Earth's highest
/// ground over its lowest.
pub const CASTING_RELIEF_M: f64 = 9_000.0;

/// The lattice the sun map's grid is anchored on, metres: the anchor
/// nearest the eye.
const GRID_ANCHOR_STEP_M: f64 = 2_000.0;

/// How far up the sun's rays, from the ground a camera at `eye` sees,
/// stands the relief that can shade it: [`CASTING_RELIEF_M`] over the
/// sine of the sun's elevation at the eye, and never past `reach`. What
/// the casting view reaches toward the sun
/// ([`crate::traversal::ViewState::casting`]). Zero with the sun at or below
/// the eye's horizon.
pub fn casting_extension(to_sun: DVec3, eye: DVec3, reach: f64) -> f64 {
    extension(to_sun, eye, reach, 0.0)
}

/// [`casting_extension`], for a view whose casters have a sweep of their own
/// ([`crate::traversal::Casting::sweep`]), as far as `sweep`: what that view
/// reaches toward the sun, and what the sun's maps reach past the camera's
/// own box ([`SunView::fitted_with_casters`]) — the two agree, so that a
/// caster selected is a caster drawn. The whole of it while the sun is under
/// the eye's level but still seen from its height (`horizon_dip`): casters
/// that came in at the level itself moved every shadow in one frame of a
/// sunrise. Zero below.
pub fn sweep_extension(to_sun: DVec3, eye: DVec3, sweep: f64) -> f64 {
    extension(to_sun, eye, sweep, -horizon_dip(eye))
}

/// `lowest` the sine of the sun's elevation under which nothing casts.
fn extension(to_sun: DVec3, eye: DVec3, reach: f64, lowest: f64) -> f64 {
    let elevation = to_sun.dot(eye.normalize_or_zero());
    if elevation <= lowest || !(reach.is_finite() && reach > 0.0) {
        return 0.0;
    }
    (CASTING_RELIEF_M / elevation.max(LOWEST_SWEPT_SINE)).min(reach)
}

/// How far under its level, as a sine, an eye sees the horizon: 2.7° from
/// seven kilometres up. The sun lights the ground until it is as low.
fn horizon_dip(eye: DVec3) -> f64 {
    let height = crate::geo::ecef_to_geodetic(eye).height.max(0.0);
    let level = crate::geo::WGS84_A / (crate::geo::WGS84_A + height);
    libm::sqrt(1.0 - level * level)
}

impl SunView {
    /// Fitted, on a map `side` texels across, to the ground that can
    /// show a shadow: what lies both among `spheres` — each drawn tile's
    /// bounding sphere, its centre from the eye — and in the part of the
    /// camera's view that `rays`, its corners' and edges' unit rays, bound
    /// out to `reach`. `None` when there is nothing to fit to, or no sun
    /// to look from.
    ///
    /// Only the ground that receives is held between the map's near and
    /// far planes. Ground nearer the sun than that casts all the same: the
    /// shadow raster flattens it onto the near plane.
    ///
    /// The map's window is cut on a grid fixed to the Earth, a texel a
    /// step, and its width is one of a ladder of widths: from one frame to
    /// the next, for as long as the tiles drawn ask for the same width, the
    /// ground falls on the same texels and a shadow's edge does not crawl
    /// as the camera moves.
    pub fn fitted(
        to_sun: Vec3,
        eye: DVec3,
        spheres: impl Iterator<Item = (DVec3, f64)>,
        rays: &[Vec3],
        reach: f64,
        side: u32,
    ) -> Option<Self> {
        let to_sun = to_sun.as_dvec3().try_normalize()?;
        Self::fit(to_sun, eye, spheres, rays, reach, None, side)
    }

    /// [`Self::fitted`], for a frame whose tiles were selected with the
    /// view that adds what casts a shadow into it
    /// ([`crate::traversal::ViewState::casting`]): the map's box reaches
    /// past the camera's own toward the sun, as far as that view does
    /// ([`sweep_extension`] of its `sweep`), so that the relief it selected
    /// off screen is held between the map's planes and not only flattened
    /// onto the near one. And it is as wide as the view is across, whichever
    /// way that is turned: fitted to what the camera sees along the sun's
    /// axes, the width changed rung as the camera panned, and with it every
    /// texel a grazing shadow is drawn from. A frame selected by its camera
    /// alone keeps [`Self::fitted`]: its map is the one it always drew.
    pub fn fitted_with_casters(
        to_sun: Vec3,
        eye: DVec3,
        spheres: impl Iterator<Item = (DVec3, f64)>,
        rays: &[Vec3],
        [reach, sweep]: [f64; 2],
        side: u32,
    ) -> Option<Self> {
        let to_sun = to_sun.as_dvec3().try_normalize()?;
        let toward_sun = sweep_extension(to_sun, eye, sweep.max(reach));
        Self::fit(to_sun, eye, spheres, rays, reach, Some(toward_sun), side)
    }

    /// The fit itself, `to_sun` a unit vector. With casters, `toward_sun`:
    /// the camera's box reaches that many metres past its own up the sun's
    /// rays, and the map's width is held through a turn.
    fn fit(
        to_sun: DVec3,
        eye: DVec3,
        spheres: impl Iterator<Item = (DVec3, f64)>,
        rays: &[Vec3],
        reach: f64,
        toward_sun: Option<f64>,
        side: u32,
    ) -> Option<Self> {
        // A rotation only: the eye stays the origin, as for the camera.
        let view = glam::dcamera::rh::view::look_to_mat4(
            DVec3::ZERO,
            -to_sun,
            to_sun.any_orthonormal_vector(),
        );
        let (mut low, mut high) = (DVec3::INFINITY, DVec3::NEG_INFINITY);
        for (centre, radius) in spheres {
            let centre = view.transform_vector3(centre);
            low = low.min(centre - radius);
            high = high.max(centre + radius);
        }
        let drawn = (high - low).truncate().max_element();
        // What the camera sees within reach: the eye, and the end of each
        // ray. Ground that shows a shadow is in both boxes — and what
        // shades it stands up the sun's rays from that ground, off screen
        // as often as not: with casters selected the box reaches that far
        // toward the sun, as the view that selects them does.
        let (mut near, mut far) = (DVec3::ZERO, DVec3::ZERO);
        for ray in rays {
            let end = view.transform_vector3(ray.as_dvec3() * reach);
            (near, far) = (near.min(end), far.max(end));
        }
        far.z += toward_sun.unwrap_or(0.0);
        let (low, high) = (low.max(near), high.min(far));
        if !(low.is_finite() && high.is_finite()) || low.cmpgt(high).any() {
            return None;
        }
        let fitted = (high - low).truncate().max_element();
        // With casters, as wide as what the camera sees within reach is
        // across, whichever way it is turned — less where the tiles drawn
        // span less.
        let wanted = match toward_sun {
            Some(_) => fitted.max(across(rays, reach).min(drawn)),
            None => fitted,
        };
        // The next width up the ladder, four rungs to a doubling.
        let wanted = wanted.max(1.0) * 1.01;
        let width = ((wanted.log2() * 4.0).ceil() / 4.0).exp2();
        let texel = width / f64::from(side);
        // Where the eye is along the sun's axes, from an anchor fixed on
        // the Earth near it: what turns a place from the eye into a place
        // on the Earth, which is where the grid is. Anchored at the Earth's
        // centre, the grid turned with the sun about a point 6 400 km
        // away: a sun turning a few thousandths of a radian a frame moved
        // it by kilometres at the ground, a phase of its own every frame.
        let anchor = (eye / GRID_ANCHOR_STEP_M).round() * GRID_ANCHOR_STEP_M;
        let eye = view.transform_vector3(eye - anchor);
        let snapped = |from_eye: f64, eye: f64| ((from_eye + eye) / texel).floor() * texel - eye;
        let (x, y) = (snapped(low.x, eye.x), snapped(low.y, eye.y));
        // The view looks down −z: what is nearest the sun has the greatest z.
        let projection = glam::dcamera::rh::proj::directx::orthographic(
            x,
            x + width,
            y,
            y + width,
            -high.z,
            -low.z,
        );
        Some(Self {
            view_proj: (projection * view).as_mat4(),
            texel: texel as f32,
            reach: reach as f32,
            depth: (high.z - low.z) as f32,
        })
    }

    /// Whether anything of the sphere at `centre`, from the map's origin, can
    /// be drawn on the map: over its window, and no deeper than its far
    /// plane. Nearer the sun than its near plane it is: it casts from there.
    pub fn can_hold(&self, centre: DVec3, radius: f64) -> bool {
        let at = self.view_proj.project_point3(centre.as_vec3());
        // The map is square: a texel is as long across as up.
        let half = f64::from(self.view_proj.row(0).truncate().length());
        let margin = (radius * half) as f32 + 1e-3;
        let deep = (radius / f64::from(self.depth.max(1e-3))) as f32 + 1e-3;
        at.x.abs() <= 1.0 + margin && at.y.abs() <= 1.0 + margin && at.z <= 1.0 + deep
    }
}

/// The widest what the camera sees within `reach` is: between the ends of two
/// of its `rays`, or from the eye to one.
fn across(rays: &[Vec3], reach: f64) -> f64 {
    let ends = || rays.iter().map(|ray| ray.as_dvec3() * reach);
    ends()
        .flat_map(|a| ends().map(move |b| a.distance(b)))
        .fold(reach, f64::max)
}

/// The side, in texels, the sun's map needs for a frame `pixels` across
/// (width, height), when the map is `width` metres wide and the ground the
/// camera sees within reach, of it, `seen` metres wide (the same fit
/// without the casters' reach toward the sun, [`SunView::fitted`]): as
/// many texels over the ground seen as the screen has pixels to show it,
/// `√(w·h)` across, and the map wider by what it holds past that ground.
/// Finer than that, no pixel tells two texels apart on average; a single
/// map over a perspective view is still coarser than a pixel on the
/// nearest ground and finer on the farthest. On the ladder of sides four
/// rungs to a doubling, rounded up, so that the side changes once a rung
/// and not with every frame's fit.
pub fn needed_side(pixels: (u32, u32), width: f64, seen: f64) -> u32 {
    let across = libm::sqrt(f64::from(pixels.0) * f64::from(pixels.1));
    let wider = if seen > 0.0 && width > seen {
        width / seen
    } else {
        1.0
    };
    rung(across * wider, libm::ceil)
}

/// The largest side, in texels, on the same ladder ([`needed_side`]), of a
/// map of `texel_bytes` a texel that holds no more than `bytes`: what the
/// graphics budget grants the map bounds its side. Zero when not even one
/// texel fits.
pub fn side_within(bytes: u64, texel_bytes: u64) -> u32 {
    let texels = bytes / texel_bytes.max(1);
    if texels == 0 {
        return 0;
    }
    let side = rung(libm::sqrt(texels as f64), libm::floor);
    // A rung rounded to whole texels may pass the bytes by one: step down.
    let mut side = u64::from(side);
    while side * side > texels {
        side -= 1;
    }
    side as u32
}

/// `side` on the ladder four rungs to a doubling, `round` choosing the
/// rung (up or down), in whole texels, at least one.
fn rung(side: f64, round: fn(f64) -> f64) -> u32 {
    if !(side.is_finite() && side >= 1.0) {
        return 1;
    }
    let side = libm::exp2(round(libm::log2(side) * 4.0) / 4.0);
    libm::round(side).clamp(1.0, f64::from(u32::MAX)) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tile's sphere `east` metres from a point over null island.
    fn sphere(east: f64) -> (DVec3, f64) {
        (DVec3::new(-1000.0, east, 0.0), 300.0)
    }

    const EYE: DVec3 = DVec3::new(6_379_137.0, 10.0, 20.0);

    /// Rays to every side: a camera that sees everything, so that what is
    /// drawn is all that bounds the map.
    const ALL_ROUND: [Vec3; 6] = [
        Vec3::X,
        Vec3::NEG_X,
        Vec3::Y,
        Vec3::NEG_Y,
        Vec3::Z,
        Vec3::NEG_Z,
    ];
    const FAR: f64 = 100_000.0;

    #[test]
    fn the_suns_view_holds_every_sphere_it_was_fitted_to() {
        let to_sun = Vec3::new(1.0, 0.4, 0.3);
        let spheres = [sphere(-2000.0), sphere(0.0), sphere(5000.0)];
        let sun = SunView::fitted(to_sun, EYE, spheres.into_iter(), &ALL_ROUND, FAR, 1024)
            .expect("a view");
        let along = to_sun.normalize().as_dvec3();
        for (centre, radius) in spheres {
            // The centre, and the ends of the sphere along and across.
            for reach in [DVec3::ZERO, along, -along, along.any_orthonormal_vector()] {
                let clip = sun
                    .view_proj
                    .project_point3((centre + reach * radius).as_vec3());
                assert!(clip.x.abs() <= 1.0 && clip.y.abs() <= 1.0, "{clip}");
                assert!((-1e-4..=1.0 + 1e-4).contains(&clip.z), "{clip}");
            }
        }
        // Nearer the sun is nearer zero.
        let (near, far) = (
            sun.view_proj.project_point3((along * 100.0).as_vec3()),
            sun.view_proj.project_point3((along * -100.0).as_vec3()),
        );
        assert!(near.z < far.z);
        // And no wider than a rung of the ladder past what they span.
        assert!(sun.texel * 1024.0 < 7600.0 * 1.25, "{}", sun.texel);
    }

    /// As the sun turns over a still eye, a place near it moves on the
    /// map by what the turn moves it, a small part of a texel, and by
    /// whole texels as the window slides: the grid is not thrown to a new
    /// phase each frame.
    #[test]
    fn a_turning_sun_does_not_throw_the_grid_of_a_still_eye() {
        let side = 1024;
        let around = [sphere(-2000.0), sphere(0.0), sphere(3000.0)];
        let place = DVec3::new(-1000.0, 400.0, 150.0);
        let at = |turn: f32| {
            let to_sun = Vec3::new(1.0, 0.4 + turn, 0.3);
            let sun = SunView::fitted(to_sun, EYE, around.into_iter(), &ALL_ROUND, FAR, side)
                .expect("a view");
            let clip = sun.view_proj.project_point3(place.as_vec3());
            (
                (f64::from(clip.x) + 1.0) / 2.0 * f64::from(side),
                (f64::from(clip.y) + 1.0) / 2.0 * f64::from(side),
                sun.texel,
            )
        };
        let mut was = at(0.0);
        for step in 1..40 {
            let now = at(step as f32 * 0.0003);
            // The same rung of the ladder, so the same texel.
            if now.2 == was.2 {
                // The window slides by whole texels; the grid's phase is
                // what is left over.
                let phase = |d: f64| d - d.round();
                let moved = phase(now.0 - was.0).hypot(phase(now.1 - was.1));
                assert!(moved < 0.2, "step {step}: {moved} of a texel");
            }
            was = now;
        }
    }

    /// As the eye moves, a place on the ground stays on the map's grid: its
    /// texel coordinate moves by whole texels, never by a part of one.
    #[test]
    fn the_suns_map_is_cut_on_a_grid_fixed_to_the_ground() {
        let to_sun = Vec3::new(1.0, 0.4, 0.3);
        let side = 1024;
        // A place on the ground, and what is drawn around the eye: it
        // follows the eye, so the window slides with every frame.
        let place = DVec3::new(6_378_137.0, 1234.5, -321.25);
        let around = [
            DVec3::new(-1000.0, -2000.0, 0.0),
            DVec3::new(-1000.0, 5000.0, 900.0),
        ];
        let texel_of = |eye: DVec3| {
            let drawn = around.iter().map(|c| (*c, 300.0));
            let sun = SunView::fitted(to_sun, eye, drawn, &ALL_ROUND, FAR, side).expect("a view");
            let clip = sun.view_proj.project_point3((place - eye).as_vec3());
            (clip.truncate() * 0.5 + 0.5) * side as f32
        };
        let first = texel_of(EYE);
        let mut moved = false;
        for step in 1..40 {
            // 3.7 m a frame, along nothing in particular.
            let eye = EYE + DVec3::new(0.9, 3.1, -1.8) * f64::from(step);
            let delta = texel_of(eye) - first;
            let off = (delta - delta.round()).abs().max_element();
            assert!(off < 0.02, "step {step}: {off} of a texel off the grid");
            moved |= delta.round().abs().max_element() >= 1.0;
        }
        assert!(moved, "the window never moved: nothing was tested");
    }

    /// A caster off screen, up the sun's rays from the ground seen: past
    /// the camera's own box toward the sun, and in the map all the same.
    #[test]
    fn the_suns_view_reaches_the_relief_over_the_ground_seen() {
        // The sun 30° up in the east, the camera looking straight down.
        let to_sun = Vec3::new(0.5, 0.866, 0.0);
        let down = [Vec3::NEG_X];
        let ground = (DVec3::new(-1000.0, 0.0, 0.0), 300.0);
        // Three kilometres up the sun's ray from that ground.
        let caster = (ground.0 + to_sun.as_dvec3() * 3000.0, 300.0);
        let seen = || [ground, caster].into_iter();
        let sun = SunView::fitted_with_casters(to_sun, EYE, seen(), &down, [FAR; 2], 1024)
            .expect("a view");
        for (centre, _) in [ground, caster] {
            let clip = sun.view_proj.project_point3(centre.as_vec3());
            assert!((-1e-4..=1.0 + 1e-4).contains(&clip.z), "{centre}: {clip}");
        }
        // Fitted to what the camera sees alone, the map stops at the
        // camera's box: the caster is before its near plane, where the
        // raster flattens it.
        let alone = SunView::fitted(to_sun, EYE, seen(), &down, FAR, 1024).expect("a view");
        assert!(alone.view_proj.project_point3(caster.0.as_vec3()).z < 0.0);
        // The reach agrees with the view that selects casters.
        let eye = EYE;
        let extension = casting_extension(to_sun.as_dvec3(), eye, FAR);
        assert!(
            (extension - CASTING_RELIEF_M / 0.5).abs() < 1.0,
            "{extension}"
        );
        assert_eq!(casting_extension(-to_sun.as_dvec3(), eye, FAR), 0.0);
        assert!(casting_extension(to_sun.as_dvec3(), eye, 5000.0) <= 5000.0);
    }

    /// The casters' depth is held while the eye moves near the ground, and
    /// changes at most once a doubling of its height.
    #[test]
    fn the_casters_depth_changes_once_a_doubling() {
        assert_eq!(casters_priced_at(2.0), casters_priced_at(3_900.0));
        assert_eq!(casters_priced_at(4_000.0), 2.0 * casters_priced_at(3_900.0));
        assert_eq!(casters_priced_at(4_000.0), casters_priced_at(7_900.0));
    }
    /// What is over the map's window is drawn on it, however near the sun;
    /// what is beside it, or under all it holds, is not.
    #[test]
    fn a_map_is_drawn_from_what_can_stand_in_it() {
        let to_sun = Vec3::new(1.0, 0.0, 0.0);
        let near = [(DVec3::new(-1000.0, 0.0, 0.0), 300.0)];
        let sun =
            SunView::fitted(to_sun, EYE, near.into_iter(), &ALL_ROUND, FAR, 1024).expect("a view");
        let at = |x: f64, y: f64, r: f64| sun.can_hold(DVec3::new(x, y, 0.0), r);
        assert!(at(-1000.0, 0.0, 300.0));
        assert!(at(50_000.0, 0.0, 10.0), "up the sun's rays");
        assert!(at(-1000.0, 5000.0, 4900.0), "reaching in from the side");
        assert!(!at(-1000.0, 5000.0, 300.0), "beside it");
        assert!(!at(-9000.0, 0.0, 300.0), "under it");
    }

    /// A camera turned on the spot keeps the texels its shadows are drawn
    /// from: the map moves by whole ones and never changes width.
    #[test]
    fn a_camera_turning_on_the_spot_keeps_the_maps_texels() {
        let to_sun = Vec3::new(0.054, 0.77, 0.635).normalize();
        let ground = || {
            (-9..=9).flat_map(|e| {
                (-9..=9).map(move |n| {
                    let at = DVec3::new(-200.0, f64::from(e) * 5_000.0, f64::from(n) * 5_000.0);
                    (at, 4_000.0)
                })
            })
        };
        let texels: Vec<f32> = (0..120)
            .map(|i| {
                let turned = glam::Quat::from_rotation_x((i as f32 * 3.0).to_radians());
                let corners = [(-0.36, 0.65), (0.36, 0.65), (-0.36, -0.65), (0.36, -0.65)];
                let rays = corners.map(|(x, y)| turned * Vec3::new(y - 0.1, x, 1.0).normalize());
                let reaches = [40_000.0; 2];
                SunView::fitted_with_casters(to_sun, EYE, ground(), &rays, reaches, 4096)
                    .expect("a view")
                    .texel
            })
            .collect();
        assert!(texels.iter().all(|t| *t == texels[0]), "{texels:?}");
    }

    /// Casters are selected past the middle map, swept farther than that,
    /// and never past the farthest map, which draws them.
    #[test]
    fn casters_are_selected_past_the_middle_map_and_within_the_farthest() {
        for height in [2.0, 189.0, 1_000.0, 5_000.0, 1e5] {
            let [_, middle, farthest] = map_reaches(height);
            let casters = casters_reach(height);
            assert!(casters >= middle && casters <= farthest, "{height}");
            let sweep = casters_sweep(height);
            assert!(sweep >= casters && sweep <= farthest, "{height}");
            // Mont Blanc over its valley, the sun six degrees up.
            assert!(3_800.0 / 6f64.to_radians().sin() < sweep, "{height}");
        }
    }

    /// No ridge past the first step is priced at more than four times its
    /// distance, nor nearer than it stands but past the last; and over the
    /// whole way in, its level changes twice.
    #[test]
    fn a_caster_is_priced_by_its_distance_in_three_steps() {
        let at = casters_priced_at(200.0);
        let mut depths = Vec::new();
        for i in 1..=480 {
            let away = f64::from(i) * 100.0;
            let depth = caster_depth(at, away);
            assert!(depth >= away, "{away}: {depth}");
            if away > at / 4.0 {
                assert!(depth <= 4.0 * away, "{away}: {depth}");
            }
            depths.push(depth);
        }
        assert!(depths.is_sorted());
        depths.dedup();
        assert_eq!(depths, [3_000.0, 12_000.0, 48_000.0]);
    }

    /// From a height the sun is seen under the eye's level, and casts until
    /// it is under the horizon: 2.7° down from seven kilometres, at once from
    /// the ground. A view with no sweep of its own stops at the level.
    #[test]
    fn casters_stay_until_the_sun_is_under_the_horizon_seen() {
        let up = DVec3::X;
        let low = |degrees: f64| up * -degrees.to_radians().sin() + DVec3::Y;
        let from = |height: f64| up * (crate::geo::WGS84_A + height);
        assert_eq!(sweep_extension(low(2.0), from(7_000.0), FAR), 90_000.0);
        assert_eq!(sweep_extension(low(3.0), from(7_000.0), FAR), 0.0);
        assert_eq!(sweep_extension(low(0.1), from(0.0), FAR), 0.0);
        assert_eq!(casting_extension(low(2.0), from(7_000.0), FAR), 0.0);
    }

    /// Each map reaches farther than the one before.
    #[test]
    fn the_maps_reach_in_order() {
        for height in [2.0, 189.0, 5_000.0, 1e7] {
            let reaches = map_reaches(height);
            assert!(
                reaches[0] < reaches[1] && reaches[1] <= reaches[2],
                "{reaches:?}"
            );
        }
    }

    #[test]
    fn nothing_drawn_and_no_sun_have_no_view() {
        let none = std::iter::empty();
        assert!(SunView::fitted(Vec3::X, EYE, none, &ALL_ROUND, FAR, 1024).is_none());
        let one = [sphere(0.0)].into_iter();
        assert!(SunView::fitted(Vec3::ZERO, EYE, one, &ALL_ROUND, FAR, 1024).is_none());
        // What is drawn is all behind the camera: nothing shows a shadow.
        let behind = [(DVec3::new(5000.0, 0.0, 0.0), 300.0)].into_iter();
        assert!(SunView::fitted(Vec3::Z, EYE, behind, &[Vec3::NEG_X], 3000.0, 1024).is_none());
    }

    /// The map's side follows the screen: `√(w·h)` over the ground seen,
    /// wider by what the casters add, on the ladder, and never past what
    /// the budget's bytes hold.
    #[test]
    fn the_maps_side_follows_the_screen_and_the_budget() {
        let hd = needed_side((1920, 1080), 6_000.0, 6_000.0);
        let across = (1920.0f64 * 1080.0).sqrt();
        assert!(
            f64::from(hd) >= across && f64::from(hd) < across * 2f64.powf(0.25) + 1.0,
            "{hd}"
        );
        // Twice the ground for the casters: twice the side, within a rung.
        let wide = needed_side((1920, 1080), 12_000.0, 6_000.0);
        assert!(
            f64::from(wide) >= 2.0 * across
                && f64::from(wide) < 2.0 * across * 2f64.powf(0.25) + 1.0
        );
        // A larger screen asks for more, a smaller for less.
        assert!(needed_side((3840, 2160), 6_000.0, 6_000.0) > hd);
        assert!(needed_side((640, 360), 6_000.0, 6_000.0) < hd);
        // What the bytes hold, four a texel.
        for bytes in [0u64, 3, 4, 1 << 20, 64 << 20, 12_345_678] {
            let side = u64::from(side_within(bytes, 4));
            assert!(side * side * 4 <= bytes, "{bytes}: {side}");
            assert!(bytes < 4 || side >= 1);
        }
        assert_eq!(side_within(64 << 20, 4), 4096);
    }
}
