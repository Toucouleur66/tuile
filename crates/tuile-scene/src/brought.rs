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
use serde::de::VariantAccess;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::decode::{self, refuse, Result, Shape, Shaped};
use crate::error::ErrorKind;
use crate::path::Path;

/// The language's extension interfaces (section 5b, "The extension
/// interfaces").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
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

/// Where a module's bytes come from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(deny_unknown_fields)]
pub struct ModuleSource {
    /// The address the module is fetched from. Its content is pinned by the
    /// declaration's digest, so the address may change and the scene not.
    pub url: String,
}

/// A module: sandboxed code that implements one extension interface,
/// named by its digest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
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
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(untagged)]
pub enum Arg {
    Bool(bool),
    Number(f64),
    Text(String),
    Colour(Colour),
}

/// Something an author brings in place of a shipped part: a module and
/// the arguments it is called with.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(deny_unknown_fields)]
pub struct Brought {
    pub module: Module,
    /// Arguments, by parameter name; each names a declared parameter.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub with: BTreeMap<String, Arg>,
}

/// Keys of a brought part that the design has and this version does not
/// read: a part named in `define`, and a body's picture of its face.
pub(crate) const BROUGHT_LATER: &[(&str, &str)] = &[
    ("use", "`use`, a part named in `define`,"),
    ("face", "`face`, a body's picture read from a source,"),
];

impl Brought {
    /// A declaration at a place that takes `interface` ([`check_declaration`]).
    pub(crate) fn check(&mut self, path: &Path, interface: Interface) -> Result<()> {
        check_declaration(&self.module, &mut self.with, path, interface)
    }
}

/// A declaration well-formed at a place that takes `interface`: its digest
/// written as one, the interface its place takes, and an argument of the
/// declared type for each parameter it names — a colour's text read as a
/// colour.
pub(crate) fn check_declaration(
    module: &Module,
    with: &mut BTreeMap<String, Arg>,
    path: &Path,
    interface: Interface,
) -> Result<()> {
    let at = path.key("module");
    if !is_digest(&module.digest) {
        return refuse(
            &at.key("digest"),
            ErrorKind::BadDigest {
                text: module.digest.clone(),
            },
        );
    }
    if module.implements != interface {
        return refuse(
            &at.key("implements"),
            ErrorKind::WrongInterface {
                expected: interface.name(),
                found: module.implements.name().to_owned(),
            },
        );
    }
    let at = path.key("with");
    for (name, arg) in with.iter_mut() {
        let at = at.key(name);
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
        match (declared, &*arg) {
            (ParamType::Number | ParamType::Angle, Arg::Number(_))
            | (ParamType::Bool, Arg::Bool(_))
            | (ParamType::Text, Arg::Text(_)) => {}
            (ParamType::Number | ParamType::Angle, _) => return wrong("a number"),
            (ParamType::Bool, _) => return wrong("a boolean"),
            (ParamType::Text, _) => return wrong("a string"),
            (ParamType::Colour, Arg::Text(text)) => {
                let colour = Colour::Hex(text.clone());
                check_hex(text, &at)?;
                *arg = Arg::Colour(colour);
            }
            (ParamType::Colour, Arg::Colour(colour)) => colour.check(&at)?,
            (ParamType::Colour, other) => {
                return refuse(
                    &at,
                    ErrorKind::BadColour {
                        text: serde_json::to_string(other).unwrap_or_default(),
                    },
                )
            }
            (ParamType::Point | ParamType::Pose, _) => {
                return refuse(
                    &at,
                    ErrorKind::NotInThisVersion {
                        what: "an argument that is a point or a pose".to_owned(),
                    },
                )
            }
        }
    }
    Ok(())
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
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(untagged)]
pub enum Colour {
    /// `#rrggbb`, sRGB.
    Hex(String),
    /// `[r, g, b, a]`, linear; each channel at least zero, alpha at most one.
    Linear([f64; 4]),
}

impl<'de> Shaped<'de> for Arg {
    const NAME: &'static str = "Arg";

    /// Read by its shape; [`check_declaration`] holds it to the parameter's
    /// declared type.
    fn read<A: VariantAccess<'de>>(shape: Shape, node: A) -> std::result::Result<Self, A::Error> {
        match shape {
            Shape::Bool => node.newtype_variant().map(Arg::Bool),
            Shape::String => node.newtype_variant().map(Arg::Text),
            Shape::List => node.newtype_variant().map(Arg::Colour),
            _ => node.newtype_variant().map(Arg::Number),
        }
    }
}

impl<'de> Deserialize<'de> for Arg {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        decode::shaped(deserializer)
    }
}

impl<'de> Shaped<'de> for Colour {
    const NAME: &'static str = "Colour";

    fn read<A: VariantAccess<'de>>(shape: Shape, node: A) -> std::result::Result<Self, A::Error> {
        match shape {
            Shape::String => node.newtype_variant().map(Colour::Hex),
            _ => node.newtype_variant().map(Colour::Linear),
        }
    }
}

impl<'de> Deserialize<'de> for Colour {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        decode::shaped(deserializer)
    }
}

fn check_hex(text: &str, path: &Path) -> Result<()> {
    let hex = text.strip_prefix('#').unwrap_or("");
    if hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(())
    } else {
        refuse(
            path,
            ErrorKind::BadColour {
                text: text.to_owned(),
            },
        )
    }
}

/// A colour's form: a hex string `#rrggbb`, or a list (of four numbers,
/// which the type reads).
pub(crate) fn check_colour(value: &Value, path: &Path) -> Result<()> {
    match value {
        Value::String(text) => check_hex(text, path),
        Value::Array(_) => Ok(()),
        _ => refuse(
            path,
            ErrorKind::BadColour {
                text: value.to_string(),
            },
        ),
    }
}

impl Colour {
    /// A linear colour's channels at least zero, its alpha at most one.
    pub(crate) fn check(&self, path: &Path) -> Result<()> {
        if let Colour::Linear(linear) = self {
            for (i, x) in linear.iter().enumerate() {
                let max = if i == 3 { 1.0 } else { f64::MAX };
                decode::within(*x, &path.index(i), 0.0, max, "a linear colour")?;
            }
        }
        Ok(())
    }

    /// Linear red, green, blue and alpha, not premultiplied: a hex string
    /// through sRGB's own curve (IEC 61966-2-1), opaque.
    pub fn linear(&self) -> [f64; 4] {
        match self {
            Colour::Linear(linear) => *linear,
            Colour::Hex(text) => {
                let channel = |i: usize| {
                    let s = text
                        .get(1 + 2 * i..3 + 2 * i)
                        .and_then(|hex| u8::from_str_radix(hex, 16).ok())
                        .map_or(0.0, |byte| f64::from(byte) / 255.0);
                    if s <= 0.040_45 {
                        s / 12.92
                    } else {
                        libm::pow((s + 0.055) / 1.055, 2.4)
                    }
                };
                [channel(0), channel(1), channel(2), 1.0]
            }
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
            assert_eq!(
                serde_json::to_value(interface).ok(),
                Some(Value::String((*name).to_owned()))
            );
        }
    }
}
