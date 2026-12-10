//! Read JSON primitives without silently losing precision.

use std::borrow::Cow;

use jiff::Timestamp;
use rust_decimal::Decimal;

use crate::arithmetic::POSTING_PLACES;

const MAX_DIGITS: usize = Decimal::MAX_SCALE as usize + 1;

pub(crate) fn read_decimal(value: &str, subject: &str, field: &str) -> Result<Decimal, String> {
    // Keep the original scale for ordinary literals.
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
    let normalized = normalize_decimal_padding(sign, whole, fraction).ok_or_else(invalid)?;
    Decimal::from_str_exact(&normalized).map_err(|_| invalid())
}

// Bound rust_decimal's parser on heavily padded strings.
fn normalize_decimal_padding(sign: &str, whole: &str, fraction: &str) -> Option<String> {
    let whole = whole.trim_start_matches('0');
    let fraction = fraction.trim_end_matches('0');
    if whole.len().saturating_add(fraction.len()) > MAX_DIGITS {
        return None;
    }
    let whole = if whole.is_empty() { "0" } else { whole };
    Some(format!("{sign}{whole}.{fraction}"))
}

pub(crate) fn read_timestamp(value: &str, subject: &str, field: &str) -> Result<Timestamp, String> {
    if value.split_once('.').is_some_and(|(_, fraction)| {
        fraction
            .bytes()
            .take_while(u8::is_ascii_digit)
            .skip(9)
            .any(|digit| digit != b'0')
    }) {
        return Err(format!(
            "{subject}: {field} has a nonzero fractional-second digit beyond the ninth place"
        ));
    }
    let not_rfc3339 = || format!("{subject}: {field} is not an RFC 3339 timestamp");
    let Some(second) = rfc3339_second(value) else {
        return Err(not_rfc3339());
    };
    // The parser would move a leap second to :59, changing the instant.
    if second == *b"60" {
        return Err(format!(
            "{subject}: {field} is a leap second, which the replay does not support"
        ));
    }
    trim_fraction_to_nanoseconds(value)
        .parse::<Timestamp>()
        .map_err(|_| not_rfc3339())
}

// The timestamp parser also accepts other ISO 8601 forms. Check the RFC 3339
// shape first and return the seconds digits; the parser checks the ranges.
fn rfc3339_second(value: &str) -> Option<[u8; 2]> {
    let [
        y0,
        y1,
        y2,
        y3,
        b'-',
        mo0,
        mo1,
        b'-',
        d0,
        d1,
        b'T' | b't' | b' ',
        h0,
        h1,
        b':',
        mi0,
        mi1,
        b':',
        s0,
        s1,
        rest @ ..,
    ] = value.as_bytes()
    else {
        return None;
    };
    let digits = [y0, y1, y2, y3, mo0, mo1, d0, d1, h0, h1, mi0, mi1, s0, s1];
    if !digits.iter().all(|digit| digit.is_ascii_digit()) {
        return None;
    }
    let offset = match rest {
        [b'.', fraction @ ..] => {
            let count = fraction
                .iter()
                .take_while(|byte| byte.is_ascii_digit())
                .count();
            if count == 0 {
                return None;
            }
            fraction.get(count..)?
        }
        _ => rest,
    };
    let valid_offset = match offset {
        [b'Z' | b'z'] => true,
        [b'+' | b'-', h0, h1, b':', m0, m1] => {
            [h0, h1, m0, m1].iter().all(|digit| digit.is_ascii_digit())
        }
        _ => false,
    };
    valid_offset.then_some([*s0, *s1])
}

// The caller has checked that any digits beyond the ninth are zeros. Drop
// them, because the timestamp parser accepts at most nine.
fn trim_fraction_to_nanoseconds(value: &str) -> Cow<'_, str> {
    let Some((head, tail)) = value.split_once('.') else {
        return Cow::Borrowed(value);
    };
    let digits = tail.bytes().take_while(u8::is_ascii_digit).count();
    if digits <= 9 {
        return Cow::Borrowed(value);
    }
    Cow::Owned(format!("{head}.{}{}", &tail[..9], &tail[digits..]))
}
