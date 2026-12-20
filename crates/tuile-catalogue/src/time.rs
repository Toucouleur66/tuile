// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Instants, periods and durations as a catalogue writes them.
//!
//! An instant is Unix seconds, UTC, as an `f64` — the unit the scene's clock
//! counts in. A catalogue writes them as the standards it follows do:
//!
//! - an instant as RFC 3339 (`2026-06-14T10:38:23Z`, an offset allowed);
//! - a period as a calendar date at the grain it is known to — a year
//!   (`2023`), a month (`2023-06`), a day (`2023-06-14`) — or an instant;
//! - a duration as ISO 8601, in weeks, days, hours, minutes and seconds
//!   (`P30D`, `PT12H`, `P1DT6H`). Years and months are refused: their length
//!   depends on where they fall, and a tolerance has to mean one length.

/// Seconds in a day.
const DAY: f64 = 86_400.0;

/// A stretch of time, `start` included and `end` excluded, Unix seconds. An
/// instant is a period whose two ends are equal.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Period {
    pub start: f64,
    pub end: f64,
}

impl Period {
    /// The instant `at`, as a period.
    pub fn instant(at: f64) -> Self {
        Self { start: at, end: at }
    }

    /// How far `at` is from the period: nought inside it.
    pub fn distance(&self, at: f64) -> f64 {
        if at < self.start {
            self.start - at
        } else if at > self.end {
            at - self.end
        } else {
            0.0
        }
    }
}

/// `text` as a period: a year, a month, a day or an RFC 3339 instant.
pub fn parse_period(text: &str) -> Result<Period, String> {
    let t = text.trim();
    if t.contains(['T', 't']) {
        return parse_instant(t).map(Period::instant);
    }
    let bad = || format!("not a date (2023, 2023-06, 2023-06-14 or an RFC 3339 instant): {text:?}");
    let parts: Vec<&str> = t.split('-').collect();
    let number = |s: &str| s.parse::<i64>().map_err(|_| bad());
    match parts.as_slice() {
        [y] if y.len() == 4 => {
            let y = number(y)?;
            Ok(span(days_from_civil(y, 1, 1), days_from_civil(y + 1, 1, 1)))
        }
        [y, m] if y.len() == 4 => {
            let (y, m) = (number(y)?, number(m)?);
            if !(1..=12).contains(&m) {
                return Err(bad());
            }
            let (ny, nm) = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
            Ok(span(days_from_civil(y, m, 1), days_from_civil(ny, nm, 1)))
        }
        [y, m, d] if y.len() == 4 => {
            let (y, m, d) = (number(y)?, number(m)?, number(d)?);
            if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
                return Err(bad());
            }
            let day = days_from_civil(y, m, d);
            Ok(span(day, day + 1))
        }
        _ => Err(bad()),
    }
}

fn span(first_day: i64, end_day: i64) -> Period {
    Period {
        start: first_day as f64 * DAY,
        end: end_day as f64 * DAY,
    }
}

/// An RFC 3339 instant — `2026-06-14T10:38:23Z`, `2026-06-14T12:38+02:00`,
/// seconds optional, a fraction allowed — as Unix seconds.
pub fn parse_instant(text: &str) -> Result<f64, String> {
    let bad = || format!("not an RFC 3339 instant (2026-06-14T10:38:23Z): {text:?}");
    let t = text.trim();
    let (date, rest) = t.split_once(['T', 't']).ok_or_else(bad)?;
    let day = match parse_period(date) {
        Ok(p) if p.end - p.start == DAY => p.start,
        _ => return Err(bad()),
    };
    let (clock, zone) = match rest.strip_suffix(['Z', 'z']) {
        Some(clock) => (clock, 0.0),
        None => {
            let at = rest.rfind(['+', '-']).ok_or_else(bad)?;
            let (clock, zone) = rest.split_at(at);
            let sign = if zone.starts_with('-') { -1.0 } else { 1.0 };
            let (h, m) = zone[1..].split_once(':').ok_or_else(bad)?;
            let h: f64 = h.parse().map_err(|_| bad())?;
            let m: f64 = m.parse().map_err(|_| bad())?;
            (clock, sign * (h * 3600.0 + m * 60.0))
        }
    };
    let fields: Vec<&str> = clock.split(':').collect();
    let value = |s: &str| s.parse::<f64>().map_err(|_| bad());
    let (h, m, s) = match fields.as_slice() {
        [h, m] => (value(h)?, value(m)?, 0.0),
        [h, m, s] => (value(h)?, value(m)?, value(s)?),
        _ => return Err(bad()),
    };
    if !(0.0..24.0).contains(&h) || !(0.0..60.0).contains(&m) || !(0.0..61.0).contains(&s) {
        return Err(bad());
    }
    Ok(day + h * 3600.0 + m * 60.0 + s - zone)
}

/// An ISO 8601 duration in weeks, days, hours, minutes and seconds, as
/// seconds: `P30D`, `PT12H`, `P2W`, `P1DT6H30M`.
pub fn parse_duration(text: &str) -> Result<f64, String> {
    let bad =
        || format!("not an ISO 8601 duration in weeks, days and time (P30D, PT12H): {text:?}");
    let body = text.trim().strip_prefix('P').ok_or_else(bad)?;
    let (days, time) = match body.split_once('T') {
        Some((d, t)) if !t.is_empty() => (d, Some(t)),
        Some(_) => return Err(bad()),
        None => (body, None),
    };
    let date_units: &[(char, f64)] = &[('W', 7.0 * DAY), ('D', DAY)];
    let time_units: &[(char, f64)] = &[('H', 3600.0), ('M', 60.0), ('S', 1.0)];
    let total = sum_units(days, date_units).ok_or_else(bad)?
        + time
            .map_or(Some(0.0), |t| sum_units(t, time_units))
            .ok_or_else(bad)?;
    if body.is_empty() || !total.is_finite() {
        return Err(bad());
    }
    Ok(total)
}

/// `12D`, `1W3D`: numbers each followed by one of `units`, in the units'
/// order, each at most once.
fn sum_units(text: &str, units: &[(char, f64)]) -> Option<f64> {
    let mut total = 0.0;
    let mut number = String::new();
    let mut next_unit = 0;
    for ch in text.chars() {
        if ch.is_ascii_digit() || ch == '.' {
            number.push(ch);
            continue;
        }
        let offset = units[next_unit..].iter().position(|(u, _)| *u == ch)?;
        let n: f64 = number.parse().ok()?;
        total += n * units[next_unit + offset].1;
        next_unit += offset + 1;
        number.clear();
    }
    number.is_empty().then_some(total)
}

/// An instant as RFC 3339, to the second, UTC.
pub fn format_instant(instant: f64) -> String {
    let seconds = instant.floor() as i64;
    let (y, m, d) = civil_from_days(seconds.div_euclid(86_400));
    let of_day = seconds.rem_euclid(86_400);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        of_day / 3600,
        of_day / 60 % 60,
        of_day % 60
    )
}

/// Days since 1970-01-01 of a proleptic Gregorian date (H. Hinnant's
/// published algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The date of a day since 1970-01-01, the inverse of [`days_from_civil`].
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A year, a month and a day are the stretch of time they name.
    #[test]
    fn a_date_is_the_period_it_names() {
        let year = parse_period("2023").unwrap();
        assert_eq!(format_instant(year.start), "2023-01-01T00:00:00Z");
        assert_eq!(format_instant(year.end), "2024-01-01T00:00:00Z");
        let december = parse_period("2023-12").unwrap();
        assert_eq!(format_instant(december.end), "2024-01-01T00:00:00Z");
        let day = parse_period("2024-02-29").unwrap();
        assert_eq!(day.end - day.start, DAY);
        assert_eq!(format_instant(day.start), "2024-02-29T00:00:00Z");
        let at = parse_period("2026-12-14T10:38:23Z").unwrap();
        assert_eq!(at.start, at.end);
        for bad in ["23", "2023-13", "2023-01-32", "June 2023", ""] {
            assert!(parse_period(bad).is_err(), "{bad}");
        }
    }

    /// An instant with an offset is the same instant in UTC.
    #[test]
    fn an_instant_reads_with_its_offset() {
        let utc = parse_instant("2026-06-21T19:42:00Z").unwrap();
        assert_eq!(utc, 1_782_070_920.0);
        assert_eq!(parse_instant("2026-06-21T21:42+02:00").unwrap(), utc);
        assert_eq!(format_instant(utc), "2026-06-21T19:42:00Z");
        assert!(parse_instant("2026-06-21").is_err());
        assert!(parse_instant("2026-06-21T25:00Z").is_err());
    }

    /// Durations in weeks, days and time; years and months refused.
    #[test]
    fn a_duration_is_weeks_days_and_time() {
        assert_eq!(parse_duration("P30D").unwrap(), 30.0 * DAY);
        assert_eq!(parse_duration("PT12H").unwrap(), 12.0 * 3600.0);
        assert_eq!(parse_duration("P2W").unwrap(), 14.0 * DAY);
        assert_eq!(parse_duration("P1DT6H30M").unwrap(), DAY + 6.5 * 3600.0);
        for bad in ["P1Y", "P1M", "30D", "P", "PT", "P1D1W", "P1DT"] {
            assert!(parse_duration(bad).is_err(), "{bad}");
        }
    }
}
