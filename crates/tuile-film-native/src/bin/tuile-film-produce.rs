// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A whole film from a tape of cameras or a scene file, in one command: see
//! [`tuile_film_native::produce_command`].

use std::process::ExitCode;

fn main() -> ExitCode {
    tuile_film_native::produce_command::main_with(&tuile_film_native::produce_command::Plain)
}
