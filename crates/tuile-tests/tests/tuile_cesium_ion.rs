// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! `tuile-cesium-ion`'s integration tests, compiled into tuile-tests' one binary. Each
//! file stays in `crates/tuile-cesium-ion/tests`; `tuile-cesium-ion` keeps the
//! target with `test = false`, so `cargo test -p tuile-cesium-ion --test <name>` still
//! builds its own binary when you work on that crate alone.

#[path = "../../tuile-cesium-ion/tests/live_external_tileset.rs"]
mod live_external_tileset;
