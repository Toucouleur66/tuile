// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! `tuile-budget`'s integration tests, compiled into tuile-tests' one binary. Each
//! file stays in `crates/tuile-budget/tests`; `tuile-budget` keeps the
//! target with `test = false`, so `cargo test -p tuile-budget --test <name>` still
//! builds its own binary when you work on that crate alone.

#[path = "../../tuile-budget/tests/budget_core.rs"]
mod budget_core;
#[path = "../../tuile-budget/tests/budget_properties.rs"]
mod budget_properties;
#[path = "../../tuile-budget/tests/budget_signals.rs"]
mod budget_signals;
#[path = "../../tuile-budget/tests/budget_sim/main.rs"]
mod budget_sim;
#[path = "../../tuile-budget/tests/main.rs"]
mod integration;
