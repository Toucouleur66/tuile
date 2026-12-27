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
    /// Rows of credits under the picture, the first of them directly under
    /// it; the status follows.
    pub credit_rows: u16,
    /// Rows of the open panel, between the credits and the status.
    pub panel_rows: u16,
    pub terminal_rows: u16,
}

impl Placed {
    pub fn new(
        output: Output,
        terminal: TerminalSize,
        largest: Option<(u32, u32)>,
        asked: StatsMode,
    ) -> Self {
        Self::with_panel(output, terminal, largest, asked, "", 0)
    }

    /// As [`Placed::new`], with `credits` shown in rows of their own under
    /// the picture, in every mode and whatever the stats: whose pictures
    /// these are is a licence matter, the figures are not. The credits come
    /// first in the rows there are.
    pub fn with_credits(
        output: Output,
        terminal: TerminalSize,
        largest: Option<(u32, u32)>,
        asked: StatsMode,
        credits: &str,
    ) -> Self {
        Self::with_panel(output, terminal, largest, asked, credits, 0)
    }

    /// As [`Placed::with_credits`], with a panel of `panel` rows wanted under
    /// the credits: after the credits, before the stats, in the rows the
    /// picture can spare.
    pub fn with_panel(
        output: Output,
        terminal: TerminalSize,
        largest: Option<(u32, u32)>,
        asked: StatsMode,
        credits: &str,
        panel: u16,
    ) -> Self {
        let total = terminal.rows.max(1);
        let wanted_credits =
            u16::try_from(wrap(credits, usize::from(terminal.cols.max(2)) - 1).len())
                .unwrap_or(u16::MAX);
        let credit_rows = wanted_credits.min(max_credit_rows(total));
        let after_credits = total
            .saturating_sub(MIN_PICTURE_ROWS)
            .saturating_sub(credit_rows);
        let panel_rows = panel.min(after_credits);
        let room = after_credits - panel_rows;
        let wanted = match asked {
            StatsMode::Off => 0,
            StatsMode::Compact => 1,
            StatsMode::Full => 1 + REPORT_LINES,
        };
        let status_taken = wanted.min(room);
        let taken = status_taken + credit_rows + panel_rows;
        let stats = match status_taken {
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
            credit_rows,
            panel_rows,
            terminal_rows: total,
        }
    }

    /// The first row of the panel.
    pub fn panel_row(&self) -> u16 {
        self.layout.rows + self.credit_rows
    }

    /// The row of the status line.
    pub fn status_row(&self) -> u16 {
        self.panel_row() + self.panel_rows
    }

    /// Rows of the status: its line and its panel.
    pub fn status_rows(&self) -> u16 {
        self.terminal_rows.saturating_sub(self.status_row())
    }
}

/// The most rows the credits take of a terminal of `rows`: a quarter, one at
/// least; what does not fit is said by the help page, which has the whole
/// text.
fn max_credit_rows(rows: u16) -> u16 {
    (rows / 4).max(1).min(rows.saturating_sub(2))
}

/// `text` wrapped at spaces to lines of at most `width` characters; a word
/// longer than a line is cut at the width. No line is empty.
pub fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let mut word = word;
        while word.chars().count() > width {
            if !line.is_empty() {
                lines.push(std::mem::take(&mut line));
            }
            let cut = word
                .char_indices()
                .nth(width)
                .map_or(word.len(), |(i, _)| i);
            lines.push(word[..cut].to_owned());
            word = &word[cut..];
        }
        if word.is_empty() {
            continue;
        }
        let joined = line.chars().count() + usize::from(!line.is_empty()) + word.chars().count();
        if !line.is_empty() && joined > width {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

/// The credits as drawn in `rows` rows of `cols` columns: wrapped, and when
/// they do not fit the last row ends with an ellipsis (the help has them
/// whole).
pub fn credit_lines(credits: &str, cols: u16, rows: u16) -> Vec<String> {
    let mut lines = wrap(credits, usize::from(cols.max(2)) - 1);
    let rows = usize::from(rows);
    if lines.len() > rows {
        lines.truncate(rows);
        if let Some(last) = lines.last_mut() {
            let keep = usize::from(cols.max(3)) - 3;
            *last = format!("{}…", last.chars().take(keep).collect::<String>());
        }
    }
    lines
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
    reversed_line(out, placed.status_row(), cols, line);
    if placed.stats == StatsMode::Full {
        for (n, text) in report
            .lines()
            .take(usize::from(placed.status_rows().saturating_sub(1)))
            .enumerate()
        {
            reversed_line(out, placed.status_row() + 1 + n as u16, cols, text);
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

/// The credits under the picture: whose pictures these are, wrapped in their
/// rows (plain video, to tell them from the status), each row written whole.
pub fn draw_credits(out: &mut Vec<u8>, placed: &Placed, credits: &str) {
    let lines = credit_lines(credits, placed.layout.cols, placed.credit_rows);
    for n in 0..placed.credit_rows {
        let text = lines.get(usize::from(n)).map_or("", String::as_str);
        row_at(out, placed.layout.rows + n);
        out.extend_from_slice(b"\x1b[0m");
        out.extend_from_slice(padded(text, placed.layout.cols).as_bytes());
    }
}

/// The title of the imagery layers panel.
pub const LAYERS_TITLE: &str = "imagery layer: Up Down, 1-9 or Enter choose, a, Tab or Esc close";

/// The title of the 3D Tiles panel.
pub const TILESETS_TITLE: &str =
    "3D Tiles (* = on): Up Down, 1-9 or Enter switch, g, Tab or Esc close";

/// A list a panel shows: the imagery layers, or the 3D Tiles tilesets.
#[derive(Debug, Clone, Copy)]
pub struct Picker<'a> {
    /// What the first row says, and the keys.
    pub title: &'a str,
    /// Each line's name and what is said of it.
    pub items: &'a [(String, String)],
    /// The lines marked: the layer drawn, the tilesets on.
    pub marked: &'a [usize],
    /// The line under the cursor; in text (not `numbered`) the first line
    /// shown.
    pub cursor: usize,
    /// Whether the lines are choices, numbered and the cursor's reversed;
    /// else they are text, scrolled to `cursor`.
    pub numbered: bool,
}

/// Rows the picker wants: its title and a line a layer.
pub fn picker_rows(layers: usize) -> u16 {
    u16::try_from(layers + 1).unwrap_or(u16::MAX)
}

/// The picker's lines for `rows` rows of `cols` columns: the title, then the
/// layers, scrolled so that the cursor is in view; each says whether it is
/// the one under the cursor.
pub fn picker_lines(picker: &Picker<'_>, cols: u16, rows: u16) -> Vec<(String, bool)> {
    let rows = usize::from(rows);
    if rows == 0 {
        return Vec::new();
    }
    let room = rows - 1;
    let last_first = picker.items.len().saturating_sub(room);
    let first = if picker.numbered {
        (picker.cursor + 1).saturating_sub(room).min(last_first)
    } else {
        picker.cursor.min(last_first)
    };
    let more = if picker.items.len() <= room {
        String::new()
    } else if picker.numbered {
        format!(" ({} of {})", picker.cursor + 1, picker.items.len())
    } else {
        format!(
            " (lines {}-{} of {})",
            first + 1,
            first + room,
            picker.items.len()
        )
    };
    let fit = |text: String| -> String {
        text.chars()
            .take(usize::from(cols).saturating_sub(1))
            .collect()
    };
    let mut lines = vec![(fit(format!("{}{more}", picker.title)), false)];
    for (n, (name, attribution)) in picker.items.iter().enumerate().skip(first).take(room) {
        if !picker.numbered {
            lines.push((fit(name.clone()), false));
            continue;
        }
        let mark = if picker.marked.contains(&n) { '*' } else { ' ' };
        let line = if attribution.is_empty() {
            format!("{mark}{:>2} {name}", n + 1)
        } else {
            format!("{mark} {} {name} · {attribution}", n + 1)
        };
        lines.push((fit(line), n == picker.cursor));
    }
    lines
}

/// The picker in its rows, under the credits: the cursor's line in reversed
/// video, every row written whole.
pub fn draw_picker(out: &mut Vec<u8>, placed: &Placed, picker: &Picker<'_>) {
    let lines = picker_lines(picker, placed.layout.cols, placed.panel_rows);
    for n in 0..placed.panel_rows {
        let (text, highlighted) = lines
            .get(usize::from(n))
            .map_or(("", false), |(t, h)| (t.as_str(), *h));
        row_at(out, placed.panel_row() + n);
        out.extend_from_slice(if highlighted {
            b"\x1b[0;7m"
        } else {
            b"\x1b[0m"
        });
        out.extend_from_slice(padded(text, placed.layout.cols).as_bytes());
        out.extend_from_slice(b"\x1b[0m");
    }
}

/// The help, as lines of text: the output in use, the keys and the mouse.
pub fn help_lines(output_name: &str, stats: StatsMode, credits: &str, cols: u16) -> Vec<String> {
    let keys = key_lines();
    let width = keys.iter().map(|(label, _)| label.chars().count()).max();
    let mut lines = vec![
        "tuile: keys".to_owned(),
        String::new(),
        format!("output: {output_name}"),
        format!("status line: {}", stats.name()),
        String::new(),
    ];
    // Before the keys: a short terminal cuts the end of the page, and the
    // credits, whole here, are not what is cut.
    if !credits.is_empty() {
        lines.push("credits:".to_owned());
        lines.extend(
            wrap(credits, usize::from(cols.max(4)) - 3)
                .into_iter()
                .map(|l| format!("  {l}")),
        );
        lines.push(String::new());
    }
    let width = width.unwrap_or(0);
    for (label, what) in keys {
        if usize::from(cols) < 2 * width {
            // Too narrow for two columns: one under the other, wrapped.
            lines.extend(wrap(
                &format!("{label}: {what}"),
                usize::from(cols.max(4)) - 2,
            ));
        } else {
            lines.push(format!("{label:<width$}  {what}"));
        }
    }
    lines.push(String::new());
    lines.push("budget views (b):".to_owned());
    for legend in tuile_viewer::offscreen::BUDGET_LEGEND {
        lines.extend(
            wrap(legend, usize::from(cols.max(4)) - 3)
                .into_iter()
                .map(|l| format!("  {l}")),
        );
    }
    lines.push(String::new());
    lines.push("? or h again closes this page".to_owned());
    lines
}

/// The help page over the picture's cells: the APC images deleted, every
/// cell of the picture written (a line of text, padded with spaces), the
/// status line left alone.
pub fn draw_help(out: &mut Vec<u8>, placed: &Placed, output: Output, credits: &str) {
    crate::encode::delete_all_images(out);
    let cols = placed.layout.cols;
    let rows = usize::from(placed.layout.rows);
    let mut lines = help_lines(output.name(), placed.stats, credits, cols);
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
    fn text_wraps_at_spaces_and_long_words_are_cut() {
        assert_eq!(wrap("aa bb cc", 5), ["aa bb", "cc"]);
        assert_eq!(wrap("aa bb cc", 8), ["aa bb cc"]);
        assert_eq!(wrap("abcdefgh ij", 3), ["abc", "def", "gh", "ij"]);
        assert!(wrap("   ", 5).is_empty());
        assert_eq!(wrap("é é é", 3), ["é é", "é"]);
    }

    #[test]
    fn credits_that_do_not_fit_end_with_an_ellipsis() {
        let text = "one two three four five six";
        assert_eq!(
            credit_lines(text, 11, 10),
            ["one two", "three four", "five six"]
        );
        let cut = credit_lines(text, 11, 2);
        assert_eq!(cut.len(), 2);
        assert!(cut[1].ends_with('\u{2026}'), "{cut:?}");
        assert!(cut[1].chars().count() <= 10);
    }

    #[test]
    fn the_credits_come_first_in_the_rows_there_are() {
        let long = "word ".repeat(100);
        let placed = Placed::with_credits(CELLS, terminal(12), None, StatsMode::Full, &long);
        assert_eq!(placed.credit_rows, 3);
        assert_eq!(placed.layout.rows, 4, "the picture keeps its minimum");
        assert_eq!(placed.stats, StatsMode::Full);
        assert_eq!(placed.status_row(), 7);
        // A one-row terminal still shows its picture.
        let tiny = Placed::with_credits(CELLS, terminal(3), None, StatsMode::Full, &long);
        assert_eq!(tiny.layout.rows + tiny.credit_rows + tiny.status_rows(), 3);
    }

    fn layers(n: usize) -> Vec<(String, String)> {
        (1..=n)
            .map(|i| (format!("Layer {i}"), format!("Owner {i}")))
            .collect()
    }

    #[test]
    fn the_picker_marks_the_current_layer_and_highlights_the_cursor() {
        let layers = layers(3);
        let picker = Picker {
            title: LAYERS_TITLE,
            items: &layers,
            marked: &[1],
            cursor: 2,
            numbered: true,
        };
        let lines = picker_lines(&picker, 80, 4);
        assert_eq!(lines.len(), 4);
        assert!(lines[0].0.starts_with("imagery layer"));
        assert_eq!(lines[1], ("  1 Layer 1 · Owner 1".to_owned(), false));
        assert_eq!(lines[2], ("* 2 Layer 2 · Owner 2".to_owned(), false));
        assert_eq!(lines[3], ("  3 Layer 3 · Owner 3".to_owned(), true));
        assert_eq!(picker_rows(3), 4);
    }

    #[test]
    fn text_lines_scroll_from_the_cursor_and_carry_no_numbers() {
        let lines: Vec<(String, String)> = (0..10)
            .map(|n| (format!("budget line {n}"), String::new()))
            .collect();
        let shown = |cursor| {
            picker_lines(
                &Picker {
                    title: "budget",
                    items: &lines,
                    marked: &[],
                    cursor,
                    numbered: false,
                },
                80,
                4,
            )
        };
        let top = shown(0);
        assert_eq!(top[0].0, "budget (lines 1-3 of 10)");
        assert_eq!(top[1], ("budget line 0".to_owned(), false));
        assert_eq!(shown(4)[1].0, "budget line 4");
        // Past the end, the last lines stay in view.
        assert_eq!(shown(99)[3].0, "budget line 9");
        assert!(shown(3).iter().all(|(_, hot)| !hot), "no cursor line");
    }

    #[test]
    fn the_picker_scrolls_to_keep_the_cursor_in_view() {
        let layers = layers(10);
        for cursor in 0..10 {
            let picker = Picker {
                title: LAYERS_TITLE,
                items: &layers,
                marked: &[0],
                cursor,
                numbered: true,
            };
            let lines = picker_lines(&picker, 80, 4);
            assert_eq!(lines.len(), 4);
            let shown = lines.iter().filter(|(_, hot)| *hot).count();
            assert_eq!(shown, 1, "cursor {cursor} in view: {lines:?}");
            assert!(lines[0].0.contains(&format!("({} of 10)", cursor + 1)));
        }
    }

    /// On a telephone's 40 columns the help keeps every word of every key.
    #[test]
    fn the_help_is_whole_in_forty_columns() {
        let lines = help_lines("cells", StatsMode::Compact, "", 40);
        assert!(lines.iter().all(|l| l.chars().count() < 40), "{lines:#?}");
        let words = lines.join(" ");
        let words: String = words.split_whitespace().collect::<Vec<_>>().join(" ");
        for (label, what) in key_lines() {
            assert!(words.contains(&format!("{label}: {what}")), "{label}");
        }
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
