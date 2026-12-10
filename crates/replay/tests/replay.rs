//! Engine edge cases that the fixtures cannot express: input validation,
//! precision limits, custom settings, and arithmetic overflow. The CLI tests
//! check every fixture against its golden output.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::arithmetic_side_effects
)]

use std::{fs, path::Path};

use jiff::Timestamp;
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use serde_json::{Value, json};
use trellis_replay::{
    Asset, CandleFile, Contribution, ContributionFile, DecisionAction, Event, EventId, EventKind,
    Posting, PostingCause, PurchaseOutcome, RejectionReason, ReplayError, ReplayResult,
    ReplaySettings, StrategyId, format_eight_places, replay,
};

/// The candle and contribution JSON of a fixture under `fixtures/`.
fn fixture_json(scenario: &str) -> (Value, Value) {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures")
        .join(scenario);
    let read = |file| serde_json::from_slice(&fs::read(directory.join(file)).unwrap()).unwrap();
    (read("candles.json"), read("contributions.json"))
}

fn json_inputs() -> (Value, Value) {
    fixture_json("walkthrough")
}

fn walkthrough() -> (CandleFile, ContributionFile) {
    let (market, schedule) = json_inputs();
    (
        serde_json::from_value(market).unwrap(),
        serde_json::from_value(schedule).unwrap(),
    )
}

fn time(value: &str) -> Timestamp {
    value.parse().unwrap()
}

fn run(candles: &CandleFile, contributions: &ContributionFile) -> ReplayResult {
    replay(candles, contributions, ReplaySettings::default()).unwrap()
}

fn event(result: &ReplayResult, id: EventId) -> &Event {
    let event = &result.events[id.0 - 1];
    assert_eq!(event.id, id);
    event
}

fn matching_events(
    result: &ReplayResult,
    portfolio: StrategyId,
    predicate: impl Fn(&EventKind) -> bool,
) -> Vec<&Event> {
    result
        .events
        .iter()
        .filter(|event| event.portfolio == Some(portfolio) && predicate(&event.kind))
        .collect()
}

fn decisions(result: &ReplayResult, portfolio: StrategyId) -> Vec<&Event> {
    matching_events(result, portfolio, |kind| {
        matches!(kind, EventKind::Decision { .. })
    })
}

fn fills(result: &ReplayResult, portfolio: StrategyId) -> Vec<&Event> {
    matching_events(result, portfolio, |kind| {
        matches!(kind, EventKind::Fill { .. })
    })
}

/// A fill's contribution, time, and price, quantity, cost and fee.
fn fill_details(result: &ReplayResult, fill: &Event) -> (String, Timestamp, [Decimal; 4]) {
    let EventKind::Fill {
        purchase,
        price,
        quantity,
        purchase_cost,
        fee_id,
        ..
    } = &fill.kind
    else {
        panic!("expected a fill");
    };
    let EventKind::Fee { amount, .. } = event(result, *fee_id).kind else {
        panic!("expected a fee");
    };
    (
        purchase.contribution_id.clone(),
        fill.time,
        [*price, *quantity, *purchase_cost, amount],
    )
}

const AT_C_OPEN: [Decimal; 4] = [
    dec!(9200),
    dec!(0.01086956),
    dec!(99.99995200),
    dec!(0.99999952),
];

#[test]
fn drawdown_trigger_compares_exact_prices_and_floors_the_shown_drawdown() {
    for (peak, close, shown, expected) in [
        (dec!(10000), dec!(9001), "0.09990000", DecisionAction::Wait),
        (
            dec!(10000),
            dec!(9000.00000001),
            "0.09999999",
            DecisionAction::Wait,
        ),
        (dec!(10000), dec!(9000), "0.10000000", DecisionAction::Buy),
        (
            dec!(100000),
            dec!(90000.0001),
            "0.09999999",
            DecisionAction::Wait,
        ),
        (
            dec!(100000),
            dec!(89999.9999),
            "0.10000000",
            DecisionAction::Buy,
        ),
    ] {
        let (mut market, schedule) = walkthrough();
        market.candles[0].close = peak;
        market.candles[1].close = close;
        let result = run(&market, &schedule);
        let decision = decisions(&result, StrategyId::Drawdown)[1];
        assert!(
            matches!(decision.kind, EventKind::Decision { action, observed_close, .. }
                if action == expected && observed_close == close),
            "{close}"
        );
        assert_eq!(
            serde_json::to_value(decision).unwrap()["observation"]["drawdown"],
            shown,
            "{close}"
        );
    }
}

#[test]
fn purchases_that_round_to_zero_btc_are_rejected_without_postings() {
    // 100 / 10000000001 and 9.99999999 / 1000000000 are below one satoshi.
    for (budget, open) in [
        (dec!(100), dec!(10000000001)),
        (dec!(9.99999999), dec!(1000000000)),
    ] {
        let (mut market, mut schedule) = walkthrough();
        market.candles[1].open = open;
        schedule.contributions[0].purchase_budget = budget;
        let result = run(&market, &schedule);
        let summary = &result.portfolios[0].summary;
        assert_eq!(
            (summary.cash, summary.btc, summary.equity),
            (dec!(110), Decimal::ZERO, dec!(110))
        );
        let PurchaseOutcome::Rejected { rejection_id, .. } = summary.planned_purchases[0].outcome
        else {
            panic!("expected a rejection");
        };
        assert!(
            matches!(event(&result, rejection_id).kind, EventKind::PurchaseRejected {
                reason: RejectionReason::ZeroQuantity, quantity, purchase_cost, fee, required,
                available, ..
            } if [quantity, purchase_cost, fee, required] == [Decimal::ZERO; 4]
                && available == dec!(110)),
            "{budget} at {open}"
        );
        assert_eq!(fills(&result, StrategyId::Scheduled), Vec::<&Event>::new());
    }
}

#[test]
fn json_rejects_numeric_decimals_on_all_four_input_fields() {
    for field in ["open", "close"] {
        let (mut market, _) = json_inputs();
        market["candles"][0][field] = json!(10000);
        assert!(
            serde_json::from_value::<CandleFile>(market).is_err(),
            "{field}"
        );
    }
    for field in ["amount", "purchase_budget"] {
        let (_, mut schedule) = json_inputs();
        schedule["contributions"][0][field] = json!(100);
        assert!(
            serde_json::from_value::<ContributionFile>(schedule).is_err(),
            "{field}"
        );
    }
}

#[test]
fn validation_explains_every_invalid_market_input() {
    let (market, schedule) = walkthrough();
    let mut empty = market.clone();
    empty.candles.clear();
    let mut wrong_instrument = market.clone();
    wrong_instrument.instrument = "ETH/USDT".into();
    let mut zero_duration = market.clone();
    zero_duration.candles[0].close_time = market.candles[0].open_time;
    let mut backwards_duration = market.clone();
    backwards_duration.candles[0].close_time = time("2025-12-31T00:00:00Z");
    let mut overlap = market.clone();
    overlap.candles[1].open_time = time("2026-01-01T12:00:00Z");
    let mut zero_open = market.clone();
    zero_open.candles[0].open = Decimal::ZERO;
    let mut negative_close = market;
    negative_close.candles[0].close = dec!(-1);

    for (input, expected) in [
        (empty, "candle list is empty"),
        (wrong_instrument, "expected instrument BTC/USDT"),
        (zero_duration, "close_time must be after open_time"),
        (backwards_duration, "close_time must be after open_time"),
        (
            overlap,
            "open_time is before the previous candle's close_time",
        ),
        (zero_open, "open and close prices must be positive"),
        (negative_close, "open and close prices must be positive"),
    ] {
        assert_input_error(&input, &schedule, expected);
    }
}

#[test]
fn validation_explains_every_invalid_contribution_input() {
    let (market, schedule) = walkthrough();
    let mut wrong_currency = schedule.clone();
    wrong_currency.currency = "USD".into();
    let mut zero_amount = schedule.clone();
    zero_amount.contributions[0].amount = Decimal::ZERO;
    let mut negative_amount = schedule.clone();
    negative_amount.contributions[0].amount = dec!(-1);
    let mut zero_budget = schedule.clone();
    zero_budget.contributions[0].purchase_budget = Decimal::ZERO;
    let mut negative_budget = schedule.clone();
    negative_budget.contributions[0].purchase_budget = dec!(-1);
    let mut over_budget = schedule.clone();
    over_budget.contributions[0].purchase_budget = dec!(111);
    let mut duplicate = schedule.clone();
    duplicate
        .contributions
        .push(schedule.contributions[0].clone());
    let mut late = schedule;
    late.contributions[0].time = time("2026-01-04T00:00:01Z");

    for (input, expected) in [
        (wrong_currency, "expected contribution currency USDT"),
        (zero_amount, "amount must be positive"),
        (negative_amount, "amount must be positive"),
        (zero_budget, "purchase_budget must be positive"),
        (negative_budget, "purchase_budget must be positive"),
        (over_budget, "purchase_budget exceeds amount"),
        (duplicate, "duplicate contribution id"),
        (late, "time is after the final candle close"),
    ] {
        assert_input_error(&market, &input, expected);
    }
}

fn assert_input_error(market: &CandleFile, schedule: &ContributionFile, expected: &str) {
    let error = replay(market, schedule, ReplaySettings::default()).unwrap_err();
    assert!(matches!(error, ReplayError::InvalidInput(_)));
    assert!(error.to_string().contains(expected), "{error}");
}

#[test]
fn each_fill_attempt_checks_current_cash_after_earlier_purchases() {
    let (market, mut schedule) = walkthrough();
    schedule.contributions[0].amount = dec!(100);
    let mut second = schedule.contributions[0].clone();
    second.id = "c2".into();
    schedule.contributions.push(second);
    let result = run(&market, &schedule);
    for (portfolio, available) in [
        (&result.portfolios[0], dec!(99)),
        (&result.portfolios[1], dec!(99.00004848)),
    ] {
        assert_eq!(fills(&result, portfolio.strategy).len(), 1);
        let rejections = matching_events(&result, portfolio.strategy, |kind| {
            matches!(kind, EventKind::PurchaseRejected { .. })
        });
        assert_eq!(rejections.len(), 1);
        assert!(matches!(&rejections[0].kind, EventKind::PurchaseRejected {
            purchase, available: actual, reason: RejectionReason::InsufficientFunds, ..
        } if purchase.contribution_id == "c2" && *actual == available));
        assert_eq!(portfolio.summary.cash, available);
    }
}

#[test]
fn shared_timestamp_credits_both_portfolios_before_close_and_next_open() {
    let (market, mut schedule) = walkthrough();
    let shared_time = market.candles[0].close_time;
    assert_eq!(shared_time, market.candles[1].open_time);
    schedule.contributions[0].time = shared_time;
    let mut second = schedule.contributions[0].clone();
    second.id = "c2".into();
    schedule.contributions.push(second);
    let result = run(&market, &schedule);
    let phases = result
        .events
        .iter()
        .filter(|event| event.time == shared_time)
        .filter_map(|event| match &event.kind {
            EventKind::ContributionCredited {
                contribution_id, ..
            } => Some(("credit", event.portfolio, contribution_id.as_str())),
            EventKind::CandleClosed { candle, .. } => Some(("close", None, candle.as_str())),
            EventKind::Decision { purchase, .. } => Some((
                "decision",
                event.portfolio,
                purchase.contribution_id.as_str(),
            )),
            EventKind::CandleOpened { candle, .. } => Some(("open", None, candle.as_str())),
            EventKind::Fill { purchase, .. } => {
                Some(("fill", event.portfolio, purchase.contribution_id.as_str()))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    let scheduled = Some(StrategyId::Scheduled);
    let drawdown = Some(StrategyId::Drawdown);
    assert_eq!(
        phases,
        [
            ("credit", scheduled, "c1"),
            ("credit", scheduled, "c2"),
            ("credit", drawdown, "c1"),
            ("credit", drawdown, "c2"),
            ("close", None, "A"),
            ("decision", scheduled, "c1"),
            ("decision", scheduled, "c2"),
            ("decision", drawdown, "c1"),
            ("decision", drawdown, "c2"),
            ("open", None, "B"),
            ("fill", scheduled, "c1"),
            ("fill", scheduled, "c2"),
        ]
    );
}

#[test]
fn a_cost_just_below_a_half_tick_rounds_to_the_lower_tick() {
    let (mut market, mut schedule) = walkthrough();
    market.candles[1].open = dec!(2.49999999);
    schedule.contributions[0].purchase_budget = dec!(0.00000003);
    let result = run(&market, &schedule);
    assert_eq!(
        fill_details(&result, fills(&result, StrategyId::Scheduled)[0]),
        (
            "c1".into(),
            market.candles[1].open_time,
            [
                market.candles[1].open,
                dec!(0.00000001),
                dec!(0.00000002),
                Decimal::ZERO,
            ]
        )
    );
}

#[test]
fn rounds_cost_and_fee_half_up_and_accepts_exactly_required_cash() {
    let (mut market, mut schedule) = walkthrough();
    schedule.contributions[0].amount = dec!(0.00000004);
    schedule.contributions[0].purchase_budget = dec!(0.00000003);
    market.candles[1].open = dec!(2.5);
    let settings = ReplaySettings {
        fee_rate: dec!(0.5),
        ..ReplaySettings::default()
    };
    let result = replay(&market, &schedule, settings).unwrap();
    let scheduled = &result.portfolios[0].summary;
    // 1 satoshi costs exactly 2.5 USDT ticks. Cost rounds to 3 ticks,
    // and its fee of 1.5 ticks rounds to 2 ticks, exceeding the credit.
    assert!(matches!(
        scheduled.planned_purchases[0].outcome,
        PurchaseOutcome::Rejected { .. }
    ));
    schedule.contributions[0].amount = dec!(0.00000005);
    let result = replay(&market, &schedule, settings).unwrap();
    assert_eq!(
        fill_details(&result, fills(&result, StrategyId::Scheduled)[0]),
        (
            "c1".into(),
            market.candles[1].open_time,
            [
                dec!(2.5),
                dec!(0.00000001),
                dec!(0.00000003),
                dec!(0.00000002),
            ]
        )
    );
    assert_eq!(
        result.portfolios[0].summary.total_contributed,
        dec!(0.00000005)
    );
    assert_eq!(result.portfolios[0].summary.cash, Decimal::ZERO);
    assert_eq!(result.settings.fee_rate, dec!(0.5));
}

#[test]
fn drawdown_rejects_an_unrepresentable_trigger_from_eight_place_inputs() {
    let (mut market, schedule) = walkthrough();
    market.candles[0].close = dec!(123456789012345678901.12345678);
    let settings = ReplaySettings {
        drawdown_threshold: dec!(0.12345678),
        ..ReplaySettings::default()
    };
    let error = replay(&market, &schedule, settings).unwrap_err();
    assert!(matches!(error, ReplayError::Arithmetic(_)));
    assert!(error.to_string().contains("drawdown trigger"), "{error}");
}

fn large_final_close() -> (CandleFile, ContributionFile) {
    let (mut market, mut schedule) = walkthrough();
    market.candles[0].close = dec!(200);
    market.candles[1].open = dec!(100);
    market.candles[1].close = dec!(100);
    market.candles[2].open = dec!(100);
    market.candles[2].close = dec!(100000000000000000000.00000001);
    schedule.contributions[0].amount = dec!(101);
    (market, schedule)
}

#[test]
fn waiting_purchase_requires_exact_trigger_at_a_large_final_close() {
    let (market, mut schedule) = large_final_close();
    schedule.contributions.push(Contribution {
        id: "c2".into(),
        time: market.candles[2].close_time,
        amount: dec!(101),
        purchase_budget: dec!(100),
    });
    let error = replay(&market, &schedule, ReplaySettings::default()).unwrap_err();
    assert_eq!(
        error,
        ReplayError::Arithmetic("calculating the drawdown trigger")
    );
}

#[test]
fn replay_rejects_every_input_field_with_a_nonzero_ninth_decimal() {
    let (market, schedule) = walkthrough();
    for (field, price) in [
        ("open", dec!(10000.000000001)),
        ("close", dec!(9000.000000001)),
    ] {
        let mut input = market.clone();
        if field == "open" {
            input.candles[1].open = price;
        } else {
            input.candles[1].close = price;
        }
        assert_input_error(&input, &schedule, &format!("candle B: {field}"));
    }
    for (field, amount) in [
        ("amount", dec!(110.000000005)),
        ("purchase_budget", dec!(100.000099995)),
    ] {
        let mut input = schedule.clone();
        if field == "amount" {
            input.contributions[0].amount = amount;
        } else {
            input.contributions[0].purchase_budget = amount;
        }
        assert_input_error(&market, &input, &format!("contribution \"c1\": {field}"));
    }
    let defaults = ReplaySettings::default();
    for (field, settings) in [
        (
            "fee_rate",
            ReplaySettings {
                fee_rate: dec!(0.010000001),
                ..defaults
            },
        ),
        (
            "drawdown_threshold",
            ReplaySettings {
                drawdown_threshold: dec!(0.100000001),
                ..defaults
            },
        ),
    ] {
        let error = replay(&market, &schedule, settings).unwrap_err();
        assert!(matches!(error, ReplayError::InvalidInput(_)));
        assert!(error.to_string().contains(field), "{error}");
        assert!(error.to_string().contains("8 decimal"), "{error}");
    }
}

#[test]
fn json_rejects_subnanosecond_times_that_change_replay_order() {
    let (market, mut schedule) = json_inputs();
    schedule["contributions"][0]["amount"] = json!("100");
    schedule["contributions"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "id": "c2", "time": "2026-01-02T00:00:00.0000000001Z",
            "amount": "1", "purchase_budget": "1"
        }));
    let error = serde_json::from_value::<ContributionFile>(schedule).unwrap_err();
    assert_eq!(
        error.to_string(),
        "contribution \"c2\": time has a nonzero fractional-second digit beyond the ninth place"
    );

    for (index, label, field) in [(0, "A", "close_time"), (1, "B", "open_time")] {
        let mut input = market.clone();
        input["candles"][index][field] = json!("2026-01-02T00:00:00.0000000001Z");
        let error = serde_json::from_value::<CandleFile>(input).unwrap_err();
        assert_eq!(
            error.to_string(),
            format!(
                "candle {label}: {field} has a nonzero fractional-second digit beyond the ninth place"
            )
        );
    }
}

#[test]
fn malformed_timestamps_name_the_record_and_field() {
    let (mut market, mut schedule) = json_inputs();
    market["candles"][0]["open_time"] = json!("not a timestamp");
    let error = serde_json::from_value::<CandleFile>(market).unwrap_err();
    assert_eq!(
        error.to_string(),
        "candle A: open_time is not an RFC 3339 timestamp"
    );

    schedule["contributions"][0]["time"] = json!("not a timestamp");
    let error = serde_json::from_value::<ContributionFile>(schedule).unwrap_err();
    assert_eq!(
        error.to_string(),
        "contribution \"c1\": time is not an RFC 3339 timestamp"
    );
}

#[test]
fn timestamps_must_be_rfc_3339() {
    for value in [
        "2026-01-01T00:00Z",
        "20260101T000000Z",
        "2026-01-01T00:00:00Z[UTC]",
        "2026-01-01T00:00:00+0000",
        "2026-01-01T00:00:00,5Z",
        "2026-01-01T00:00:00.Z",
        "2026-01-01T00:00:00",
    ] {
        let (mut market, _) = json_inputs();
        market["candles"][0]["open_time"] = json!(value);
        let error = serde_json::from_value::<CandleFile>(market).unwrap_err();
        assert_eq!(
            error.to_string(),
            "candle A: open_time is not an RFC 3339 timestamp",
            "{value}"
        );
    }
    for (value, expected) in [
        ("2026-01-01t02:00:00+02:00", "2026-01-01T00:00:00Z"),
        ("2026-01-01 00:00:00z", "2026-01-01T00:00:00Z"),
        ("2026-01-01T00:00:00.5-00:00", "2026-01-01T00:00:00.5Z"),
    ] {
        let (mut market, _) = json_inputs();
        market["candles"][0]["open_time"] = json!(value);
        let market = serde_json::from_value::<CandleFile>(market).unwrap();
        assert_eq!(market.candles[0].open_time, time(expected), "{value}");
    }
}

#[test]
fn timestamp_offsets_must_be_valid_clock_offsets() {
    for value in [
        "2026-01-01T23:00:00+24:00",
        "2026-01-01T23:00:00-24:00",
        "2026-01-01T23:00:00+25:59",
        "2026-01-01T23:00:00+00:60",
        "2026-01-01T23:00:00+0a:00",
    ] {
        let (mut market, _) = json_inputs();
        market["candles"][0]["open_time"] = json!(value);
        let error = serde_json::from_value::<CandleFile>(market).unwrap_err();
        assert_eq!(
            error.to_string(),
            "candle A: open_time is not an RFC 3339 timestamp",
            "{value}"
        );
    }
    for (value, expected) in [
        ("2026-01-01T23:59:00+23:59", "2026-01-01T00:00:00Z"),
        ("2025-12-31T00:01:00-23:59", "2026-01-01T00:00:00Z"),
    ] {
        let (mut market, _) = json_inputs();
        market["candles"][0]["open_time"] = json!(value);
        let market = serde_json::from_value::<CandleFile>(market).unwrap();
        assert_eq!(market.candles[0].open_time, time(expected), "{value}");
    }
}

#[test]
fn decimals_must_be_plain_ascii_digits() {
    for value in [
        "1_10",
        "110_",
        "1__10",
        "_110",
        "+110",
        ".5",
        "110.",
        "-",
        "",
        "1e3",
        "1E3",
        " 110",
        "110 ",
        "1.2.3",
        "0x10",
        "１１０",
        "--110",
        "NaN",
    ] {
        let (mut market, _) = json_inputs();
        market["candles"][0]["open"] = json!(value);
        let error = serde_json::from_value::<CandleFile>(market).unwrap_err();
        assert_eq!(
            error.to_string(),
            "candle A: open cannot be read as an exact decimal",
            "{value:?}"
        );
    }
    for (value, expected) in [
        ("0010000", dec!(10000)),
        ("10000.5", dec!(10000.5)),
        ("-0.5", dec!(-0.5)),
        ("79228162514264337593543950335", Decimal::MAX),
    ] {
        let (mut market, _) = json_inputs();
        market["candles"][0]["open"] = json!(value);
        let market = serde_json::from_value::<CandleFile>(market).unwrap();
        assert_eq!(market.candles[0].open, expected, "{value}");
    }
    // The written scale is kept when it fits, and it is printed as written.
    let (mut market, _) = json_inputs();
    market["candles"][0]["open"] = json!("10000.000");
    let market = serde_json::from_value::<CandleFile>(market).unwrap();
    assert_eq!(market.candles[0].open.to_string(), "10000.000");
}

#[test]
fn leap_seconds_are_rejected_instead_of_moved() {
    let (_, mut schedule) = json_inputs();
    schedule["contributions"][0]["time"] = json!("2025-12-31T23:59:60Z");
    let error = serde_json::from_value::<ContributionFile>(schedule).unwrap_err();
    assert_eq!(
        error.to_string(),
        "contribution \"c1\": time is a leap second, which the replay does not support"
    );
}

#[test]
fn json_precision_errors_name_the_record_and_field_even_beyond_decimal_storage() {
    let (mut market, mut schedule) = json_inputs();
    // A candle without a label is named by its index.
    market["candles"][2]
        .as_object_mut()
        .unwrap()
        .remove("label");
    market["candles"][2]["close"] = json!("12000.000000000000000000000000000000000000001");
    let error = serde_json::from_value::<CandleFile>(market).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("candle 2: close must have at most 8 decimal places")
    );
    schedule["contributions"][0]["amount"] = json!("110.000000000000000000000000000000000000001");
    let error = serde_json::from_value::<ContributionFile>(schedule).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("contribution \"c1\": amount must have at most 8 decimal places")
    );
}

#[test]
fn trailing_zeroes_do_not_lose_input_precision() {
    let (mut market, mut schedule) = json_inputs();
    market["candles"][0]["open_time"] = json!("2026-01-01T00:00:00.000000001000Z");
    market["candles"][0]["close"] = json!("10000.0000000000");
    schedule["contributions"][0]["amount"] = json!("110.000000000000000000000000000000000000000");
    schedule["contributions"][0]["purchase_budget"] = json!("100.0000000000");
    let market = serde_json::from_value::<CandleFile>(market).unwrap();
    let schedule = serde_json::from_value::<ContributionFile>(schedule).unwrap();
    assert_eq!(
        market.candles[0].open_time,
        time("2026-01-01T00:00:00.000000001Z")
    );
    let result = replay(
        &market,
        &schedule,
        ReplaySettings {
            fee_rate: dec!(0.0100000000),
            drawdown_threshold: dec!(0.1000000000),
        },
    )
    .unwrap();
    let json = serde_json::to_value(result).unwrap();
    assert_eq!(json["events"][0]["amount"], "110.00000000");
    assert_eq!(json["events"][0]["purchase_budget"], "100.00000000");
    assert_eq!(json["portfolios"][0]["summary"]["equity"], "129.00000000");
}

#[test]
fn long_decimal_padding_does_not_overflow_the_parser() {
    let (mut market, _) = json_inputs();
    let padding = "0".repeat(100_000);
    market["candles"][0]["open"] = json!(format!("{padding}10000.{padding}"));
    let market = serde_json::from_value::<CandleFile>(market).unwrap();
    assert_eq!(market.candles[0].open, dec!(10000));
}

#[test]
fn long_zero_padded_price_preserves_the_eighth_decimal_place() {
    let (mut market, _) = json_inputs();
    let padding = "0".repeat(64);
    market["candles"][2]["open"] = json!(format!("{padding}9200.00000001{padding}"));
    let parsed = serde_json::from_value::<CandleFile>(market.clone()).unwrap();
    assert_eq!(parsed.candles[2].open, dec!(9200.00000001));

    market["candles"][2]["open"] = json!(format!("{padding}9200.000000011{padding}"));
    let error = serde_json::from_value::<CandleFile>(market).unwrap_err();
    assert_eq!(
        error.to_string(),
        "candle C: open must have at most 8 decimal places"
    );
}

#[test]
fn json_rejects_unknown_fields_in_all_four_input_objects() {
    let (market, schedule) = json_inputs();
    let mut file = market.clone();
    file["typo"] = json!(true);
    let mut nested = market;
    nested["candles"][0]["typo"] = json!(true);
    for input in [file, nested] {
        let error = serde_json::from_value::<CandleFile>(input).unwrap_err();
        assert!(
            error.to_string().contains("unknown field `typo`"),
            "{error}"
        );
    }
    let mut file = schedule.clone();
    file["typo"] = json!(true);
    let mut nested = schedule;
    nested["contributions"][0]["typo"] = json!(true);
    for input in [file, nested] {
        let error = serde_json::from_value::<ContributionFile>(input).unwrap_err();
        assert!(
            error.to_string().contains("unknown field `typo`"),
            "{error}"
        );
    }
}

#[test]
fn a_large_ledger_balance_that_would_lose_a_tick_returns_an_arithmetic_error() {
    let (mut market, mut schedule) = walkthrough();
    market.candles.truncate(1);
    schedule.contributions[0].amount = dec!(100000000000000000000000);
    schedule.contributions.push(Contribution {
        id: "tick".into(),
        amount: dec!(0.00000001),
        purchase_budget: dec!(0.00000001),
        ..schedule.contributions[0].clone()
    });
    let error = replay(&market, &schedule, ReplaySettings::default()).unwrap_err();
    assert!(matches!(error, ReplayError::Arithmetic(_)));
    assert!(
        error.to_string().contains("summing ledger postings"),
        "{error}"
    );
}

#[test]
fn eight_place_formatter_matches_json() {
    for (asset, value, expected) in [
        (Asset::Usdt, Decimal::ZERO, "0.00000000"),
        (Asset::Usdt, dec!(-99.999952), "-99.99995200"),
        (Asset::Btc, dec!(0.0000000100), "0.00000001"),
        (
            Asset::Usdt,
            Decimal::MAX,
            "79228162514264337593543950335.00000000",
        ),
    ] {
        let formatted = format_eight_places(value).unwrap();
        assert_eq!(formatted, expected);
        let posting = Posting {
            asset,
            amount: value,
            balance_after: value,
            cause: PostingCause::Fill(EventId(1)),
        };
        let json = serde_json::to_value(posting).unwrap();
        assert_eq!(json["amount"], formatted);
        assert_eq!(json["balance_after"], formatted);
    }
}

#[test]
fn validation_explains_invalid_settings() {
    let (market, schedule) = walkthrough();
    let defaults = ReplaySettings::default();
    for (settings, expected) in [
        (
            ReplaySettings {
                fee_rate: dec!(-0.01),
                ..defaults
            },
            "fee_rate must be non-negative",
        ),
        (
            ReplaySettings {
                drawdown_threshold: dec!(1.01),
                ..defaults
            },
            "drawdown_threshold must be between zero and one",
        ),
    ] {
        let error = replay(&market, &schedule, settings).unwrap_err();
        assert_eq!(error.to_string(), expected);
    }
}

#[test]
fn gaps_preserve_pending_orders_and_peak_observation_without_eligible_purchases() {
    let (mut market, mut schedule) = walkthrough();
    market.candles[2].open_time = time("2026-01-03T12:00:00Z");
    schedule.contributions[0].time = time("2026-01-02T12:00:00Z");
    let mut second = schedule.contributions[0].clone();
    second.id = "c2".into();
    second.time = time("2026-01-03T06:00:00Z");
    schedule.contributions.push(second);
    let result = run(&market, &schedule);
    for strategy in [StrategyId::Scheduled, StrategyId::Drawdown] {
        let fills = fills(&result, strategy);
        assert_eq!(fills.len(), 1);
        assert_eq!(
            fill_details(&result, fills[0]),
            ("c1".into(), market.candles[2].open_time, AT_C_OPEN)
        );
    }
    assert!(matches!(
        result.portfolios[1].summary.planned_purchases[1].outcome,
        PurchaseOutcome::WaitingAtEndOfReplay {
            last_decision_id: Some(_)
        }
    ));
}
