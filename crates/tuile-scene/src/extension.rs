// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A host's extensions in a scene (`tuile_extension`): declared in
//! `define`, used by a layer of kind `extension`.
//!
//! ```yaml
//! define:
//!   veil: { extension: { id: example.mist, version: "1" } }
//! layers:
//!   - name: valley-mist
//!     kind: extension
//!     use: veil
//!     with:
//!       anchor: { lon: 6.86, lat: 45.92, height_m: 1000 }
//!       coverage: { keys: [[0, 0.6], [900, 0.15]] }
//! ```
//!
//! Validation has two levels. **Well formed** needs no host: the
//! declaration is an identifier and a version, the layer names a
//! declaration, its arguments are values of the language (no null).
//! **Playable here** needs the host's extensions ([`tuile_extension::Offered`]):
//! the extension is there at a version the scene takes, and each argument
//! is of its parameter's type, keys only where the parameter changes over
//! time, every value within its range ([`crate::Document::validate_with`]).
//!
//! An argument is read as its parameter declares: a number or an angle (in
//! degrees, handed over in radians) as a number or keys of numbers on the
//! shown clock; a point as a place, or keys of places; a colour as a hex
//! string or four linear numbers; a text, a boolean; numbers as a list of
//! numbers or keys; a list of records as a list of maps, each read the same
//! way. What is left out takes the declaration's default.

use std::collections::BTreeMap;

use schemars::{json_schema, JsonSchema, Schema, SchemaGenerator};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use tuile_extension::{Asked, Offered, ParamDecl, ParamShape, ParamType, ParamValue, Params, Used};

use crate::brought::Colour;
use crate::camera::{self, Place};
use crate::compile::ResolvedScene;
use crate::decode::{self, refuse, Result};
use crate::error::{ErrorKind, SceneError};
use crate::expr::Expr;
use crate::path::Path;

/// `{ extension: { id, version } }` in `define`: a host's extension, by
/// its identifier and the version the scene was written for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(deny_unknown_fields)]
pub struct ExtensionDefinition {
    pub extension: ExtensionId,
}

/// An extension, as a scene names it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(deny_unknown_fields)]
pub struct ExtensionId {
    /// `owner.name`, lowercase.
    pub id: String,
    /// The major version the scene was written for, `"1"`, or a major and
    /// the least minor it takes, `"1.2"`. A string, so that `1.10` is not
    /// read as `1.1`.
    pub version: String,
}

/// Keys of an extension's declaration that the design has and this
/// version does not read.
pub(crate) const EXTENSION_LATER: &[(&str, &str)] =
    &[("digest", "an extension pinned by its digest, `digest`,")];

impl ExtensionId {
    /// The version, read.
    pub fn asked(&self) -> Option<Asked> {
        self.version.parse().ok()
    }

    /// What a host must have to play it: `extension/owner.name@1`.
    pub fn need(&self) -> String {
        format!("extension/{}@{}", self.id, self.version)
    }

    pub(crate) fn check(&self, path: &Path) -> Result<()> {
        let word = |part: &str| {
            part.starts_with(|c: char| c.is_ascii_lowercase())
                && part
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        };
        let owned = self.id.split_once('.');
        if !owned.is_some_and(|(owner, name)| word(owner) && word(name)) {
            return refuse(
                &path.key("id"),
                ErrorKind::BadExtensionId {
                    text: self.id.clone(),
                },
            );
        }
        if self.asked().is_none() {
            return refuse(
                &path.key("version"),
                ErrorKind::BadVersion {
                    text: self.version.clone(),
                },
            );
        }
        Ok(())
    }
}

/// An argument of an extension layer's `with`: a value of the language,
/// read against the parameter it is for once the host's declaration is
/// known. Carried as written; no null anywhere in it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(transparent)]
pub struct Argument(pub Value);

impl<'de> Deserialize<'de> for Argument {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        Value::deserialize(deserializer).map(|value| Argument(numbers_as_reals(value)))
    }
}

/// `value`, every number in it a real: the language has one kind of
/// number, so `1000` and `1000.0` are one argument, in either notation.
fn numbers_as_reals(value: Value) -> Value {
    match value {
        Value::Number(n) => n
            .as_f64()
            .and_then(serde_json::Number::from_f64)
            .map_or(Value::Number(n), Value::Number),
        Value::Array(items) => Value::Array(items.into_iter().map(numbers_as_reals).collect()),
        Value::Object(fields) => Value::Object(
            fields
                .into_iter()
                .map(|(key, value)| (key, numbers_as_reals(value)))
                .collect(),
        ),
        other => other,
    }
}

impl JsonSchema for Argument {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Argument".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "description": "A value of the language for a parameter the host's extension declares: a number or keys, a place or keys, a colour, a text, a boolean, a list of numbers, a list of records.",
            "type": ["boolean", "number", "string", "array", "object"]
        })
    }
}

/// The surfaces write an argument as their own "any", as the authoring
/// value.
#[cfg(feature = "types")]
impl specta::Type for Argument {
    fn definition(_: &mut specta::Types) -> specta::datatype::DataType {
        specta::datatype::DataType::Reference(specta::datatype::Reference::opaque(
            crate::types::AnyValue,
        ))
    }
}

impl Argument {
    /// No null at any depth: the language has none.
    pub(crate) fn check(&self, path: &Path) -> Result<()> {
        fn walk(value: &Value, path: &Path) -> Result<()> {
            match value {
                Value::Null => decode::wrong(path, "a value: the language has no null", value),
                Value::Array(items) => items
                    .iter()
                    .enumerate()
                    .try_for_each(|(i, item)| walk(item, &path.index(i))),
                Value::Object(entries) => entries
                    .iter()
                    .try_for_each(|(key, item)| walk(item, &path.key(key))),
                _ => Ok(()),
            }
        }
        walk(&self.0, path)
    }
}

/// An extension layer, compiled: what a host makes a use of.
#[derive(Debug, Clone, PartialEq)]
pub struct ExtensionLayer {
    /// The layer's name.
    pub name: String,
    /// The extension, as `define` declares it.
    pub extension: ExtensionId,
    /// The arguments as written, by parameter name.
    pub with: BTreeMap<String, Argument>,
    /// Whether it is drawn: only a `visible` of `false` says no.
    pub drawn: bool,
    /// The layer's node, `/layers/<i>`, and its declaration's,
    /// `/define/<name>/extension`.
    pub(crate) at: Path,
    pub(crate) declared_at: Path,
}

/// An argument read against its declaration.
enum Typed {
    Number { expr: Expr<f64>, radians: bool },
    Numbers(Vec<Expr<f64>>),
    Point(Expr<Place>),
    Colour([f64; 4]),
    Text(String),
    Bool(bool),
    List(Vec<Vec<(String, Typed)>>),
}

impl Typed {
    fn at(&self, shown_s: f64) -> ParamValue {
        match self {
            Typed::Number { expr, radians } => {
                let x = expr.at(shown_s);
                ParamValue::Number(if *radians { x.to_radians() } else { x })
            }
            Typed::Numbers(exprs) => {
                ParamValue::Numbers(exprs.iter().map(|e| e.at(shown_s)).collect())
            }
            Typed::Point(place) => ParamValue::Point(camera::ecef(place.at(shown_s))),
            Typed::Colour(colour) => ParamValue::Colour(*colour),
            Typed::Text(text) => ParamValue::Text(text.clone()),
            Typed::Bool(b) => ParamValue::Bool(*b),
            Typed::List(records) => ParamValue::List(
                records
                    .iter()
                    .map(|record| params_at(record, shown_s))
                    .collect(),
            ),
        }
    }

    /// The times of every key in it.
    fn times(&self, out: &mut Vec<f64>) {
        match self {
            Typed::Number { expr, .. } => out.extend(expr.times()),
            Typed::Numbers(exprs) => exprs.iter().for_each(|e| out.extend(e.times())),
            Typed::Point(place) => out.extend(place.times()),
            Typed::List(records) => records
                .iter()
                .flatten()
                .for_each(|(_, typed)| typed.times(out)),
            Typed::Colour(_) | Typed::Text(_) | Typed::Bool(_) => {}
        }
    }
}

fn params_at(args: &[(String, Typed)], shown_s: f64) -> Params {
    Params::stated(
        args.iter()
            .map(|(name, typed)| (name.clone(), typed.at(shown_s))),
    )
}

/// `with` read against `decls`: each argument of a declared parameter, of
/// its type, with keys only where it changes over time.
fn typed(
    with: &BTreeMap<String, &Value>,
    decls: &[ParamDecl],
    path: &Path,
) -> Result<Vec<(String, Typed)>> {
    with.iter()
        .map(|(name, value)| {
            let at = path.key(name);
            let Some(decl) = decls.iter().find(|decl| decl.name == name.as_str()) else {
                return refuse(&at, ErrorKind::UnknownParameter { name: name.clone() });
            };
            Ok((name.clone(), argument(decl, value, &at)?))
        })
        .collect()
}

fn argument(decl: &ParamDecl, value: &Value, at: &Path) -> Result<Typed> {
    let name = decl.name.to_string();
    let wrong = |expected| {
        refuse(
            at,
            ErrorKind::ParameterType {
                name: name.clone(),
                expected,
            },
        )
    };
    let over_time = decl.domain == tuile_extension::Domain::SceneTime;
    let constant = |varies: bool| {
        if varies && !over_time {
            refuse(at, ErrorKind::ConstantParameter { name: name.clone() })
        } else {
            Ok(())
        }
    };
    let number = |value: &Value, at: &Path| -> Result<Expr<f64>> {
        let expr: Expr<f64> = decode::read(value, at)?;
        constant(expr.depends_on_time())?;
        Ok(expr)
    };
    Ok(match &decl.shape {
        ParamShape::One(kind @ (ParamType::Number | ParamType::Angle)) => {
            if !(value.is_number() || value.is_object()) {
                return wrong("a number, or keys of numbers");
            }
            Typed::Number {
                expr: number(value, at)?,
                radians: *kind == ParamType::Angle,
            }
        }
        ParamShape::One(ParamType::Point) => {
            if !value.is_object() {
                return wrong("a place, or keys of places");
            }
            let place: Expr<Place> = decode::read(value, at)?;
            constant(place.depends_on_time())?;
            Typed::Point(place)
        }
        ParamShape::One(ParamType::Colour) => {
            let colour: Colour = decode::read(value, at)?;
            colour.check(at)?;
            Typed::Colour(colour.linear())
        }
        ParamShape::One(ParamType::Text) => match value {
            Value::String(text) => Typed::Text(text.clone()),
            _ => return wrong("a string"),
        },
        ParamShape::One(ParamType::Bool) => match value {
            Value::Bool(b) => Typed::Bool(*b),
            _ => return wrong("a boolean"),
        },
        ParamShape::One(ParamType::Pose) => {
            return refuse(
                at,
                ErrorKind::NotInThisVersion {
                    what: "an argument that is a pose".to_owned(),
                },
            )
        }
        ParamShape::One(ParamType::Data) => {
            return refuse(
                at,
                ErrorKind::NotInThisVersion {
                    what: "an extension's argument that is data".to_owned(),
                },
            )
        }
        ParamShape::Numbers(_) => match value {
            Value::Array(items) => Typed::Numbers(
                items
                    .iter()
                    .enumerate()
                    .map(|(i, item)| number(item, &at.index(i)))
                    .collect::<Result<_>>()?,
            ),
            _ => return wrong("a list of numbers"),
        },
        ParamShape::List { fields, .. } => match value {
            Value::Array(items) => Typed::List(
                items
                    .iter()
                    .enumerate()
                    .map(|(i, item)| {
                        let at = at.index(i);
                        let Value::Object(entries) = item else {
                            return decode::wrong(&at, "a record: a map", item);
                        };
                        let record: BTreeMap<String, &Value> =
                            entries.iter().map(|(k, v)| (k.clone(), v)).collect();
                        typed(&record, fields, &at)
                    })
                    .collect::<Result<_>>()?,
            ),
            _ => return wrong("a list of records"),
        },
    })
}

impl ExtensionLayer {
    /// The layer's node in the document, `/layers/<i>`.
    pub fn node(&self) -> String {
        self.at.pointer()
    }

    /// Its arguments at `shown_s` seconds of picture (the authored clock),
    /// read against `decls`, the host's declaration of them. What is left
    /// out is left to the declaration's default; ranges are the host's to
    /// hold ([`Offered::used`]).
    pub fn params_at(
        &self,
        decls: &[ParamDecl],
        shown_s: f64,
    ) -> std::result::Result<Params, SceneError> {
        Ok(params_at(&self.typed(decls)?, shown_s))
    }

    fn typed(&self, decls: &[ParamDecl]) -> Result<Vec<(String, Typed)>> {
        let with: BTreeMap<String, &Value> =
            self.with.iter().map(|(k, v)| (k.clone(), &v.0)).collect();
        typed(&with, decls, &self.at.key("with"))
    }

    /// Whether any of its arguments has keys, read against `decls`.
    pub fn changes_over_time(&self, decls: &[ParamDecl]) -> std::result::Result<bool, SceneError> {
        let mut times = Vec::new();
        self.typed(decls)?
            .iter()
            .for_each(|(_, typed)| typed.times(&mut times));
        Ok(!times.is_empty())
    }

    /// A use of what `offered` has of it, its arguments at `shown_s`;
    /// refused, naming the node, for an extension the host has not, at a
    /// version the scene does not take, or arguments its declaration does
    /// not take.
    pub fn used(&self, offered: &Offered, shown_s: f64) -> std::result::Result<Used, SceneError> {
        let declared = self.declared(offered)?;
        let params = self.params_at(&declared, shown_s)?;
        self.offered_use(offered, params)
    }

    /// The host's declaration of its parameters.
    fn declared(&self, offered: &Offered) -> Result<Vec<ParamDecl>> {
        let refused = |why: tuile_extension::Refusal| {
            SceneError::new(
                self.declared_at.clone(),
                ErrorKind::ExtensionRefused { why: why.0 },
            )
        };
        offered.check().map_err(refused)?;
        let asked = self.extension.asked().ok_or_else(|| {
            SceneError::new(
                self.declared_at.key("version"),
                ErrorKind::BadVersion {
                    text: self.extension.version.clone(),
                },
            )
        })?;
        let found = offered
            .0
            .iter()
            .find(|e| e.manifest().id == self.extension.id.as_str());
        match found {
            Some(extension) if asked.takes(extension.manifest().version) => {
                Ok(extension.manifest().params.to_vec())
            }
            // The host's own sentence, which says what it has.
            _ => Err(refused(
                offered
                    .used(&self.extension.id, asked, Params::default())
                    .err()
                    .unwrap_or_else(|| tuile_extension::Refusal("not taken".to_owned())),
            )),
        }
    }

    fn offered_use(&self, offered: &Offered, params: Params) -> Result<Used> {
        let asked = self.extension.asked().unwrap_or(Asked {
            major: 0,
            minor: None,
        });
        offered
            .used(&self.extension.id, asked, params)
            .map_err(|why| {
                SceneError::new(
                    self.at.key("with"),
                    ErrorKind::ExtensionRefused { why: why.0 },
                )
            })
    }

    /// Playable with `offered`: the extension there, and its arguments
    /// taken at every key and at the first picture.
    pub(crate) fn check_with(&self, offered: &Offered) -> Result<()> {
        let declared = self.declared(offered)?;
        let typed = self.typed(&declared)?;
        let mut times = vec![0.0];
        typed.iter().for_each(|(_, t)| t.times(&mut times));
        for t in times {
            self.offered_use(offered, params_at(&typed, t))?;
        }
        Ok(())
    }
}

impl ResolvedScene {
    /// A use of each drawn extension layer, in their order, made of what
    /// `offered` has, the arguments at `shown_s` seconds of picture.
    pub fn uses(
        &self,
        offered: &Offered,
        shown_s: f64,
    ) -> std::result::Result<Vec<Used>, SceneError> {
        self.extensions
            .iter()
            .filter(|layer| layer.drawn)
            .map(|layer| layer.used(offered, shown_s))
            .collect()
    }
}
