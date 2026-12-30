// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! `tuile-repository`'s integration tests, compiled into tuile-tests' one binary. Each
//! file stays in `crates/tuile-repository/tests`; `tuile-repository` keeps the
//! target with `test = false`, so `cargo test -p tuile-repository --test <name>` still
//! builds its own binary when you work on that crate alone.

#[path = "../../tuile-repository/tests/main.rs"]
mod integration;
