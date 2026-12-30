// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! `tuile-extension`'s integration tests, compiled into tuile-tests' one binary. Each
//! file stays in `crates/tuile-extension/tests`; `tuile-extension` keeps the
//! target with `test = false`, so `cargo test -p tuile-extension --test <name>` still
//! builds its own binary when you work on that crate alone.

#[path = "../../tuile-extension/tests/profile.rs"]
mod profile;
