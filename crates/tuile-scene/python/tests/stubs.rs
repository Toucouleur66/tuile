// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The committed `__init__.py` and stubs are the ones pyo3-stub-gen writes
//! from this crate's items, under the repository's licence header, which
//! the tool has no option to write and this test puts first. Rewrite them
//! with
//! `TUILE_SCENE_WRITE_STUBS=1 cargo test -p tuile-scene-python --features stubs --test stubs`.

use std::path::{Path, PathBuf};

const WRITTEN: &[&str] = &[
    "tuile_scene/__init__.py",
    "tuile_scene/_native/__init__.pyi",
];

/// The licence header every file of the repository opens with.
const HEADER: &str =
    "# SPDX-License-Identifier: MIT OR Apache-2.0\n# Copyright (c) lapoule.dev\n#\n";

#[test]
fn the_stubs_and_init_are_the_extensions() {
    let committed = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("python");
    let mut info = tuile_scene_python::stub_info().expect("pyproject.toml is read");
    let scratch = std::env::temp_dir().join(format!("tuile-scene-stubs-{}", std::process::id()));
    info.python_root = scratch.clone();
    info.generate().expect("the stubs are written");
    let write = std::env::var_os("TUILE_SCENE_WRITE_STUBS").is_some();
    for file in WRITTEN {
        let read = |root: &Path| std::fs::read_to_string(root.join(file)).unwrap_or_default();
        let generated = format!("{HEADER}{}", read(&scratch));
        if write {
            std::fs::write(committed.join(file), &generated).expect("the stub is written");
        } else {
            assert!(
                read(&committed) == generated,
                "python/{file} is not what pyo3-stub-gen writes: regenerate it (see this test's header)"
            );
        }
    }
    let _ = std::fs::remove_dir_all(scratch);
}
