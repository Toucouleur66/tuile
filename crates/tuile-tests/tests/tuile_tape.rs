// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! `tuile-tape`'s integration tests, compiled into tuile-tests' one binary. Each
//! file stays in `crates/tuile-tape/tests`; `tuile-tape` keeps the
//! target with `test = false`, so `cargo test -p tuile-tape --test <name>` still
//! builds its own binary when you work on that crate alone.

#[path = "../../tuile-tape/tests/main.rs"]
mod integration;
