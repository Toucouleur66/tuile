// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! `tuile-record`'s integration tests, compiled into tuile-tests' one binary. Each
//! file stays in `crates/tuile-record/tests`; `tuile-record` keeps the
//! target with `test = false`, so `cargo test -p tuile-record --test <name>` still
//! builds its own binary when you work on that crate alone.

#[path = "../../tuile-record/tests/flicker.rs"]
mod flicker;
