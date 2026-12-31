// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! `tuile-raster`'s integration tests, compiled into tuile-tests' one binary. Each
//! file stays in `crates/tuile-raster/tests`; `tuile-raster` keeps the
//! target with `test = false`, so `cargo test -p tuile-raster --test <name>` still
//! builds its own binary when you work on that crate alone.

#[path = "../../tuile-raster/tests/main.rs"]
mod integration;
