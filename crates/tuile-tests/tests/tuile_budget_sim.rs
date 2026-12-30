// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! `tuile-budget-sim`'s integration tests, compiled into tuile-tests' one binary. Each
//! file stays in `crates/tuile-budget-sim/tests`; `tuile-budget-sim` keeps the
//! target with `test = false`, so `cargo test -p tuile-budget-sim --test <name>` still
//! builds its own binary when you work on that crate alone.

#[path = "../../tuile-budget-sim/tests/aggressive.rs"]
mod aggressive;
#[path = "../../tuile-budget-sim/tests/main.rs"]
mod integration;
#[path = "../../tuile-budget-sim/tests/prediction.rs"]
mod prediction;
