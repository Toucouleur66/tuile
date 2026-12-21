// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The document's root, and `time` as far as the sky and the air need it.

use std::borrow::Cow;

use schemars::{json_schema, JsonSchema, Schema, SchemaGenerator};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use crate::atmosphere::Atmosphere;
use crate::decode::{self, refuse, Result};
use crate::error::{ErrorKind, SceneError};
use crate::look::Look;
use crate::path::Path;
use crate::sky::Sky;
use crate::write::{self, Digest};

/// The version of the scene language this model reads: `scene: 0`.
/// Version 0 is not frozen; a host refuses what it does not know.
pub const LANGUAGE_VERSION: u32 = 0;

/// The scene's date at the first picture.
#[derive(Debug, Clone, PartialEq)]
pub enum At {
    /// A live scene: scene time is real time.
    Now,
    /// An RFC 3339 instant, kept as written (its zone included) and as
    /// Unix seconds.
    Instant { text: String, unix_seconds: f64 },
}

impl At {
    /// `now` or an RFC 3339 instant, read by the engine's own reader
    /// (`tuile_atmosphere::clock::parse_rfc3339`).
    pub fn parse(text: &str) -> std::result::Result<Self, ErrorKind> {
        if text == "now" {
            return Ok(At::Now);
        }
        tuile_atmosphere::clock::parse_rfc3339(text)
            .map(|unix_seconds| At::Instant {
                text: text.to_owned(),
                unix_seconds,
            })
            .map_err(|why| ErrorKind::BadInstant { why })
    }

    fn text(&self) -> &str {
        match self {
            At::Now => "now",
            At::Instant { text, .. } => text,
        }
    }
}

impl Serialize for At {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(self.text())
    }
}

impl JsonSchema for At {
    fn schema_name() -> Cow<'static, str> {
        "At".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "type": "string",
            "description": "`now`, or an RFC 3339 instant: `2026-06-21T13:05:00Z`, `2026-06-21T15:05+02:00`."
        })
    }
}

/// `time`: the scene's clock. This version reads its date, `at`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Time {
    /// The scene's date at the first picture; `now` by default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<At>,
}

const TIME_FIELDS: &[&str] = &["at"];
const TIME_LATER: &[(&str, &str)] = &[
    ("pace", "`time.pace`, scene seconds for each shown second,"),
    ("chapters", "`time.chapters`"),
];

impl Time {
    fn decode(value: &Value, path: &Path) -> Result<Self> {
        let entries = decode::map(value, path, TIME_FIELDS, TIME_LATER)?;
        let at = decode::field(entries, path, "at", |v, p| {
            At::parse(decode::string(v, p)?).map_err(|kind| SceneError::new(p.clone(), kind))
        })?;
        Ok(Self { at })
    }
}

/// A scene document: the root, with the parts this version reads.
///
/// Read it from either notation ([`crate::from_json`], [`crate::from_yaml`])
/// or from a tree ([`Document::from_value`]); every refusal is a
/// [`SceneError`] naming its node.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Document {
    /// The language's version: 0.
    pub scene: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time: Option<Time>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sky: Option<Sky>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub atmosphere: Option<Atmosphere>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub look: Option<Look>,
}

const ROOT_FIELDS: &[&str] = &["scene", "time", "sky", "atmosphere", "look"];
const ROOT_LATER: &[(&str, &str)] = &[
    ("needs", "`needs`"),
    ("define", "`define`"),
    ("import", "`import`"),
    ("ground", "`ground`"),
    ("layers", "`layers`"),
    ("camera", "`camera`"),
];

impl Default for Document {
    /// The empty document: `scene: 0`, a globe under today's sky.
    fn default() -> Self {
        Self {
            scene: LANGUAGE_VERSION,
            time: None,
            sky: None,
            atmosphere: None,
            look: None,
        }
    }
}

impl Document {
    /// Read a document from a tree, as either notation's reader gives it.
    pub fn from_value(value: &Value) -> std::result::Result<Self, SceneError> {
        let root = Path::root();
        let Value::Object(entries) = value else {
            return decode::wrong(&root, "a document: a map", value);
        };
        // The version first: a document of another version may hold keys
        // this one does not know, and the version is what to say.
        let scene = decode::required(entries, &root, "scene", |v, p| match v {
            Value::Number(_) => {
                let x = decode::number(v, p)?;
                if x == f64::from(LANGUAGE_VERSION) {
                    Ok(LANGUAGE_VERSION)
                } else {
                    refuse(
                        p,
                        ErrorKind::UnsupportedVersion {
                            found: v.to_string(),
                            supported: LANGUAGE_VERSION,
                        },
                    )
                }
            }
            _ => decode::wrong(p, "the language's version, a number", v),
        })?;
        decode::map(value, &root, ROOT_FIELDS, ROOT_LATER)?;
        Ok(Self {
            scene,
            time: decode::field(entries, &root, "time", Time::decode)?,
            sky: decode::field(entries, &root, "sky", Sky::decode)?,
            atmosphere: decode::field(entries, &root, "atmosphere", Atmosphere::decode)?,
            look: decode::field(entries, &root, "look", Look::decode)?,
        })
    }

    /// The document as a tree.
    pub fn to_value(&self) -> Value {
        // Serialising the model cannot fail: every map is keyed by strings
        // and no `Serialize` here refuses. Should it ever, the tree is null
        // and `validate` refuses it.
        serde_json::to_value(self).unwrap_or(Value::Null)
    }

    /// Whether a document built in code is one the readers would accept:
    /// it is written to a tree and read back, through every check.
    pub fn validate(&self) -> std::result::Result<(), SceneError> {
        Self::from_value(&self.to_value()).map(|_| ())
    }

    /// The canonical form (RFC 8785) of the document.
    pub fn to_canonical_json(&self) -> String {
        write::canonical(&self.to_value())
    }

    /// The document in the YAML profile.
    pub fn to_yaml(&self) -> String {
        write::yaml(&self.to_value())
    }

    /// The document compiled: every default filled ([`crate::compile()`]).
    pub fn compile(&self) -> crate::compile::ResolvedScene {
        crate::compile::compile(self)
    }

    /// SHA-256 of the canonical form: one digest for one scene, whichever
    /// notation it was written in.
    pub fn digest(&self) -> Digest {
        Digest::of_canonical(&self.to_canonical_json())
    }
}

impl<'de> Deserialize<'de> for Document {
    /// Through [`Document::from_value`]. A reader that gives serde a tree
    /// has already settled a duplicate key (serde_json keeps the last one):
    /// use [`crate::from_json`] or [`crate::from_yaml`] to have it refused.
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        Document::from_value(&value).map_err(serde::de::Error::custom)
    }
}
