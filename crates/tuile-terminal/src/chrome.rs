// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! What the terminal shows besides the picture: the status line, the panel
//! of the full report, and the help.
//!
//! **The status line and its panel sit under the picture**, in rows of their
//! own: text laid over a picture is not drawn by every output (the APC
//! graphics protocol paints its image above the text cells, a sixel or an
//! inline image replaces them), but rows the picture does not cover are the
//! same in all of them. Off, the picture takes those rows; compact, one row;
//! full, one row and the report under it (as many lines as leave the picture
//! its minimum).
//!
//! **The help is a page in the place of the picture**, for the same reason:
//! it is text on the cells the picture covered, in every output. Showing it
//! deletes the APC images and writes over every cell of the picture; hiding
//! it writes the last frame again (the engine's frames are kept while it is
//! up), so nothing of the page stays.
//!
//! Everything here is bytes for a terminal: no clock, no engine, tested by
//! replaying them.

use crate::input::key_lines;
use crate::output::{layout, Layout, Output, TerminalSize};

/// Rows the picture keeps whatever the status takes, when the terminal has
/// them.
pub const MIN_PICTURE_ROWS: u16 = 4;

/// What the status shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StatsMode {
    Off,
    #[default]
    Compact,
    Full,
}

impl StatsMode {
    pub fn named(name: &str) -> Result<Self, String> {
        match name {
            "off" => Ok(Self::Off),
            "compact" => Ok(Self::Compact),
            "full" => Ok(Self::Full),
            other => Err(format!("unknown stats `{other}` (off, compact, full)")),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Compact => "compact",
            Self::Full => "full",
        }
    }

    /// What `m` goes to: off, compact, full, off…
    pub fn next(self) -> Self {
        match self {
            Self::Off => Self::Compact,
            Self::Compact => Self::Full,
            Self::Full => Self::Off,
        }
    }
}

/// Lines the full report takes (`Stats::report`).
pub const REPORT_LINES: u16 = 9;

/// The layout of the picture and what sits under it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placed {
    pub layout: Layout,
    /// What is really shown: the mode asked for, cut down to what the
    /// terminal has rows for.
    pub stats: StatsMode,
    pub terminal_rows: u16,
}

impl Placed {
    pub fn new(
        output: Output,
        terminal: TerminalSize,
        largest: Option<(u32, u32)>,
        asked: StatsMode,
    ) -> Self {
        let total = terminal.rows.max(1);
        let room = total.saturating_sub(MIN_PICTURE_ROWS);
        let wanted = match asked {
            StatsMode::Off => 0,
            StatsMode::Compact => 1,
            StatsMode::Full => 1 + REPORT_LINES,
        };
        let taken = wanted.min(room);
        let stats = match taken {
            0 => StatsMode::Off,
            1 => StatsMode::Compact,
            _ => StatsMode::Full,
        };
        // `layout` keeps one row for the status; it is given a terminal
        // whose rows leave exactly the picture's, with the pixels scaled so
        // that a cell keeps its size.
        let rows = total - taken + 1;
        let pixels = terminal.pixels.map(|(w, h)| {
            let h = (u64::from(h) * u64::from(rows) / u64::from(total)) as u32;
            (w, h.max(1))
        });
        let layout = layout(
            output,
            TerminalSize {
                cols: terminal.cols,
                rows,
                pixels,
            },
            largest,
        );
        Self {
            layout,
            stats,
            terminal_rows: total,
        }
    }

    /// Rows under the picture.
    pub fn status_rows(&self) -> u16 {
        self.terminal_rows.saturating_sub(self.layout.rows)
    }
}

fn row_at(out: &mut Vec<u8>, row: u16) {
    out.extend_from_slice(format!("\x1b[{};1H", row + 1).as_bytes());
}

/// A line of text on `row`, in reversed video, the width of `cols`.
fn reversed_line(out: &mut Vec<u8>, row: u16, cols: u16, text: &str) {
    row_at(out, row);
    out.extend_from_slice(b"\x1b[0;7m");
    out.extend_from_slice(padded(text, cols).as_bytes());
    out.extend_from_slice(b"\x1b[0m");
}

/// `text` cut or padded to `cols` characters, with a space before it.
fn padded(text: &str, cols: u16) -> String {
    let width = usize::from(cols);
    let mut line: String = format!(" {text}").chars().take(width).collect();
    let pad = width.saturating_sub(line.chars().count());
    line.extend(std::iter::repeat_n(' ', pad));
    line
}

/// The status line, and under it the report when the stats are full: each
/// line the width of the picture, so a line over another leaves nothing of
/// it. Every row under the picture is written whole whenever the status is
/// shown, and the picture covers every other row, so nothing needs erasing
/// when the layout changes (a row is the picture's or the status's, never
/// neither).
pub fn draw_status(out: &mut Vec<u8>, placed: &Placed, line: &str, report: &str) {
    if placed.stats == StatsMode::Off {
        return;
    }
    let cols = placed.layout.cols;
    reversed_line(out, placed.layout.status_row, cols, line);
    if placed.stats == StatsMode::Full {
        for (n, text) in report
            .lines()
            .take(usize::from(placed.status_rows().saturating_sub(1)))
            .enumerate()
        {
            reversed_line(out, placed.layout.status_row + 1 + n as u16, cols, text);
        }
    }
}

/// `rgba`, a frame of `from` pixels, drawn at `to` pixels by nearest
/// neighbour: what is shown at once when the layout changes, until the
/// engine's frame of the new size arrives. The old picture is replaced by a
/// picture, never by a blank.
pub fn rescaled(rgba: &[u8], from: (u32, u32), to: (u32, u32)) -> Vec<u8> {
    let (fw, fh) = (from.0.max(1) as usize, from.1.max(1) as usize);
    let (tw, th) = (to.0 as usize, to.1 as usize);
    let mut out = Vec::with_capacity(tw * th * 4);
    for y in 0..th {
        let sy = (y * fh / th.max(1)).min(fh - 1);
        for x in 0..tw {
            let sx = (x * fw / tw.max(1)).min(fw - 1);
            let at = (sy * fw + sx) * 4;
            out.extend_from_slice(rgba.get(at..at + 4).unwrap_or(&[0, 0, 0, 255]));
        }
    }
    out
}

/// Every cell of the picture written blank: only for a session that has had
/// no frame at all.
pub fn blank_picture(out: &mut Vec<u8>, placed: &Placed) {
    for row in 0..placed.layout.rows {
        row_at(out, row);
        out.extend_from_slice(b"\x1b[0m");
        out.extend_from_slice(padded("", placed.layout.cols).as_bytes());
    }
}

/// The help, as lines of text: the output in use, the keys and the mouse.
pub fn help_lines(output_name: &str, stats: StatsMode) -> Vec<String> {
    let keys = key_lines();
    let width = keys.iter().map(|(label, _)| label.chars().count()).max();
    let mut lines = vec![
        "tuile: keys".to_owned(),
        String::new(),
        format!("output: {output_name}"),
        format!("status line: {}", stats.name()),
        String::new(),
    ];
    for (label, what) in keys {
        lines.push(format!("{label:<w$}  {what}", w = width.unwrap_or(0)));
    }
    lines.push(String::new());
    lines.push("? or h again closes this page".to_owned());
    lines
}

/// The help page over the picture's cells: the APC images deleted, every
/// cell of the picture written (a line of text, padded with spaces), the
/// status line left alone.
pub fn draw_help(out: &mut Vec<u8>, placed: &Placed, output: Output) {
    crate::encode::delete_all_images(out);
    let cols = placed.layout.cols;
    let rows = usize::from(placed.layout.rows);
    let mut lines = help_lines(output.name(), placed.stats);
    if lines.len() > rows {
        // Too short a terminal: the end is cut, and the page says so.
        lines.truncate(rows.max(1));
        if let Some(last) = lines.last_mut() {
            *last = "(enlarge the terminal for the rest)".to_owned();
        }
    }
    for row in 0..placed.layout.rows {
        let text = lines.get(usize::from(row)).map_or("", String::as_str);
        row_at(out, row);
        out.extend_from_slice(b"\x1b[0m");
        out.extend_from_slice(padded(text, cols).as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::Colours;

    const CELLS: Output = Output::HalfBlocks(Colours::True);

    fn terminal(rows: u16) -> TerminalSize {
        TerminalSize {
            cols: 80,
            rows,
            pixels: Some((800, u32::from(rows) * 20)),
        }
    }

    #[test]
    fn a_frame_is_rescaled_by_nearest_neighbour() {
        // Two pixels across, one down: left red, right green.
        let rgba = [255, 0, 0, 255, 0, 255, 0, 255];
        let big = rescaled(&rgba, (2, 1), (4, 2));
        assert_eq!(big.len(), 4 * 2 * 4);
        let pixel = |x: usize, y: usize| &big[(y * 4 + x) * 4..][..4];
        assert_eq!(pixel(0, 0), &[255, 0, 0, 255]);
        assert_eq!(pixel(1, 1), &[255, 0, 0, 255]);
        assert_eq!(pixel(2, 0), &[0, 255, 0, 255]);
        assert_eq!(pixel(3, 1), &[0, 255, 0, 255]);
        let small = rescaled(&rgba, (2, 1), (1, 1));
        assert_eq!(small, [255, 0, 0, 255]);
    }

    #[test]
    fn the_stats_cycle_off_compact_full() {
        let mut mode = StatsMode::Off;
        let mut seen = Vec::new();
        for _ in 0..4 {
            mode = mode.next();
            seen.push(mode);
        }
        assert_eq!(
            seen,
            [
                StatsMode::Compact,
                StatsMode::Full,
                StatsMode::Off,
                StatsMode::Compact
            ]
        );
        assert_eq!(StatsMode::named("full"), Ok(StatsMode::Full));
        assert!(StatsMode::named("loud").is_err());
        assert_eq!(StatsMode::default(), StatsMode::Compact);
    }

    /// The picture uses the rows a hidden status line frees, and gives rows
    /// to the report when it is full.
    #[test]
    fn the_picture_uses_the_rows_the_status_leaves() {
        let rows = |stats| Placed::new(CELLS, terminal(40), None, stats).layout.rows;
        assert_eq!(rows(StatsMode::Off), 40);
        assert_eq!(rows(StatsMode::Compact), 39);
        assert_eq!(rows(StatsMode::Full), 40 - 1 - REPORT_LINES);
    }

    #[test]
    fn the_cell_keeps_its_size_whatever_the_rows() {
        for stats in [StatsMode::Off, StatsMode::Compact, StatsMode::Full] {
            let on = |output, rows| Placed::new(output, terminal(rows), None, stats).layout;
            let l = on(Output::ApcGraphics, 40);
            assert_eq!(l.cell.1.round(), 20.0, "{stats:?}");
            assert_eq!(l.frame.1, (f64::from(l.rows) * l.cell.1).floor() as u32);
        }
    }

    #[test]
    fn a_short_terminal_shows_what_it_has_rows_for() {
        let on = |rows, stats| Placed::new(CELLS, terminal(rows), None, stats);
        // The picture keeps its rows; the status takes what is left.
        assert_eq!(on(6, StatsMode::Full).stats, StatsMode::Full);
        assert_eq!(on(6, StatsMode::Full).layout.rows, 4);
        assert_eq!(on(5, StatsMode::Full).stats, StatsMode::Compact);
        assert_eq!(on(5, StatsMode::Full).layout.rows, 4);
        assert_eq!(on(4, StatsMode::Full).stats, StatsMode::Off);
        assert_eq!(on(4, StatsMode::Full).layout.rows, 4);
        assert_eq!(on(1, StatsMode::Compact).layout.rows, 1);
    }
}
