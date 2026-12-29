// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The integration tests of `tuile-film-gpu`, built as one test binary.
//!
//! Each `tests/<name>.rs` below used to be a test binary of its own, which
//! linked the whole dependency graph again: across the workspace that made
//! the CI's test archive weigh gigabytes. They are modules of this binary
//! now. nextest still runs every test in its own process; a test's name
//! starts with its file's (`<name>::...`). A new test file is declared
//! here, or it is never compiled (`autotests = false` in Cargo.toml):
//! `scripts/check-test-modules.py` fails the `static` job on a file
//! declared nowhere.

#[path = "../../tuile-terrain/tests/support/mod.rs"]
mod support;

mod air_tuning;
mod apparent_sun;
mod atmosphere;
mod coarse_ground;
mod continuous;
mod covering;
mod covering_light;
mod earth_from_far;
mod glare_enters;
mod headless;
mod horizon_profile;
mod horizon_stills;
mod many_tiles;
mod no_seams;
mod pass_times;
mod picture_intervals;
mod picture_passes;
mod sea;
mod seam_ground_height;
mod space_floor;
mod stitched;
mod terminator_floor;
mod thin_shadows;
