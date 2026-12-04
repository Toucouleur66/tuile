// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! **The render binary has no way to draw the ground unstitched.**
//!
//! Stitching is mandatory. A command line that asks for none is refused
//! with that reason before anything is read or drawn: never rendered
//! unstitched, never silently stitched either.

#[test]
fn the_render_binary_refuses_to_draw_unstitched() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_tuile-film-render"))
        .arg("--no-stitch")
        .output()
        .expect("the render binary runs");
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success() && said.contains("stitching is mandatory"),
        "--no-stitch was not refused for that reason: {:?}, {said}",
        out.status
    );
}
