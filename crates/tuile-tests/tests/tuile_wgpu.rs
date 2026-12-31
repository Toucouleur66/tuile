// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! `tuile-wgpu`'s integration tests, compiled into tuile-tests' one binary. Each
//! file stays in `crates/tuile-wgpu/tests`; `tuile-wgpu` keeps the
//! target with `test = false`, so `cargo test -p tuile-wgpu --test <name>` still
//! builds its own binary when you work on that crate alone.

#[path = "../../tuile-wgpu/tests/main.rs"]
mod integration;
