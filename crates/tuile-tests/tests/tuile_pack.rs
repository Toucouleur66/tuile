// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! `tuile-pack`'s integration tests, compiled into tuile-tests' one binary. Each
//! file stays in `crates/tuile-pack/tests`; `tuile-pack` keeps the
//! target with `test = false`, so `cargo test -p tuile-pack --test <name>` still
//! builds its own binary when you work on that crate alone.

#[path = "../../tuile-pack/tests/schema.rs"]
mod schema;
