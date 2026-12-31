// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! `tuile-film`'s integration tests, compiled into tuile-tests' one binary. Each
//! file stays in `crates/tuile-film/tests`; `tuile-film` keeps the
//! target with `test = false`, so `cargo test -p tuile-film --test <name>` still
//! builds its own binary when you work on that crate alone.

#[path = "../../tuile-film/tests/store_seams.rs"]
mod store_seams;
