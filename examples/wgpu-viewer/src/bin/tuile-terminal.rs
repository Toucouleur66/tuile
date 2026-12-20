// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The viewer in a terminal, over the public connectors: see
//! `crates/tuile-terminal/README.md`.
//!
//! ```text
//! CESIUM_ION_TOKEN=... cargo run --release --bin tuile-terminal
//! cargo run --release --bin tuile-terminal -- --config mine.tuile
//! ```
//!
//! Without the variable, the token is read from `--config`'s file, else from
//! `terminal.tuile` in the application's support directory.

#[cfg(not(any(target_os = "ios", target_os = "android")))]
fn main() {
    tuile_terminal::main(tuile_wgpu_viewer::Public)
}

/// A phone has no terminal to draw in: the program exists so that a build of
/// the whole package compiles there, and says so.
#[cfg(any(target_os = "ios", target_os = "android"))]
fn main() {
    eprintln!("tuile-terminal draws in a terminal; this platform has none");
    std::process::exit(1)
}
