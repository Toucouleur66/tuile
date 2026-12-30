// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! `tuile-bevy`'s integration tests, compiled into tuile-tests' one binary. Each
//! file stays in `crates/tuile-bevy/tests`; `tuile-bevy` keeps the
//! target with `test = false`, so `cargo test -p tuile-bevy --test <name>` still
//! builds its own binary when you work on that crate alone.

#[path = "../../tuile-bevy/tests/headless.rs"]
mod headless;
