// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! `tuile-viewer`'s integration tests, compiled into tuile-tests' one binary. Each
//! file stays in `crates/tuile-viewer/tests`; `tuile-viewer` keeps the
//! target with `test = false`, so `cargo test -p tuile-viewer --test <name>` still
//! builds its own binary when you work on that crate alone.

#[path = "../../tuile-viewer/tests/main.rs"]
mod integration;
