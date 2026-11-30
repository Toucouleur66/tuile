// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Sixel, through `icy_sixel`: each frame quantised to its own palette of
//! the protocol's 256 registers (Wu's quantiser), dithered.

use super::{EncodeError, Frame};

/// The colour registers a sixel picture may define: the protocol's.
const REGISTERS: u16 = 256;

pub(super) fn sixel(frame: Frame<'_>, out: &mut Vec<u8>) -> Result<(), EncodeError> {
    let options = icy_sixel::EncodeOptions {
        max_colors: REGISTERS,
        ..icy_sixel::EncodeOptions::default()
    };
    let text = icy_sixel::sixel_encode(
        frame.rgba,
        frame.size.0 as usize,
        frame.size.1 as usize,
        &options,
    )
    .map_err(|e| EncodeError(format!("sixel: {e}")))?;
    out.extend_from_slice(text.as_bytes());
    Ok(())
}
