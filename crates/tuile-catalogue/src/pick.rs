// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Which of a source's acquisitions answers a date: the rule, as data.
//!
//! A dated source has acquisitions, each a [`Period`] — the year of a
//! vintage, the day of a scene, the instant of a capture. Given the scene's
//! date, a [`PickRule`] chooses one of them, or none:
//!
//! - [`Pick::Nearest`]: the acquisition nearest the date, one containing it
//!   being at nought;
//! - [`Pick::LatestBefore`]: the latest one begun by the date;
//! - [`Pick::FirstAfter`]: the first one not over by the date;
//!
//! and with a tolerance (`within`), none at all if the one chosen is further
//! from the date than that: a source past its tolerance is absent — what is
//! drawn instead is the next source's business — never wrong.
//!
//! The rule is a public, serialisable type: a client states it in its
//! catalogue, and a server takes it as a request parameter in the same
//! words (`nearest`, `latest-before`, `first-after`).

use serde::{Deserialize, Serialize};

use crate::time::Period;

/// How an acquisition is chosen for a date: see the module.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Pick {
    #[default]
    Nearest,
    LatestBefore,
    FirstAfter,
}

impl Pick {
    /// The word the rule is written with.
    pub fn name(self) -> &'static str {
        match self {
            Self::Nearest => "nearest",
            Self::LatestBefore => "latest-before",
            Self::FirstAfter => "first-after",
        }
    }
}

/// A [`Pick`] and its tolerance, seconds: see the module.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct PickRule {
    pub pick: Pick,
    /// The furthest an acquisition may be from the date and still be
    /// chosen, seconds; `None` for no limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub within: Option<f64>,
}

impl PickRule {
    /// The index, in `periods`, of the acquisition the rule chooses for
    /// `at`, or `None`.
    ///
    /// Ties go to the acquisition that begins later — the more recent of two
    /// equally near pictures — and then to the first in the list.
    pub fn choose(&self, at: f64, periods: &[Period]) -> Option<usize> {
        let mut best: Option<(usize, f64)> = None;
        for (index, period) in periods.iter().enumerate() {
            if !self.admits(period, at) {
                continue;
            }
            let distance = period.distance(at);
            let better = match best {
                None => true,
                Some((b, d)) => self.prefers(period, distance, &periods[b], d),
            };
            if better {
                best = Some((index, distance));
            }
        }
        let (index, distance) = best?;
        match self.within {
            Some(within) if distance > within => None,
            _ => Some(index),
        }
    }

    /// Whether `period` may answer `at` at all, by the rule's direction.
    fn admits(&self, period: &Period, at: f64) -> bool {
        match self.pick {
            Pick::Nearest => true,
            Pick::LatestBefore => period.start <= at,
            Pick::FirstAfter => period.end >= at,
        }
    }

    /// Whether `a`, at `da` from the date, is a better answer than `b`, at
    /// `db`.
    fn prefers(&self, a: &Period, da: f64, b: &Period, db: f64) -> bool {
        match self.pick {
            Pick::Nearest => da < db || (da == db && a.start > b.start),
            Pick::LatestBefore => a.start > b.start,
            Pick::FirstAfter => a.start < b.start,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::parse_period;

    fn vintages() -> Vec<Period> {
        ["2014", "2017", "2020", "2023"]
            .iter()
            .map(|y| parse_period(y).unwrap())
            .collect()
    }

    fn at(text: &str) -> f64 {
        parse_period(text).unwrap().start
    }

    fn rule(pick: Pick) -> PickRule {
        PickRule { pick, within: None }
    }

    /// Each rule on vintages: inside one, between two, before and after
    /// them all.
    #[test]
    fn each_rule_chooses_its_acquisition() {
        let v = vintages();
        // Inside 2020: every rule answers 2020.
        for pick in [Pick::Nearest, Pick::LatestBefore, Pick::FirstAfter] {
            assert_eq!(rule(pick).choose(at("2020-06-14"), &v), Some(2), "{pick:?}");
        }
        // Mid-2016: 2017 is nearer than 2014's end, 2014 is before, 2017 after.
        assert_eq!(rule(Pick::Nearest).choose(at("2016-09-01"), &v), Some(1));
        assert_eq!(
            rule(Pick::LatestBefore).choose(at("2016-09-01"), &v),
            Some(0)
        );
        assert_eq!(rule(Pick::FirstAfter).choose(at("2016-09-01"), &v), Some(1));
        // Before them all, after them all.
        assert_eq!(rule(Pick::LatestBefore).choose(at("2010"), &v), None);
        assert_eq!(rule(Pick::Nearest).choose(at("2010"), &v), Some(0));
        assert_eq!(rule(Pick::FirstAfter).choose(at("2030"), &v), None);
        assert_eq!(rule(Pick::LatestBefore).choose(at("2030"), &v), Some(3));
        assert_eq!(rule(Pick::Nearest).choose(at("2030"), &[]), None);
    }

    /// Past its tolerance an acquisition is not chosen: absent, not wrong.
    #[test]
    fn past_the_tolerance_nothing_is_chosen() {
        let v = vintages();
        let day = 86_400.0;
        let tight = PickRule {
            pick: Pick::Nearest,
            within: Some(30.0 * day),
        };
        assert_eq!(
            tight.choose(at("2024-01-20"), &v),
            Some(3),
            "19 days after 2023"
        );
        assert_eq!(tight.choose(at("2024-03-01"), &v), None, "two months after");
    }

    /// Two acquisitions equally near: the later one.
    #[test]
    fn a_tie_goes_to_the_later_acquisition() {
        let scenes = [Period::instant(100.0), Period::instant(300.0)];
        assert_eq!(rule(Pick::Nearest).choose(200.0, &scenes), Some(1));
    }

    /// The rule is written as a server reads it in a request.
    #[test]
    fn the_rule_is_written_in_its_words() {
        let r = PickRule {
            pick: Pick::LatestBefore,
            within: Some(60.0),
        };
        let json = serde_json::to_string(&r).unwrap();
        assert_eq!(json, r#"{"pick":"latest-before","within":60.0}"#);
        assert_eq!(serde_json::from_str::<PickRule>(&json).unwrap(), r);
        assert_eq!(Pick::FirstAfter.name(), "first-after");
    }
}
