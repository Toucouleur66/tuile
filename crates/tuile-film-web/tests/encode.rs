// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Parts encoded by the browser's WebCodecs: each an MP4 of every frame it
//! was given, its first a key frame, and two of them joined into one film.

#![cfg(target_arch = "wasm32")]

use tuile_film_web::webcodecs::{Encoder, Settings, Video};
use tuile_mp4::film::{join_bytes, read_track};
use wasm_bindgen_test::{console_log, wasm_bindgen_test, wasm_bindgen_test_configure};

wasm_bindgen_test_configure!(run_in_browser);

const W: u32 = 128;
const H: u32 = 96;
const FRAMES: u32 = 12;

fn settings(video: Video) -> Settings {
    Settings {
        video,
        width: W,
        height: H,
        fps: 30,
        bits_per_second: 500_000.0,
        key_every: 60,
    }
}

/// Frame `n`: a gradient that moves, grey chroma.
fn frame(n: u32) -> Vec<u8> {
    let (w, h) = (W as usize, H as usize);
    let mut i420 = vec![128u8; w * h + 2 * (w / 2) * (h / 2)];
    for y in 0..h {
        for x in 0..w {
            i420[y * w + x] = ((x + y + 4 * n as usize) % 220 + 16) as u8;
        }
    }
    i420
}

async fn part(video: Video, from: u32) -> Vec<u8> {
    let mut encoder = Encoder::new(settings(video)).await.expect("an encoder");
    for n in from..from + FRAMES {
        encoder.push_i420(&frame(n)).await.expect("a frame");
    }
    assert_eq!(encoder.frames(), u64::from(FRAMES));
    encoder.finish().await.expect("a part")
}

fn frames_of(mp4: &[u8]) -> Vec<bool> {
    let track = read_track(&mut std::io::Cursor::new(mp4))
        .expect("read")
        .expect("a video track");
    track.samples.iter().map(|s| s.key).collect()
}

async fn parts_encode_and_join(video: Video) {
    let (a, b) = (part(video, 0).await, part(video, FRAMES).await);
    for mp4 in [&a, &b] {
        let keys = frames_of(mp4);
        assert_eq!(keys.len(), FRAMES as usize);
        assert!(keys[0], "a part starts on a key frame");
    }
    let (film, frames) = join_bytes(&[&a, &b]).expect("joined");
    assert_eq!(frames, u64::from(2 * FRAMES));
    assert_eq!(frames_of(&film).len(), 2 * FRAMES as usize);
    console_log!(
        "{video:?}: two parts of {} and {} bytes, a film of {}",
        a.len(),
        b.len(),
        film.len()
    );
}

#[wasm_bindgen_test]
async fn av1_parts_are_encoded_and_joined() {
    parts_encode_and_join(Video::Av1).await;
}

/// H.264 where the browser has an encoder for it; said when it has none.
#[wasm_bindgen_test]
async fn h264_parts_are_encoded_and_joined_where_the_browser_can() {
    match Encoder::new(settings(Video::H264)).await {
        Ok(_) => parts_encode_and_join(Video::H264).await,
        Err(why) => console_log!("no H.264 here: {why}"),
    }
}

/// A frame of the wrong size is refused, not encoded.
#[wasm_bindgen_test]
async fn a_frame_of_another_size_is_refused() {
    let mut encoder = Encoder::new(settings(Video::Av1))
        .await
        .expect("an encoder");
    assert!(encoder.push_i420(&[0; 10]).await.is_err());
}
