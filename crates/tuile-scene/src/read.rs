// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The two notations, read into one tree.
//!
//! JSON is read whole; YAML is read through a strict profile (section 3 of
//! the language's design):
//!
//! - the core schema of YAML 1.2: a plain `null`, `~` or nothing is null,
//!   `true` and `false` (and their capitalised forms) are booleans, a plain
//!   scalar of the core schema's number grammar is a number, and every other
//!   scalar is a string — so `on`, `off`, `yes` and `no` are strings;
//! - no anchors, aliases or merge keys, no tags, one document;
//! - a key written twice is refused, in both notations;
//! - no infinity and no NaN, which JSON cannot write.
//!
//! Both produce a [`serde_json::Value`], which the model reads; so a
//! document means the same in either notation by construction, not by a
//! second reading of the rules.

use std::cell::RefCell;
use std::fmt;

use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Number, Value};
use yaml_rust2::parser::{Event, Parser};
use yaml_rust2::scanner::{Marker, ScanError, TScalarStyle};

use crate::error::{ErrorKind, Notation, SceneError};
use crate::path::Path;

/// How deep lists and maps may nest. JSON's reader stops at the same depth
/// (`serde_json`'s own limit), so both notations refuse the same texts.
pub const DEPTH_LIMIT: usize = 128;

/// A JSON text, as a tree, a duplicate key refused.
pub fn read_json(text: &str) -> Result<Value, SceneError> {
    let refusal = RefCell::new(None);
    let mut reader = serde_json::Deserializer::from_str(text);
    let read = NodeSeed {
        path: Path::root(),
        refusal: &refusal,
    }
    .deserialize(&mut reader)
    .and_then(|value| reader.end().map(|()| value));
    match read {
        Ok(value) => Ok(value),
        Err(error) => match refusal.into_inner() {
            Some(refusal) => Err(refusal),
            None => {
                let mut message = error.to_string();
                if let Some(at) = message.rfind(" at line ") {
                    message.truncate(at);
                }
                Err(SceneError::new(
                    Path::root(),
                    ErrorKind::Syntax {
                        notation: Notation::Json,
                        line: error.line(),
                        column: error.column(),
                        message,
                    },
                ))
            }
        },
    }
}

/// Reads one JSON node, remembering where it is so that a duplicate key can
/// be named by its place.
struct NodeSeed<'a> {
    path: Path,
    refusal: &'a RefCell<Option<SceneError>>,
}

impl<'de> DeserializeSeed<'de> for NodeSeed<'_> {
    type Value = Value;

    fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<Value, D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for NodeSeed<'_> {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON value")
    }

    fn visit_bool<E: de::Error>(self, v: bool) -> Result<Value, E> {
        Ok(Value::Bool(v))
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<Value, E> {
        Ok(Value::Number(v.into()))
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Value, E> {
        Ok(Value::Number(v.into()))
    }

    fn visit_f64<E: de::Error>(self, v: f64) -> Result<Value, E> {
        Number::from_f64(v)
            .map(Value::Number)
            .ok_or_else(|| E::custom("not a finite number"))
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<Value, E> {
        Ok(Value::String(v.to_owned()))
    }

    fn visit_string<E: de::Error>(self, v: String) -> Result<Value, E> {
        Ok(Value::String(v))
    }

    fn visit_unit<E: de::Error>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let mut items = Vec::new();
        while let Some(item) = seq.next_element_seed(NodeSeed {
            path: self.path.index(items.len()),
            refusal: self.refusal,
        })? {
            items.push(item);
        }
        Ok(Value::Array(items))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let mut entries = Map::new();
        while let Some(key) = map.next_key::<String>()? {
            if entries.contains_key(&key) {
                *self.refusal.borrow_mut() = Some(SceneError::new(
                    self.path.clone(),
                    ErrorKind::DuplicateKey { key },
                ));
                return Err(de::Error::custom("duplicate key"));
            }
            let value = map.next_value_seed(NodeSeed {
                path: self.path.key(&key),
                refusal: self.refusal,
            })?;
            entries.insert(key, value);
        }
        Ok(Value::Object(entries))
    }
}

/// A YAML text, as a tree, through the strict profile.
pub fn read_yaml(text: &str) -> Result<Value, SceneError> {
    let mut reader = YamlReader {
        parser: Parser::new_from_str(text),
    };
    let root = Path::root();
    match reader.next(&root)? {
        (Event::StreamStart, _) => {}
        (_, mark) => return Err(yaml_syntax(&root, mark, "the text does not start")),
    }
    match reader.next(&root)? {
        // An empty text: no document, which the model refuses as not a map.
        (Event::StreamEnd, _) => return Ok(Value::Null),
        (Event::DocumentStart, _) => {}
        (_, mark) => return Err(yaml_syntax(&root, mark, "expected a document")),
    }
    let (event, mark) = reader.next(&root)?;
    let value = reader.node(event, mark, &root, 0)?;
    match reader.next(&root)? {
        (Event::DocumentEnd, _) => {}
        (_, mark) => return Err(yaml_syntax(&root, mark, "expected the document's end")),
    }
    match reader.next(&root)? {
        (Event::StreamEnd, _) => Ok(value),
        (Event::DocumentStart, _) => Err(SceneError::new(root, ErrorKind::YamlMultipleDocuments)),
        (_, mark) => Err(yaml_syntax(&root, mark, "expected the text's end")),
    }
}

struct YamlReader<'a> {
    parser: Parser<std::str::Chars<'a>>,
}

impl YamlReader<'_> {
    fn next(&mut self, path: &Path) -> Result<(Event, Marker), SceneError> {
        self.parser
            .next_token()
            .map_err(|error| scan_error(path, &error))
    }

    fn node(
        &mut self,
        event: Event,
        mark: Marker,
        path: &Path,
        depth: usize,
    ) -> Result<Value, SceneError> {
        if depth >= DEPTH_LIMIT {
            return Err(SceneError::new(
                path.clone(),
                ErrorKind::TooDeep { limit: DEPTH_LIMIT },
            ));
        }
        match event {
            Event::Alias(_) => Err(SceneError::new(path.clone(), ErrorKind::YamlAnchor)),
            Event::Scalar(text, style, anchor, tag) => {
                plain_node(path, anchor, tag.is_some())?;
                scalar(&text, style, path)
            }
            Event::SequenceStart(anchor, tag) => {
                plain_node(path, anchor, tag.is_some())?;
                let mut items = Vec::new();
                loop {
                    let (event, mark) = self.next(path)?;
                    if event == Event::SequenceEnd {
                        break;
                    }
                    let item = path.index(items.len());
                    items.push(self.node(event, mark, &item, depth + 1)?);
                }
                Ok(Value::Array(items))
            }
            Event::MappingStart(anchor, tag) => {
                plain_node(path, anchor, tag.is_some())?;
                let mut entries = Map::new();
                loop {
                    let (event, mark) = self.next(path)?;
                    let key = match event {
                        Event::MappingEnd => break,
                        Event::Scalar(text, style, anchor, tag) => {
                            plain_node(path, anchor, tag.is_some())?;
                            // A merge key is YAML 1.1's; the profile has
                            // none. Quoted, it is a key like any other.
                            if text == "<<" && style == TScalarStyle::Plain {
                                return Err(SceneError::new(path.clone(), ErrorKind::YamlAnchor));
                            }
                            text
                        }
                        Event::Alias(_) => {
                            return Err(SceneError::new(path.clone(), ErrorKind::YamlAnchor))
                        }
                        Event::SequenceStart(..) | Event::MappingStart(..) => {
                            return Err(SceneError::new(path.clone(), ErrorKind::YamlComplexKey))
                        }
                        _ => return Err(yaml_syntax(path, mark, "expected a key")),
                    };
                    if entries.contains_key(&key) {
                        return Err(SceneError::new(
                            path.clone(),
                            ErrorKind::DuplicateKey { key },
                        ));
                    }
                    let (event, mark) = self.next(path)?;
                    let at = path.key(&key);
                    let value = self.node(event, mark, &at, depth + 1)?;
                    entries.insert(key, value);
                }
                Ok(Value::Object(entries))
            }
            _ => Err(yaml_syntax(path, mark, "expected a value")),
        }
    }
}

/// Refuses an anchor (its id is not zero) or a tag on a node.
fn plain_node(path: &Path, anchor: usize, tagged: bool) -> Result<(), SceneError> {
    if anchor != 0 {
        return Err(SceneError::new(path.clone(), ErrorKind::YamlAnchor));
    }
    if tagged {
        return Err(SceneError::new(path.clone(), ErrorKind::YamlTag));
    }
    Ok(())
}

fn scan_error(path: &Path, error: &ScanError) -> SceneError {
    yaml_syntax(path, *error.marker(), error.info())
}

fn yaml_syntax(path: &Path, mark: Marker, message: &str) -> SceneError {
    SceneError::new(
        path.clone(),
        ErrorKind::Syntax {
            notation: Notation::Yaml,
            line: mark.line(),
            column: mark.col() + 1,
            message: message.to_owned(),
        },
    )
}

/// A scalar under the core schema: a quoted or block scalar is always a
/// string; a plain one is null, a boolean, a number or a string.
fn scalar(text: &str, style: TScalarStyle, path: &Path) -> Result<Value, SceneError> {
    if !matches!(style, TScalarStyle::Plain) {
        return Ok(Value::String(text.to_owned()));
    }
    match text {
        "" | "~" | "null" | "Null" | "NULL" => return Ok(Value::Null),
        "true" | "True" | "TRUE" => return Ok(Value::Bool(true)),
        "false" | "False" | "FALSE" => return Ok(Value::Bool(false)),
        _ => {}
    }
    let not_finite = || {
        SceneError::new(
            path.clone(),
            ErrorKind::NotFinite {
                text: text.to_owned(),
            },
        )
    };
    if is_core_infinity_or_nan(text) {
        return Err(not_finite());
    }
    match core_number(text) {
        None => Ok(Value::String(text.to_owned())),
        Some(None) => Err(not_finite()),
        Some(Some(x)) => Number::from_f64(x)
            .map(Value::Number)
            .ok_or_else(not_finite),
    }
}

/// `.inf`, `-.Inf`, `.NaN` and their forms in the core schema.
fn is_core_infinity_or_nan(text: &str) -> bool {
    let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
    matches!(unsigned, ".inf" | ".Inf" | ".INF") || matches!(text, ".nan" | ".NaN" | ".NAN")
}

/// A plain scalar of the core schema's number grammar: `None` when it is
/// not one (a string), `Some(None)` when it is one too large for a double.
/// Decimal numbers are read by Rust's correctly rounded parser, the same
/// rounding as the JSON reader's (`float_roundtrip`).
fn core_number(text: &str) -> Option<Option<f64>> {
    if let Some(digits) = text.strip_prefix("0o") {
        return radix(digits, 8);
    }
    if let Some(digits) = text.strip_prefix("0x") {
        return radix(digits, 16);
    }
    if !is_decimal(text) {
        return None;
    }
    Some(text.parse::<f64>().ok().filter(|x| x.is_finite()))
}

fn radix(digits: &str, base: u32) -> Option<Option<f64>> {
    if digits.is_empty() || !digits.chars().all(|c| c.is_digit(base)) {
        return None;
    }
    Some(u64::from_str_radix(digits, base).ok().map(|n| n as f64))
}

/// `[-+]? ( \. [0-9]+ | [0-9]+ ( \. [0-9]* )? ) ( [eE] [-+]? [0-9]+ )?`:
/// the core schema's integers and floats together.
fn is_decimal(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut i = 0;
    if matches!(bytes.first(), Some(b'+' | b'-')) {
        i += 1;
    }
    let digits = |i: &mut usize| {
        let start = *i;
        while bytes.get(*i).is_some_and(u8::is_ascii_digit) {
            *i += 1;
        }
        *i - start
    };
    let whole = digits(&mut i);
    if bytes.get(i) == Some(&b'.') {
        i += 1;
        let fraction = digits(&mut i);
        if whole == 0 && fraction == 0 {
            return false;
        }
    } else if whole == 0 {
        return false;
    }
    if matches!(bytes.get(i), Some(b'e' | b'E')) {
        i += 1;
        if matches!(bytes.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        if digits(&mut i) == 0 {
            return false;
        }
    }
    i == bytes.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_core_schema_reads_numbers_and_leaves_words_alone() {
        for (text, number) in [
            ("1", 1.0),
            ("-2", -2.0),
            ("1.10", 1.1),
            (".5", 0.5),
            ("1.", 1.0),
            ("1e3", 1000.0),
            ("+1.5E-2", 0.015),
            ("0o17", 15.0),
            ("0x1F", 31.0),
        ] {
            assert_eq!(core_number(text), Some(Some(number)), "{text}");
        }
        for text in [
            "on", "off", "yes", "no", "1.2.3", "e3", ".", "-", "1e", "0x", "0b1",
        ] {
            assert_eq!(core_number(text), None, "{text}");
        }
    }

    #[test]
    fn infinities_and_nan_are_refused() {
        for text in [".inf", "-.Inf", "+.INF", ".nan", ".NaN"] {
            assert!(is_core_infinity_or_nan(text), "{text}");
        }
        assert!(!is_core_infinity_or_nan("inf"));
        assert_eq!(core_number("1e999"), Some(None));
    }
}
