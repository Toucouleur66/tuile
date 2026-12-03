// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A frame becomes the same bytes every time, and those bytes show the
//! frame: held for half-block cells and for the APC graphics protocol, the
//! picture read back through a terminal emulator (`tuile_terminal::replay`).

use tuile_terminal::encode::{Encoder, Frame, Span};
use tuile_terminal::output::{Colours, Output};
use tuile_terminal::replay::Replay;

/// Two pixels across, four down: two rows of half-block cells.
fn frame() -> Vec<u8> {
    [
        [255, 0, 0, 255],
        [0, 255, 0, 255],
        [0, 0, 255, 255],
        [255, 255, 255, 255],
        [10, 20, 30, 255],
        [10, 20, 30, 255],
        [10, 20, 30, 255],
        [200, 100, 0, 255],
    ]
    .concat()
}

const SIZE: (u32, u32) = (2, 4);

fn encode(output: Output, rgba: &[u8], span: Span) -> Vec<u8> {
    let mut out = Vec::new();
    Encoder::new(output)
        .encode(Frame { rgba, size: SIZE }, span, &mut out)
        .expect("a 2×4 frame encodes");
    out
}

/// **24-bit half-block cells, byte for byte**: each row of cells from its
/// first column, a colour written only where it changes.
#[test]
fn half_block_cells_are_these_bytes() {
    let rgba = frame();
    let span = Span { cols: 2, rows: 2 };
    let bytes = encode(Output::HalfBlocks(Colours::True), &rgba, span);
    let expected = concat!(
        "\x1b[1;1H",
        "\x1b[1;1H",
        "\x1b[38;2;255;0;0m\x1b[48;2;0;0;255m\u{2580}",
        "\x1b[38;2;0;255;0m\x1b[48;2;255;255;255m\u{2580}",
        "\x1b[0m",
        "\x1b[2;1H",
        "\x1b[38;2;10;20;30m\x1b[48;2;10;20;30m\u{2580}",
        "\x1b[48;2;200;100;0m\u{2580}",
        "\x1b[0m",
    );
    assert_eq!(String::from_utf8(bytes).unwrap(), expected);
}

/// The cells, read back by a terminal emulator, are the frame: the upper
/// half of each cell its upper pixel, the lower half its lower one.
#[test]
fn half_block_cells_show_the_frame() {
    let rgba = frame();
    let bytes = encode(
        Output::HalfBlocks(Colours::True),
        &rgba,
        Span { cols: 2, rows: 2 },
    );
    let mut terminal = Replay::new(2, 2, (2, 4));
    terminal.feed(&bytes);
    let (picture, size) = terminal.picture();
    assert_eq!(size, (4, 8));
    // Each frame pixel is a 2×2 block of the picture.
    for y in 0..SIZE.1 {
        for x in 0..SIZE.0 {
            let source = &rgba[((y * SIZE.0 + x) * 4) as usize..][..4];
            let i = (((y * 2) * size.0 + x * 2) * 4) as usize;
            assert_eq!(&picture[i..i + 4], source, "pixel {x},{y}");
        }
    }
}

/// **APC graphics: the same bytes for the same frame**, and the image the
/// terminal decodes from them is the frame, pixel for pixel, over the cells
/// it was given.
#[test]
fn apc_graphics_is_the_same_bytes_and_shows_the_frame() {
    let rgba = frame();
    let span = Span { cols: 2, rows: 1 };
    let first = encode(Output::ApcGraphics, &rgba, span);
    let again = encode(Output::ApcGraphics, &rgba, span);
    assert_eq!(first, again);
    let text = String::from_utf8_lossy(&first);
    assert!(
        text.starts_with("\x1b[1;1H\x1b_Ga=T,f=32,o=z,q=2,C=1,s=2,v=4,i=1,c=2,r=1,m=0;"),
        "{text}"
    );
    let mut terminal = Replay::new(2, 1, (1, 4));
    terminal.feed(&first);
    assert!(terminal.problems.is_empty(), "{:?}", terminal.problems);
    let (picture, size) = terminal.picture();
    assert_eq!(size, SIZE);
    assert_eq!(picture, rgba);
}

/// **New before old**: the second frame is placed under the other number
/// before the first is deleted, so no instant shows neither.
#[test]
fn apc_graphics_places_the_new_frame_before_deleting_the_old() {
    let rgba = frame();
    let span = Span { cols: 2, rows: 1 };
    let mut encoder = Encoder::new(Output::ApcGraphics);
    let mut first = Vec::new();
    encoder
        .encode(
            Frame {
                rgba: &rgba,
                size: SIZE,
            },
            span,
            &mut first,
        )
        .unwrap();
    let mut second = Vec::new();
    encoder
        .encode(
            Frame {
                rgba: &rgba,
                size: SIZE,
            },
            span,
            &mut second,
        )
        .unwrap();
    let text = String::from_utf8_lossy(&second);
    let placed = text.find("a=T,").unwrap();
    let deleted = text.find("a=d,d=I,q=2,i=1").unwrap();
    assert!(text[placed..].contains(",i=2,"), "{text}");
    assert!(placed < deleted, "{text}");
}
