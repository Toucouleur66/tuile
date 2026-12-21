// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A source's date dimension: the vintages it serves, how one is asked
//! for, and which one a scene's date draws.
//!
//! ```toml
//! [source.date]
//! asked_by = "param"        # "param", "layers" or "time"
//! param = "Layer"           # asked_by = "param": the template's word
//! pick = "latest-before"    # nearest (default), latest-before, first-after
//! within = "P5Y"            # optional tolerance, an ISO 8601 duration
//!
//! [[source.date.vintage]]
//! value = "ORTHO.2021"      # what the request carries
//! label = "2021"            # what the layer is called
//! published = "2021"        # when the vintage was published
//! captured = "2019/2021"    # when its pixels were captured, if documented
//! metadata = "https://…"    # its own metadata document, if it has one
//! ```
//!
//! A date is asked for one of three ways ([`Asked`]): a template word filled
//! with the vintage's value (a layer per vintage in a tile service's path or
//! query, a release of an archive), the layer names of a map service, or a
//! map service's `TIME`.
//!
//! **What a vintage is labelled is not when its pixels were captured.** A
//! national mosaic published at the end of a year holds flights of the
//! three years before it; a release of an archive is dated by its release.
//! So a vintage carries its `published` period and, apart from it, its
//! `captured` period when its documentation states one. A scene's date is
//! matched to the capture where it is known — what the ground looked like —
//! and to the publication otherwise, and the [`Choice`] says which it was
//! matched to ([`Basis`]), so a credit never presents a publication year as
//! a day of flight. When each pixel was captured is a footprints source's to
//! answer, at a point, not a vintage's.
//!
//! Periods are written as a year, a month, a day, an RFC 3339 instant, or
//! two of those as an ISO 8601 interval `start/end`.

use url::Url;

use crate::entry::Fault;
use crate::pick::{Pick, PickRule};
use crate::raw::{RawDate, RawVintage};
use crate::time::{parse_duration, parse_period, Period};

/// How a vintage is asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Asked {
    /// The tile template's word `{name}`, filled with the vintage's value.
    Param(String),
    /// A map service's layer names: the vintage's value.
    Layers,
    /// A map service's `TIME`: the vintage's value.
    Time,
}

/// One vintage a source serves.
#[derive(Debug, Clone, PartialEq)]
pub struct Vintage {
    /// What the request carries.
    pub value: String,
    /// What it is called: its label, else its value.
    pub label: String,
    /// When it was published.
    pub published: Option<Period>,
    /// When its pixels were captured, as documented.
    pub captured: Option<Period>,
    /// Its own metadata document.
    pub metadata: Option<Url>,
}

impl Vintage {
    /// The period a scene's date is matched to, and which one it is.
    pub fn matched(&self) -> Option<(Period, Basis)> {
        match (self.captured, self.published) {
            (Some(captured), _) => Some((captured, Basis::Captured)),
            (None, Some(published)) => Some((published, Basis::Published)),
            (None, None) => None,
        }
    }
}

/// What a vintage's period, matched to a date, is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Basis {
    /// When its pixels were captured.
    Captured,
    /// When it was published: its pixels are older.
    Published,
}

/// The vintage a date draws.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Choice {
    /// Its index among the source's vintages.
    pub index: usize,
    pub period: Period,
    pub basis: Basis,
}

/// A source's date dimension: see the module.
#[derive(Debug, Clone, PartialEq)]
pub struct DateDimension {
    pub asked: Asked,
    pub vintages: Vec<Vintage>,
    pub rule: PickRule,
}

impl DateDimension {
    /// The vintage the rule draws for `at` (Unix seconds), or `None`: no
    /// vintage within the rule's reach.
    pub fn choose(&self, at: f64) -> Option<Choice> {
        let matched: Vec<(Period, Basis)> =
            self.vintages.iter().filter_map(Vintage::matched).collect();
        let periods: Vec<Period> = matched.iter().map(|m| m.0).collect();
        let index = self.rule.choose(at, &periods)?;
        let (period, basis) = matched[index];
        Some(Choice {
            index,
            period,
            basis,
        })
    }
}

/// `text` as a period, or two periods `start/end` as one.
pub fn parse_interval(text: &str) -> Result<Period, String> {
    match text.split_once('/') {
        Some((start, end)) => {
            let (start, end) = (parse_period(start)?, parse_period(end)?);
            if end.end < start.start {
                return Err(format!("{text:?} ends before it starts"));
            }
            Ok(Period {
                start: start.start,
                end: end.end,
            })
        }
        None => parse_period(text),
    }
}

/// The date table, checked. `param_named` says whether the template has a
/// word of a name; `wms` whether the reader is a map service's.
pub(crate) fn read_date(
    raw: &RawDate,
    param_named: impl Fn(&str) -> bool,
    wms: bool,
) -> Result<DateDimension, Fault> {
    let asked = match (raw.asked_by.as_str(), &raw.param) {
        ("param", Some(name)) if param_named(name) => Asked::Param(name.clone()),
        ("param", Some(name)) => {
            return Err(Fault::at(
                "date.param",
                format!("the template has no word {{{name}}} for the vintage's value"),
            ))
        }
        ("param", None) => {
            return Err(Fault::at(
                "date.param",
                "the template word the value fills is named",
            ))
        }
        ("layers" | "time", Some(_)) => {
            return Err(Fault::at(
                "date.param",
                "only asked_by = \"param\" names a word",
            ))
        }
        ("layers", None) if wms => Asked::Layers,
        ("time", None) if wms => Asked::Time,
        ("layers" | "time", None) => {
            return Err(Fault::at(
                "date.asked_by",
                "layers and time are a map service's",
            ))
        }
        (other, _) => {
            return Err(Fault::at(
                "date.asked_by",
                format!("{other:?} is not param, layers or time"),
            ))
        }
    };
    let pick = match raw.pick.as_deref() {
        None | Some("nearest") => Pick::Nearest,
        Some("latest-before") => Pick::LatestBefore,
        Some("first-after") => Pick::FirstAfter,
        Some(other) => {
            return Err(Fault::at(
                "date.pick",
                format!("{other:?} is not nearest, latest-before or first-after"),
            ))
        }
    };
    let within = raw
        .within
        .as_deref()
        .map(|w| parse_duration(w).map_err(|e| Fault::at("date.within", e)))
        .transpose()?;
    let vintages = raw
        .vintage
        .iter()
        .map(read_vintage)
        .collect::<Result<Vec<_>, _>>()?;
    if vintages.is_empty() {
        return Err(Fault::at(
            "date.vintage",
            "a date dimension serves at least one vintage",
        ));
    }
    for (i, v) in vintages.iter().enumerate() {
        if vintages[..i].iter().any(|w| w.value == v.value) {
            return Err(Fault::at(
                "date.vintage",
                format!("{:?} is given twice", v.value),
            ));
        }
    }
    Ok(DateDimension {
        asked,
        vintages,
        rule: PickRule { pick, within },
    })
}

fn read_vintage(raw: &RawVintage) -> Result<Vintage, Fault> {
    if raw.value.trim().is_empty() {
        return Err(Fault::at(
            "date.vintage.value",
            "a vintage is asked for by a value",
        ));
    }
    let period = |field: &str, text: &Option<String>| {
        text.as_deref()
            .map(|t| parse_interval(t).map_err(|e| Fault::at(field, e)))
            .transpose()
    };
    let published = period("date.vintage.published", &raw.published)?;
    let captured = period("date.vintage.captured", &raw.captured)?;
    if published.is_none() && captured.is_none() {
        return Err(Fault::at(
            "date.vintage",
            format!("{:?} gives no date: published, captured or both", raw.value),
        ));
    }
    let metadata = raw
        .metadata
        .as_deref()
        .map(|m| Url::parse(m).map_err(|e| Fault::at("date.vintage.metadata", e.to_string())))
        .transpose()?;
    Ok(Vintage {
        value: raw.value.clone(),
        label: raw.label.clone().unwrap_or_else(|| raw.value.clone()),
        published,
        captured,
        metadata,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(
        asked_by: &str,
        param: Option<&str>,
        vintages: &[(&str, Option<&str>, Option<&str>)],
    ) -> RawDate {
        RawDate {
            asked_by: asked_by.to_owned(),
            param: param.map(str::to_owned),
            pick: Some("latest-before".to_owned()),
            within: None,
            vintage: vintages
                .iter()
                .map(|(value, published, captured)| RawVintage {
                    value: (*value).to_owned(),
                    label: None,
                    published: published.map(str::to_owned),
                    captured: captured.map(str::to_owned),
                    metadata: None,
                })
                .collect(),
        }
    }

    fn year(y: &str) -> f64 {
        parse_period(y).unwrap().start
    }

    /// A vintage labelled by its publication year is matched by when its
    /// pixels were captured where that is known, and the choice says which.
    #[test]
    fn a_publication_year_is_not_a_capture_date() {
        let dates = read_date(
            &raw(
                "param",
                Some("Layer"),
                &[
                    ("ORTHO.2021", Some("2021"), Some("2018/2020")),
                    ("ORTHO.2024", Some("2024"), None),
                ],
            ),
            |w| w == "Layer",
            false,
        )
        .unwrap();
        assert_eq!(dates.asked, Asked::Param("Layer".to_owned()));
        // Mid-2021: the 2021 layer's pixels end in 2020; the 2024 layer is
        // published later. Latest before is the 2021 layer, by capture.
        let choice = dates.choose(year("2021-07")).unwrap();
        assert_eq!((choice.index, choice.basis), (0, Basis::Captured));
        let later = dates.choose(year("2025")).unwrap();
        assert_eq!((later.index, later.basis), (1, Basis::Published));
        assert_eq!(dates.choose(year("2010")), None);
    }

    /// A period is an interval of two dates, or one date's span.
    #[test]
    fn an_interval_runs_from_its_start_to_its_end() {
        let p = parse_interval("2000/2005").unwrap();
        assert_eq!(
            (p.start, p.end),
            (year("2000"), parse_period("2005").unwrap().end)
        );
        assert!(parse_interval("2005/2000").is_err());
    }

    /// How a date is asked is held to the reader.
    #[test]
    fn the_way_a_date_is_asked_fits_the_reader() {
        let one = [("A", Some("2020"), None)];
        let fault = |r: RawDate, wms| read_date(&r, |w| w == "Layer", wms).unwrap_err();
        assert_eq!(
            fault(raw("param", Some("Year"), &one), false)
                .field
                .as_deref(),
            Some("date.param")
        );
        assert_eq!(
            fault(raw("layers", None, &one), false).field.as_deref(),
            Some("date.asked_by")
        );
        assert_eq!(
            read_date(&raw("time", None, &one), |_| false, true)
                .unwrap()
                .asked,
            Asked::Time
        );
        assert_eq!(
            fault(raw("param", Some("Layer"), &[("A", None, None)]), false)
                .field
                .as_deref(),
            Some("date.vintage")
        );
        assert_eq!(
            fault(raw("param", Some("Layer"), &[]), false)
                .field
                .as_deref(),
            Some("date.vintage")
        );
        assert_eq!(
            fault(
                raw(
                    "param",
                    Some("Layer"),
                    &[("A", Some("2020"), None), ("A", Some("2021"), None)]
                ),
                false
            )
            .field
            .as_deref(),
            Some("date.vintage")
        );
    }
}
