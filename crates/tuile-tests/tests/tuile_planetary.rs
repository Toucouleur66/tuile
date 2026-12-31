// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! `tuile-planetary`'s integration tests, compiled into tuile-tests' one binary. Each
//! file stays in `crates/tuile-planetary/tests`; `tuile-planetary` keeps the
//! target with `test = false`, so `cargo test -p tuile-planetary --test <name>` still
//! builds its own binary when you work on that crate alone.

#[path = "../../tuile-planetary/tests/main.rs"]
mod integration;
