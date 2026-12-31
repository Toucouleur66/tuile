// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! `tuile-overlay`'s integration tests, compiled into tuile-tests' one binary. Each
//! file stays in `crates/tuile-overlay/tests`; `tuile-overlay` keeps the
//! target with `test = false`, so `cargo test -p tuile-overlay --test <name>` still
//! builds its own binary when you work on that crate alone.

#[path = "../../tuile-overlay/tests/marks_on_a_picture.rs"]
mod marks_on_a_picture;
