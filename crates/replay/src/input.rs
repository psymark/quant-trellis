//! Read JSON primitives without silently losing precision.

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Deserializer, de};

use crate::arithmetic::POSTING_PLACES;

pub(crate) fn read_decimal(value: &str, subject: &str, field: &str) -> Result<Decimal, String> {
    const MAX_DIGITS: usize = Decimal::MAX_SCALE as usize + 1;
    // Keep the original scale for ordinary literals. Bound the input to
    // Decimal's recursive parser even when the JSON contains extensive padding.
    if value.len() <= MAX_DIGITS + 2
        && let Ok(decimal) = Decimal::from_str_exact(value)
    {
        return Ok(decimal);
    }

    let invalid = || format!("{subject}: {field} cannot be read as an exact decimal");
    if value
        .split_once('_')
        .is_some_and(|(prefix, _)| !prefix.bytes().any(|byte| byte.is_ascii_digit()))
    {
        return Err(invalid());
    }
    let compact = value.replace('_', "");
    let (sign, digits) = if let Some(digits) = compact.strip_prefix('-') {
        ("-", digits)
    } else {
        ("", compact.strip_prefix('+').unwrap_or(&compact))
    };
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    if (whole.is_empty() && fraction.is_empty())
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|byte| byte.is_ascii_digit())
    {
        return Err(invalid());
    }
    if fraction
        .bytes()
        .skip(POSTING_PLACES as usize)
        .any(|digit| digit != b'0')
    {
        return Err(format!(
            "{subject}: {field} must have at most {POSTING_PLACES} decimal places"
        ));
    }
    let whole = whole.trim_start_matches('0');
    let fraction = fraction.trim_end_matches('0');
    if whole.len() + fraction.len() > MAX_DIGITS {
        return Err(invalid());
    }
    let whole = if whole.is_empty() { "0" } else { whole };
    Decimal::from_str_exact(&format!("{sign}{whole}.{fraction}")).map_err(|_| invalid())
}

pub(crate) fn read_timestamp<'de, D: Deserializer<'de>>(
    source: D,
) -> Result<DateTime<Utc>, D::Error> {
    let value = String::deserialize(source)?;
    if value.split_once('.').is_some_and(|(_, fraction)| {
        fraction
            .bytes()
            .take_while(u8::is_ascii_digit)
            .skip(9)
            .any(|digit| digit != b'0')
    }) {
        return Err(de::Error::custom(format_args!(
            "timestamp {value:?} has a nonzero fractional-second digit beyond the ninth place"
        )));
    }
    DateTime::parse_from_rfc3339(&value)
        .map(|time| time.to_utc())
        .map_err(de::Error::custom)
}
