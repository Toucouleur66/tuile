// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A finished frame, as the bytes that put it on the terminal.
//!
//! Every output writes over the picture already there and clears nothing:
//! the frame before stays on screen until this one has replaced it. The
//! APC graphics protocol, which keeps images by number, places the new one
//! before deleting the old — new before old, as the engine swaps its own
//! surfaces.
//!
//! The protocols are written here rather than through a crate: each is a
//! header and a base64 body (APC graphics, OSC inline image), and the crates
//! that write them (`viuer`, `ratatui-image`) print a still picture through
//! their own resize and placement, where a frame stream wants its own
//! numbering, placement and buffer reused frame after frame. Sixel, which
//! needs a quantiser, goes through `icy_sixel`.

mod apc;
mod cells;
mod osc;
mod sixel;

pub use apc::{delete_all as delete_all_images, CHUNK as APC_CHUNK};
pub use osc::png_of;

use crate::output::Output;

/// A frame: tightly packed RGBA8, top row first.
#[derive(Debug, Clone, Copy)]
pub struct Frame<'a> {
    pub rgba: &'a [u8],
    pub size: (u32, u32),
}

/// The cells a frame is shown on, from the top-left corner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub cols: u16,
    pub rows: u16,
}

/// What a frame could not be encoded for.
#[derive(Debug)]
pub struct EncodeError(pub String);

impl std::fmt::Display for EncodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for EncodeError {}

/// What an encode spent in the two stages the APC graphics output has apart
/// from the rest: zlib and base64. Zero for an output without them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stages {
    pub compress: std::time::Duration,
    pub base64: std::time::Duration,
}

/// Encodes frame after frame for one output. Stateful only where the
/// protocol keeps images by number.
#[derive(Debug)]
pub struct Encoder {
    output: Output,
    /// The APC graphics image on screen, if any.
    shown: Option<u32>,
    stages: Stages,
}

impl Encoder {
    pub fn new(output: Output) -> Self {
        Self {
            output,
            shown: None,
            stages: Stages::default(),
        }
    }

    /// The stages of the last [`Encoder::encode`].
    pub fn stages(&self) -> Stages {
        self.stages
    }

    pub fn output(&self) -> Output {
        self.output
    }

    /// Appends to `out` the bytes that show `frame` over `span`, the cursor
    /// first put in the top-left corner.
    pub fn encode(
        &mut self,
        frame: Frame<'_>,
        span: Span,
        out: &mut Vec<u8>,
    ) -> Result<(), EncodeError> {
        check(frame)?;
        self.stages = Stages::default();
        out.extend_from_slice(b"\x1b[1;1H");
        match self.output {
            Output::HalfBlocks(colours) => cells::half_blocks(frame, colours, out),
            Output::ApcGraphics => {
                let id = apc::next_id(self.shown);
                self.stages = apc::transmit_and_place(frame, span, id, out)?;
                if let Some(old) = self.shown.replace(id) {
                    apc::delete(old, out);
                }
            }
            Output::OscInlineImage => osc::inline_image(frame, span, out)?,
            Output::Sixel => sixel::sixel(frame, out)?,
        }
        Ok(())
    }
}

fn check(frame: Frame<'_>) -> Result<(), EncodeError> {
    let expected = frame.size.0 as usize * frame.size.1 as usize * 4;
    if frame.rgba.len() != expected || expected == 0 {
        return Err(EncodeError(format!(
            "a {}×{} frame has {} bytes, not {expected}",
            frame.size.0,
            frame.size.1,
            frame.rgba.len()
        )));
    }
    Ok(())
}
