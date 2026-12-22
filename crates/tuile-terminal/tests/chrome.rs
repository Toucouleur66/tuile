// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The status line, its panel and the help page, written as bytes and read
//! back through a terminal emulator (`tuile_terminal::replay`): what they
//! leave on the screen, and what they take back.

use tuile_terminal::chrome::{
    draw_credits, draw_help, draw_picker, draw_status, rescaled, Picker, Placed, StatsMode,
    LAYERS_TITLE, REPORT_LINES, TILESETS_TITLE,
};
use tuile_terminal::encode::{Encoder, Frame, Span};
use tuile_terminal::output::{Colours, Output, TerminalSize};
use tuile_terminal::replay::Replay;

const CELLS: Output = Output::HalfBlocks(Colours::True);
const REPORT: &str = "frames sent: 3\n  engine ready p50 1.0 ms\n  encode (all) p50 2.0 ms\n  zlib p50 0\n  base64 p50 0\n  write blocked p50 0\n  frame interval p50 9\n  bytes a frame p50 0.1 MB\n  write rate p50 5 MB/s\n";

fn terminal(cols: u16, rows: u16) -> TerminalSize {
    TerminalSize {
        cols,
        rows,
        pixels: None,
    }
}

/// A frame of the size the placement draws, distinct from one row to the
/// next, so that a row left over shows.
fn frame(placed: &Placed) -> Vec<u8> {
    let (w, h) = placed.layout.frame;
    let mut rgba = Vec::new();
    for y in 0..h {
        for x in 0..w {
            rgba.extend_from_slice(&[(x * 7 % 256) as u8, (y * 11 % 256) as u8, 90, 255]);
        }
    }
    rgba
}

/// What the terminal is sent for the picture and the status, as the
/// session sends them.
fn picture(encoder: &mut Encoder, placed: &Placed, rgba: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::new();
    encoder
        .encode(
            Frame {
                rgba,
                size: placed.layout.frame,
            },
            Span {
                cols: placed.layout.cols,
                rows: placed.layout.rows,
            },
            &mut bytes,
        )
        .expect("the frame encodes");
    draw_status(&mut bytes, placed, "cells · 30.0 fps · ? help", REPORT);
    bytes
}

fn session(cols: u16, rows: u16, stats: StatsMode) -> (Placed, Encoder, Replay) {
    let placed = Placed::new(CELLS, terminal(cols, rows), None, stats);
    (placed, Encoder::new(CELLS), Replay::new(cols, rows, (1, 2)))
}

/// **The help shown then hidden leaves the screen as it was**: every cell,
/// text and colours, is the same as before the page.
#[test]
fn the_help_shown_then_hidden_leaves_the_screen_as_before() {
    let (placed, mut encoder, mut screen) = session(70, 30, StatsMode::Compact);
    let rgba = frame(&placed);
    screen.feed(&picture(&mut encoder, &placed, &rgba));
    let before = screen.screen_state();

    let mut page = Vec::new();
    draw_help(&mut page, &placed, CELLS, "");
    screen.feed(&page);
    let text = screen.text();
    assert!(text.contains("show or hide this help"), "{text}");
    assert!(text.contains("output: half-block cells, 24-bit"), "{text}");
    assert!(
        !text.contains('\u{2580}'),
        "half blocks left under the page"
    );
    assert_ne!(screen.screen_state(), before);

    screen.feed(&picture(&mut encoder, &placed, &rgba));
    assert_eq!(screen.screen_state(), before);
}

/// The page covers the picture's every cell, even when the page is cut, and
/// the cut says so.
#[test]
fn a_short_terminal_cuts_the_page_and_says_so() {
    let (placed, mut encoder, mut screen) = session(60, 12, StatsMode::Compact);
    screen.feed(&picture(&mut encoder, &placed, &frame(&placed)));
    let mut page = Vec::new();
    draw_help(&mut page, &placed, CELLS, "");
    screen.feed(&page);
    let text = screen.text();
    assert!(text.contains("enlarge the terminal"), "{text}");
    assert!(!text.contains('\u{2580}'), "{text}");
}

/// **A resize while the help is up**: the terminal is now another size, the
/// page is written again for it and covers it whole; closed, the last frame
/// is shown rescaled to the new size at once, and the engine's frame of that
/// size then replaces it: nothing of the page, nothing blank.
#[test]
fn a_resize_while_the_help_is_up_leaves_nothing_of_either_size() {
    let old = Placed::new(CELLS, terminal(70, 30), None, StatsMode::Compact);
    let old_frame = frame(&old);
    let (placed, mut encoder, mut screen) = session(90, 40, StatsMode::Compact);
    let rgba = frame(&placed);
    // A bigger terminal holding the page written for it.
    let mut page = Vec::new();
    draw_help(&mut page, &placed, CELLS, "");
    screen.feed(&page);
    let text = screen.text();
    assert!(text.contains("show or hide this help"));
    assert!(!text.contains('\u{2580}'));
    // Closed, the engine not yet at the new size: the old frame, rescaled.
    let shown = rescaled(&old_frame, old.layout.frame, placed.layout.frame);
    screen.feed(&picture(&mut encoder, &placed, &shown));
    assert_every_picture_row_has_ground(&screen, &placed);
    // Then the engine's own frame of the size.
    screen.feed(&picture(&mut encoder, &placed, &rgba));
    let (_, _, mut fresh) = session(90, 40, StatsMode::Compact);
    fresh.feed(&picture(&mut Encoder::new(CELLS), &placed, &rgba));
    assert_eq!(screen.screen_state(), fresh.screen_state());
}

/// Every row the picture covers holds picture (a half block), none is blank.
fn assert_every_picture_row_has_ground(screen: &Replay, placed: &Placed) {
    let text = screen.text();
    let rows: Vec<&str> = text.lines().collect();
    for row in 0..usize::from(placed.layout.rows) {
        assert!(
            rows.get(row).is_some_and(|r| r.contains('\u{2580}')),
            "row {row} of {} is blank: {text}",
            placed.layout.rows
        );
    }
}

/// **A layout change never shows a blank picture**: the stats go from
/// compact to full and back, the picture's rows change, and at every step
/// every row the picture covers holds ground: the old frame rescaled, until
/// the engine's own arrives.
#[test]
fn a_change_of_layout_never_shows_a_blank_picture() {
    let (mut placed, mut encoder, mut screen) = session(70, 30, StatsMode::Compact);
    let mut rgba = frame(&placed);
    screen.feed(&picture(&mut encoder, &placed, &rgba));
    assert_every_picture_row_has_ground(&screen, &placed);
    for stats in [StatsMode::Full, StatsMode::Off, StatsMode::Compact] {
        let next = Placed::new(CELLS, terminal(70, 30), None, stats);
        assert_ne!(next.layout.rows, placed.layout.rows, "{stats:?}");
        let shown = rescaled(&rgba, placed.layout.frame, next.layout.frame);
        screen.feed(&picture(&mut encoder, &next, &shown));
        assert_every_picture_row_has_ground(&screen, &next);
        // The status under the picture is what the mode says.
        assert_eq!(
            screen.text().contains("write rate"),
            stats == StatsMode::Full
        );
        rgba = frame(&next);
        placed = next;
    }
}

/// An image the APC graphics protocol holds is deleted by the page, and the
/// next frame puts one back.
#[test]
fn the_page_deletes_the_images_of_the_graphics_protocol() {
    let placed = Placed::new(
        Output::ApcGraphics,
        TerminalSize {
            cols: 40,
            rows: 20,
            pixels: Some((400, 400)),
        },
        None,
        StatsMode::Compact,
    );
    let mut screen = Replay::new(40, 20, (10, 20));
    let mut encoder = Encoder::new(Output::ApcGraphics);
    let rgba = frame(&placed);
    screen.feed(&picture(&mut encoder, &placed, &rgba));
    assert!(screen.has_images());
    let mut page = Vec::new();
    draw_help(&mut page, &placed, Output::ApcGraphics, "");
    screen.feed(&page);
    assert!(!screen.has_images());
    assert!(screen.text().contains("APC graphics"));
    screen.feed(&picture(&mut encoder, &placed, &rgba));
    assert!(screen.has_images());
}

/// **Cycling the stats changes the picture's rows**, and the rows left are
/// blank: off gives the status line's row to the picture; full takes rows
/// for the report, and what the panel held is gone when it goes.
#[test]
fn the_stats_cycle_changes_the_pictures_rows() {
    let rows_of = |stats| {
        Placed::new(CELLS, terminal(70, 30), None, stats)
            .layout
            .rows
    };
    assert_eq!(rows_of(StatsMode::Off), 30);
    assert_eq!(rows_of(StatsMode::Compact), 29);
    assert_eq!(rows_of(StatsMode::Full), 30 - 1 - REPORT_LINES);

    let (full, mut encoder, mut screen) = session(70, 30, StatsMode::Full);
    screen.feed(&picture(&mut encoder, &full, &frame(&full)));
    assert!(screen.text().contains("write rate"));
    let off = Placed::new(CELLS, terminal(70, 30), None, StatsMode::Off);
    let rgba = frame(&off);
    screen.feed(&picture(&mut encoder, &off, &rgba));
    let text = screen.text();
    assert!(
        !text.contains("write rate") && !text.contains("fps"),
        "{text}"
    );
    // As if it had been Off from the start.
    let mut fresh = Replay::new(70, 30, (1, 2));
    fresh.feed(&picture(&mut Encoder::new(CELLS), &off, &rgba));
    assert_eq!(screen.screen_state(), fresh.screen_state());
}

const CREDITS: &str = "Fake imagery · Tiles by Nobody and Somebody Else, used under their licence; Terrain from the Fake Survey 2026, all rights reserved, https://example.invalid/terms";

/// The text of the screen's row `row`.
fn row_text(screen: &Replay, row: usize) -> String {
    screen
        .text()
        .lines()
        .nth(row)
        .unwrap_or("")
        .trim_end()
        .to_owned()
}

fn encoded(output: Output, placed: &Placed, bytes: &mut Vec<u8>) {
    Encoder::new(output)
        .encode(
            Frame {
                rgba: &frame(placed),
                size: placed.layout.frame,
            },
            Span {
                cols: placed.layout.cols,
                rows: placed.layout.rows,
            },
            bytes,
        )
        .expect("the frame encodes");
}

/// **The credits are on screen in every stats mode**, wrapped under the
/// picture, whole when they fit: nothing of them is cut, and the picture
/// gives them the rows.
#[test]
fn the_credits_are_shown_whole_whatever_the_stats() {
    for stats in [StatsMode::Off, StatsMode::Compact, StatsMode::Full] {
        let placed = Placed::with_credits(CELLS, terminal(60, 40), None, stats, CREDITS);
        assert!(placed.credit_rows >= 3, "{stats:?}: wrapped on rows");
        let mut screen = Replay::new(60, 40, (1, 2));
        let mut bytes = Vec::new();
        encoded(CELLS, &placed, &mut bytes);
        draw_credits(&mut bytes, &placed, CREDITS);
        draw_status(&mut bytes, &placed, "cells · 30 fps", REPORT);
        screen.feed(&bytes);
        let under: Vec<String> = (0..usize::from(placed.credit_rows))
            .map(|n| row_text(&screen, usize::from(placed.layout.rows) + n))
            .collect();
        let said: Vec<&str> = under.iter().flat_map(|l| l.split_whitespace()).collect();
        let wanted: Vec<&str> = CREDITS.split_whitespace().collect();
        assert_eq!(said, wanted, "{stats:?}: {under:?}");
        assert_every_picture_row_has_ground(&screen, &placed);
        let status = usize::from(placed.layout.rows + placed.credit_rows);
        assert_eq!(
            row_text(&screen, status).contains("30 fps"),
            stats != StatsMode::Off,
            "{stats:?}"
        );
    }
}

/// The credits are drawn under a graphics protocol's image as well: the
/// image is above the cells it covers, the credits are in rows it does not.
#[test]
fn the_credits_are_shown_under_a_pixel_image_too() {
    let placed = Placed::with_credits(
        Output::ApcGraphics,
        TerminalSize {
            cols: 60,
            rows: 30,
            pixels: Some((600, 600)),
        },
        None,
        StatsMode::Compact,
        CREDITS,
    );
    let mut screen = Replay::new(60, 30, (10, 20));
    let mut bytes = Vec::new();
    encoded(Output::ApcGraphics, &placed, &mut bytes);
    draw_credits(&mut bytes, &placed, CREDITS);
    screen.feed(&bytes);
    assert!(screen.has_images());
    let text = screen.text();
    for word in CREDITS.split_whitespace() {
        assert!(text.contains(word), "{word} missing: {text}");
    }
}

/// **Never cut silently**: credits too long for their rows end the last row
/// with an ellipsis, and the help page has them whole.
#[test]
fn credits_that_do_not_fit_say_so_and_the_help_has_them_whole() {
    let long = CREDITS.repeat(6);
    let placed = Placed::with_credits(CELLS, terminal(40, 16), None, StatsMode::Off, &long);
    assert_eq!(placed.credit_rows, 4, "a quarter of the rows");
    let mut bytes = Vec::new();
    draw_credits(&mut bytes, &placed, &long);
    let mut screen = Replay::new(40, 16, (1, 2));
    screen.feed(&bytes);
    let last = row_text(
        &screen,
        usize::from(placed.layout.rows + placed.credit_rows - 1),
    );
    assert!(last.ends_with('\u{2026}'), "{last}");
    let wide = Placed::new(CELLS, terminal(200, 200), None, StatsMode::Off);
    let mut page = Vec::new();
    draw_help(&mut page, &wide, CELLS, &long);
    let mut screen = Replay::new(200, 200, (1, 2));
    screen.feed(&page);
    let said = screen
        .text()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let whole = long.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(said.contains(&whole), "{said}");
}

fn layer_list() -> Vec<(String, String)> {
    vec![
        ("Fake aerial".to_owned(), "Aerial by Nobody".to_owned()),
        ("Fake map".to_owned(), "Map by Somebody".to_owned()),
        ("Fake relief".to_owned(), "Relief by Another".to_owned()),
    ]
}

/// **The layers panel**: opened, it takes rows under the picture, which
/// shrinks and never goes blank (the old frame rescaled), and lists every
/// layer with its attribution, the current one marked; closed, the screen
/// is what it was before, with nothing of the panel.
#[test]
fn the_layers_panel_opens_and_closes_leaving_the_screen_as_before() {
    let layers = layer_list();
    let (closed, mut encoder, mut screen) = session(80, 30, StatsMode::Compact);
    let rgba = frame(&closed);
    screen.feed(&picture(&mut encoder, &closed, &rgba));
    let before = screen.screen_state();

    let wanted = tuile_terminal::chrome::picker_rows(layers.len());
    let open = Placed::with_panel(
        CELLS,
        terminal(80, 30),
        None,
        StatsMode::Compact,
        "",
        wanted,
    );
    assert_eq!(open.panel_rows, wanted);
    assert_eq!(open.layout.rows, closed.layout.rows - wanted);
    let shown = rescaled(&rgba, closed.layout.frame, open.layout.frame);
    let mut bytes = Vec::new();
    encoded_frame(&mut encoder, &open, &shown, &mut bytes);
    draw_picker(
        &mut bytes,
        &open,
        &Picker {
            title: LAYERS_TITLE,
            items: &layers,
            marked: &[1],
            cursor: 2,
            numbered: true,
        },
    );
    draw_status(&mut bytes, &open, "cells · 30 fps", REPORT);
    screen.feed(&bytes);
    assert_every_picture_row_has_ground(&screen, &open);
    let text = screen.text();
    for (name, owner) in &layers {
        assert!(text.contains(name) && text.contains(owner), "{text}");
    }
    assert!(
        text.contains("* 2 Fake map"),
        "the current layer is marked: {text}"
    );

    // Closed: the last frame rescaled back, then the engine's: as before.
    let back = rescaled(&shown, open.layout.frame, closed.layout.frame);
    let mut bytes = Vec::new();
    encoded_frame(&mut encoder, &closed, &back, &mut bytes);
    draw_status(&mut bytes, &closed, "cells · 30 fps", REPORT);
    screen.feed(&bytes);
    screen.feed(&picture(&mut encoder, &closed, &rgba));
    assert_eq!(screen.screen_state(), before);
    assert!(!screen.text().contains("Fake map"));
}

fn encoded_frame(encoder: &mut Encoder, placed: &Placed, rgba: &[u8], bytes: &mut Vec<u8>) {
    encoder
        .encode(
            Frame {
                rgba,
                size: placed.layout.frame,
            },
            Span {
                cols: placed.layout.cols,
                rows: placed.layout.rows,
            },
            bytes,
        )
        .expect("the frame encodes");
}

/// A short terminal gives the panel what the picture can spare and no more:
/// the list scrolls, the picture keeps its minimum.
#[test]
fn a_short_terminal_scrolls_the_layers_panel() {
    let layers = layer_list();
    let placed = Placed::with_panel(CELLS, terminal(80, 8), None, StatsMode::Off, "", 4);
    assert_eq!(placed.layout.rows, 4);
    assert_eq!(placed.panel_rows, 4);
    let tight = Placed::with_panel(CELLS, terminal(80, 6), None, StatsMode::Off, "", 4);
    assert_eq!(tight.layout.rows, 4);
    assert_eq!(tight.panel_rows, 2);
    let mut bytes = Vec::new();
    draw_picker(
        &mut bytes,
        &tight,
        &Picker {
            title: LAYERS_TITLE,
            items: &layers,
            marked: &[0],
            cursor: 2,
            numbered: true,
        },
    );
    let mut screen = Replay::new(80, 6, (1, 2));
    screen.feed(&bytes);
    assert!(screen.text().contains("Fake relief"), "{}", screen.text());
}

/// **The 3D Tiles panel**: several tilesets can be on at once, each marked;
/// the panel is the same rows under the picture, which keeps its ground.
#[test]
fn the_tilesets_panel_marks_every_tileset_that_is_on() {
    let tilesets = vec![
        ("Fake mesh".to_owned(), "asset 7".to_owned()),
        ("Fake city".to_owned(), "asset 8".to_owned()),
        ("Fake coast".to_owned(), "asset 9".to_owned()),
    ];
    let (closed, mut encoder, mut screen) = session(80, 30, StatsMode::Compact);
    let rgba = frame(&closed);
    screen.feed(&picture(&mut encoder, &closed, &rgba));
    let wanted = tuile_terminal::chrome::picker_rows(tilesets.len());
    let open = Placed::with_panel(
        CELLS,
        terminal(80, 30),
        None,
        StatsMode::Compact,
        "",
        wanted,
    );
    let shown = rescaled(&rgba, closed.layout.frame, open.layout.frame);
    let mut bytes = Vec::new();
    encoded_frame(&mut encoder, &open, &shown, &mut bytes);
    draw_picker(
        &mut bytes,
        &open,
        &Picker {
            title: TILESETS_TITLE,
            items: &tilesets,
            marked: &[0, 2],
            cursor: 1,
            numbered: true,
        },
    );
    draw_status(&mut bytes, &open, "cells · 30 fps", REPORT);
    screen.feed(&bytes);
    assert_every_picture_row_has_ground(&screen, &open);
    let text = screen.text();
    assert!(text.contains("3D Tiles"), "{text}");
    assert!(text.contains("* 1 Fake mesh"), "{text}");
    assert!(text.contains("  2 Fake city"), "off, unmarked: {text}");
    assert!(text.contains("* 3 Fake coast"), "{text}");
}

/// **The budget panel**: text rows under the picture, scrolled from a top
/// line, with no choices numbered; the picture keeps its ground and the
/// status line stays below them.
#[test]
fn the_budget_panel_shows_its_lines_under_the_picture() {
    let lines: Vec<(String, String)> = [
        "pressure normal · thermal 0 · SSE scale 1.00",
        "terrain  ####|.....! 12.0/20.0 MiB ok",
        "imagery  #####|....! 40.0/30.0 MiB ALERT",
    ]
    .iter()
    .map(|l| ((*l).to_owned(), String::new()))
    .collect();
    let (closed, mut encoder, mut screen) = session(80, 30, StatsMode::Compact);
    let rgba = frame(&closed);
    screen.feed(&picture(&mut encoder, &closed, &rgba));
    let wanted = tuile_terminal::chrome::picker_rows(lines.len());
    let open = Placed::with_panel(
        CELLS,
        terminal(80, 30),
        None,
        StatsMode::Compact,
        "",
        wanted,
    );
    let shown = rescaled(&rgba, closed.layout.frame, open.layout.frame);
    let mut bytes = Vec::new();
    encoded_frame(&mut encoder, &open, &shown, &mut bytes);
    draw_picker(
        &mut bytes,
        &open,
        &Picker {
            title: "budget · classes (1 of 4)",
            items: &lines,
            marked: &[],
            cursor: 0,
            numbered: false,
        },
    );
    draw_status(&mut bytes, &open, "cells · 30 fps", REPORT);
    screen.feed(&bytes);
    assert_every_picture_row_has_ground(&screen, &open);
    let text = screen.text();
    assert!(text.contains("budget · classes (1 of 4)"), "{text}");
    assert!(
        text.contains("imagery  #####|....! 40.0/30.0 MiB ALERT"),
        "{text}"
    );
    assert!(
        !text.contains("1 terrain"),
        "text lines are not numbered: {text}"
    );
}
