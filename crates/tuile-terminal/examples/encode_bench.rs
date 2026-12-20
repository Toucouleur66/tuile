// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! What a frame costs to encode and how many bytes it sends, for each of
//! this crate's outputs and for the TUI framework's image widget
//! (`ratatui-image`, through a `ratatui` terminal writing into memory), at
//! the sizes a terminal frame is drawn at. Two frames in a row each time: a
//! stream pays for the second one too, and a framework that diffs its cells
//! pays less for it.
//!
//! ```text
//! cargo run --release -p tuile-terminal --example encode_bench -- [engine-frame.png] > bench.txt
//! ```
//!
//! Without a frame, a synthetic one (a smooth gradient with noise): give it
//! one the engine drew, whose compression is the real one.

use std::time::{Duration, Instant};

use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Rect, Size};
use ratatui::{Terminal, TerminalOptions, Viewport};
use ratatui_image::picker::{Picker, ProtocolType};
use ratatui_image::{Image, Resize};
use tuile_terminal::encode::{Encoder, Frame, Span, Stages};
use tuile_terminal::output::{Colours, Output};

/// A cell of the pixel protocols, pixels, when a case does not say.
const CELL: (u32, u32) = (10, 20);
/// Encodes timed for each figure; the median is said.
const RUNS: usize = 5;

/// A terminal size: cells across and down.
struct Case {
    name: &'static str,
    cols: u16,
    rows: u16,
    cell: (u32, u32),
}

const CASES: [Case; 3] = [
    Case {
        name: "80x24",
        cols: 80,
        rows: 24,
        cell: CELL,
    },
    Case {
        name: "200x60",
        cols: 200,
        rows: 60,
        cell: CELL,
    },
    // A real GPU terminal on a laptop: a text area of 1584x1190 pixels, cells
    // of 16x34 (99 columns, 35 rows and the status line).
    Case {
        name: "99x36 (1584x1190 px)",
        cols: 99,
        rows: 36,
        cell: (16, 34),
    },
];

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let source = match std::env::args().nth(1) {
        Some(path) => {
            let bytes = std::fs::read(path)?;
            tuile_terminal::replay::decode_png(&bytes).ok_or("not a PNG")?
        }
        None => synthetic((1920, 1080)),
    };
    println!(
        "encoder\tterminal\tframe px\tencode ms (median of {RUNS}, 2nd frame)\tbytes (2nd frame)\tof which zlib ms\tbase64 ms"
    );
    for case in CASES {
        for output in [
            Output::HalfBlocks(Colours::True),
            Output::HalfBlocks(Colours::Palette256),
            Output::ApcGraphics,
            Output::OscInlineImage,
            Output::Sixel,
        ] {
            let size = frame_size(output, &case);
            let frames = two_frames(&source, size);
            let (time, bytes, stages) = ours(output, &frames, size, &case);
            println!(
                "tuile-terminal {}\t{}\t{}x{}\t{:.2}\t{bytes}\t{:.2}\t{:.2}",
                output.name(),
                case.name,
                size.0,
                size.1,
                ms(time),
                ms(stages.compress),
                ms(stages.base64)
            );
        }
        for protocol in [
            ProtocolType::Halfblocks,
            ProtocolType::Kitty,
            ProtocolType::Iterm2,
            ProtocolType::Sixel,
        ] {
            let output = match protocol {
                ProtocolType::Halfblocks => Output::HalfBlocks(Colours::True),
                _ => Output::ApcGraphics,
            };
            let size = frame_size(output, &case);
            let frames = two_frames(&source, size);
            let (time, bytes) = widget(protocol, &frames, size, &case)?;
            println!(
                "ratatui-image {protocol:?}\t{}\t{}x{}\t{:.2}\t{bytes}\t-\t-",
                case.name,
                size.0,
                size.1,
                ms(time)
            );
        }
    }
    Ok(())
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1e3
}

fn frame_size(output: Output, case: &Case) -> (u32, u32) {
    let rows = u32::from(case.rows - 1);
    if output.sends_pixels() {
        (u32::from(case.cols) * case.cell.0, rows * case.cell.1)
    } else {
        (u32::from(case.cols), rows * 2)
    }
}

/// The source at `size`, and again shifted by a pixel: two frames of a
/// moving view.
fn two_frames(source: &(Vec<u8>, (u32, u32)), size: (u32, u32)) -> [Vec<u8>; 2] {
    [resize(source, size, 0), resize(source, size, 1)]
}

fn resize(source: &(Vec<u8>, (u32, u32)), size: (u32, u32), shift: u32) -> Vec<u8> {
    let (rgba, from) = source;
    let mut out = Vec::with_capacity(size.0 as usize * size.1 as usize * 4);
    for y in 0..size.1 {
        let sy = (u64::from(y) * u64::from(from.1) / u64::from(size.1)) as usize;
        for x in 0..size.0 {
            let sx = ((u64::from((x + shift) % size.0) * u64::from(from.0)) / u64::from(size.0))
                as usize;
            let i = (sy * from.0 as usize + sx) * 4;
            out.extend_from_slice(&rgba[i..i + 4]);
        }
    }
    out
}

fn synthetic(size: (u32, u32)) -> (Vec<u8>, (u32, u32)) {
    let mut state = 0x2545_f491_u32;
    let mut noise = move || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        (state % 16) as u8
    };
    let mut rgba = Vec::with_capacity(size.0 as usize * size.1 as usize * 4);
    for y in 0..size.1 {
        for x in 0..size.0 {
            rgba.extend_from_slice(&[
                (x * 255 / size.0) as u8 + noise() / 2,
                (y * 255 / size.1) as u8 / 2 + noise(),
                120 + noise(),
                255,
            ]);
        }
    }
    (rgba, size)
}

fn median(mut times: Vec<Duration>) -> Duration {
    times.sort();
    times[times.len() / 2]
}

fn ours(
    output: Output,
    frames: &[Vec<u8>; 2],
    size: (u32, u32),
    case: &Case,
) -> (Duration, usize, Stages) {
    let span = Span {
        cols: case.cols,
        rows: case.rows - 1,
    };
    let mut times = Vec::new();
    let mut bytes = 0;
    let mut stages = Vec::new();
    for _ in 0..RUNS {
        let mut encoder = Encoder::new(output);
        let mut out = Vec::new();
        let _ = encoder.encode(
            Frame {
                rgba: &frames[0],
                size,
            },
            span,
            &mut out,
        );
        out.clear();
        let began = Instant::now();
        let _ = encoder.encode(
            Frame {
                rgba: &frames[1],
                size,
            },
            span,
            &mut out,
        );
        times.push(began.elapsed());
        stages.push(encoder.stages());
        bytes = out.len();
    }
    stages.sort_by_key(|s| s.compress + s.base64);
    (median(times), bytes, stages[stages.len() / 2])
}

fn widget(
    protocol: ProtocolType,
    frames: &[Vec<u8>; 2],
    size: (u32, u32),
    case: &Case,
) -> Result<(Duration, usize), Box<dyn std::error::Error>> {
    // The half-block picker assumes a 10×20 cell, the bench's own (`CELL`):
    // no terminal is asked, so both libraries draw the same frame size.
    let mut picker = Picker::halfblocks();
    picker.set_protocol_type(protocol);
    let area = Rect::new(0, 0, case.cols, case.rows - 1);
    let mut times = Vec::new();
    let mut bytes = 0;
    for _ in 0..RUNS {
        let mut terminal = Terminal::with_options(
            CrosstermBackend::new(Vec::<u8>::new()),
            TerminalOptions {
                viewport: Viewport::Fixed(area),
            },
        )?;
        let mut cost = Duration::ZERO;
        for (n, rgba) in frames.iter().enumerate() {
            let image = image::RgbaImage::from_raw(size.0, size.1, rgba.clone())
                .ok_or("a frame of the wrong size")?;
            let before = terminal.backend().writer().len();
            let began = Instant::now();
            let shown = picker.new_protocol(
                image::DynamicImage::ImageRgba8(image),
                Size::new(area.width, area.height),
                Resize::Fit(None),
            )?;
            terminal.draw(|f| f.render_widget(Image::new(&shown), area))?;
            if n == 1 {
                cost = began.elapsed();
                bytes = terminal.backend().writer().len() - before;
            }
        }
        times.push(cost);
    }
    Ok((median(times), bytes))
}
