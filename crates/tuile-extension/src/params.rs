// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! What an extension takes: declared in the scene language's own value
//! types, checked here, and handed to an instance as values.

use std::borrow::Cow;
use std::collections::BTreeMap;

use glam::DVec3;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::Refusal;

/// The type of a module's parameter: the language's value types (section
/// 4, "Values").
// Its text is the document's schema: `tuile-scene` states modules with it.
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
    // A tree of numbers, texts, booleans, lists and records, with no null:
    // what a module reads as it likes, passed to it whole. For a module's
    // parameter; an extension declares typed ones.
    Data,
}

/// When a parameter may change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Domain {
    /// One value for the whole scene.
    #[default]
    Constant,
    /// An expression of scene time, evaluated every frame.
    SceneTime,
}

/// The numbers a parameter takes; no bound where none is stated.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Range {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at_least: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub above: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at_most: Option<f64>,
}

impl Range {
    fn holds(&self, x: f64) -> bool {
        x.is_finite()
            && self.at_least.is_none_or(|least| x >= least)
            && self.above.is_none_or(|floor| x > floor)
            && self.at_most.is_none_or(|most| x <= most)
    }

    fn is_open(&self) -> bool {
        *self == Self::default()
    }
}

impl std::fmt::Display for Range {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let low = match (self.at_least, self.above) {
            (Some(least), _) => format!("[{least}"),
            (None, Some(floor)) => format!("]{floor}"),
            (None, None) => "]-∞".to_owned(),
        };
        match self.at_most {
            Some(most) => write!(f, "{low}, {most}]"),
            None => write!(f, "{low}, ∞["),
        }
    }
}

/// One value, several numbers, or a list of records.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub enum ParamShape {
    One(ParamType),
    /// This many numbers.
    Numbers(u32),
    /// Up to `at_most` records of `fields`.
    List {
        fields: Cow<'static, [ParamDecl]>,
        at_most: u32,
    },
}

/// A parameter an extension takes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParamDecl {
    pub name: Cow<'static, str>,
    pub shape: ParamShape,
    #[serde(default, skip_serializing_if = "Range::is_open")]
    pub range: Range,
    #[serde(default)]
    pub domain: Domain,
    /// Numbers left out are these; a parameter without a default must be
    /// given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Cow<'static, [f64]>>,
}

impl ParamDecl {
    const fn of(name: &'static str, shape: ParamShape) -> Self {
        Self {
            name: Cow::Borrowed(name),
            shape,
            range: Range {
                at_least: None,
                above: None,
                at_most: None,
            },
            domain: Domain::Constant,
            default: None,
        }
    }

    pub const fn one(name: &'static str, kind: ParamType) -> Self {
        Self::of(name, ParamShape::One(kind))
    }

    pub const fn number(name: &'static str) -> Self {
        Self::one(name, ParamType::Number)
    }

    pub const fn colour(name: &'static str) -> Self {
        Self::one(name, ParamType::Colour)
    }

    pub const fn point(name: &'static str) -> Self {
        Self::one(name, ParamType::Point)
    }

    pub const fn numbers(name: &'static str, count: u32) -> Self {
        Self::of(name, ParamShape::Numbers(count))
    }

    pub const fn list(name: &'static str, fields: &'static [ParamDecl], at_most: u32) -> Self {
        Self::of(
            name,
            ParamShape::List {
                fields: Cow::Borrowed(fields),
                at_most,
            },
        )
    }

    pub const fn at_least(mut self, least: f64) -> Self {
        self.range.at_least = Some(least);
        self
    }

    pub const fn above(mut self, floor: f64) -> Self {
        self.range.above = Some(floor);
        self
    }

    pub const fn at_most(mut self, most: f64) -> Self {
        self.range.at_most = Some(most);
        self
    }

    pub const fn over_time(mut self) -> Self {
        self.domain = Domain::SceneTime;
        self
    }

    /// The numbers it is when left out: one, or as many as it takes.
    pub const fn default(mut self, numbers: &'static [f64]) -> Self {
        let before = self.default.replace(Cow::Borrowed(numbers));
        // Nothing to free: a declaration under construction owns nothing.
        std::mem::forget(before);
        self
    }

    /// The value it takes when left out.
    fn left_out(&self) -> Option<ParamValue> {
        let numbers = self.default.as_deref()?;
        Some(match (&self.shape, numbers) {
            (ParamShape::One(ParamType::Number | ParamType::Angle), [x]) => ParamValue::Number(*x),
            (ParamShape::One(ParamType::Colour), [r, g, b, a]) => {
                ParamValue::Colour([*r, *g, *b, *a])
            }
            (ParamShape::Numbers(_), _) => ParamValue::Numbers(numbers.to_vec()),
            _ => return None,
        })
    }

    /// What is wrong with the declaration itself.
    pub(crate) fn fault(&self) -> Option<String> {
        let name = &self.name;
        if !is_word(name) {
            return Some(format!("`{name}` is not a parameter's name"));
        }
        if self.default.is_some() {
            let Some(value) = self.left_out() else {
                return Some(format!("`{name}`'s default is not one of its values"));
            };
            if let Err(why) = self.check(name, &value) {
                return Some(why.0);
            }
        }
        match &self.shape {
            ParamShape::List { fields, .. } => fields.iter().find_map(Self::fault),
            _ => None,
        }
    }

    fn check(&self, at: &str, value: &ParamValue) -> Result<(), Refusal> {
        let within = |x: f64| {
            if self.range.holds(x) {
                Ok(())
            } else {
                Err(Refusal(format!("{at}: {x} is outside {}", self.range)))
            }
        };
        match (&self.shape, value) {
            (ParamShape::One(ParamType::Number | ParamType::Angle), ParamValue::Number(x)) => {
                within(*x)
            }
            (ParamShape::One(ParamType::Point), ParamValue::Point(p)) if p.is_finite() => Ok(()),
            (ParamShape::One(ParamType::Pose), ParamValue::Pose(at, turn))
                if at.is_finite() && turn.is_normalized() =>
            {
                Ok(())
            }
            (ParamShape::One(ParamType::Colour), ParamValue::Colour(c)) => {
                let sound = c.iter().all(|x| x.is_finite() && *x >= 0.0) && c[3] <= 1.0;
                if sound {
                    Ok(())
                } else {
                    Err(Refusal(format!("{at}: {c:?} is no colour")))
                }
            }
            (ParamShape::One(ParamType::Text), ParamValue::Text(_))
            | (ParamShape::One(ParamType::Bool), ParamValue::Bool(_)) => Ok(()),
            (ParamShape::Numbers(count), ParamValue::Numbers(xs))
                if xs.len() == *count as usize =>
            {
                xs.iter().try_for_each(|x| within(*x))
            }
            (ParamShape::List { at_most, .. }, ParamValue::List(records)) => {
                if records.len() <= *at_most as usize {
                    Ok(())
                } else {
                    Err(Refusal(format!(
                        "{at}: {} records, and at most {at_most} are taken",
                        records.len()
                    )))
                }
            }
            (shape, _) => Err(Refusal(format!("{at}: not {}", kind_of(shape)))),
        }
    }
}

fn kind_of(shape: &ParamShape) -> String {
    match shape {
        ParamShape::One(kind) => format!("a sound {kind:?}").to_lowercase(),
        ParamShape::Numbers(count) => format!("{count} numbers"),
        ParamShape::List { .. } => "a list of records".to_owned(),
    }
}

/// A name of the language: a lowercase letter, then letters, digits and
/// underscores, all lowercase.
pub(crate) fn is_word(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_lowercase())
        && text
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// A parameter's value at a frame.
// Written with its type, so that no two values have one digest.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ParamValue {
    /// A number, or an angle in radians.
    Number(f64),
    Numbers(Vec<f64>),
    /// Earth-centred, metres.
    Point(DVec3),
    /// Where, and how turned from the Earth's axes.
    Pose(DVec3, glam::DQuat),
    /// Linear red, green, blue and alpha.
    Colour([f64; 4]),
    Text(String),
    Bool(bool),
    List(Vec<Params>),
}

/// An instance's parameters at a frame, each of its declared type and within
/// its range, those left out at their defaults.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(transparent)]
pub struct Params(BTreeMap<String, ParamValue>);

impl Params {
    /// Parameters as a host states them: not yet held to a declaration
    /// ([`Self::checked`]).
    pub fn stated<N: Into<String>>(values: impl IntoIterator<Item = (N, ParamValue)>) -> Self {
        Self(values.into_iter().map(|(n, v)| (n.into(), v)).collect())
    }

    /// These, held to `decls`: what is left out takes its default; what is
    /// unknown, missing, of another type or out of range is refused at its
    /// place.
    pub fn checked(&self, decls: &[ParamDecl]) -> Result<Self, Refusal> {
        self.checked_at("", decls)
    }

    fn checked_at(&self, at: &str, decls: &[ParamDecl]) -> Result<Self, Refusal> {
        if let Some(name) = self.0.keys().find(|n| !decls.iter().any(|d| d.name == **n)) {
            return Err(Refusal(format!("{at}{name}: no such parameter")));
        }
        let mut out = BTreeMap::new();
        for decl in decls {
            let at = format!("{at}{}", decl.name);
            let given = self.0.get(decl.name.as_ref()).cloned();
            let value = given
                .or_else(|| decl.left_out())
                .ok_or_else(|| Refusal(format!("{at}: must be given")))?;
            decl.check(&at, &value)?;
            let value = match (&decl.shape, value) {
                (ParamShape::List { fields, .. }, ParamValue::List(records)) => {
                    let one =
                        |(i, r): (usize, &Params)| r.checked_at(&format!("{at}/{i}/"), fields);
                    ParamValue::List(
                        records
                            .iter()
                            .enumerate()
                            .map(one)
                            .collect::<Result<_, _>>()?,
                    )
                }
                (_, value) => value,
            };
            out.insert(decl.name.clone().into_owned(), value);
        }
        Ok(Self(out))
    }

    pub fn get(&self, name: &str) -> Option<&ParamValue> {
        self.0.get(name)
    }

    /// The number `name` is; NaN if it is not one, which no declaration
    /// that was checked leaves.
    pub fn number(&self, name: &str) -> f64 {
        match self.get(name) {
            Some(ParamValue::Number(x)) => *x,
            _ => f64::NAN,
        }
    }

    pub fn numbers(&self, name: &str) -> &[f64] {
        match self.get(name) {
            Some(ParamValue::Numbers(xs)) => xs,
            _ => &[],
        }
    }

    pub fn colour(&self, name: &str) -> [f64; 4] {
        match self.get(name) {
            Some(ParamValue::Colour(c)) => *c,
            _ => [0.0; 4],
        }
    }

    pub fn point(&self, name: &str) -> Option<DVec3> {
        match self.get(name) {
            Some(ParamValue::Point(p)) => Some(*p),
            _ => None,
        }
    }

    pub fn list(&self, name: &str) -> &[Params] {
        match self.get(name) {
            Some(ParamValue::List(records)) => records,
            _ => &[],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAYER: &[ParamDecl] = &[
        ParamDecl::number("coverage")
            .at_least(0.0)
            .at_most(1.0)
            .default(&[0.35]),
        ParamDecl::number("scale_m").above(0.0).default(&[3_000.0]),
        ParamDecl::numbers("wind_m_s", 2)
            .default(&[0.0, 0.0])
            .over_time(),
    ];
    const PARAMS: &[ParamDecl] = &[
        ParamDecl::point("anchor"),
        ParamDecl::list("layers", LAYER, 2),
    ];

    fn layers(records: Vec<Params>) -> Params {
        Params::stated([
            ("anchor", ParamValue::Point(DVec3::X)),
            ("layers", ParamValue::List(records)),
        ])
    }

    #[test]
    fn what_is_left_out_is_the_default() {
        let given = Params::stated([("coverage", ParamValue::Number(0.5))]);
        let params = layers(vec![given]).checked(PARAMS).expect("sound");
        let [layer] = params.list("layers") else {
            panic!("one layer")
        };
        assert_eq!(layer.number("coverage"), 0.5);
        assert_eq!(layer.number("scale_m"), 3_000.0);
        assert_eq!(layer.numbers("wind_m_s"), [0.0, 0.0]);
    }

    #[test]
    fn a_refusal_names_the_place_and_the_rule() {
        let of = |name: &str, value| {
            let bad = Params::stated([(name, value)]);
            let sound = Params::default();
            layers(vec![sound, bad]).checked(PARAMS).expect_err(name).0
        };
        let number = ParamValue::Number;
        assert_eq!(
            of("coverage", number(1.4)),
            "layers/1/coverage: 1.4 is outside [0, 1]"
        );
        assert_eq!(
            of("scale_m", number(0.0)),
            "layers/1/scale_m: 0 is outside ]0, ∞["
        );
        assert!(of("coverage", number(f64::NAN)).contains("outside"));
        assert!(of("cover", number(0.1)).contains("no such parameter"));
        assert!(of("coverage", ParamValue::Bool(true)).contains("not a sound number"));
        assert!(of("wind_m_s", ParamValue::Numbers(vec![1.0])).contains("2 numbers"));
        let many = layers(vec![Params::default(); 3]).checked(PARAMS);
        assert!(many.expect_err("three").0.contains("at most 2"));
        let none = Params::default()
            .checked(PARAMS)
            .expect_err("nothing given");
        assert_eq!(none.0, "anchor: must be given");
    }

    #[test]
    fn a_default_out_of_its_own_range_is_a_fault() {
        assert!(LAYER.iter().chain(PARAMS).all(|d| d.fault().is_none()));
        let decl = ParamDecl::number("share").at_most(1.0).default(&[2.0]);
        assert!(decl.fault().is_some_and(|why| why.contains("outside")));
        assert!(ParamDecl::number("Share").fault().is_some());
        assert!(ParamDecl::numbers("two", 2)
            .default(&[1.0])
            .fault()
            .is_some());
    }
}
