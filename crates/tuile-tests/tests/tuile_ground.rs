// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! `tuile-ground`'s integration tests, compiled into tuile-tests' one binary. Each
//! file stays in `crates/tuile-ground/tests`; `tuile-ground` keeps the
//! target with `test = false`, so `cargo test -p tuile-ground --test <name>` still
//! builds its own binary when you work on that crate alone.

#[path = "../../tuile-ground/tests/contract.rs"]
mod contract;
