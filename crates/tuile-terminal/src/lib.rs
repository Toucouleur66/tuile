// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

#![doc = include_str!("../README.md")]

pub mod chrome;
mod clipboard;
pub mod encode;
mod input;
mod menu;
pub mod options;
pub mod output;
pub mod pace;
#[cfg(test)]
mod parity;
pub mod probe;
pub mod replay;
pub mod screen;
mod session;
pub mod stats;
mod writer;

pub use session::main;
