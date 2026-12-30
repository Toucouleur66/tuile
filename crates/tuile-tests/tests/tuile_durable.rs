// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! `tuile-durable`'s integration tests, compiled into tuile-tests' one binary. Each
//! file stays in `crates/tuile-durable/tests`; `tuile-durable` keeps the
//! target with `test = false`, so `cargo test -p tuile-durable --test <name>` still
//! builds its own binary when you work on that crate alone.

#[path = "../../tuile-durable/tests/film.rs"]
mod film;
