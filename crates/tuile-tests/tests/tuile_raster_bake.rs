// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! `tuile-raster-bake`'s integration tests, compiled into tuile-tests' one binary. Each
//! file stays in `crates/tuile-raster-bake/tests`; `tuile-raster-bake` keeps the
//! target with `test = false`, so `cargo test -p tuile-raster-bake --test <name>` still
//! builds its own binary when you work on that crate alone.

#[path = "../../tuile-raster-bake/tests/main.rs"]
mod integration;
