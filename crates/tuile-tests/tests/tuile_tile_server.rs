// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! `tuile-tile-server`'s integration tests, compiled into tuile-tests' one binary. Each
//! file stays in `crates/tuile-tile-server/tests`; `tuile-tile-server` keeps the
//! target with `test = false`, so `cargo test -p tuile-tile-server --test <name>` still
//! builds its own binary when you work on that crate alone.

#[path = "../../tuile-tile-server/tests/main.rs"]
mod integration;
