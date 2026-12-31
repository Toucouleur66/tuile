// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! `tuile-scene`'s integration tests, compiled into tuile-tests' one binary. Each
//! file stays in `crates/tuile-scene/tests`; `tuile-scene` keeps the
//! target with `test = false`, so `cargo test -p tuile-scene --test <name>` still
//! builds its own binary when you work on that crate alone.

#[path = "../../tuile-scene/tests/main.rs"]
mod integration;
