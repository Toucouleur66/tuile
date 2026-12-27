// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! How a frame reaches the terminal, and how much of the terminal it covers.

/// The colours half-block cells are written in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Colours {
    /// 24-bit: each cell's two colours exactly.
    True,
    /// The xterm 256-colour palette: each colour's nearest entry.
    Palette256,
}

/// How a frame is sent: a closed set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Output {
    /// Each cell an upper half block, its foreground the upper pixel and its
    /// background the lower one: two pixels a cell, in any terminal.
    HalfBlocks(Colours),
    /// The APC graphics protocol: RGBA, zlib-compressed, base64, in chunks.
    ApcGraphics,
    /// The OSC 1337 inline-image protocol: a PNG, base64.
    OscInlineImage,
    /// Sixel: at most 256 colours a frame, quantised for that frame.
    Sixel,
}

impl Output {
    /// As the status line and the log name it.
    pub fn name(self) -> &'static str {
        match self {
            Self::HalfBlocks(Colours::True) => "half-block cells, 24-bit",
            Self::HalfBlocks(Colours::Palette256) => "half-block cells, 256 colours",
            Self::ApcGraphics => "APC graphics",
            Self::OscInlineImage => "OSC inline image",
            Self::Sixel => "sixel",
        }
    }

    /// Whether the terminal is sent pixels rather than cells.
    pub fn sends_pixels(self) -> bool {
        !matches!(self, Self::HalfBlocks(_))
    }
}

/// What the command line forces, if anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OutputChoice {
    /// What the terminal answers it can show.
    #[default]
    Detected,
    Cells,
    Apc,
    Osc,
    Sixel,
}

impl OutputChoice {
    pub fn named(name: &str) -> Result<Self, String> {
        match name {
            "auto" => Ok(Self::Detected),
            "cells" => Ok(Self::Cells),
            "apc" => Ok(Self::Apc),
            "osc" => Ok(Self::Osc),
            "sixel" => Ok(Self::Sixel),
            other => Err(format!(
                "unknown output `{other}` (auto, cells, apc, osc, sixel)"
            )),
        }
    }
}

/// The colours the command line forces, if any.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ColourChoice {
    #[default]
    Detected,
    Exactly(Colours),
}

impl ColourChoice {
    pub fn named(name: &str) -> Result<Self, String> {
        match name {
            "auto" => Ok(Self::Detected),
            "24bit" | "truecolor" => Ok(Self::Exactly(Colours::True)),
            "256" => Ok(Self::Exactly(Colours::Palette256)),
            other => Err(format!("unknown colours `{other}` (auto, 24bit, 256)")),
        }
    }
}

/// The terminal as measured: its cells, and its text area in pixels when
/// it says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalSize {
    pub cols: u16,
    pub rows: u16,
    pub pixels: Option<(u32, u32)>,
}

/// Rows of text under the picture: the status line.
pub const STATUS_ROWS: u16 = 1;

/// Pixels a half-block cell holds, across and down.
const HALF_BLOCK_PIXELS: (u32, u32) = (1, 2);

/// Sixel draws in bands of six pixel rows: a picture whose height is not a
/// multiple would spill a band onto the status line.
pub const SIXEL_BAND: u32 = 6;

/// Where the picture goes and how large a frame the engine draws for it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Layout {
    /// Cells the picture covers, from the top-left corner.
    pub cols: u16,
    pub rows: u16,
    /// The status line's row, 0-based.
    pub status_row: u16,
    /// The frame the engine draws, device pixels.
    pub frame: (u32, u32),
    /// A cell in pixels, as the frame maps onto the cells.
    pub cell: (f64, f64),
}

impl Layout {
    /// The frame's pixel under the centre of cell `(col, row)`, 0-based.
    pub fn pixel_of(&self, col: u16, row: u16) -> (f64, f64) {
        let row = row.min(self.rows.saturating_sub(1));
        (
            (f64::from(col) + 0.5) * self.cell.0,
            (f64::from(row) + 0.5) * self.cell.1,
        )
    }
}

/// The first of `said` that is a measure of a text area of `cols` × `rows`
/// cells, in the order they are asked. A size that gives a cell less than
/// two pixels each way is none: a terminal reached over a network may report
/// a text area of one pixel. It is taken as not said.
pub fn first_measure(cols: u16, rows: u16, said: [Option<(u32, u32)>; 3]) -> Option<(u32, u32)> {
    said.into_iter()
        .flatten()
        .find(|&(w, h)| w >= 2 * u32::from(cols) && h >= 2 * u32::from(rows))
}

/// The pixels of a cell taken for a terminal that shows pixels and does not
/// say how many a cell has.
const UNSAID_CELL: (u32, u32) = (10, 20);

/// The layout of `output` on `terminal`: every row but the status line, at
/// the terminal's own pixels for a pixel protocol (two pixels a cell for
/// cells, or when the terminal does not say its pixels), no larger than
/// `largest` when it is said.
pub fn layout(output: Output, terminal: TerminalSize, largest: Option<(u32, u32)>) -> Layout {
    let cols = terminal.cols.max(1);
    let rows = terminal.rows.saturating_sub(STATUS_ROWS).max(1);
    let cell_pixels = match (output.sends_pixels(), terminal.pixels) {
        (true, Some((w, h))) if w > 0 && h > 0 => (
            f64::from(w) / f64::from(terminal.cols.max(1)),
            f64::from(h) / f64::from(terminal.rows.max(1)),
        ),
        // A pixel protocol whose terminal does not say its pixels: a cell
        // of an ordinary size, which the terminal scales to its own.
        (true, _) => (f64::from(UNSAID_CELL.0), f64::from(UNSAID_CELL.1)),
        _ => (
            f64::from(HALF_BLOCK_PIXELS.0),
            f64::from(HALF_BLOCK_PIXELS.1),
        ),
    };
    let full = (
        (f64::from(cols) * cell_pixels.0).floor() as u32,
        (f64::from(rows) * cell_pixels.1).floor() as u32,
    );
    let mut frame = fit_within(full, largest);
    if output == Output::Sixel {
        frame.1 = (frame.1 / SIXEL_BAND * SIXEL_BAND).max(SIXEL_BAND);
    }
    let frame = (frame.0.max(1), frame.1.max(1));
    Layout {
        cols,
        rows,
        status_row: rows,
        frame,
        cell: (
            f64::from(frame.0) / f64::from(cols),
            f64::from(frame.1) / f64::from(rows),
        ),
    }
}

/// `size`, scaled down to fit within `largest` with its shape kept.
fn fit_within(size: (u32, u32), largest: Option<(u32, u32)>) -> (u32, u32) {
    let Some((w, h)) = largest else {
        return size;
    };
    let scale = (f64::from(w) / f64::from(size.0.max(1)))
        .min(f64::from(h) / f64::from(size.1.max(1)))
        .min(1.0);
    (
        (f64::from(size.0) * scale).floor() as u32,
        (f64::from(size.1) * scale).floor() as u32,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A terminal over a network said its text area was one pixel, and was
    /// sent frames of one pixel: that is no measure, the next source is.
    #[test]
    fn a_text_area_of_a_pixel_is_not_a_measure() {
        let one = Some((1, 1));
        assert_eq!(first_measure(60, 40, [one, None, None]), None);
        assert_eq!(
            first_measure(60, 40, [one, Some((0, 0)), Some((600, 800))]),
            Some((600, 800))
        );
        let first = Some((1200, 1600));
        assert_eq!(
            first_measure(60, 40, [first, Some((600, 800)), None]),
            first
        );
    }

    /// With no measure, a pixel protocol still gets a picture finer than
    /// its cells, in the shape of ordinary ones; half-blocks are unchanged.
    #[test]
    fn a_pixel_protocol_with_no_measure_is_sent_a_picture_all_the_same() {
        let terminal = TerminalSize {
            cols: 60,
            rows: 41,
            pixels: None,
        };
        for output in [Output::ApcGraphics, Output::Sixel] {
            let (w, h) = layout(output, terminal, None).frame;
            assert!(w >= 60 * 4 && h >= 40 * 8, "{output:?}: {w}x{h}");
        }
        let cells = layout(Output::HalfBlocks(Colours::True), terminal, None);
        assert_eq!(cells.frame, (60, 80));
    }

    #[test]
    fn cells_are_two_pixels_tall_and_leave_the_status_line() {
        let terminal = TerminalSize {
            cols: 80,
            rows: 24,
            pixels: Some((800, 480)),
        };
        let l = layout(Output::HalfBlocks(Colours::True), terminal, None);
        assert_eq!((l.cols, l.rows, l.status_row), (80, 23, 23));
        assert_eq!(l.frame, (80, 46));
    }

    #[test]
    fn a_pixel_protocol_takes_the_terminals_pixels_within_the_largest() {
        let terminal = TerminalSize {
            cols: 100,
            rows: 41,
            pixels: Some((1000, 820)),
        };
        let l = layout(Output::ApcGraphics, terminal, None);
        assert_eq!(l.frame, (1000, 800));
        let l = layout(Output::ApcGraphics, terminal, Some((500, 500)));
        assert_eq!(l.frame, (500, 400));
        let l = layout(Output::Sixel, terminal, None);
        assert_eq!(l.frame.1 % SIXEL_BAND, 0);
    }
}
