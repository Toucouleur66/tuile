// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The APC graphics protocol: `ESC _ G <keys> ; <base64> ESC \`.
//!
//! A frame is transmitted and placed in one command (`a=T`), as 32-bit RGBA
//! (`f=32`) compressed with zlib (`o=z`), over the cells it spans (`c`, `r`)
//! without moving the cursor (`C=1`), the terminal asked to answer nothing
//! (`q=2`: an answer would arrive among the keys). The payload is cut in
//! chunks of [`CHUNK`] bytes, the protocol's limit, all but the last marked
//! `m=1`. Images alternate between two numbers so that the new one is
//! placed before the old one is deleted.

use std::io::Write as _;

use base64::Engine as _;

use super::cells::push_number;
use super::{EncodeError, Frame, Span, Stages};

/// The largest chunk of base64 one command may carry.
pub const CHUNK: usize = 4096;

/// The two image numbers frames alternate between.
const IDS: [u32; 2] = [1, 2];

pub(super) fn next_id(shown: Option<u32>) -> u32 {
    if shown == Some(IDS[0]) {
        IDS[1]
    } else {
        IDS[0]
    }
}

pub(super) fn transmit_and_place(
    frame: Frame<'_>,
    span: Span,
    id: u32,
    out: &mut Vec<u8>,
) -> Result<Stages, EncodeError> {
    let began = std::time::Instant::now();
    let compressed = zlib(frame.rgba)?;
    let compressed_at = std::time::Instant::now();
    let payload = base64::engine::general_purpose::STANDARD.encode(compressed);
    let stages = Stages {
        compress: compressed_at - began,
        base64: compressed_at.elapsed(),
    };
    let chunks: Vec<&[u8]> = payload.as_bytes().chunks(CHUNK).collect();
    for (index, chunk) in chunks.iter().enumerate() {
        let more = u32::from(index + 1 < chunks.len());
        out.extend_from_slice(b"\x1b_G");
        if index == 0 {
            header(frame.size, span, id, out);
            out.push(b',');
        }
        out.extend_from_slice(b"m=");
        push_number(more, out);
        out.push(b';');
        out.extend_from_slice(chunk);
        out.extend_from_slice(b"\x1b\\");
    }
    Ok(stages)
}

fn header(size: (u32, u32), span: Span, id: u32, out: &mut Vec<u8>) {
    let keys: [(&[u8], u32); 5] = [
        (b"a=T,f=32,o=z,q=2,C=1,s=", size.0),
        (b",v=", size.1),
        (b",i=", id),
        (b",c=", u32::from(span.cols)),
        (b",r=", u32::from(span.rows)),
    ];
    for (key, value) in keys {
        out.extend_from_slice(key);
        push_number(value, out);
    }
}

/// Deletes image `id` and frees its data (`d=I`).
pub(super) fn delete(id: u32, out: &mut Vec<u8>) {
    out.extend_from_slice(b"\x1b_Ga=d,d=I,q=2,i=");
    push_number(id, out);
    out.extend_from_slice(b"\x1b\\");
}

/// Deletes every image and frees their data: the way out.
pub fn delete_all(out: &mut Vec<u8>) {
    out.extend_from_slice(b"\x1b_Ga=d,d=A,q=2\x1b\\");
}

fn zlib(bytes: &[u8]) -> Result<Vec<u8>, EncodeError> {
    let mut encoder = flate2::write::ZlibEncoder::new(
        Vec::with_capacity(bytes.len() / 4),
        flate2::Compression::fast(),
    );
    encoder
        .write_all(bytes)
        .and_then(|()| encoder.finish())
        .map_err(|e| EncodeError(format!("zlib: {e}")))
}
