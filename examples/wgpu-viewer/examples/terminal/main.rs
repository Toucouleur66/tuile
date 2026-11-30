// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The viewer in a terminal, over the public connectors: see
//! `crates/tuile-terminal/README.md`.
//!
//! ```text
//! CESIUM_ION_TOKEN=... cargo run --release -p tuile-wgpu-viewer --example terminal
//! ```

fn main() {
    tuile_terminal::main(tuile_wgpu_viewer::Public)
}
