// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! `tuile-bench-run`'s integration tests, compiled into tuile-tests' one binary. Each
//! file stays in `crates/tuile-bench-run/tests`; `tuile-bench-run` keeps the
//! target with `test = false`, so `cargo test -p tuile-bench-run --test <name>` still
//! builds its own binary when you work on that crate alone.

#[path = "../../tuile-bench-run/tests/main.rs"]
mod integration;
