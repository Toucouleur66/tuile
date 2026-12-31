// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! `tuile-bake`'s integration tests, compiled into tuile-tests' one binary. Each
//! file stays in `crates/tuile-bake/tests`; `tuile-bake` keeps the
//! target with `test = false`, so `cargo test -p tuile-bake --test <name>` still
//! builds its own binary when you work on that crate alone.

#[path = "../../tuile-bake/tests/hosted_identity.rs"]
mod hosted_identity;
#[path = "../../tuile-bake/tests/main.rs"]
mod integration;
