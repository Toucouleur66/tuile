// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! `tuile-pnts`'s integration tests, compiled into tuile-tests' one binary. Each
//! file stays in `crates/tuile-pnts/tests`; `tuile-pnts` keeps the
//! target with `test = false`, so `cargo test -p tuile-pnts --test <name>` still
//! builds its own binary when you work on that crate alone.

#[path = "../../tuile-pnts/tests/compressed.rs"]
mod compressed;
