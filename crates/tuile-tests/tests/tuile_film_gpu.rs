// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! `tuile-film-gpu`'s integration tests, compiled into tuile-tests' one binary. Each
//! file stays in `crates/tuile-film-gpu/tests`; `tuile-film-gpu` keeps the
//! target with `test = false`, so `cargo test -p tuile-film-gpu --test <name>` still
//! builds its own binary when you work on that crate alone.

#[path = "../../tuile-film-gpu/tests/main.rs"]
mod integration;
