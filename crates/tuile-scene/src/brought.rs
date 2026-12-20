// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! What an author brings: a module declared by its digest (road 3 of
//! section 5b), and the colours a declaration and a body are written in.
//!
//! **Declaration only.** Nothing here fetches, verifies or runs a module:
//! the model checks that a declaration is well-formed — a source, a digest,
//! the interface its place takes, typed parameters and arguments that match
//! them — and a compiled scene carries it to a host, which says by
//! capability whether it runs modules.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::Serialize;
use serde_json::Value;

use crate::decode::{self, refuse, Result};
use crate::error::ErrorKind;
use crate::path::Path;

/// The language's extension interfaces (section 5b, "The extension
/// interfaces").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Interface {
    ScalarSignal,
    PoseSignal,
    Constraint,
    Layer,
    Surface,
    Medium,
    Air,
    Body,
    Backdrop,
    Format,
    Provider,
    Scale,
}

impl Interface {
    pub(crate) const WORDS: &'static [(&'static str, Interface)] = &[
        ("scalar-signal", Interface::ScalarSignal),
        ("pose-signal", Interface::PoseSignal),
        ("constraint", Interface::Constraint),
        ("layer", Interface::Layer),
        ("surface", Interface::Surface),
        ("medium", Interface::Medium),
        ("air", Interface::Air),
        ("body", Interface::Body),
        ("backdrop", Interface::Backdrop),
        ("format", Interface::Format),
        ("provider", Interface::Provider),
        ("scale", Interface::Scale),
    ];
    const NAMES: &'static [&'static str] = &[
        "scalar-signal",
        "pose-signal",
        "constraint",
        "layer",
        "surface",
        "medium",
        "air",
        "body",
        "backdrop",
        "format",
        "provider",
        "scale",
    ];

    /// Its name in a document.
    pub fn name(self) -> &'static str {
        Self::WORDS
            .iter()
            .find(|(_, i)| *i == self)
            .map_or("", |(name, _)| name)
    }
}

/// The type of a module's parameter: the language's value types (section
/// 4, "Values").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ParamType {
    Number,
    Angle,
    Point,
    Pose,
    Colour,
    Text,
    Bool,
}

impl ParamType {
    const WORDS: &'static [(&'static str, ParamType)] = &[
        ("number", ParamType::Number),
        ("angle", ParamType::Angle),
        ("point", ParamType::Point),
        ("pose", ParamType::Pose),
        ("colour", ParamType::Colour),
        ("text", ParamType::Text),
        ("bool", ParamType::Bool),
    ];
    const NAMES: &'static [&'static str] =
        &["number", "angle", "point", "pose", "colour", "text", "bool"];
}

/// Where a module's bytes come from.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ModuleSource {
    /// The address the module is fetched from. Its content is pinned by the
    /// declaration's digest, so the address may change and the scene not.
    pub url: String,
}

/// A module: sandboxed code that implements one extension interface,
/// named by its digest.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Module {
    pub from: ModuleSource,
    /// `sha256:` and 64 lowercase hexadecimal digits: the module's bytes.
    pub digest: String,
    /// The interface it implements, which must be the one its place takes.
    pub implements: Interface,
    /// The parameters it takes, by name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub params: BTreeMap<String, ParamType>,
}

/// An argument given to a module's parameter: a literal of its type.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum Arg {
    Bool(bool),
    Number(f64),
    Text(String),
    Colour(Colour),
}

/// Something an author brings in place of a shipped part: a module and
/// the arguments it is called with.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Brought {
    pub module: Module,
    /// Arguments, by parameter name; each names a declared parameter.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub with: BTreeMap<String, Arg>,
}

pub(crate) const BROUGHT_FIELDS: &[&str] = &["module", "with"];
const MODULE_FIELDS: &[&str] = &["from", "digest", "implements", "params"];
const SOURCE_FIELDS: &[&str] = &["url"];

impl Brought {
    /// Read a declaration at a place that takes `interface`.
    pub(crate) fn decode(value: &Value, path: &Path, interface: Interface) -> Result<Self> {
        let entries = decode::map(value, path, BROUGHT_FIELDS, BROUGHT_LATER)?;
        Self::decode_fields(entries, path, interface)
    }

    /// Read `module` and `with` from a map whose other keys the caller has
    /// checked.
    pub(crate) fn decode_fields(
        entries: &serde_json::Map<String, Value>,
        path: &Path,
        interface: Interface,
    ) -> Result<Self> {
        let module = decode::required(entries, path, "module", |v, p| {
            Module::decode(v, p, interface)
        })?;
        let with = decode::field(entries, path, "with", |v, p| decode_args(v, p, &module))?
            .unwrap_or_default();
        Ok(Self { module, with })
    }
}

/// Keys of a brought part that the design has and this version does not
/// read: a part named in `define`, and a body's picture of its face.
pub(crate) const BROUGHT_LATER: &[(&str, &str)] = &[
    ("use", "`use`, a part named in `define`,"),
    ("face", "`face`, a body's picture read from a source,"),
];

impl Module {
    fn decode(value: &Value, path: &Path, interface: Interface) -> Result<Self> {
        let entries = decode::map(value, path, MODULE_FIELDS, &[])?;
        let from = decode::required(entries, path, "from", |v, p| {
            let source = decode::map(v, p, SOURCE_FIELDS, &[])?;
            let url = decode::required(source, p, "url", |v, p| {
                decode::string(v, p).map(str::to_owned)
            })?;
            Ok(ModuleSource { url })
        })?;
        let digest = decode::required(entries, path, "digest", |v, p| {
            let text = decode::string(v, p)?;
            if is_digest(text) {
                Ok(text.to_owned())
            } else {
                refuse(
                    p,
                    ErrorKind::BadDigest {
                        text: text.to_owned(),
                    },
                )
            }
        })?;
        let implements = decode::required(entries, path, "implements", |v, p| {
            let found = decode::word(v, p, Interface::WORDS, Interface::NAMES)?;
            if found == interface {
                Ok(found)
            } else {
                refuse(
                    p,
                    ErrorKind::WrongInterface {
                        expected: interface.name(),
                        found: found.name().to_owned(),
                    },
                )
            }
        })?;
        let params = decode::field(entries, path, "params", |v, p| {
            let Value::Object(declared) = v else {
                return decode::wrong(p, "a map of parameter types", v);
            };
            declared
                .iter()
                .map(|(name, t)| {
                    decode::word(t, &p.key(name), ParamType::WORDS, ParamType::NAMES)
                        .map(|t| (name.clone(), t))
                })
                .collect::<Result<BTreeMap<_, _>>>()
        })?
        .unwrap_or_default();
        Ok(Self {
            from,
            digest,
            implements,
            params,
        })
    }
}

fn decode_args(value: &Value, path: &Path, module: &Module) -> Result<BTreeMap<String, Arg>> {
    let Value::Object(given) = value else {
        return decode::wrong(path, "a map of arguments", value);
    };
    given
        .iter()
        .map(|(name, v)| {
            let at = path.key(name);
            let Some(declared) = module.params.get(name) else {
                return refuse(&at, ErrorKind::UnknownParameter { name: name.clone() });
            };
            let wrong = |expected| {
                refuse(
                    &at,
                    ErrorKind::ParameterType {
                        name: name.clone(),
                        expected,
                    },
                )
            };
            let arg = match declared {
                ParamType::Number | ParamType::Angle => match v {
                    Value::Number(_) => Arg::Number(decode::number(v, &at)?),
                    _ => return wrong("a number"),
                },
                ParamType::Bool => match v {
                    Value::Bool(b) => Arg::Bool(*b),
                    _ => return wrong("a boolean"),
                },
                ParamType::Text => match v {
                    Value::String(s) => Arg::Text(s.clone()),
                    _ => return wrong("a string"),
                },
                ParamType::Colour => Arg::Colour(Colour::decode(v, &at)?),
                ParamType::Point | ParamType::Pose => {
                    return refuse(
                        &at,
                        ErrorKind::NotInThisVersion {
                            what: "an argument that is a point or a pose".to_owned(),
                        },
                    )
                }
            };
            Ok((name.clone(), arg))
        })
        .collect()
}

/// `sha256:` and 64 lowercase hexadecimal digits.
pub(crate) fn is_digest(text: &str) -> bool {
    text.strip_prefix("sha256:").is_some_and(|hex| {
        hex.len() == 64 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

/// A colour (section 4, "Values"): a hex string is sRGB, as every design
/// tool writes it; four numbers are linear red, green, blue and alpha.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum Colour {
    /// `#rrggbb`, sRGB.
    Hex(String),
    /// `[r, g, b, a]`, linear; each channel at least zero, alpha at most one.
    Linear([f64; 4]),
}

impl Colour {
    pub(crate) fn decode(value: &Value, path: &Path) -> Result<Self> {
        match value {
            Value::String(text) => {
                let hex = text.strip_prefix('#').unwrap_or("");
                if hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                    Ok(Colour::Hex(text.clone()))
                } else {
                    refuse(path, ErrorKind::BadColour { text: text.clone() })
                }
            }
            Value::Array(_) => {
                let linear = decode::numbers::<4>(value, path)?;
                for (i, x) in linear.iter().enumerate() {
                    let max = if i == 3 { 1.0 } else { f64::MAX };
                    decode::within(*x, &path.index(i), 0.0, max, "a linear colour")?;
                }
                Ok(Colour::Linear(linear))
            }
            _ => refuse(
                path,
                ErrorKind::BadColour {
                    text: value.to_string(),
                },
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_digest_is_sha256_and_64_lowercase_hex_digits() {
        let hex = "0123456789abcdef".repeat(4);
        assert!(is_digest(&format!("sha256:{hex}")));
        assert!(!is_digest(&format!("sha256:{}", hex.to_uppercase())));
        assert!(!is_digest(&format!("sha512:{hex}")));
        assert!(!is_digest("sha256:…"));
    }

    #[test]
    fn every_interface_has_its_name() {
        for (name, interface) in Interface::WORDS {
            assert_eq!(interface.name(), *name);
        }
        assert_eq!(Interface::WORDS.len(), Interface::NAMES.len());
    }
}
