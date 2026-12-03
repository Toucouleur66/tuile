// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Half-block cells: `▀` in every cell, its foreground the upper pixel and
//! its background the lower one. A colour is written only where it changes
//! along the row.

use super::Frame;
use crate::output::Colours;

/// The upper half block, U+2580.
const UPPER_HALF: &str = "\u{2580}";

/// One SGR colour: which plane, and in which palette.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Plane {
    Foreground,
    Background,
}

impl Plane {
    fn code(self) -> &'static [u8] {
        match self {
            Self::Foreground => b"38",
            Self::Background => b"48",
        }
    }
}

pub(super) fn half_blocks(frame: Frame<'_>, colours: Colours, out: &mut Vec<u8>) {
    let (width, height) = frame.size;
    for cell_row in 0..height.div_ceil(2) {
        move_to_row(cell_row + 1, out);
        let mut last: (Option<[u8; 3]>, Option<[u8; 3]>) = (None, None);
        for x in 0..width {
            let upper = rgb_at(frame, x, cell_row * 2);
            // An odd last row: its lower half is the upper's.
            let lower = rgb_at(frame, x, (cell_row * 2 + 1).min(height - 1));
            if last.0 != Some(upper) {
                colour(Plane::Foreground, upper, colours, out);
                last.0 = Some(upper);
            }
            if last.1 != Some(lower) {
                colour(Plane::Background, lower, colours, out);
                last.1 = Some(lower);
            }
            out.extend_from_slice(UPPER_HALF.as_bytes());
        }
        out.extend_from_slice(b"\x1b[0m");
    }
}

fn rgb_at(frame: Frame<'_>, x: u32, y: u32) -> [u8; 3] {
    let i = (y as usize * frame.size.0 as usize + x as usize) * 4;
    [frame.rgba[i], frame.rgba[i + 1], frame.rgba[i + 2]]
}

fn move_to_row(row: u32, out: &mut Vec<u8>) {
    out.extend_from_slice(b"\x1b[");
    push_number(row, out);
    out.extend_from_slice(b";1H");
}

fn colour(plane: Plane, rgb: [u8; 3], colours: Colours, out: &mut Vec<u8>) {
    out.extend_from_slice(b"\x1b[");
    out.extend_from_slice(plane.code());
    match colours {
        Colours::True => {
            out.extend_from_slice(b";2");
            for channel in rgb {
                out.push(b';');
                push_number(u32::from(channel), out);
            }
        }
        Colours::Palette256 => {
            out.extend_from_slice(b";5;");
            let index = anstyle_lossy::rgb_to_xterm(anstyle::RgbColor(rgb[0], rgb[1], rgb[2]));
            push_number(u32::from(index.0), out);
        }
    }
    out.push(b'm');
}

/// `n` in decimal, without the formatting machinery: this runs for every
/// colour change of every frame.
pub(super) fn push_number(n: u32, out: &mut Vec<u8>) {
    let mut digits = [0u8; 10];
    let mut len = 0;
    let mut rest = n;
    loop {
        digits[len] = b'0' + (rest % 10) as u8;
        len += 1;
        rest /= 10;
        if rest == 0 {
            break;
        }
    }
    out.extend(digits[..len].iter().rev());
}
