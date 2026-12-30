// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! `tuile-terrain`'s integration tests, compiled into tuile-tests' one binary. Each
//! file stays in `crates/tuile-terrain/tests`; `tuile-terrain` keeps the
//! target with `test = false`, so `cargo test -p tuile-terrain --test <name>` still
//! builds its own binary when you work on that crate alone.

#[path = "../../tuile-terrain/tests/main.rs"]
mod integration;
