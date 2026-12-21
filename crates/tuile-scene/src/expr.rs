// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Expressions, as far as the sky, the atmosphere and the look need them.
//!
//! The one encoding of section 4 of the design: a literal is itself, and
//! everything else is an object with **one key, the operator**, whose value
//! is its arguments. This version evaluates one operator, `keys`:
//!
//! ```yaml
//! contrast: 1.05                                  # a constant
//! contrast: { keys: [[0, 1.0], [30, 1.1]] }       # a function of time
//! ```
//!
//! `keys` holds `[time, value]` pairs whose times strictly increase. Between
//! two keys the value moves linearly — an angle the short way round, a
//! triple channel by channel — and before the first or after the last it
//! holds that key's value. Which clock the times are read on is the part's:
//! scene seconds after `time.at` in the sky and the atmosphere, shown
//! seconds after the first picture in the look (section 7).
//!
//! Every other operator of the design is known by name and refused as not in
//! this version ([`crate::ErrorKind::OperatorNotInThisVersion`]), so that a
//! document written for a later version is never misread as a typo. The
//! enum is `non_exhaustive`: the algebra lands in it, operator by operator.

use std::fmt;

use schemars::JsonSchema;
use serde::de::{DeserializeOwned, VariantAccess};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::decode::{self, refuse, Result, Shape, Shaped};
use crate::error::ErrorKind;
use crate::path::Path;

/// The operators of the language's design (sections 4, 4b, 5 and 5b) that
/// this version does not evaluate.
pub const LATER_OPERATORS: &[&str] = &[
    "ref",
    "of",
    "previous",
    "param",
    "use",
    "series",
    "smooth",
    "envelope",
    "leash",
    "pursue",
    "shift",
    "velocity",
    "retime",
    "then",
    "blend",
    "clear",
    "add",
    "mul",
    "lerp",
    "clamp",
    "min",
    "max",
    "select",
    "get",
    "scale",
    "format",
    "match",
    "place",
    "bearing",
    "centre",
    "diagonal",
    "offset",
    "on_ground",
    "timed",
    "light",
    "integrate",
    "differentiate",
    "filter",
    "solve",
];

/// A value an expression may take in this version: a number, an angle in
/// degrees, or a triple (red, green, blue).
pub trait ExprValue:
    Clone + fmt::Debug + PartialEq + Serialize + DeserializeOwned + JsonSchema
{
    /// The value a share `s` (in `[0, 1)`) of the way from `a` to `b`.
    fn lerp(a: &Self, b: &Self, s: f64) -> Self;
    /// The numbers it holds, each with its index when it is a list.
    fn components(&self) -> Vec<(Option<usize>, f64)>;
    /// The same value, each number passed through `f`.
    fn map_numbers(&self, f: &dyn Fn(f64) -> f64) -> Self;
}

impl ExprValue for f64 {
    fn lerp(a: &Self, b: &Self, s: f64) -> Self {
        a + (b - a) * s
    }

    fn components(&self) -> Vec<(Option<usize>, f64)> {
        vec![(None, *self)]
    }

    fn map_numbers(&self, f: &dyn Fn(f64) -> f64) -> Self {
        f(*self)
    }
}

/// An angle in degrees: any finite number, read modulo a turn, interpolated
/// the short way round.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(transparent)]
pub struct Degrees(pub f64);

impl ExprValue for Degrees {
    fn lerp(a: &Self, b: &Self, s: f64) -> Self {
        let turn = (b.0 - a.0 + 180.0).rem_euclid(360.0) - 180.0;
        Degrees(a.0 + turn * s)
    }

    fn components(&self) -> Vec<(Option<usize>, f64)> {
        vec![(None, self.0)]
    }

    fn map_numbers(&self, f: &dyn Fn(f64) -> f64) -> Self {
        Degrees(f(self.0))
    }
}

impl ExprValue for [f64; 3] {
    fn lerp(a: &Self, b: &Self, s: f64) -> Self {
        [0, 1, 2].map(|c| a[c] + (b[c] - a[c]) * s)
    }

    fn components(&self) -> Vec<(Option<usize>, f64)> {
        self.iter()
            .enumerate()
            .map(|(i, x)| (Some(i), *x))
            .collect()
    }

    fn map_numbers(&self, f: &dyn Fn(f64) -> f64) -> Self {
        self.map(f)
    }
}

/// A property's value: a constant, or a function of the part's clock.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(untagged)]
#[non_exhaustive]
pub enum Expr<V> {
    /// A literal.
    Constant(V),
    /// `{ keys: [[time, value], …] }`.
    Keys(Keys<V>),
}

/// The `keys` operator: `[time, value]` pairs, times strictly increasing,
/// at least one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(feature = "types", derive(specta::Type))]
#[serde(deny_unknown_fields)]
pub struct Keys<V> {
    /// `[time, value]` pairs: seconds on the part's clock, then the value.
    #[schemars(length(min = 1))]
    keys: Vec<(f64, V)>,
}

impl<V: ExprValue> Keys<V> {
    /// Keys from `pairs`, refused when empty, when a time is not finite or
    /// when the times do not strictly increase.
    pub fn new(pairs: Vec<(f64, V)>) -> std::result::Result<Self, ErrorKind> {
        if pairs.is_empty() {
            return Err(ErrorKind::EmptyKeys);
        }
        if let Some((time, _)) = pairs.iter().find(|(time, _)| !time.is_finite()) {
            return Err(ErrorKind::NotFinite {
                text: time.to_string(),
            });
        }
        for pair in pairs.windows(2) {
            if let [(previous, _), (time, _)] = pair {
                if time <= previous {
                    return Err(ErrorKind::KeysOutOfOrder {
                        previous: *previous,
                        time: *time,
                    });
                }
            }
        }
        Ok(Self { keys: pairs })
    }

    /// The pairs, in order of time.
    pub fn pairs(&self) -> &[(f64, V)] {
        &self.keys
    }

    fn at(&self, t: f64) -> V {
        let Some(((first_t, first), rest)) = self.keys.split_first() else {
            unreachable!("Keys::new refuses an empty list")
        };
        if t <= *first_t || rest.is_empty() {
            return first.clone();
        }
        let mut previous = (*first_t, first);
        for (time, value) in rest {
            if t < *time {
                let s = (t - previous.0) / (time - previous.0);
                return V::lerp(previous.1, value, s);
            }
            previous = (*time, value);
        }
        previous.1.clone()
    }
}

impl<V: ExprValue> Expr<V> {
    /// A constant.
    pub fn constant(value: V) -> Self {
        Expr::Constant(value)
    }

    /// Keys over the part's clock; refused as [`Keys::new`] refuses.
    pub fn keys(pairs: Vec<(f64, V)>) -> std::result::Result<Self, ErrorKind> {
        Keys::new(pairs).map(Expr::Keys)
    }

    /// The value at `t` seconds on the part's clock.
    pub fn at(&self, t: f64) -> V {
        match self {
            Expr::Constant(value) => value.clone(),
            Expr::Keys(keys) => keys.at(t),
        }
    }

    /// Whether the value moves with the clock: the expression's domain is
    /// the part's time rather than a constant (section 4).
    pub fn depends_on_time(&self) -> bool {
        matches!(self, Expr::Keys(_))
    }

    /// The times of its keys; none for a constant.
    pub fn times(&self) -> Vec<f64> {
        match self {
            Expr::Constant(_) => Vec::new(),
            Expr::Keys(keys) => keys.keys.iter().map(|(t, _)| *t).collect(),
        }
    }

    /// The same expression, each value's numbers passed through `f`. Exact
    /// for an affine `f`: the keys move linearly, so does their image.
    pub(crate) fn map_numbers(&self, f: &dyn Fn(f64) -> f64) -> Self {
        match self {
            Expr::Constant(value) => Expr::Constant(value.map_numbers(f)),
            Expr::Keys(keys) => Expr::Keys(Keys {
                keys: keys
                    .keys
                    .iter()
                    .map(|(t, v)| (*t, v.map_numbers(f)))
                    .collect(),
            }),
        }
    }

    /// Each number the expression can take — its constant, or the value of
    /// each key — within `[min, max]`, the refusal naming the number.
    pub(crate) fn within(
        &self,
        path: &Path,
        min: f64,
        max: f64,
        bound: &'static str,
    ) -> Result<()> {
        let each = |value: &V, at: &Path| -> Result<()> {
            for (index, x) in value.components() {
                let at = match index {
                    Some(i) => at.index(i),
                    None => at.clone(),
                };
                decode::within(x, &at, min, max, bound)?;
            }
            Ok(())
        };
        match self {
            Expr::Constant(value) => each(value, path),
            Expr::Keys(keys) => {
                let at = path.key("keys");
                for (i, (_, value)) in keys.keys.iter().enumerate() {
                    each(value, &at.index(i).index(1))?;
                }
                Ok(())
            }
        }
    }
}

impl<'de, V: ExprValue> Shaped<'de> for Expr<V> {
    const NAME: &'static str = "Expr";

    fn read<A: VariantAccess<'de>>(shape: Shape, node: A) -> std::result::Result<Self, A::Error> {
        match shape {
            Shape::Map | Shape::MapWithKey => node.newtype_variant().map(Expr::Keys),
            _ => node.newtype_variant().map(Expr::Constant),
        }
    }
}

impl<'de, V: ExprValue> Deserialize<'de> for Expr<V> {
    /// A literal is read as the value; an object is an operator, which
    /// the reader has found, by its form check, to be `keys`, well formed.
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        decode::shaped(deserializer)
    }
}

/// An expression's form, before its values are read: a literal, or an
/// object with exactly one key, its operator, which is `keys` — a list of
/// `[time, value]` pairs whose times are numbers that strictly increase.
pub(crate) fn check_form(value: &Value, path: &Path) -> Result<()> {
    let Value::Object(entries) = value else {
        return Ok(());
    };
    let mut only = entries.iter();
    let (Some((operator, arguments)), None) = (only.next(), only.next()) else {
        return refuse(
            path,
            ErrorKind::NotAnExpression {
                count: entries.len(),
            },
        );
    };
    let at = path.key(operator);
    match operator.as_str() {
        "keys" => check_keys(arguments, &at),
        name if LATER_OPERATORS.contains(&name) => refuse(
            &at,
            ErrorKind::OperatorNotInThisVersion {
                name: name.to_owned(),
            },
        ),
        name => refuse(
            &at,
            ErrorKind::UnknownOperator {
                name: name.to_owned(),
            },
        ),
    }
}

fn check_keys(value: &Value, path: &Path) -> Result<()> {
    let Value::Array(items) = value else {
        return decode::wrong(path, "a list of [time, value] pairs", value);
    };
    if items.is_empty() {
        return refuse(path, ErrorKind::EmptyKeys);
    }
    let mut previous: Option<f64> = None;
    for (i, item) in items.iter().enumerate() {
        let at = path.index(i);
        let Some([time, _]) = item.as_array().map(Vec::as_slice) else {
            return refuse(&at, ErrorKind::NotAPair);
        };
        let time = decode::number(time, &at.index(0))?;
        if let Some(previous) = previous.filter(|previous| time <= *previous) {
            return refuse(&at.index(0), ErrorKind::KeysOutOfOrder { previous, time });
        }
        previous = Some(time);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_hold_before_and_after_and_move_linearly_between() {
        let e = Expr::keys(vec![(10.0, 0.0), (20.0, 1.0), (40.0, 0.0)]).unwrap();
        assert_eq!(e.at(-5.0), 0.0);
        assert_eq!(e.at(10.0), 0.0);
        assert_eq!(e.at(15.0), 0.5);
        assert_eq!(e.at(20.0), 1.0);
        assert_eq!(e.at(30.0), 0.5);
        assert_eq!(e.at(40.0), 0.0);
        assert_eq!(e.at(1e9), 0.0);
    }

    #[test]
    fn an_angle_turns_the_short_way() {
        let e = Expr::keys(vec![(0.0, Degrees(350.0)), (10.0, Degrees(10.0))]).unwrap();
        assert!((e.at(5.0).0 - 360.0).abs() < 1e-12, "{:?}", e.at(5.0));
        let e = Expr::keys(vec![(0.0, Degrees(10.0)), (10.0, Degrees(350.0))]).unwrap();
        assert!((e.at(5.0).0 - 0.0).abs() < 1e-12, "{:?}", e.at(5.0));
    }

    #[test]
    fn keys_are_refused_empty_or_out_of_order() {
        assert_eq!(Expr::<f64>::keys(vec![]), Err(ErrorKind::EmptyKeys));
        assert_eq!(
            Expr::keys(vec![(1.0, 0.0), (1.0, 2.0)]),
            Err(ErrorKind::KeysOutOfOrder {
                previous: 1.0,
                time: 1.0
            })
        );
    }
}
