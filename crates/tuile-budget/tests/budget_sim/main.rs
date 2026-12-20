// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The budget's deterministic simulation (plan Step 3): a synthetic world
//! with sea, plain and mountains, a seeded network with failures and stalls,
//! a GPU that refuses the impossible, scripted cameras, and every invariant
//! I1–I15 that applies checked at every step.
//!
//! Scenarios are named after the behaviour they pin down. The one-hour soak
//! is `#[ignore]`d and run by hand in release (no nightly job exists yet); a
//! five-minute soak runs on every PR.

#![allow(clippy::unwrap_used, clippy::panic)]
// The counting allocator (`alloc.rs`) is the one unsafe item: a
// `GlobalAlloc` that forwards to the system allocator. Test-only.
#![allow(unsafe_code)]

mod alloc;
mod coastal;
mod compress;
mod depth;
mod detmath;
mod fade;
mod fade_start;
mod gpu;
mod motion;
mod net;
mod options;
mod patterns;
mod ratchets;
mod rng;
mod scenarios;
mod server;
mod soak;
mod world;

/// Writes the test's `tracing` events to its output, filtered by
/// `TUILE_LOG` (the repository's filter; nothing when it is unset), for as
/// long as the guard lives: `TUILE_LOG=tuile_budget::sim=debug` shows the
/// simulation's DEBUG events (`tuile_budget::sim::*`). With the level off an
/// event costs a level check, nothing is formatted.
pub(crate) fn traced() -> tracing::subscriber::DefaultGuard {
    let filter = tracing_subscriber::EnvFilter::try_from_env("TUILE_LOG")
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("off"));
    tracing::subscriber::set_default(
        tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_test_writer()
            .finish(),
    )
}

/// Every allocation of this binary goes through the counter; it counts only
/// on a thread that armed it (`alloc::counted`).
#[global_allocator]
static HEAP: alloc::Counting = alloc::Counting;
