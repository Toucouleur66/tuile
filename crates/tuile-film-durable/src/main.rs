// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! `tuile-film-produce`, the same command and flags, with `--history`: see
//! [`tuile_film_durable::Durable`].
//!
//! ```text
//! tuile-film-durable walk.yaml --dispatch process --history film.db
//! ```

use std::process::ExitCode;

fn main() -> ExitCode {
    tuile_film_native::produce_command::main_with(&tuile_film_durable::Durable)
}
