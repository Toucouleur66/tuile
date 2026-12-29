// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! `define`: the parts of a scene several others read, each named once, and
//! `{ ref: name }`, which reads one (section 5).
//!
//! ```yaml
//! define:
//!   route:  { line: [[6.208, 45.837, 494], [6.265, 45.845, 1685]] }
//!   walk:   { timed: { of: { ref: route }, stops: [[0, 0], [1, 16200]] } }
//!   summit: { lon: 6.239, lat: 45.841, height_m: 2351, name: "The summit" }
//! camera:
//!   follow: { subject: { ref: walk }, … }
//! ```
//!
//! A definition is what it is written as, by the same keys as in place: a
//! line, a line timed by stops, a place — which may carry a name to show.
//! It is checked where it is defined, whether or not anything reads it. A
//! reference is checked where it is written: the name must be defined, and
//! be of the kind its place reads. No reference can go round: a timed line
//! reads a line, and a line reads nothing.
//!
//! The document keeps its references as written, so its digest is of what
//! the author wrote; the compiled scene holds none, each replaced by what
//! it names.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::de::VariantAccess;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::brought::Module;
use crate::camera::{Line, LineSource, Place, Timed, Track};
use crate::decode::{self, refuse, Result, Shape, Shaped};
use crate::error::ErrorKind;
use crate::extension::ExtensionDefinition;
use crate::path::Path;

/// `{ ref: name }`: what `define` holds under that name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(deny_unknown_fields)]
pub struct Ref {
    /// A name of `define`.
    #[serde(rename = "ref")]
    pub name: String,
}

/// A place of `define`: a place, and the name a layer may show there.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(deny_unknown_fields)]
pub struct NamedPlace {
    /// Degrees, east positive, -180 to 180.
    pub lon: f64,
    /// Degrees, north positive, -90 to 90.
    pub lat: f64,
    /// Metres above the WGS 84 ellipsoid.
    pub height_m: f64,
    /// What the place is called: read by a `text` layer's `{ get: name }`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl NamedPlace {
    /// The place, without its name.
    pub fn place(&self) -> Place {
        Place {
            lon: self.lon,
            lat: self.lat,
            height_m: self.height_m,
        }
    }
}

/// What a name of `define` holds.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(untagged)]
pub enum Definition {
    /// `{ line: … }`: a line, with no times.
    Line(Line),
    /// `{ timed: … }`: a line given times.
    Timed(Timed),
    /// `{ extension: { id, version } }`: a host's extension, used by
    /// layers of kind `extension` ([`crate::extension`]).
    Extension(ExtensionDefinition),
    /// `{ module: { from, digest, implements, params } }`: an author's
    /// module, run by the host; a camera's `use` names one
    /// ([`crate::signal`]).
    Module(ModuleDefinition),
    /// A place, with a name or none.
    Place(NamedPlace),
}

/// `{ module: … }` in `define`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(deny_unknown_fields)]
pub struct ModuleDefinition {
    pub module: Module,
}

/// `define`: definitions by name, each name `[A-Za-z0-9._-]`.
pub type Define = BTreeMap<String, Definition>;

/// The forms a part may be defined by in the design and not here.
const DEFINITION_LATER: &[&str] = &["source", "inline", "keys", "ref"];

/// A definition by a form of the design this version does not read is
/// refused by its name; anything else is read as the kind its keys say.
pub(crate) fn check_definition(value: &Value, path: &Path) -> Result<()> {
    let Value::Object(entries) = value else {
        return decode::wrong(
            path,
            "a definition: a line, a timed line, a place, an extension or a module",
            value,
        );
    };
    let later =
        |key: &str| DEFINITION_LATER.contains(&key) || crate::expr::LATER_OPERATORS.contains(&key);
    match entries.keys().find(|key| later(key)) {
        Some(key) => refuse(
            &path.key(key),
            ErrorKind::NotInThisVersion {
                what: format!("a definition by `{key}`"),
            },
        ),
        None => Ok(()),
    }
}

impl<'de> Shaped<'de> for Definition {
    const NAME: &'static str = "Definition";

    fn read<A: VariantAccess<'de>>(shape: Shape, node: A) -> std::result::Result<Self, A::Error> {
        match shape {
            Shape::MapWithKey => node.newtype_variant().map(Definition::Line),
            Shape::MapWithOther => node.newtype_variant().map(Definition::Timed),
            Shape::MapWithThird => node.newtype_variant().map(Definition::Extension),
            Shape::MapWithFourth => node.newtype_variant().map(Definition::Module),
            _ => node.newtype_variant().map(Definition::Place),
        }
    }
}

impl<'de> Deserialize<'de> for Definition {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        decode::shaped(deserializer)
    }
}

impl Definition {
    /// What it is, as a refusal calls it.
    pub(crate) fn kind(&self) -> &'static str {
        match self {
            Definition::Line(_) => "a line",
            Definition::Timed(_) => "a timed line",
            Definition::Place(_) => "a place",
            Definition::Extension(_) => "an extension",
            Definition::Module(_) => "a module",
        }
    }
}

/// The definitions of a document, checked, the lines its timed lines read
/// put in their place.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Definitions(Define);

impl Definitions {
    /// Every definition checked at its node, used or not.
    pub(crate) fn read(define: Option<&Define>, path: &Path, at_unix: Option<f64>) -> Result<Self> {
        let written = Definitions(define.cloned().unwrap_or_default());
        let mut read = Define::new();
        for (name, definition) in &written.0 {
            let at = path.key(name);
            crate::source::check_identifier(name, &at)?;
            let definition = match definition {
                Definition::Timed(timed) => {
                    let timed = written.timed(timed, &at)?;
                    timed.check(&at, at_unix)?;
                    Definition::Timed(timed)
                }
                Definition::Extension(declared) => {
                    declared.extension.check(&at.key("extension"))?;
                    Definition::Extension(declared.clone())
                }
                Definition::Module(declared) => {
                    crate::signal::check_module(&declared.module, &at.key("module"))?;
                    Definition::Module(declared.clone())
                }
                other => other.clone(),
            };
            read.insert(name.clone(), definition);
        }
        Ok(Definitions(read))
    }

    /// What `name` holds, when it is defined.
    pub(crate) fn get(&self, name: &str) -> Option<&Definition> {
        self.0.get(name)
    }

    /// The names defined, in order.
    pub(crate) fn names(&self) -> Vec<String> {
        self.0.keys().cloned().collect()
    }

    fn find(&self, reference: &Ref, path: &Path) -> Result<&Definition> {
        match self.0.get(&reference.name) {
            Some(definition) => Ok(definition),
            None => refuse(
                &path.key("ref"),
                ErrorKind::UnknownReference {
                    name: reference.name.clone(),
                    known: self.0.keys().cloned().collect(),
                },
            ),
        }
    }

    fn wrong<T>(
        reference: &Ref,
        path: &Path,
        expected: &'static str,
        found: &Definition,
    ) -> Result<T> {
        refuse(
            &path.key("ref"),
            ErrorKind::WrongReference {
                name: reference.name.clone(),
                expected,
                found: found.kind(),
            },
        )
    }

    /// The timed line, its line put in place of the name of one.
    fn timed(&self, timed: &Timed, path: &Path) -> Result<Timed> {
        let LineSource::Ref(reference) = &timed.timed.of else {
            return Ok(timed.clone());
        };
        let at = path.key("timed").key("of");
        match self.find(reference, &at)? {
            Definition::Line(line) => {
                let mut timed = timed.clone();
                timed.timed.of = LineSource::Line(line.clone());
                Ok(timed)
            }
            other => Self::wrong(reference, &at, "a line", other),
        }
    }

    /// The timed line a name holds.
    pub(crate) fn series(&self, reference: &Ref, path: &Path) -> Result<&Timed> {
        match self.find(reference, path)? {
            Definition::Timed(timed) => Ok(timed),
            other => Self::wrong(reference, path, "a timed line", other),
        }
    }

    /// The extension `name` declares, for a layer's `use` at `path`.
    pub(crate) fn extension(&self, name: &str, path: &Path) -> Result<&ExtensionDefinition> {
        match self.0.get(name) {
            Some(Definition::Extension(declared)) => Ok(declared),
            Some(other) => refuse(
                path,
                ErrorKind::WrongReference {
                    name: name.to_owned(),
                    expected: "an extension",
                    found: other.kind(),
                },
            ),
            None => refuse(
                path,
                ErrorKind::UnknownReference {
                    name: name.to_owned(),
                    known: self.0.keys().cloned().collect(),
                },
            ),
        }
    }

    /// The place a name holds.
    pub(crate) fn place(&self, reference: &Ref, path: &Path) -> Result<&NamedPlace> {
        match self.find(reference, path)? {
            Definition::Place(place) => Ok(place),
            other => Self::wrong(reference, path, "a place", other),
        }
    }

    /// A place over time with no reference left in it.
    pub(crate) fn track(&self, track: &Track, path: &Path) -> Result<Track> {
        match track {
            Track::Expr(_) => Ok(track.clone()),
            Track::Timed(timed) => self.timed(timed, path).map(Track::Timed),
            Track::Ref(reference) => match self.find(reference, path)? {
                Definition::Timed(timed) => Ok(Track::Timed(timed.clone())),
                Definition::Place(place) => Ok(place.place().into()),
                other => Self::wrong(reference, path, "a place or a timed line", other),
            },
        }
    }
}
