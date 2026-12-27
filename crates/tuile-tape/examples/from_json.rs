// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev
//! `from_json <cameras.json> <out.mcap> <clock>`: a tape from a flat list of
//! ten numbers a frame — eye, direction, up, vertical field of view.
use tuile_tape::{Clock, Frame, Tape};
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let text = std::fs::read_to_string(&args[0])?;
    let numbers: Vec<f64> = text
        .trim_matches(|c: char| c == '[' || c == ']' || c.is_whitespace())
        .split(',')
        .map(|n| n.trim().parse())
        .collect::<Result<_, _>>()?;
    let mut tape = Tape::recording(&args[1])?;
    tape.set_clock(Clock::parse(&args[2])?)?;
    for n in numbers.chunks_exact(10) {
        tape.push(Frame {
            position: [n[0], n[1], n[2]],
            direction: [n[3], n[4], n[5]],
            up: [n[6], n[7], n[8]],
            fovy: n[9],
        });
    }
    println!("{} frames", tape.finish()?);
    Ok(())
}
