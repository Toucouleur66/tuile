// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The exposure a scene opens its shot by as the film goes
//! (`look: { compensation_ev: { keys: … } }`), read on the shown clock:
//! seconds of picture since the first one.

use tuile_scene::Expr;

pub(super) struct Compensation {
    /// The scene's, where it changes with time.
    stops: Option<Expr<f64>>,
    /// The wall's instant the first picture was asked for.
    began: Option<f64>,
    /// Whether it has still to change.
    moves: bool,
}

impl Compensation {
    pub(super) fn of(stops: Option<Expr<f64>>) -> Self {
        Self {
            moves: stops.is_some(),
            stops,
            began: None,
        }
    }

    /// The stops of the frame drawn at `wall`; `None` leaves the look's.
    pub(super) fn at(&mut self, wall: f64) -> Option<f32> {
        let stops = self.stops.as_ref()?;
        let shown = (wall - *self.began.get_or_insert(wall)).max(0.0);
        let last = stops.times().into_iter().fold(0.0, f64::max);
        self.moves = shown < last;
        Some(stops.at(shown) as f32)
    }

    /// Whether the next frame is exposed otherwise than this one.
    pub(super) fn moves(&self) -> bool {
        self.moves
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Between its keys it moves, from the first picture on; past the last
    /// it holds, and asks for no more frames.
    #[test]
    fn a_shot_is_opened_as_its_keys_say_from_the_first_picture() {
        let keys = Expr::keys(vec![(0.0, 0.0), (10.0, 1.0)]).expect("sound keys");
        let mut shot = Compensation::of(Some(keys));
        assert!(shot.moves());
        for (wall, stops, moves) in [
            (1_000.0, 0.0, true),
            (1_005.0, 0.5, true),
            (1_010.0, 1.0, false),
            (1_060.0, 1.0, false),
            // The wall set back before the first picture.
            (900.0, 0.0, true),
        ] {
            let seen = shot.at(wall).expect("stated");
            assert!((seen - stops).abs() < 1e-6, "{seen} at {wall}");
            assert_eq!(shot.moves(), moves, "at {wall}");
        }
        let mut none = Compensation::of(None);
        assert_eq!((none.at(5.0), none.moves()), (None, false));
    }
}
