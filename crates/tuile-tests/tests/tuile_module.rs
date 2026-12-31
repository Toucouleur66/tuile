// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! `tuile-module`'s integration tests, compiled into tuile-tests' one binary. Each
//! file stays in `crates/tuile-module/tests`; `tuile-module` keeps the
//! target with `test = false`, so `cargo test -p tuile-module --test <name>` still
//! builds its own binary when you work on that crate alone.

#[path = "../../tuile-module/tests/main.rs"]
mod integration;
