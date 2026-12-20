// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The tree read into the model, a refusal naming its node.
//!
//! One reader, by hand, for both notations: serde's derived readers stop at
//! the first problem with a message in prose, and this model owes a typed
//! refusal with a path. The types still derive `Serialize` and
//! `JsonSchema`; the round-trip tests hold the three together.

use serde_json::{Map, Value};

use crate::error::{ErrorKind, Found, SceneError};
use crate::path::Path;

pub(crate) type Result<T> = std::result::Result<T, SceneError>;

pub(crate) fn found(value: &Value) -> Found {
    match value {
        Value::Null => Found::Null,
        Value::Bool(_) => Found::Bool,
        Value::Number(_) => Found::Number,
        Value::String(_) => Found::String,
        Value::Array(_) => Found::List,
        Value::Object(_) => Found::Map,
    }
}

pub(crate) fn refuse<T>(path: &Path, kind: ErrorKind) -> Result<T> {
    Err(SceneError::new(path.clone(), kind))
}

pub(crate) fn wrong<T>(path: &Path, expected: &'static str, value: &Value) -> Result<T> {
    refuse(
        path,
        ErrorKind::WrongType {
            expected,
            found: found(value),
        },
    )
}

/// A map whose keys are all `known`. A key the design has but this version
/// does not read is in `later`, with what to call it in the refusal.
pub(crate) fn map<'v>(
    value: &'v Value,
    path: &Path,
    known: &'static [&'static str],
    later: &[(&str, &str)],
) -> Result<&'v Map<String, Value>> {
    let Value::Object(entries) = value else {
        return wrong(path, "a map", value);
    };
    for key in entries.keys() {
        if known.contains(&key.as_str()) {
            continue;
        }
        if let Some((_, what)) = later.iter().find(|(name, _)| name == key) {
            return refuse(
                &path.key(key),
                ErrorKind::NotInThisVersion {
                    what: (*what).to_owned(),
                },
            );
        }
        return refuse(
            &path.key(key),
            ErrorKind::UnknownField {
                field: key.clone(),
                expected: known,
            },
        );
    }
    Ok(entries)
}

/// The field `key` of `entries`, read by `read` when present.
pub(crate) fn field<T>(
    entries: &Map<String, Value>,
    path: &Path,
    key: &str,
    read: impl FnOnce(&Value, &Path) -> Result<T>,
) -> Result<Option<T>> {
    entries
        .get(key)
        .map(|value| read(value, &path.key(key)))
        .transpose()
}

/// The field `key` of `entries`, which must be present.
pub(crate) fn required<T>(
    entries: &Map<String, Value>,
    path: &Path,
    key: &'static str,
    read: impl FnOnce(&Value, &Path) -> Result<T>,
) -> Result<T> {
    match entries.get(key) {
        Some(value) => read(value, &path.key(key)),
        None => refuse(path, ErrorKind::Missing { field: key }),
    }
}

/// A number. The readers admit no infinity and no NaN, so it is finite.
pub(crate) fn number(value: &Value, path: &Path) -> Result<f64> {
    match value.as_f64() {
        Some(x) if value.is_number() && x.is_finite() => Ok(x),
        _ => wrong(path, "a number", value),
    }
}

/// A string. A number here is refused with the advice to quote it.
pub(crate) fn string<'v>(value: &'v Value, path: &Path) -> Result<&'v str> {
    match value {
        Value::String(s) => Ok(s),
        Value::Number(n) => refuse(
            path,
            ErrorKind::NumberForString {
                number: n.to_string(),
            },
        ),
        _ => wrong(path, "a string", value),
    }
}

/// A boolean.
pub(crate) fn boolean(value: &Value, path: &Path) -> Result<bool> {
    match value {
        Value::Bool(b) => Ok(*b),
        _ => wrong(path, "a boolean", value),
    }
}

/// One of a closed list of words.
pub(crate) fn word<T: Copy>(
    value: &Value,
    path: &Path,
    words: &[(&'static str, T)],
    expected: &'static [&'static str],
) -> Result<T> {
    let text = match value {
        Value::String(s) => s.as_str(),
        _ => {
            return refuse(
                path,
                ErrorKind::WrongType {
                    expected: "a word",
                    found: found(value),
                },
            )
        }
    };
    match words.iter().find(|(w, _)| *w == text) {
        Some((_, t)) => Ok(*t),
        None => refuse(
            path,
            ErrorKind::UnknownWord {
                found: text.to_owned(),
                expected,
            },
        ),
    }
}

/// A list of exactly `N` numbers.
pub(crate) fn numbers<const N: usize>(value: &Value, path: &Path) -> Result<[f64; N]> {
    let Value::Array(items) = value else {
        return wrong(path, "a list of numbers", value);
    };
    if items.len() != N {
        return wrong(path, "a list of numbers of the right length", value);
    }
    let mut out = [0.0; N];
    for (i, item) in items.iter().enumerate() {
        out[i] = number(item, &path.index(i))?;
    }
    Ok(out)
}

/// `x` within `[min, max]`.
pub(crate) fn within(x: f64, path: &Path, min: f64, max: f64, bound: &'static str) -> Result<()> {
    if (min..=max).contains(&x) {
        Ok(())
    } else {
        refuse(
            path,
            ErrorKind::OutOfRange {
                value: x,
                min,
                max,
                bound,
            },
        )
    }
}
