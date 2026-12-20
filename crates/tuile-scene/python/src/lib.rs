// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

#![doc = include_str!("../README.md")]
// `#[pyfunction]`, `#[pymodule]` and `create_exception!` expand to the
// CPython registration, which is `unsafe` code of the macros'; this crate
// writes none.
#![allow(unsafe_code)]

use pyo3::create_exception;
use pyo3::exceptions::PyException;
use pyo3::prelude::*;
use pyo3::types::PyDict;

create_exception!(
    tuile_scene,
    SceneRefusal,
    PyException,
    "A document the model refuses. `args` is (message, path, code): the \
     refusal's sentence, the node as a JSON Pointer, the refusal's name."
);

/// Reads, validates and digests one document: `notation` is "json" or
/// "yaml". Returns a dict with `canonical`, `digest` and `yaml`, or raises
/// `SceneRefusal`.
#[pyfunction]
fn check<'py>(py: Python<'py>, text: &str, notation: &str) -> PyResult<Bound<'py, PyDict>> {
    let checked = tuile_scene::surface::check(text, notation)
        .map_err(|refusal| SceneRefusal::new_err((refusal.message, refusal.path, refusal.code)))?;
    let out = PyDict::new(py);
    out.set_item("canonical", checked.canonical)?;
    out.set_item("digest", checked.digest)?;
    out.set_item("yaml", checked.yaml)?;
    Ok(out)
}

/// The JSON Schema the model emits, as text.
#[pyfunction]
fn schema() -> String {
    tuile_scene::schema::json_schema_text()
}

/// The `scene` number this model reads.
#[pyfunction]
fn language_version() -> u32 {
    tuile_scene::LANGUAGE_VERSION
}

#[pymodule]
#[pyo3(name = "_native")]
fn tuile_scene_python(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add("SceneRefusal", m.py().get_type::<SceneRefusal>())?;
    m.add_function(wrap_pyfunction!(check, m)?)?;
    m.add_function(wrap_pyfunction!(schema, m)?)?;
    m.add_function(wrap_pyfunction!(language_version, m)?)?;
    Ok(())
}
