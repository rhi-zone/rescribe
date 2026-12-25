//! `prop::DATE` and the texts it is read from.

use rescribe_core::PropValue;
use std::collections::HashMap;

/// The value of `prop::DATE`.
pub(super) type Date = HashMap<String, PropValue>;

/// The year, month and day of a `YYYY/MM/DD/other` date; `None` unless it
/// starts with a four-digit year.
pub(super) fn parse_date(text: &str) -> Option<Date> {
    let mut parts = text.trim().split('/');
    let year = parts
        .next()
        .filter(|y| y.len() == 4 && y.bytes().all(|b| b.is_ascii_digit()))?;
    let mut number = |range: std::ops::RangeInclusive<i64>| {
        let value = parts.next()?.parse().ok()?;
        range.contains(&value).then_some(value)
    };
    let month = number(1..=12);
    let day = month.and_then(|_| number(1..=31));
    let mut map = Date::from([("year".to_string(), PropValue::Int(year.parse().ok()?))]);
    for (key, value) in [("month", month), ("day", day)] {
        if let Some(value) = value {
            map.insert(key.to_string(), PropValue::Int(value));
        }
    }
    Some(map)
}

/// The date in `full` (a `DA` field) if it completes `date`, which has only a
/// year.
pub(super) fn completed_date(date: &Date, full: &str) -> Option<Date> {
    parse_date(full)
        .filter(|full| date.len() == 1 && full.len() > 1 && full.get("year") == date.get("year"))
}

/// `YYYY`, `YYYY-MM` or `YYYY-MM-DD` and nothing else.
#[cfg(feature = "writer-builder")]
pub(super) fn iso_date(text: &str) -> Option<Date> {
    let parts = text.trim().split('-').count();
    let date = parse_date(&text.trim().replace('-', "/"))?;
    (date.len() == parts && !text.contains('/')).then_some(date)
}
