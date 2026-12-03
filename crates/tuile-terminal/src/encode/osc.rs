// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The OSC 1337 inline-image protocol: `ESC ] 1337 ; File = <args> :
//! <base64 PNG> BEL`, stretched over the cells it spans, the cursor left
//! where it was.

use base64::Engine as _;

use super::cells::push_number;
use super::{EncodeError, Frame, Span};

pub(super) fn inline_image(
    frame: Frame<'_>,
    span: Span,
    out: &mut Vec<u8>,
) -> Result<(), EncodeError> {
    let png = png_of(frame)?;
    out.extend_from_slice(b"\x1b]1337;File=inline=1;size=");
    push_number(png.len() as u32, out);
    out.extend_from_slice(b";width=");
    push_number(u32::from(span.cols), out);
    out.extend_from_slice(b";height=");
    push_number(u32::from(span.rows), out);
    out.extend_from_slice(b";preserveAspectRatio=0;doNotMoveCursor=1:");
    out.extend_from_slice(
        base64::engine::general_purpose::STANDARD
            .encode(png)
            .as_bytes(),
    );
    out.push(0x07);
    Ok(())
}

/// The frame as a PNG, compressed fast: a frame is sent once.
pub fn png_of(frame: Frame<'_>) -> Result<Vec<u8>, EncodeError> {
    let mut png = Vec::new();
    let mut encoder = png::Encoder::new(&mut png, frame.size.0, frame.size.1);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    encoder
        .write_header()
        .and_then(|mut writer| writer.write_image_data(frame.rgba))
        .map_err(|e| EncodeError(format!("png: {e}")))?;
    Ok(png)
}
