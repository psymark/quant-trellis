//! Decimal input, output, and shared USDT rounding.

use std::cmp::Ordering;

use rust_decimal::{Decimal, RoundingStrategy};
use serde::{Deserialize, Deserializer, Serializer, de};

pub(crate) const POSTING_PLACES: u32 = 8;

// Decimal operations can round to fit their 96-bit mantissa. Work with the
// exact integer coefficients until applying the replay's rounding rule.
pub(crate) struct ScaledQuotient {
    pub units: i128,
    pub exact: bool,
    pub fraction_vs_half: Ordering,
}

pub(crate) fn scaled_quotient(
    numerator: Decimal,
    denominator: Decimal,
    places: u32,
) -> Option<ScaledQuotient> {
    let dividend = numerator.mantissa();
    let divisor = denominator.mantissa();
    let mut units = dividend / divisor;
    let mut remainder = dividend % divisor;
    let shift = (denominator.scale() + places) as i32 - numerator.scale() as i32;

    if shift < 0 {
        let factor = 10_i128.pow(shift.unsigned_abs());
        let discarded = units % factor;
        return Some(ScaledQuotient {
            units: units / factor,
            exact: discarded == 0 && remainder == 0,
            fraction_vs_half: discarded.cmp(&(factor / 2)).then(remainder.cmp(&0)),
        });
    }

    // Long division appends only the digits needed at the requested scale.
    for _ in 0..shift {
        remainder *= 10;
        units = units.checked_mul(10)?.checked_add(remainder / divisor)?;
        remainder %= divisor;
    }
    Some(ScaledQuotient {
        units,
        exact: remainder == 0,
        fraction_vs_half: (2 * remainder).cmp(&divisor),
    })
}

pub(crate) fn from_units(mut units: i128, mut places: u32) -> Option<Decimal> {
    while places > 0 && units % 10 == 0 {
        units /= 10;
        places -= 1;
    }
    Decimal::try_from_i128_with_scale(units, places).ok()
}

pub(crate) fn add_postings(left: Decimal, right: Decimal) -> Option<Decimal> {
    let units = |value: Decimal| value.mantissa() * 10_i128.pow(POSTING_PLACES - value.scale());
    from_units(units(left) + units(right), POSTING_PLACES)
}

/// Multiply two non-negative decimals and round the exact product half up.
pub(crate) fn round_usdt_product(left: Decimal, right: Decimal) -> Option<Decimal> {
    // Splitting each 96-bit coefficient into 14-digit parts keeps every
    // partial product within i128. The combined product has two 28-digit parts.
    const PART: i128 = 10_i128.pow(14);
    const BASE: i128 = PART * PART;
    let (left_high, left_low) = (left.mantissa() / PART, left.mantissa() % PART);
    let (right_high, right_low) = (right.mantissa() / PART, right.mantissa() % PART);
    let low_product = left_low * right_low;
    let middle = left_high * right_low + left_low * right_high + low_product / PART;
    let mut high = left_high * right_high + middle / PART;
    let mut low = (middle % PART) * PART + low_product % PART;

    let scale = left.scale() + right.scale();
    let mut first_discarded = 0;
    for _ in POSTING_PLACES..scale {
        first_discarded = low % 10;
        low = low / 10 + (high % 10) * (BASE / 10);
        high /= 10;
    }
    let units = high
        .checked_mul(BASE)?
        .checked_add(low + i128::from(first_discarded >= 5))?;
    from_units(units, scale.min(POSTING_PLACES))
}

pub(crate) fn round_usdt(value: Decimal) -> Decimal {
    value.round_dp_with_strategy(POSTING_PLACES, RoundingStrategy::MidpointAwayFromZero)
}

pub(crate) fn read_decimal<'de, D: Deserializer<'de>>(source: D) -> Result<Decimal, D::Error> {
    let value = String::deserialize(source)?;
    Decimal::from_str_exact(&value).map_err(de::Error::custom)
}

pub(crate) fn write_decimal<S: Serializer>(
    value: &Decimal,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.collect_str(value)
}

pub(crate) fn write_posting<S: Serializer>(
    value: &Decimal,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    let value = round_usdt(*value);
    let value = if value.is_zero() {
        Decimal::ZERO
    } else {
        value
    };
    serializer.collect_str(&format_args!("{value:.8}"))
}
