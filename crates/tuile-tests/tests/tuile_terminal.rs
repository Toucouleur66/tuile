// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! `tuile-terminal`'s integration tests, compiled into tuile-tests' one binary. Each
//! file stays in `crates/tuile-terminal/tests`; `tuile-terminal` keeps the
//! target with `test = false`, so `cargo test -p tuile-terminal --test <name>` still
//! builds its own binary when you work on that crate alone.

#[path = "../../tuile-terminal/tests/main.rs"]
mod integration;
