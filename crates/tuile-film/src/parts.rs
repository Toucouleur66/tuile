// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! How a film is cut to be made in parts: the one rule, a farm's and a
//! page's.
//!
//! ```text
//! frames  1 ───────────────────────────────────────────────── 18000
//! packs   [   1–450   ][  451–900  ][  901–1350 ] …   baked, each once
//! parts   [ 1–225 ][ 226–450 ][ 451–675 ] …            rendered, each to a segment
//! ```
//!
//! **The cut is the film's, never the machine's.** It is made of numbers of
//! frames, and says nothing of how many parts are made at once. A bake
//! remembers what its frame before chose
//! (`tuile_core::traversal::Config::refine_hysteresis`), and a pack's first
//! frame has none before it: a film cut elsewhere is another film near its
//! cuts. Cut by the number of workers, it would change with the machine it is
//! made on; cut here, it is the same made one part at a time or twenty.

/// Frames `first..=last`.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct Stretch {
    pub first: u32,
    pub last: u32,
}

impl Stretch {
    pub fn frames(&self) -> u64 {
        u64::from(self.last - self.first) + 1
    }

    /// Cut every `by` frames from its first, the last piece as long as what
    /// is left. `None` for a stretch of no frame, or pieces of none.
    pub fn cut(self, by: u32) -> Option<Vec<Stretch>> {
        if by == 0 || self.first > self.last {
            return None;
        }
        let mut out = Vec::new();
        let mut at = self.first;
        loop {
            let end = at.saturating_add(by - 1).min(self.last);
            out.push(Stretch {
                first: at,
                last: end,
            });
            if end == self.last {
                return Some(out);
            }
            at = end + 1;
        }
    }
}

impl std::fmt::Display for Stretch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}-{}", self.first, self.last)
    }
}

/// One pack and the parts rendered from it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lane {
    pub pack: Stretch,
    pub parts: Vec<Stretch>,
}

/// Frames to a pack, and to a part, unless a film says.
pub const PART_FRAMES: u32 = 450;

/// The lanes of a film: its packs in order, each with its parts in order. A
/// part never straddles two packs. `None` for no frame, or a pack or a part
/// of none.
pub fn lanes(frames: Stretch, pack_frames: u32, part_frames: u32) -> Option<Vec<Lane>> {
    frames
        .cut(pack_frames)?
        .into_iter()
        .map(|pack| {
            Some(Lane {
                pack,
                parts: pack.cut(part_frames)?,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stretch(first: u32, last: u32) -> Stretch {
        Stretch { first, last }
    }

    #[test]
    fn a_stretch_is_cut_every_so_many_frames_the_last_piece_what_is_left() {
        assert_eq!(
            stretch(1, 64).cut(21),
            Some(vec![
                stretch(1, 21),
                stretch(22, 42),
                stretch(43, 63),
                stretch(64, 64)
            ])
        );
        assert_eq!(stretch(5, 6).cut(40), Some(vec![stretch(5, 6)]));
    }

    #[test]
    fn nothing_is_cut_into_nothing() {
        assert_eq!(stretch(3, 2).cut(4), None);
        assert_eq!(stretch(1, 2).cut(0), None);
        assert_eq!(lanes(stretch(1, 8), 4, 0), None);
    }
}
