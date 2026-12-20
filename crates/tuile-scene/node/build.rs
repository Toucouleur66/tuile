// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The linker arguments of a Node-API addon: on macOS, Node's symbols are
//! looked up when the addon is loaded, not when it is linked.

fn main() {
    napi_build::setup();
}
