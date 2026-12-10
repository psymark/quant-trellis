//! Read JSON primitives without silently losing precision.

use jiff::Timestamp;
use rust_decimal::Decimal;

use crate::arithmetic::POSTING_PLACES;

/// The most digits a `Decimal` coefficient can have.
const MAX_DIGITS: usize = 29;

/// Read `-?[0-9]+(\.[0-9]+)?`. Keep the written scale when it fits a
/// `Decimal`, otherwise drop trailing fractional zeros. Reject nonzero digits
/// beyond the eighth decimal place.
pub(crate) fn read_decimal(value: &str, subject: &str, field: &str) -> Result<Decimal, String> {
    let invalid = || format!("{subject}: {field} cannot be read as an exact decimal");
    let (negative, digits) = match value.strip_prefix('-') {
        Some(digits) => (true, digits),
        None => (false, value),
    };
    let is_digits = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    let (whole, fraction) = match digits.split_once('.') {
        Some((whole, fraction)) if is_digits(fraction) => (whole, fraction),
        Some(_) => return Err(invalid()),
        None => (digits, ""),
    };
    if !is_digits(whole) {
        return Err(invalid());
    }
    let significant = fraction.trim_end_matches('0');
    if significant.len() > POSTING_PLACES as usize {
        return Err(format!(
            "{subject}: {field} must have at most {POSTING_PLACES} decimal places"
        ));
    }
    // Bounding the digits also bounds the work on long zero padding.
    let whole = whole.trim_start_matches('0');
    [fraction, significant]
        .into_iter()
        .filter(|places| whole.len().saturating_add(places.len()) <= MAX_DIGITS)
        .find_map(|places| {
            // At most 29 ASCII digits always fit an i128. Only "" fails: zero.
            let coefficient = format!("{whole}{places}").parse::<i128>().unwrap_or(0);
            let signed = if negative {
                coefficient.checked_neg()?
            } else {
                coefficient
            };
            Decimal::try_from_i128_with_scale(signed, u32::try_from(places.len()).ok()?).ok()
        })
        .ok_or_else(invalid)
}

/// Read an RFC 3339 timestamp, such as `2026-01-01T02:00:00+02:00`.
pub(crate) fn read_timestamp(value: &str, subject: &str, field: &str) -> Result<Timestamp, String> {
    let not_rfc3339 = || format!("{subject}: {field} is not an RFC 3339 timestamp");
    // The timestamp parser also accepts other ISO 8601 forms and offsets up
    // to 25:59, so check the RFC 3339 shape first.
    let (head, rest) = value.split_at_checked(19).ok_or_else(not_rfc3339)?;
    let (fraction, offset) = match rest.strip_prefix('.') {
        Some(tail) => tail.split_at(tail.bytes().take_while(u8::is_ascii_digit).count()),
        None => ("", rest),
    };
    let valid_fraction = !fraction.is_empty() || !rest.starts_with('.');
    if !(has_date_time_shape(head) && valid_fraction && is_offset(offset)) {
        return Err(not_rfc3339());
    }
    let (nanos, beyond) = fraction.split_at(fraction.len().min(9));
    if beyond.bytes().any(|digit| digit != b'0') {
        return Err(format!(
            "{subject}: {field} has a nonzero fractional-second digit beyond the ninth place"
        ));
    }
    // The parser would move a leap second to :59, changing the instant.
    if head.ends_with("60") {
        return Err(format!(
            "{subject}: {field} is a leap second, which the replay does not support"
        ));
    }
    let dot = if nanos.is_empty() { "" } else { "." };
    format!("{head}{dot}{nanos}{offset}")
        .parse()
        .map_err(|_| not_rfc3339())
}

fn has_date_time_shape(head: &str) -> bool {
    head.bytes()
        .zip(b"0000-00-00T00:00:00")
        .all(|(byte, shape)| match shape {
            b'0' => byte.is_ascii_digit(),
            b'T' => matches!(byte, b'T' | b't' | b' '),
            _ => byte == *shape,
        })
}

fn is_offset(offset: &str) -> bool {
    let at_most =
        |digits: [u8; 2], max: &[u8; 2]| digits.iter().all(u8::is_ascii_digit) && digits <= *max;
    match *offset.as_bytes() {
        [b'Z' | b'z'] => true,
        [b'+' | b'-', h0, h1, b':', m0, m1] => at_most([h0, h1], b"23") && at_most([m0, m1], b"59"),
        _ => false,
    }
}
