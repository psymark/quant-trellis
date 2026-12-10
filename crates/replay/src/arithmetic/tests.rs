//! Check the posting arithmetic against exact big-integer references.
//!
//! The table tests pin the walkthrough values and the cases each helper
//! exists for. The randomized tests compare each helper with a reference over
//! the whole `Decimal` range, including mantissas near 96 bits, where the
//! split multiply and the long division carry the most risk. A fixed seed
//! makes every failure reproducible.

#![allow(
    clippy::arithmetic_side_effects,
    reason = "the references use big-integer operators, which cannot overflow"
)]

use num_bigint::BigInt;
use rust_decimal::Decimal;
use rust_decimal_macros::dec;

use super::{
    DecimalProduct, POSTING_PLACES, add_postings, exact_product, floor_btc_quantity,
    floor_drawdown, format_eight_places, has_posting_precision, round_usdt,
};

const CASES: usize = 20_000;

#[test]
fn sizing_floors_to_eight_btc_places() {
    // Walkthrough fills: 100 USDT at 10000 and at 9200.
    assert_eq!(floor_btc_quantity(dec!(100), dec!(10000)), Some(dec!(0.01)));
    assert_eq!(
        floor_btc_quantity(dec!(100), dec!(9200)),
        Some(dec!(0.01086956))
    );
    // Less than one satoshi rounds down to zero.
    assert_eq!(
        floor_btc_quantity(dec!(0.00009999), dec!(10000)),
        Some(Decimal::ZERO)
    );
    // Decimal division rounds this quotient to 10000000000000000000.00
    // before any floor could apply, one satoshi too high.
    assert_eq!(
        floor_btc_quantity(dec!(499_999_999_999_999_999_999.999_999_99), dec!(50)),
        Some(dec!(9_999_999_999_999_999_999.999_999_99))
    );
    assert_eq!(floor_btc_quantity(dec!(1), Decimal::ZERO), None);
}

#[test]
fn drawdown_floors_the_fraction_lost_from_the_peak() {
    assert_eq!(
        floor_drawdown(dec!(10000), dec!(10000)),
        Some(Decimal::ZERO)
    );
    // Walkthrough trigger, and the same 10% from a peak that is not round.
    assert_eq!(floor_drawdown(dec!(10000), dec!(9000)), Some(dec!(0.1)));
    assert_eq!(floor_drawdown(dec!(10001), dec!(9000.9)), Some(dec!(0.1)));
    // One satoshi above the trigger stays below the threshold.
    assert_eq!(
        floor_drawdown(dec!(10000), dec!(9000.00000001)),
        Some(dec!(0.09999999))
    );
    // 1 - 2/3 = 0.333..., which floors to 0.33333333.
    assert_eq!(floor_drawdown(dec!(3), dec!(2)), Some(dec!(0.33333333)));
    assert_eq!(floor_drawdown(Decimal::ZERO, dec!(1)), None);
}

#[test]
fn usdt_rounding_is_half_up_at_eight_places() {
    // Walkthrough drawdown fill: cost, then the 1% fee on the rounded cost.
    assert_eq!(
        round_usdt(dec!(0.01086956), dec!(9200)),
        Some(dec!(99.999952))
    );
    assert_eq!(
        round_usdt(dec!(99.999952), dec!(0.01)),
        Some(dec!(0.99999952))
    );
    // Exactly half a unit rounds up, anything less rounds down.
    assert_eq!(
        round_usdt(dec!(0.000000005), Decimal::ONE),
        Some(dec!(0.00000001))
    );
    assert_eq!(
        round_usdt(dec!(0.0000000049999999), Decimal::ONE),
        Some(Decimal::ZERO)
    );
    // Rounding can carry through every place.
    assert_eq!(round_usdt(dec!(0.999999995), Decimal::ONE), Some(dec!(1)));
    assert_eq!(round_usdt(Decimal::MAX, Decimal::MAX), None);
}

#[test]
fn exact_product_keeps_scale_and_drops_only_zero_digits() {
    // The walkthrough trigger keeps the scale of its inputs.
    let trigger = exact_product(dec!(10000), dec!(0.90)).unwrap();
    assert_eq!((trigger, trigger.scale()), (dec!(9000), 2));
    assert_eq!(
        exact_product(dec!(1.00000001), dec!(0.90)),
        Some(dec!(0.9000000090))
    );
    // MAX / 10 * 10 needs one zero dropped to fit.
    assert_eq!(
        exact_product(Decimal::MAX / dec!(10), dec!(10)),
        Some(Decimal::MAX)
    );
    assert_eq!(exact_product(Decimal::MAX, dec!(2)), None);
    // 10^-29 needs more places than Decimal has.
    assert_eq!(exact_product(Decimal::new(1, 28), Decimal::new(1, 1)), None);
}

#[test]
fn postings_add_only_values_with_eight_places() {
    assert_eq!(add_postings(dec!(110), dec!(-100)), Some(dec!(10)));
    assert_eq!(add_postings(dec!(-0.5), dec!(0.25)), Some(dec!(-0.25)));
    assert_eq!(add_postings(dec!(1), Decimal::new(1, 9)), None);
    assert_eq!(
        add_postings(Decimal::MAX, Decimal::ZERO),
        Some(Decimal::MAX)
    );
    assert_eq!(add_postings(Decimal::MAX, Decimal::ONE), None);

    assert!(has_posting_precision(Decimal::new(1, 8)));
    assert!(has_posting_precision(Decimal::new(10, 9)));
    assert!(!has_posting_precision(Decimal::new(1, 9)));
    assert!(has_posting_precision(Decimal::MAX));
}

#[test]
fn eight_place_format_pads_and_never_rounds() {
    let cases = [
        (dec!(9.00004848), Some("9.00004848")),
        (dec!(1), Some("1.00000000")),
        (dec!(-0.5), Some("-0.50000000")),
        (Decimal::new(10, 9), Some("0.00000001")),
        (Decimal::new(1, 9), None),
        (Decimal::MAX, Some("79228162514264337593543950335.00000000")),
        (
            Decimal::MIN,
            Some("-79228162514264337593543950335.00000000"),
        ),
    ];
    for (value, expected) in cases {
        assert_eq!(
            format_eight_places(value).as_deref(),
            expected,
            "format_eight_places({value})"
        );
    }
}

#[test]
fn split_multiply_matches_the_exact_product() {
    let mut values = Values::new(1);
    for _ in 0..CASES {
        let (left, right) = (values.decimal(28), values.decimal(28));
        let context = format!("DecimalProduct::new({left}, {right})");
        let mut product = DecimalProduct::new(left, right).expect(&context);
        let mut expected = mantissa(left) * mantissa(right);
        assert_eq!(product.scale, left.scale() + right.scale(), "{context}");

        // Check the stored digits, then again after each dropped digit.
        while product.scale > 0 {
            assert!(
                (0..DecimalProduct::BASE).contains(&product.low),
                "{context}"
            );
            assert_eq!(
                BigInt::from(product.high) * DecimalProduct::BASE + product.low,
                expected,
                "{context}"
            );
            let digit = product.drop_last_digit().expect(&context);
            assert_eq!(BigInt::from(digit), &expected % 10, "{context}");
            expected /= 10;
        }
    }
}

#[test]
fn round_usdt_matches_the_reference() {
    let mut values = Values::new(2);
    for _ in 0..CASES {
        let (left, right) = (values.decimal(28), values.decimal(28));
        assert_eq!(
            round_usdt(left, right),
            reference_round_usdt(left, right),
            "round_usdt({left}, {right})"
        );
    }
}

#[test]
fn exact_product_matches_the_reference() {
    let mut values = Values::new(3);
    for _ in 0..CASES {
        let (left, right) = (values.decimal(28), values.decimal(28));
        let context = format!("exact_product({left}, {right})");
        let actual = exact_product(left, right);
        let expected = fit(
            mantissa(left) * mantissa(right),
            left.scale() + right.scale(),
        );
        assert_eq!(actual, expected, "{context}");
        // The trigger is printed as is, so its scale is part of the result.
        assert_eq!(
            actual.map(|value| value.scale()),
            expected.map(|value| value.scale()),
            "{context}"
        );
    }
}

#[test]
fn floor_btc_quantity_matches_the_reference() {
    let mut values = Values::new(4);
    for _ in 0..CASES {
        let (budget, open) = (values.decimal(28), values.decimal(28));
        let expected = if open.is_zero() {
            None
        } else {
            fit(floor_ratio(budget, open).0, POSTING_PLACES)
        };
        assert_eq!(
            floor_btc_quantity(budget, open),
            expected,
            "floor_btc_quantity({budget}, {open})"
        );
    }
}

#[test]
fn floor_drawdown_matches_the_reference() {
    let mut values = Values::new(5);
    for _ in 0..CASES {
        let (peak, close) = (values.decimal(28), values.decimal(28));
        let expected = if peak.is_zero() {
            None
        } else {
            // 1 - ceil(close / peak) at eight places.
            let (floor, inexact) = floor_ratio(close, peak);
            fit(
                ten(POSTING_PLACES) - floor - u8::from(inexact),
                POSTING_PLACES,
            )
        };
        assert_eq!(
            floor_drawdown(peak, close),
            expected,
            "floor_drawdown({peak}, {close})"
        );
    }
}

#[test]
fn posting_helpers_match_the_reference() {
    let mut values = Values::new(6);
    for _ in 0..CASES {
        let (left, right) = (values.signed(12), values.signed(12));
        let expected = posting_units(left)
            .zip(posting_units(right))
            .and_then(|(left, right)| fit(left + right, POSTING_PLACES));
        assert_eq!(
            add_postings(left, right),
            expected,
            "add_postings({left}, {right})"
        );

        assert_eq!(
            has_posting_precision(left),
            posting_units(left).is_some(),
            "has_posting_precision({left})"
        );
        assert_eq!(
            format_eight_places(left),
            reference_format(left),
            "format_eight_places({left})"
        );
    }
}

/// Pad or trim `Decimal`'s own exact text to eight places. Its `{:.8}`
/// formatting cannot serve as the reference: it panics on large values.
fn reference_format(value: Decimal) -> Option<String> {
    let text = value.to_string();
    let (whole, fraction) = text.split_once('.').unwrap_or((&text, ""));
    let (kept, dropped) = fraction.split_at(fraction.len().min(8));
    dropped
        .bytes()
        .all(|digit| digit == b'0')
        .then(|| format!("{whole}.{kept:0<8}"))
}

fn reference_round_usdt(left: Decimal, right: Decimal) -> Option<Decimal> {
    let product = mantissa(left) * mantissa(right);
    let scale = left.scale() + right.scale();
    let Some(extra) = scale.checked_sub(POSTING_PLACES) else {
        return fit(product, scale);
    };
    let unit = ten(extra);
    let remainder = &product % &unit;
    let mut units = product / &unit;
    if remainder * 2 >= unit {
        units += 1;
    }
    fit(units, POSTING_PLACES)
}

/// floor(numerator / denominator) at eight places, as a count of
/// 10^-8 units, and whether that floor discarded a remainder.
fn floor_ratio(numerator: Decimal, denominator: Decimal) -> (BigInt, bool) {
    let scaled = mantissa(numerator) * ten(denominator.scale() + POSTING_PLACES);
    let divisor = mantissa(denominator) * ten(numerator.scale());
    let inexact = &scaled % &divisor != BigInt::ZERO;
    (scaled / divisor, inexact)
}

/// The value as a count of 10^-8 units, if it has at most eight places.
fn posting_units(value: Decimal) -> Option<BigInt> {
    let units = mantissa(value);
    match value.scale().checked_sub(POSTING_PLACES) {
        None => Some(units * ten(POSTING_PLACES - value.scale())),
        Some(extra) => {
            let unit = ten(extra);
            (&units % &unit == BigInt::ZERO).then(|| units / unit)
        }
    }
}

/// The `Decimal` equal to `units` × 10^-`scale`, dropping trailing zeros
/// only while it does not fit, or `None` if no `Decimal` can hold it.
fn fit(mut units: BigInt, mut scale: u32) -> Option<Decimal> {
    loop {
        let value = i128::try_from(&units)
            .ok()
            .and_then(|units| Decimal::try_from_i128_with_scale(units, scale).ok());
        if value.is_some() {
            return value;
        }
        if scale == 0 || &units % 10 != BigInt::ZERO {
            return None;
        }
        units /= 10;
        scale -= 1;
    }
}

fn mantissa(value: Decimal) -> BigInt {
    BigInt::from(value.mantissa())
}

fn ten(exponent: u32) -> BigInt {
    BigInt::from(10).pow(exponent)
}

/// Mantissas where carries, the 10^14 split and the 96-bit limit meet.
const EDGE_MANTISSAS: [i128; 15] = [
    0,
    1,
    5,
    9,
    10,
    49_999_999,
    50_000_000,
    99_999_999,
    100_000_000,
    99_999_999_999_999,
    100_000_000_000_000,
    100_000_000_000_001,
    9_999_999_999_999_999_999_999_999_999,
    10_000_000_000_000_000_000_000_000_000,
    79_228_162_514_264_337_593_543_950_335,
];

/// Deterministic test values from an xorshift64* sequence.
struct Values(u64);

impl Values {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, bound: usize) -> usize {
        let bound = u64::try_from(bound).unwrap();
        usize::try_from(self.next() % bound).unwrap()
    }

    /// A non-negative decimal with up to `max_scale` places. Mantissas range
    /// from zero to the 96-bit maximum, and a quarter are edge values.
    fn decimal(&mut self, max_scale: u32) -> Decimal {
        let scale = u32::try_from(self.below(usize::try_from(max_scale).unwrap() + 1)).unwrap();
        let mantissa = if self.below(4) == 0 {
            EDGE_MANTISSAS[self.below(EDGE_MANTISSAS.len())]
        } else {
            let bits = u32::try_from(self.below(97)).unwrap();
            let random = (u128::from(self.next()) << 64) | u128::from(self.next());
            i128::try_from(random.checked_shr(128 - bits).unwrap_or(0)).unwrap()
        };
        Decimal::from_i128_with_scale(mantissa, scale)
    }

    /// Like `decimal`, but negative half the time when nonzero.
    fn signed(&mut self, max_scale: u32) -> Decimal {
        let value = self.decimal(max_scale);
        if !value.is_zero() && self.below(2) == 0 {
            -value
        } else {
            value
        }
    }
}
