// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The integration tests of `tuile-bake`, built as one test binary.
//!
//! Each `tests/<name>.rs` below used to be a test binary of its own, which
//! linked the whole dependency graph again: across the workspace that made
//! the CI's test archive weigh gigabytes. They are modules of this binary
//! now. nextest still runs every test in its own process; a test's name
//! starts with its file's (`<name>::...`). A new test file is declared
//! here, or it is never compiled (`autotests = false` in Cargo.toml):
//! `scripts/check-test-modules.py` fails the `static` job on a file
//! declared nowhere.
//!
//! The test binaries of their own, declared in Cargo.toml: `hosted_identity`, `bake_memory`, `bake_memory_sites`.

#[path = "bake_memory_support/mod.rs"]
mod flight;
#[path = "../../tuile-terrain/tests/support/mod.rs"]
mod support;
mod template_server;

mod absent_level_ceiling;
mod bake_identity;
mod bounded_settle;
mod ground_memory;
mod night_film;
mod projection_bake;
mod reading_bytes;
mod readings_off_the_pool;
mod settle_cpu;
mod substitute_film;
mod sunlit_film;
mod three_stages;
