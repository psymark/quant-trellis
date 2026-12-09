//! Exact decimal arithmetic and trace formatting.

use rust_decimal::Decimal;
use serde::{Serializer, ser};

pub(crate) const POSTING_PLACES: u32 = 8;
const UNITS_PER_WHOLE: i128 = 10_i128.pow(POSTING_PLACES);

pub(crate) fn floor_btc_quantity(budget: Decimal, open: Decimal) -> Option<Decimal> {
    let (units, _) = quotient_in_posting_units(budget, open)?;
    from_units(units, POSTING_PLACES)
}

pub(crate) fn floor_drawdown(peak: Decimal, close: Decimal) -> Option<Decimal> {
    // floor(1 - close / peak) at posting precision is one whole minus the
    // close / peak ratio rounded up to the same precision.
    let (units, has_remainder) = quotient_in_posting_units(close, peak)?;
    let close_units = units.checked_add(i128::from(has_remainder))?;
    from_units(UNITS_PER_WHOLE.checked_sub(close_units)?, POSTING_PLACES)
}

// Divide the exact coefficients. Decimal division can round before we apply
// the replay's rule, incorrectly moving a value across a tick boundary.
fn quotient_in_posting_units(numerator: Decimal, denominator: Decimal) -> Option<(i128, bool)> {
    let dividend = numerator.mantissa();
    let divisor = denominator.mantissa();
    let mut units = dividend.checked_div(divisor)?;
    let mut remainder = dividend % divisor;
    let shift = (denominator.scale() + POSTING_PLACES) as i32 - numerator.scale() as i32;

    if shift < 0 {
        let factor = 10_i128.pow(shift.unsigned_abs());
        return Some((units / factor, units % factor != 0 || remainder != 0));
    }

    // Long division appends only the digits needed at the requested scale.
    for _ in 0..shift {
        remainder *= 10;
        units = units.checked_mul(10)?.checked_add(remainder / divisor)?;
        remainder %= divisor;
    }
    Some((units, remainder != 0))
}

fn from_units(mut units: i128, mut places: u32) -> Option<Decimal> {
    while places > 0 && units % 10 == 0 {
        units /= 10;
        places -= 1;
    }
    Decimal::try_from_i128_with_scale(units, places).ok()
}

pub(crate) fn has_posting_precision(value: Decimal) -> bool {
    posting_units(value).is_some()
}

pub(crate) fn add_postings(left: Decimal, right: Decimal) -> Option<Decimal> {
    let units = posting_units(left)?.checked_add(posting_units(right)?)?;
    from_units(units, POSTING_PLACES)
}

fn posting_units(value: Decimal) -> Option<i128> {
    let coefficient = value.mantissa();
    if let Some(padding) = POSTING_PLACES.checked_sub(value.scale()) {
        // A 96-bit coefficient scaled up by at most 10^8 fits in i128.
        Some(coefficient * 10_i128.pow(padding))
    } else {
        let divisor = 10_i128.pow(value.scale() - POSTING_PLACES);
        (coefficient % divisor == 0).then_some(coefficient / divisor)
    }
}

/// Multiply two non-negative decimals and round the exact product half up.
pub(crate) fn round_usdt(left: Decimal, right: Decimal) -> Option<Decimal> {
    let mut product = DecimalProduct::new(left, right);
    let mut first_discarded = 0;
    while product.scale > POSTING_PLACES {
        first_discarded = product.drop_last_digit();
    }
    let units = product
        .coefficient()?
        .checked_add(i128::from(first_discarded >= 5))?;
    from_units(units, product.scale)
}

/// Multiply two non-negative decimals, removing only zero digits to fit.
pub(crate) fn exact_product(left: Decimal, right: Decimal) -> Option<Decimal> {
    let mut product = DecimalProduct::new(left, right);
    loop {
        if let Some(value) = product
            .coefficient()
            .and_then(|units| Decimal::try_from_i128_with_scale(units, product.scale).ok())
        {
            return Some(value);
        }
        if product.scale == 0 || product.drop_last_digit() != 0 {
            return None;
        }
    }
}

// Splitting each 96-bit coefficient into 14-digit parts keeps every
// partial product within i128. Store the combined product in base 10^28.
struct DecimalProduct {
    high: i128,
    low: i128,
    scale: u32,
}

impl DecimalProduct {
    const PART: i128 = 10_i128.pow(14);
    const BASE: i128 = Self::PART * Self::PART;

    fn new(left: Decimal, right: Decimal) -> Self {
        let part = Self::PART;
        let (left_high, left_low) = (left.mantissa() / part, left.mantissa() % part);
        let (right_high, right_low) = (right.mantissa() / part, right.mantissa() % part);
        let low_product = left_low * right_low;
        let middle = left_high * right_low + left_low * right_high + low_product / part;
        Self {
            high: left_high * right_high + middle / part,
            low: (middle % part) * part + low_product % part,
            scale: left.scale() + right.scale(),
        }
    }

    fn drop_last_digit(&mut self) -> i128 {
        let digit = self.low % 10;
        self.low = self.low / 10 + (self.high % 10) * (Self::BASE / 10);
        self.high /= 10;
        self.scale -= 1;
        digit
    }

    fn coefficient(&self) -> Option<i128> {
        self.high.checked_mul(Self::BASE)?.checked_add(self.low)
    }
}

pub(crate) fn write_decimal<S: Serializer>(
    value: &Decimal,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.collect_str(value)
}

/// Format a USDT amount or BTC quantity with exactly eight decimal places.
/// Returns `None` if formatting at that precision would change the value.
pub fn format_eight_places(value: Decimal) -> Option<String> {
    let units = posting_units(value)?;
    let sign = if units < 0 { "-" } else { "" };
    let magnitude = units.abs();
    let whole = magnitude / UNITS_PER_WHOLE;
    let fraction = magnitude % UNITS_PER_WHOLE;
    Some(format!("{sign}{whole}.{fraction:08}"))
}

pub(crate) fn write_posting<S: Serializer>(
    value: &Decimal,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    let formatted = format_eight_places(*value).ok_or_else(|| {
        ser::Error::custom("posting cannot be formatted exactly at 8 decimal places")
    })?;
    serializer.serialize_str(&formatted)
}
