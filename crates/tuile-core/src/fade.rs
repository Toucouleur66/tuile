// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! How far a drape fading in has come: the law of the imagery crossfade
//! (`docs/explorations/imagery-crossfade.md`).
//!
//! When the drape a drawn mesh wears changes, the old one stays under the
//! new one on the same surface, and the new one is mixed over it with the
//! weight given here. The weight is a function of a time the host gives
//! (its frame time when interactive, frame index over fps in a film) and of
//! nothing else. There is no clock here, and no step or threshold.
//!
//! A renderer evaluates it every frame for the drapes fading in and hands it
//! to `blend_layer` ([`crate::raster::WGSL`]) as the layer's opacity, packed
//! by [`crate::raster::opacity_table`]: the mix itself is the GPU's.

use crate::budget::Micros;

/// The weight of a drape that went on top `elapsed` ago, for a fade of
/// `duration`. It is 0 at the start and 1 from `duration` on, eased at both
/// ends (smoothstep) so the fade neither sets off nor arrives with a jerk.
/// A zero `duration` is no fade: 1 at once.
pub fn weight(elapsed: Micros, duration: Micros) -> f32 {
    if duration == Micros::ZERO {
        return 1.0;
    }
    let s = (elapsed.0 as f64 / duration.0 as f64).clamp(0.0, 1.0);
    (s * s * (3.0 - 2.0 * s)) as f32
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
        // eased curve's steepest slope (1.5 / D) allows in a frame.
        let frame = 1_000_000 / 240;
        let mut last = 0.0f32;
        for k in 0..=(D.0 / frame + 2) {
            let w = weight(Micros(k * frame), D);
            assert!(w >= last, "back at frame {k}: {w} < {last}");
            let most = 1.5 * frame as f32 / D.0 as f32 + 1e-6;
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
    fn a_time_gone_back_is_the_start() {
        assert_eq!(weight_at(Micros(5), Micros(10), D), 0.0);
        assert_eq!(weight_at(Micros(10 + D.0), Micros(10), D), 1.0);
    }
}
