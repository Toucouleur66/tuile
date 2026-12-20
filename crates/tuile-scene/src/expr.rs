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
use serde::Serialize;
use serde_json::Value;

use crate::decode::{self, refuse, Result};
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
pub trait ExprValue: Clone + fmt::Debug + PartialEq + Serialize + JsonSchema {
    /// Read a literal of this type.
    fn decode(value: &Value, path: &Path) -> Result<Self>;
    /// The value a share `s` (in `[0, 1)`) of the way from `a` to `b`.
    fn lerp(a: &Self, b: &Self, s: f64) -> Self;
    /// The numbers it holds, each with its index when it is a list.
    fn components(&self) -> Vec<(Option<usize>, f64)>;
    /// The same value, each number passed through `f`.
    fn map_numbers(&self, f: &dyn Fn(f64) -> f64) -> Self;
}

impl ExprValue for f64 {
    fn decode(value: &Value, path: &Path) -> Result<Self> {
        decode::number(value, path)
    }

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
#[derive(Debug, Clone, Copy, PartialEq, Serialize, JsonSchema)]
#[serde(transparent)]
pub struct Degrees(pub f64);

impl ExprValue for Degrees {
    fn decode(value: &Value, path: &Path) -> Result<Self> {
        decode::number(value, path).map(Degrees)
    }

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
    fn decode(value: &Value, path: &Path) -> Result<Self> {
        decode::numbers::<3>(value, path)
    }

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
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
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

    /// Read an expression: a literal, or an object with one key, `keys`.
    pub(crate) fn decode(value: &Value, path: &Path) -> Result<Self> {
        let Value::Object(entries) = value else {
            return V::decode(value, path).map(Expr::Constant);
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
            "keys" => decode_keys(arguments, &at).map(Expr::Keys),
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

fn decode_keys<V: ExprValue>(value: &Value, path: &Path) -> Result<Keys<V>> {
    let Value::Array(items) = value else {
        return decode::wrong(path, "a list of [time, value] pairs", value);
    };
    let mut pairs = Vec::with_capacity(items.len());
    for (i, item) in items.iter().enumerate() {
        let at = path.index(i);
        let Value::Array(pair) = item else {
            return refuse(&at, ErrorKind::NotAPair);
        };
        let [time, v] = pair.as_slice() else {
            return refuse(&at, ErrorKind::NotAPair);
        };
        let time = decode::number(time, &at.index(0))?;
        let v = V::decode(v, &at.index(1))?;
        if let Some((previous, _)) = pairs.last() {
            if time <= *previous {
                return refuse(
                    &at.index(0),
                    ErrorKind::KeysOutOfOrder {
                        previous: *previous,
                        time,
                    },
                );
            }
        }
        pairs.push((time, v));
    }
    Keys::new(pairs).map_err(|kind| crate::error::SceneError::new(path.clone(), kind))
}

/// Whether `low` stays strictly under `high` at every instant; the first
/// instant where it does not. Both move linearly between their keys, so
/// their difference does too, and checking at every key time of either (and
/// at one instant when both are constant) is exact.
pub(crate) fn first_not_below(low: &Expr<f64>, high: &Expr<f64>) -> Option<(f64, f64, f64)> {
    let mut times = low.times();
    times.extend(high.times());
    if times.is_empty() {
        times.push(0.0);
    }
    times.sort_by(f64::total_cmp);
    times
        .into_iter()
        .map(|t| (t, low.at(t), high.at(t)))
        .find(|(_, l, h)| l >= h)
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

    #[test]
    fn two_lines_are_compared_at_every_key_of_either() {
        let low = Expr::keys(vec![(0.0, 1.0), (10.0, 3.0)]).unwrap();
        let high = Expr::constant(2.5);
        assert_eq!(first_not_below(&low, &high), Some((10.0, 3.0, 2.5)));
        assert_eq!(first_not_below(&Expr::constant(1.0), &high), None);
    }
}
