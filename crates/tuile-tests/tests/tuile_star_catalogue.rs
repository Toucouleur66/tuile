// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! `tuile-star-catalogue`'s integration tests, compiled into tuile-tests' one binary. Each
//! file stays in `crates/tuile-star-catalogue/tests`; `tuile-star-catalogue` keeps the
//! target with `test = false`, so `cargo test -p tuile-star-catalogue --test <name>` still
//! builds its own binary when you work on that crate alone.

#[path = "../../tuile-star-catalogue/tests/catalogue.rs"]
mod catalogue;
