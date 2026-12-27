// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The canonical form of a document, its digest, and the two notations
//! written back.
//!
//! **The canonical form** is the JSON Canonicalization Scheme (RFC 8785)
//! of the document's model: object keys sorted by their UTF-16 code units,
//! no whitespace, strings escaped as RFC 8785 says, and every number written
//! as ECMAScript writes a double — the shortest digits that read back to the
//! same double, `1` for one, `1e-7`, `1e+21`. It is taken on the model, not
//! the text, so comments, key order, the notation and the spelling of a
//! number (`1.10`, `1.1`) leave it unchanged.
//!
//! **The digest** is SHA-256 of the canonical form's UTF-8 bytes, written
//! `sha256:` and 64 lowercase hexadecimal digits: the form the language
//! already uses to name an import or a module by its content (sections 5 and
//! 5b of the design), and a standard every host and every authoring language
//! has at hand.

use serde_json::{Map, Value};
use tuile_extension::canonical::write_string;

pub use tuile_extension::canonical::{canonical, write_number, Digest};

/// A tree as YAML of the strict profile, in block style: maps as `key:
/// value` lines, lists of scalars in flow (`[0, 1]`), every other list as
/// `-` lines. A string is written plain only when the profile reads it back
/// as that string; otherwise in double quotes, whose escapes are JSON's.
/// Numbers are written in their canonical form.
pub fn yaml(value: &Value) -> String {
    let mut out = String::new();
    match value {
        Value::Object(entries) if !entries.is_empty() => write_map(entries, 0, &mut out),
        other => {
            write_inline(other, &mut out);
            out.push('\n');
        }
    }
    out
}

fn is_block(value: &Value) -> bool {
    match value {
        Value::Object(entries) => !entries.is_empty(),
        Value::Array(items) => items
            .iter()
            .any(|item| matches!(item, Value::Array(_) | Value::Object(_))),
        _ => false,
    }
}

fn write_map(entries: &Map<String, Value>, indent: usize, out: &mut String) {
    for (key, value) in entries {
        out.extend(std::iter::repeat_n(' ', indent));
        write_yaml_string(key, out);
        out.push(':');
        write_after_marker(value, indent, out);
    }
}

fn write_list(items: &[Value], indent: usize, out: &mut String) {
    for item in items {
        out.extend(std::iter::repeat_n(' ', indent));
        out.push('-');
        write_after_marker(item, indent, out);
    }
}

/// What follows `key:` or `-`: a block on the next lines, indented, or a
/// value on this line.
fn write_after_marker(value: &Value, indent: usize, out: &mut String) {
    if is_block(value) {
        out.push('\n');
        match value {
            Value::Object(entries) => write_map(entries, indent + 2, out),
            Value::Array(items) => write_list(items, indent + 2, out),
            _ => {}
        }
    } else {
        out.push(' ');
        write_inline(value, out);
        out.push('\n');
    }
}

fn write_inline(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(_) => out.push_str(&canonical(value)),
        Value::String(s) => write_yaml_string(s, out),
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_inline(item, out);
            }
            out.push(']');
        }
        Value::Object(entries) => {
            out.push('{');
            for (i, (key, item)) in entries.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_yaml_string(key, out);
                out.push_str(": ");
                write_inline(item, out);
            }
            out.push('}');
        }
    }
}

/// Plain when it is a word the profile reads back as this string — a letter
/// or `_` first, then letters, digits, `_`, `-` and `.`, and none of the
/// core schema's nulls and booleans — else double-quoted.
fn write_yaml_string(s: &str, out: &mut String) {
    let word = s
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
    let reserved = matches!(
        s,
        "null" | "Null" | "NULL" | "true" | "True" | "TRUE" | "false" | "False" | "FALSE"
    );
    if word && !reserved {
        out.push_str(s);
    } else {
        write_string(s, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_plain_and_the_rest_is_quoted() {
        let mut out = String::new();
        for s in [
            "real", "off", "on", "true", "1.5", "#fff1dc", "a b", "", "x_y-z.w",
        ] {
            write_yaml_string(s, &mut out);
            out.push(' ');
        }
        assert_eq!(
            out,
            "real off on \"true\" \"1.5\" \"#fff1dc\" \"a b\" \"\" x_y-z.w "
        );
    }
}
