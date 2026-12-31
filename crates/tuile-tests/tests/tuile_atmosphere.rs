// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! `tuile-atmosphere`'s integration tests, compiled into tuile-tests' one binary. Each
//! file stays in `crates/tuile-atmosphere/tests`; `tuile-atmosphere` keeps the
//! target with `test = false`, so `cargo test -p tuile-atmosphere --test <name>` still
//! builds its own binary when you work on that crate alone.

#[path = "../../tuile-atmosphere/tests/main.rs"]
mod integration;
