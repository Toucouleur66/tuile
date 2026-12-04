// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! How far a drape fading in has come: the law of the imagery crossfade
//! (`docs/explorations/imagery-crossfade.md`).
//!
//! When the drape a drawn mesh wears changes, the old one stays under the
//! new one on the same surface, and the new one is mixed over it with the
//! weight given here ([`drawn`]). What the weight follows is the budget's
//! configuration ([`FadeDriver`], carried by the draw set; [`driven`]).
//! By the clock, the default, it is a ramp ([`weight`]) from when the
//! consumer first drew the fade, on a time the host gives (its frame time
//! when interactive, frame index over fps in a film): it reaches 1
//! whatever the camera does. By the camera it is the scene's ([`scene`],
//! law S1): read from the mesh's texel footprint, where the camera is — a
//! camera that stops holds it, one that goes back plays it backwards — and
//! only a picture that was waiting for its load and lands late is brought
//! in by the ramp (law S3), up to the scene's weight and never past it.
//! There is no wall clock here.
//!
//! A renderer evaluates it every frame for the drapes fading in and hands it
//! to `blend_layer` ([`crate::raster::WGSL`]) as the layer's opacity, packed
//! by [`crate::raster::opacity_table`]: the mix itself is the GPU's.

use crate::budget::imagery::{scene_anchor, HYSTERESIS_LEVELS};
use crate::budget::{FadeDriver, Micros};

/// The scene's weight (law S1) of a drape of level `new` put over one of
/// level `old`, on a mesh whose texel footprint ratio is `ratio`: with
/// `λ = log2(ratio)` and `a` the budget's
/// [`scene_anchor`],
/// `clamp((λ − (a − ½)) / H, 0, 1)` for a finer drape and
/// `clamp(((a − ½) − λ) / H, 0, 1)` for a coarser, `H` the width of the
/// level's hysteresis. Continuous in `λ`, so in the camera. The same level,
/// or a ratio that is not finite and positive, is 1: no scene variable.
pub fn scene(ratio: f64, new: u32, old: u32, landed: bool) -> f32 {
    if new == old || !(ratio.is_finite() && ratio > 0.0) {
        return 1.0;
    }
    let start = scene_anchor(new, old, landed) as f64 - 0.5;
    let toward = if new > old {
        ratio.log2() - start
    } else {
        start - ratio.log2()
    };
    (toward / f64::from(HYSTERESIS_LEVELS)).clamp(0.0, 1.0) as f32
}

/// What a fade is weighed with under `driver`, as [`drawn`] takes it: its
/// scene's weight and whether the ramp caps it. By the clock
/// ([`FadeDriver::Time`]) the scene has no say — its weight is 1 — and
/// every fade ramps, whether its picture landed or the camera chose it
/// among resident ones: the weight is the ramp's alone. By the camera
/// ([`FadeDriver::Scene`]) it is [`scene`], and the ramp is a landing's.
pub fn driven(driver: FadeDriver, ratio: f64, new: u32, old: u32, landed: bool) -> (f32, bool) {
    match driver {
        FadeDriver::Time => (1.0, true),
        FadeDriver::Scene => (scene(ratio, new, old, landed), landed),
    }
}

/// The weight a drape is drawn with: its scene's weight `scene` and, for a
/// picture that `landed` after it was asked, the ramp from when the
/// consumer first drew it (`since`, the host's time) to `now`, over
/// `duration`, whichever is less — so the ramp brings it in from 0 up to
/// the scene's weight, without a jump, and the scene rules from there (law
/// S3). A change the camera made among resident pictures is the scene's
/// alone.
pub fn drawn(scene: f32, landed: bool, now: Micros, since: Micros, duration: Micros) -> f32 {
    if landed {
        scene.min(weight_at(now, since, duration))
    } else {
        scene
    }
}

/// The weight of a drape that went on top `elapsed` ago, for a fade of
/// `duration`. It is 0 at the start and 1 from `duration` on, eased at both
/// ends (a cubic in and out: `4s³` to the half, its mirror after) so the fade
/// neither sets off nor arrives with a jerk.
/// A zero `duration` is no fade: 1 at once.
pub fn weight(elapsed: Micros, duration: Micros) -> f32 {
    if duration == Micros::ZERO {
        return 1.0;
    }
    let s = (elapsed.0 as f64 / duration.0 as f64).clamp(0.0, 1.0);
    let w = if s < 0.5 {
        4.0 * s * s * s
    } else {
        let r = 2.0 - 2.0 * s;
        1.0 - r * r * r / 2.0
    };
    w as f32
}

/// The weight at `now` of a drape that went on top at `since`. A time that
/// has gone back to before `since` is the start of the fade.
pub fn weight_at(now: Micros, since: Micros, duration: Micros) -> f32 {
    weight(Micros(now.0.saturating_sub(since.0)), duration)
}

#[cfg(test)]
mod tests {
    use super::*;

    const D: Micros = Micros(250_000);

    #[test]
    fn it_starts_at_nothing_and_ends_whole() {
        assert_eq!(weight(Micros::ZERO, D), 0.0);
        assert_eq!(weight(D, D), 1.0);
        assert_eq!(weight(Micros(10 * D.0), D), 1.0);
        assert_eq!(weight(Micros(D.0 / 2), D), 0.5);
    }

    #[test]
    fn no_duration_is_no_fade() {
        assert_eq!(weight(Micros::ZERO, Micros::ZERO), 1.0);
    }

    #[test]
    fn it_only_ever_moves_forward_and_never_by_a_step() {
        // Frame by frame at 240 Hz: never back, and never more than the
        // eased curve's steepest slope (3 / D, at the half) allows in a frame.
        let frame = 1_000_000 / 240;
        let mut last = 0.0f32;
        for k in 0..=(D.0 / frame + 2) {
            let w = weight(Micros(k * frame), D);
            assert!(w >= last, "back at frame {k}: {w} < {last}");
            let most = 3.0 * frame as f32 / D.0 as f32 + 1e-6;
            assert!(
                w - last <= most,
                "a step at frame {k}: {} > {most}",
                w - last
            );
            last = w;
        }
        assert_eq!(last, 1.0);
    }

    #[test]
    fn the_scene_is_where_the_camera_is_between_the_two_levels() {
        let r = |l: f64| 2f64.powf(l);
        // Finer, by the camera: 0 where it is asked (λ = n − ½), ½ at n,
        // 1 at the next switch (n + ½).
        assert_eq!(scene(r(3.49), 4, 3, false), 0.0);
        assert!((scene(r(4.0), 4, 3, false) - 0.5).abs() < 1e-6);
        assert_eq!(scene(r(4.6), 4, 3, false), 1.0);
        assert_eq!(scene(r(2.0), 4, 3, false), 0.0);
        // Coarser: 0 at n − ½, 1 at n − 1½.
        assert_eq!(scene(r(3.51), 4, 5, false), 0.0);
        assert!((scene(r(3.0), 4, 5, false) - 0.5).abs() < 1e-6);
        assert_eq!(scene(r(2.4), 4, 5, false), 1.0);
        // A landing over a stand-in: past its band.
        assert_eq!(scene(r(3.8), 4, 1, true), 1.0);
        // No scene variable.
        assert_eq!(scene(r(3.8), 4, 4, false), 1.0);
        assert_eq!(scene(0.0, 4, 3, false), 1.0);
    }

    #[test]
    fn the_scene_goes_back_the_way_it_came_and_never_steps() {
        let at = |k: i32| 2f64.powf(3.5 + f64::from(k) / 200.0);
        let mut last = 0.0f32;
        for k in 0..=200 {
            let w = scene(at(k), 4, 3, false);
            assert!(w >= last && w - last <= 0.0051, "a step at {k}");
            last = w;
        }
        assert_eq!(last, 1.0);
        for k in (0..=200).rev() {
            let w = scene(at(k), 4, 3, false);
            assert!(w <= last && last - w <= 0.0051, "a step back at {k}");
            last = w;
        }
        assert_eq!(last, 0.0);
    }

    #[test]
    fn a_landing_ramps_up_to_the_scene_and_no_further() {
        let half = 0.5;
        assert_eq!(drawn(half, true, Micros(0), Micros(0), D), 0.0);
        assert!(drawn(half, true, Micros(D.0 / 4), Micros(0), D) < half);
        assert_eq!(drawn(half, true, Micros(D.0), Micros(0), D), half);
        assert_eq!(drawn(half, true, Micros(100 * D.0), Micros(0), D), half);
        // The camera's change: the scene at once, whatever the time.
        assert_eq!(drawn(half, false, Micros(0), Micros(0), D), half);
    }

    #[test]
    fn by_the_clock_a_fade_is_its_ramp_wherever_the_camera_is() {
        let r = |l: f64| 2f64.powf(l);
        // Mid-band, where the scene's weight is ½, and before the band,
        // where it is 0; the camera's change and a landing alike.
        for (ratio, landed) in [(r(4.0), false), (r(3.0), false), (r(4.0), true)] {
            let (s, ramps) = driven(FadeDriver::Time, ratio, 4, 3, landed);
            assert_eq!((s, ramps), (1.0, true));
            assert_eq!(drawn(s, ramps, Micros(0), Micros(0), D), 0.0);
            assert_eq!(drawn(s, ramps, Micros(D.0 / 2), Micros(0), D), 0.5);
            assert_eq!(drawn(s, ramps, Micros(D.0), Micros(0), D), 1.0);
        }
    }

    #[test]
    fn by_the_camera_a_fade_is_the_scenes_and_only_a_landing_ramps() {
        let r = |l: f64| 2f64.powf(l);
        let (s, ramps) = driven(FadeDriver::Scene, r(4.0), 4, 3, false);
        assert!((s - 0.5).abs() < 1e-6 && !ramps);
        assert_eq!(drawn(s, ramps, Micros(100 * D.0), Micros(0), D), s);
        let (s, ramps) = driven(FadeDriver::Scene, r(3.8), 4, 1, true);
        assert_eq!((s, ramps), (1.0, true));
    }

    #[test]
    fn a_time_gone_back_is_the_start() {
        assert_eq!(weight_at(Micros(5), Micros(10), D), 0.0);
        assert_eq!(weight_at(Micros(10 + D.0), Micros(10), D), 1.0);
    }
}
