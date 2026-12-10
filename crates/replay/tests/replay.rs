#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::arithmetic_side_effects
)]

use std::collections::BTreeSet;

use jiff::Timestamp;
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use serde_json::{Value, json};
use trellis_replay::{
    Asset, Candle, CandleFile, Contribution, ContributionFile, DecisionAction, Event, EventId,
    EventKind, PortfolioSummary, Posting, PostingCause, PurchaseOutcome, RejectionReason,
    ReplayError, ReplayResult, ReplaySettings, StrategyId, format_eight_places, replay,
};

fn time(value: &str) -> Timestamp {
    value.parse().unwrap()
}

fn candle(label: &str, day: u32, open: Decimal, close: Decimal) -> Candle {
    Candle {
        label: Some(label.into()),
        open_time: time(&format!("2026-01-{day:02}T00:00:00Z")),
        close_time: time(&format!("2026-01-{:02}T00:00:00Z", day + 1)),
        open,
        close,
    }
}

fn walkthrough() -> (CandleFile, ContributionFile) {
    (
        CandleFile {
            label: "Walkthrough candles".into(),
            source: "synthetic".into(),
            instrument: "BTC/USDT".into(),
            candles: vec![
                candle("A", 1, dec!(10000), dec!(10000)),
                candle("B", 2, dec!(10000), dec!(9000)),
                candle("C", 3, dec!(9200), dec!(12000)),
            ],
        },
        ContributionFile {
            label: "Walkthrough contributions".into(),
            currency: "USDT".into(),
            contributions: vec![Contribution {
                id: "c1".into(),
                time: time("2026-01-01T00:00:00Z"),
                amount: dec!(110),
                purchase_budget: dec!(100),
            }],
        },
    )
}

fn run(candles: &CandleFile, contributions: &ContributionFile) -> ReplayResult {
    replay(candles, contributions, ReplaySettings::default()).unwrap()
}

fn event(result: &ReplayResult, id: EventId) -> &Event {
    let event = &result.events[id.0 - 1];
    assert_eq!(event.id, id);
    event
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

fn assert_fill(
    result: &ReplayResult,
    fill: &Event,
    contribution_id: &str,
    time: Timestamp,
    expected: [Decimal; 4],
) {
    let EventKind::Fill {
        purchase,
        decision_id,
        candle_opened_id,
        price,
        quantity,
        purchase_cost,
        fee_id,
        posting_ids,
    } = &fill.kind
    else {
        panic!("expected a fill");
    };
    let fee = event(result, *fee_id);
    let EventKind::Fee {
        fill_id,
        posting_id,
        amount,
        currency,
    } = fee.kind
    else {
        panic!("expected a fee");
    };
    assert_eq!([*price, *quantity, *purchase_cost, amount], expected);
    assert_eq!(fill.time, time);
    assert_eq!(fee.time, time);
    assert_eq!(fee.portfolio, fill.portfolio);
    assert_eq!(fill_id, fill.id);
    assert_eq!(currency, Asset::Usdt);
    assert_eq!(posting_id, posting_ids[2]);
    assert_eq!(purchase.contribution_id, contribution_id);
    assert!(matches!(
        &event(result, purchase.contribution_event_id).kind,
        EventKind::ContributionCredited { contribution_id: source_id, planned_purchase_id, .. }
            if source_id == contribution_id && *planned_purchase_id == purchase.planned_purchase_id
    ));
    assert!(matches!(
        &event(result, *decision_id).kind,
        EventKind::Decision { purchase: decision_purchase, action: DecisionAction::Buy, .. }
            if decision_purchase == purchase
    ));
    assert!(matches!(
        event(result, *candle_opened_id).kind,
        EventKind::CandleOpened { open, .. } if open == *price
    ));
    for (posting_id, asset, amount, cause) in [
        (
            posting_ids[0],
            Asset::Usdt,
            -*purchase_cost,
            PostingCause::Fill(fill.id),
        ),
        (
            posting_ids[1],
            Asset::Btc,
            *quantity,
            PostingCause::Fill(fill.id),
        ),
        (
            posting_ids[2],
            Asset::Usdt,
            -amount,
            PostingCause::Fee(*fee_id),
        ),
    ] {
        assert!(matches!(
            &event(result, posting_id).kind,
            EventKind::Posting { posting }
                if (posting.asset, posting.amount, posting.cause) == (asset, amount, cause)
        ));
    }
}

fn assert_summary(summary: &PortfolioSummary, cash: Decimal, btc: Decimal, equity: Decimal) {
    assert_eq!(
        (summary.cash, summary.btc, summary.equity),
        (cash, btc, equity)
    );
}

const AT_B_OPEN: [Decimal; 4] = [
    dec!(10000),
    dec!(0.01000000),
    dec!(100.00000000),
    dec!(1.00000000),
];
const AT_C_OPEN: [Decimal; 4] = [
    dec!(9200),
    dec!(0.01086956),
    dec!(99.99995200),
    dec!(0.99999952),
];

#[test]
fn walkthrough_explains_both_decisions_and_reconciles_exact_values() {
    let (market, schedule) = walkthrough();
    let result = run(&market, &schedule);
    let [scheduled, drawdown] = &result.portfolios;
    assert_eq!(scheduled.strategy, StrategyId::Scheduled);
    assert_eq!(drawdown.strategy, StrategyId::Drawdown);
    assert_eq!(scheduled.summary.total_contributed, dec!(110));
    assert_eq!(scheduled.summary.total_fees, dec!(1));
    assert_summary(&scheduled.summary, dec!(9), dec!(0.01), dec!(129));

    let scheduled_decisions = decisions(&result, StrategyId::Scheduled);
    assert_eq!(scheduled_decisions.len(), 1);
    assert_eq!(scheduled_decisions[0].time, market.candles[0].close_time);
    assert!(matches!(scheduled_decisions[0].kind, EventKind::Decision {
        action: DecisionAction::Buy, observed_close, ..
    } if observed_close == dec!(10000)));
    let scheduled_fills = fills(&result, StrategyId::Scheduled);
    assert_eq!(scheduled_fills.len(), 1);
    assert_fill(
        &result,
        scheduled_fills[0],
        "c1",
        market.candles[1].open_time,
        AT_B_OPEN,
    );

    let drawdown_decisions = decisions(&result, StrategyId::Drawdown);
    assert_eq!(drawdown_decisions.len(), 2);
    for (index, action, observed, expected_drawdown) in [
        (0, DecisionAction::Wait, dec!(10000), dec!(0)),
        (1, DecisionAction::Buy, dec!(9000), dec!(0.10)),
    ] {
        assert_eq!(
            drawdown_decisions[index].time,
            market.candles[index].close_time
        );
        let EventKind::Decision {
            action: actual,
            reason,
            observed_close,
            drawdown: Some(why),
            ..
        } = &drawdown_decisions[index].kind
        else {
            panic!("expected a drawdown decision");
        };
        assert_eq!((*actual, *observed_close), (action, observed));
        assert_eq!(
            (why.peak, why.drawdown, why.threshold, why.trigger_price),
            (dec!(10000), expected_drawdown, dec!(0.10), dec!(9000))
        );
        assert_ne!(*reason, "");
    }
    let drawdown_fills = fills(&result, StrategyId::Drawdown);
    assert_eq!(drawdown_fills.len(), 1);
    assert_fill(
        &result,
        drawdown_fills[0],
        "c1",
        market.candles[2].open_time,
        AT_C_OPEN,
    );
    assert_eq!(drawdown.summary.total_contributed, dec!(110));
    assert_eq!(drawdown.summary.total_fees, dec!(0.99999952));
    assert_eq!(drawdown.summary.btc_value, dec!(130.43472000));
    assert_eq!(drawdown.summary.final_close_price, dec!(12000));
    assert_eq!(
        drawdown.summary.final_close_time,
        market.candles[2].close_time
    );
    assert_summary(
        &drawdown.summary,
        dec!(9.00004848),
        dec!(0.01086956),
        dec!(139.43476848),
    );
}

#[test]
fn drawdown_stays_in_cash_above_the_trigger() {
    let (mut market, schedule) = walkthrough();
    market.candles[1].close = dec!(9500);
    market.candles[2].open = dec!(9600);
    let result = run(&market, &schedule);
    let summary = &result.portfolios[1].summary;
    assert_summary(summary, dec!(110), Decimal::ZERO, dec!(110));
    assert_eq!(summary.total_fees, Decimal::ZERO);
    let decisions = decisions(&result, StrategyId::Drawdown);
    assert_eq!(decisions.len(), 3);
    assert_eq!(
        summary.planned_purchases[0].outcome,
        PurchaseOutcome::WaitingAtEndOfReplay {
            last_decision_id: Some(decisions[2].id)
        }
    );
    assert!(decisions.iter().all(|event| matches!(
        event.kind,
        EventKind::Decision {
            action: DecisionAction::Wait,
            ..
        }
    )));
}

#[test]
fn drawdown_boundary_compares_unrounded_prices() {
    for (close, expected) in [
        (dec!(9001), DecisionAction::Wait),
        (dec!(9000.00000001), DecisionAction::Wait),
        (dec!(9000), DecisionAction::Buy),
    ] {
        let (mut market, schedule) = walkthrough();
        market.candles[1].close = close;
        let result = run(&market, &schedule);
        assert!(matches!(
            decisions(&result, StrategyId::Drawdown)[1].kind,
            EventKind::Decision { action, observed_close, .. }
                if action == expected && observed_close == close
        ));
    }
}

#[test]
fn final_close_buy_is_unfilled_and_scheduled_marks_at_that_close() {
    let (mut market, schedule) = walkthrough();
    market.candles[1].close = dec!(9500);
    market.candles[2].open = dec!(9600);
    market.candles[2].close = dec!(9000);
    let result = run(&market, &schedule);
    let drawdown = &result.portfolios[1].summary;
    assert_summary(drawdown, dec!(110), Decimal::ZERO, dec!(110));
    assert_eq!(drawdown.total_fees, Decimal::ZERO);
    let PurchaseOutcome::UnfilledAtEndOfReplay {
        decision_id,
        unfilled_id,
    } = drawdown.planned_purchases[0].outcome
    else {
        panic!("expected an unfilled purchase");
    };
    assert_eq!(
        event(&result, decision_id).time,
        market.candles[2].close_time
    );
    assert!(
        matches!(event(&result, decision_id).kind, EventKind::Decision {
        action: DecisionAction::Buy, observed_close, ..
    } if observed_close == dec!(9000))
    );
    assert!(
        matches!(event(&result, unfilled_id).kind, EventKind::PurchaseUnfilled {
        decision_id: linked, ..
    } if linked == decision_id)
    );
    assert_eq!(fills(&result, StrategyId::Drawdown), Vec::<&Event>::new());
    assert_summary(&result.portfolios[0].summary, dec!(9), dec!(0.01), dec!(99));
    assert_fill(
        &result,
        fills(&result, StrategyId::Scheduled)[0],
        "c1",
        market.candles[1].open_time,
        AT_B_OPEN,
    );
}

#[test]
fn insufficient_funds_rejects_both_purchases_without_posting_or_retrying() {
    let (market, mut schedule) = walkthrough();
    schedule.contributions[0].amount = dec!(100);
    let result = run(&market, &schedule);
    for (portfolio, signal, open, required) in [
        (&result.portfolios[0], 0, 1, dec!(101.00000000)),
        (&result.portfolios[1], 1, 2, dec!(100.99995152)),
    ] {
        assert_summary(&portfolio.summary, dec!(100), Decimal::ZERO, dec!(100));
        assert_eq!(portfolio.summary.total_fees, Decimal::ZERO);
        let PurchaseOutcome::Rejected {
            decision_id,
            rejection_id,
        } = portfolio.summary.planned_purchases[0].outcome
        else {
            panic!("expected a rejected purchase");
        };
        assert!(matches!(
            event(&result, decision_id).kind,
            EventKind::Decision {
                action: DecisionAction::Buy,
                ..
            }
        ));
        assert_eq!(
            event(&result, decision_id).time,
            market.candles[signal].close_time
        );
        let rejected = event(&result, rejection_id);
        assert_eq!(rejected.time, market.candles[open].open_time);
        assert!(matches!(rejected.kind, EventKind::PurchaseRejected {
            decision_id: linked, reason: RejectionReason::InsufficientFunds,
            required: actual, available, ..
        } if linked == decision_id && actual == required && available == dec!(100)));
        assert_eq!(
            decisions(&result, portfolio.strategy).last().unwrap().id,
            decision_id
        );
    }
    for event in &result.events {
        match &event.kind {
            EventKind::Fill { .. } | EventKind::Fee { .. } => panic!("rejection booked a trade"),
            EventKind::Posting { posting } => {
                assert!(matches!(posting.cause, PostingCause::Contribution(_)));
            }
            _ => {}
        }
    }
}

#[test]
fn future_open_changes_the_drawdown_fill_only_after_b_close() {
    let (mut market, schedule) = walkthrough();
    let original = run(&market, &schedule);
    market.candles[2].open = dec!(9400);
    let changed = run(&market, &schedule);
    let c_open_index = original
        .events
        .iter()
        .position(
            |event| matches!(&event.kind, EventKind::CandleOpened { candle, .. } if candle == "C"),
        )
        .unwrap();
    assert_eq!(
        original.events[..c_open_index],
        changed.events[..c_open_index]
    );
    assert_eq!(original.portfolios[0], changed.portfolios[0]);
    assert_eq!(changed.portfolios[0].summary.equity, dec!(129));
    assert_fill(
        &changed,
        fills(&changed, StrategyId::Drawdown)[0],
        "c1",
        market.candles[2].open_time,
        [
            dec!(9400),
            dec!(0.01063829),
            dec!(99.99992600),
            dec!(0.99999926),
        ],
    );
    assert_summary(
        &changed.portfolios[1].summary,
        dec!(9.00007474),
        dec!(0.01063829),
        dec!(136.65955474),
    );
}

#[test]
fn two_purchases_keep_schedule_order_when_credited_at_the_same_time() {
    let (market, mut schedule) = walkthrough();
    let mut second = schedule.contributions[0].clone();
    second.id = "c2".into();
    schedule.contributions.push(second);
    let result = run(&market, &schedule);
    let [scheduled, drawdown] = &result.portfolios;
    for (portfolio, open_index, trade) in [(scheduled, 1, AT_B_OPEN), (drawdown, 2, AT_C_OPEN)] {
        let fills = fills(&result, portfolio.strategy);
        assert_eq!(fills.len(), 2);
        for (index, contribution_id) in ["c1", "c2"].into_iter().enumerate() {
            assert_fill(
                &result,
                fills[index],
                contribution_id,
                market.candles[open_index].open_time,
                trade,
            );
            assert!(matches!(portfolio.summary.planned_purchases[index].outcome,
                PurchaseOutcome::Filled { fill_id, .. } if fill_id == fills[index].id));
        }
        assert_eq!(portfolio.summary.total_contributed, dec!(220));
    }
    let drawdown_decisions = decisions(&result, StrategyId::Drawdown);
    assert_eq!(drawdown_decisions.len(), 4);
    for (decision, contribution_id) in drawdown_decisions[2..].iter().zip(["c1", "c2"]) {
        assert_eq!(decision.time, market.candles[1].close_time);
        assert!(matches!(&decision.kind, EventKind::Decision {
            purchase, action: DecisionAction::Buy, ..
        } if purchase.contribution_id == contribution_id));
    }
    assert_summary(&scheduled.summary, dec!(18), dec!(0.02), dec!(258));
    assert_summary(
        &drawdown.summary,
        dec!(18.00009696),
        dec!(0.02173912),
        dec!(278.86953696),
    );
}

#[test]
fn later_second_contribution_is_credited_chronologically_and_buys_when_eligible() {
    let (market, mut schedule) = walkthrough();
    let mut second = schedule.contributions[0].clone();
    second.id = "c2".into();
    second.time = time("2026-01-02T12:00:00Z");
    schedule.contributions.insert(0, second);
    let result = run(&market, &schedule);
    let drawdown_fills = fills(&result, StrategyId::Drawdown);
    assert_eq!(drawdown_fills.len(), 2);
    for (fill, id) in drawdown_fills.into_iter().zip(["c1", "c2"]) {
        assert_fill(&result, fill, id, market.candles[2].open_time, AT_C_OPEN);
    }
    let scheduled_fills = fills(&result, StrategyId::Scheduled);
    let scheduled_decisions = decisions(&result, StrategyId::Scheduled);
    assert_eq!((scheduled_fills.len(), scheduled_decisions.len()), (2, 2));
    assert_eq!(scheduled_decisions[1].time, market.candles[1].close_time);
    assert_fill(
        &result,
        scheduled_fills[0],
        "c1",
        market.candles[1].open_time,
        AT_B_OPEN,
    );
    assert_fill(
        &result,
        scheduled_fills[1],
        "c2",
        market.candles[2].open_time,
        AT_C_OPEN,
    );
    assert_summary(
        &result.portfolios[0].summary,
        dec!(18.00004848),
        dec!(0.02086956),
        dec!(268.43476848),
    );
    assert_summary(
        &result.portfolios[1].summary,
        dec!(18.00009696),
        dec!(0.02173912),
        dec!(278.86953696),
    );
}

#[test]
fn exercise_marks_scheduled_btc_at_11000() {
    let (mut market, schedule) = walkthrough();
    market.candles[2].close = dec!(11000);
    let result = run(&market, &schedule);
    assert_eq!(result.portfolios[0].summary.equity, dec!(119.00000000));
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
        assert_fill(
            &result,
            fills[0],
            "c1",
            market.candles[2].open_time,
            AT_C_OPEN,
        );
    }
    assert!(matches!(
        result.portfolios[1].summary.planned_purchases[1].outcome,
        PurchaseOutcome::WaitingAtEndOfReplay {
            last_decision_id: Some(_)
        }
    ));
}

#[test]
fn zero_sized_purchase_has_a_final_rejection() {
    let (mut market, schedule) = walkthrough();
    market.candles[1].open = dec!(10000000001);
    let result = run(&market, &schedule);
    let summary = &result.portfolios[0].summary;
    assert_summary(summary, dec!(110), Decimal::ZERO, dec!(110));
    let PurchaseOutcome::Rejected { rejection_id, .. } = summary.planned_purchases[0].outcome
    else {
        panic!("expected a rejection");
    };
    assert!(
        matches!(event(&result, rejection_id).kind, EventKind::PurchaseRejected {
        reason: RejectionReason::ZeroQuantity, required, available, ..
    } if required == Decimal::ZERO && available == dec!(110))
    );
    assert_eq!(fills(&result, StrategyId::Scheduled), Vec::<&Event>::new());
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
    assert_fill(
        &result,
        fills(&result, StrategyId::Scheduled)[0],
        "c1",
        market.candles[1].open_time,
        [
            dec!(2.5),
            dec!(0.00000001),
            dec!(0.00000003),
            dec!(0.00000002),
        ],
    );
    assert_eq!(
        result.portfolios[0].summary.total_contributed,
        dec!(0.00000005)
    );
    assert_eq!(result.portfolios[0].summary.cash, Decimal::ZERO);
    assert_eq!(result.settings.fee_rate, dec!(0.5));
}

#[test]
fn trace_has_contiguous_ids_and_reconciles_balances_from_postings() {
    let (market, schedule) = walkthrough();
    let result = run(&market, &schedule);
    let mut purchase_ids = BTreeSet::new();
    for (index, event) in result.events.iter().enumerate() {
        assert_eq!((event.seq, event.id), (index + 1, EventId(index + 1)));
        if let EventKind::ContributionCredited {
            planned_purchase_id,
            posting_id,
            amount,
            ..
        } = &event.kind
        {
            assert!(purchase_ids.insert(planned_purchase_id));
            assert!(matches!(
                &result.events[posting_id.0 - 1].kind,
                EventKind::Posting { posting }
                    if posting.cause == PostingCause::Contribution(event.id)
                        && posting.asset == Asset::Usdt && posting.amount == *amount
            ));
        }
    }
    assert!(
        result
            .events
            .windows(2)
            .all(|pair| pair[0].time <= pair[1].time)
    );
    for portfolio in &result.portfolios {
        let (mut cash, mut btc) = (Decimal::ZERO, Decimal::ZERO);
        for event in result
            .events
            .iter()
            .filter(|event| event.portfolio == Some(portfolio.strategy))
        {
            if let EventKind::Posting { posting } = &event.kind {
                let balance = match posting.asset {
                    Asset::Usdt => &mut cash,
                    Asset::Btc => &mut btc,
                };
                *balance += posting.amount;
                assert_eq!(*balance, posting.balance_after);
            }
        }
        let summary = &portfolio.summary;
        assert_eq!((cash, btc), (summary.cash, summary.btc));
        assert_eq!(summary.equity, cash + summary.btc_value);
    }
}

fn json_inputs() -> (Value, Value) {
    (
        json!({
            "label": "Walkthrough candles", "source": "synthetic", "instrument": "BTC/USDT",
            "candles": [
                {"label": "A", "open_time": "2026-01-01T00:00:00Z", "close_time": "2026-01-02T00:00:00Z", "open": "10000", "close": "10000"},
                {"label": "B", "open_time": "2026-01-02T00:00:00Z", "close_time": "2026-01-03T00:00:00Z", "open": "10000", "close": "9000"},
                {"open_time": "2026-01-03T00:00:00Z", "close_time": "2026-01-04T00:00:00Z", "open": "9200", "close": "12000"}
            ]
        }),
        json!({
            "label": "Walkthrough contributions", "currency": "USDT",
            "contributions": [{"id": "c1", "time": "2026-01-01T00:00:00Z", "amount": "110", "purchase_budget": "100"}]
        }),
    )
}

#[test]
fn json_inputs_and_result_round_trip_with_decimal_strings() {
    let (market, schedule) = json_inputs();
    let market = serde_json::from_value::<CandleFile>(market).unwrap();
    let schedule = serde_json::from_value::<ContributionFile>(schedule).unwrap();
    let result = run(&market, &schedule);
    let bytes = serde_json::to_vec_pretty(&result).unwrap();
    let json: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(json["schema"], "quant-trellis.replay.v1");
    assert_eq!(json["candle_label"], market.label);
    assert_eq!(json["contribution_label"], schedule.label);
    assert_eq!(json["source"], "synthetic");
    assert_eq!(json["instrument"], "BTC/USDT");
    assert_eq!(
        json["settings"],
        json!({
            "fee_rate": "0.01", "fee_currency": "USDT", "drawdown_threshold": "0.10",
            "btc_decimal_places": 8, "btc_rounding": "down", "usdt_decimal_places": 8,
            "usdt_rounding": "half up", "fill_timing": "next candle open",
            "sizing": "floor(purchase_budget / open) to 8 BTC places",
            "fee_basis": "fee_rate x rounded purchase_cost",
            "drawdown_peak": "highest close since replay start, including the current close",
            "valuation_price": "final candle close"
        })
    );
    let summary = &json["portfolios"][0]["summary"];
    assert_eq!(summary["cash"], "9.00000000");
    assert_eq!(summary["btc"], "0.01000000");
    assert_eq!(summary["total_fees"], "1.00000000");
    assert_eq!(summary["equity"], "129.00000000");
    assert_eq!(summary["final_close_price"], "12000");
    assert_eq!(summary["planned_purchases"][0]["outcome"], "filled");
    let events = json["events"].as_array().unwrap();
    assert!(
        events
            .iter()
            .any(|event| event["kind"] == "candle_opened" && event["candle"] == "2")
    );
    for event in events {
        for field in [
            "amount",
            "purchase_budget",
            "quantity",
            "purchase_cost",
            "balance_after",
            "drawdown",
            "required",
            "available",
        ] {
            if let Some(value) = event.get(field) {
                let string = value.as_str().unwrap();
                let (whole, fractional) = string.trim_start_matches('-').split_once('.').unwrap();
                assert!(!whole.is_empty() && whole.bytes().all(|byte| byte.is_ascii_digit()));
                assert_eq!(fractional.len(), 8);
                assert!(fractional.bytes().all(|byte| byte.is_ascii_digit()));
            }
        }
    }
    let drawdown_fill = events
        .iter()
        .find(|event| event["kind"] == "fill" && event["portfolio"] == "drawdown")
        .unwrap();
    assert_eq!(drawdown_fill["price"], "9200");
    assert_eq!(drawdown_fill["quantity"], "0.01086956");
    assert_eq!(drawdown_fill["purchase_cost"], "99.99995200");
    let fee = &events[drawdown_fill["fee_id"]
        .as_u64()
        .map(usize::try_from)
        .unwrap()
        .unwrap()
        - 1];
    let fee_posting = &events[fee["posting_id"]
        .as_u64()
        .map(usize::try_from)
        .unwrap()
        .unwrap()
        - 1];
    assert_eq!(fee["fill_id"], drawdown_fill["id"]);
    assert_eq!(fee["amount"], "0.99999952");
    assert_eq!(fee_posting["cause"], "fee");
    assert_eq!(fee_posting["cause_id"], fee["id"]);
    assert_eq!(fee_posting["amount"], "-0.99999952");
    assert_eq!(fee_posting["balance_after"], "9.00004848");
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
fn repeated_runs_serialize_to_identical_bytes() {
    let (market, schedule) = walkthrough();
    let render = || serde_json::to_vec_pretty(&run(&market, &schedule)).unwrap();
    assert_eq!(render(), render());
}

#[test]
fn a_fraction_below_one_satoshi_rounds_down() {
    let (mut market, mut schedule) = walkthrough();
    schedule.contributions[0].purchase_budget = dec!(9.99999999);
    market.candles[1].open = dec!(1000000000);
    let result = run(&market, &schedule);
    assert_eq!(fills(&result, StrategyId::Scheduled), Vec::<&Event>::new());
    assert!(matches!(
        &matching_events(&result, StrategyId::Scheduled, |kind| matches!(
            kind,
            EventKind::PurchaseRejected { .. }
        ))[0]
            .kind,
        EventKind::PurchaseRejected {
            reason: RejectionReason::ZeroQuantity,
            ..
        }
    ));
}

#[test]
fn a_cost_just_below_a_half_tick_rounds_to_the_lower_tick() {
    let (mut market, mut schedule) = walkthrough();
    market.candles[1].open = dec!(2.49999999);
    schedule.contributions[0].purchase_budget = dec!(0.00000003);
    let result = run(&market, &schedule);
    assert_fill(
        &result,
        fills(&result, StrategyId::Scheduled)[0],
        "c1",
        market.candles[1].open_time,
        [
            market.candles[1].open,
            dec!(0.00000001),
            dec!(0.00000002),
            Decimal::ZERO,
        ],
    );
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
fn finished_purchases_allow_exact_equity_at_a_large_final_close() {
    let (market, schedule) = large_final_close();
    let result = run(&market, &schedule);
    let json = serde_json::to_value(&result).unwrap();
    for (index, portfolio) in result.portfolios.iter().enumerate() {
        assert_summary(
            &portfolio.summary,
            Decimal::ZERO,
            Decimal::ONE,
            market.candles[2].close,
        );
        assert_eq!(
            json["portfolios"][index]["summary"]["equity"],
            "100000000000000000000.00000001"
        );
        assert!(
            decisions(&result, portfolio.strategy)
                .iter()
                .all(|event| event.time < market.candles[2].close_time)
        );
    }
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
fn drawdown_serializes_the_exact_trigger_even_beyond_eight_places() {
    let (mut market, schedule) = walkthrough();
    market.candles[0].close = dec!(1.00000001);
    market.candles[1].close = dec!(0.90000001);
    let result = run(&market, &schedule);
    let decision = decisions(&result, StrategyId::Drawdown)[1];
    assert!(matches!(
        decision.kind,
        EventKind::Decision {
            action: DecisionAction::Wait,
            ..
        }
    ));
    let json = serde_json::to_value(decision).unwrap();
    assert_eq!(json["trigger_price"], "0.9000000090");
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
        "candle 2: open must have at most 8 decimal places"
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
fn large_deposit_serializes_all_digits_and_eight_places() {
    let (mut market, mut schedule) = walkthrough();
    market.candles.truncate(1);
    schedule.contributions[0].amount = dec!(100000000000000000000000);
    let json: Value =
        serde_json::from_str(&serde_json::to_string(&run(&market, &schedule)).unwrap()).unwrap();
    let expected = "100000000000000000000000.00000000";
    assert_eq!(json["events"][0]["amount"], expected);
    assert_eq!(json["events"][1]["balance_after"], expected);
    assert_eq!(json["portfolios"][0]["summary"]["cash"], expected);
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
fn eight_place_formatter_rejects_inexact_values() {
    assert_eq!(format_eight_places(dec!(0.000000001)), None);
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
fn displayed_drawdown_agrees_with_the_decision_at_the_threshold() {
    for (close, amount, action) in [
        (dec!(90000.0001), "0.09999999", DecisionAction::Wait),
        (dec!(90000), "0.10000000", DecisionAction::Buy),
        (dec!(89999.9999), "0.10000000", DecisionAction::Buy),
    ] {
        let (mut market, schedule) = walkthrough();
        market.candles[0].close = dec!(100000);
        market.candles[1].close = close;
        let result = run(&market, &schedule);
        let decision = decisions(&result, StrategyId::Drawdown)[1];
        assert!(
            matches!(decision.kind, EventKind::Decision { action: actual, .. } if actual == action)
        );
        assert_eq!(serde_json::to_value(decision).unwrap()["drawdown"], amount);
    }
}

#[test]
fn rejected_purchases_show_the_attempted_quantity_cost_and_fee() {
    let (market, mut schedule) = walkthrough();
    schedule.contributions[0].amount = dec!(100);
    let result = run(&market, &schedule);
    for (portfolio, [_, quantity, cost, fee]) in [
        (StrategyId::Scheduled, AT_B_OPEN),
        (StrategyId::Drawdown, AT_C_OPEN),
    ] {
        let rejections = matching_events(&result, portfolio, |kind| {
            matches!(kind, EventKind::PurchaseRejected { .. })
        });
        let json = serde_json::to_value(rejections[0]).unwrap();
        for (field, value) in [
            ("quantity", quantity),
            ("purchase_cost", cost),
            ("fee", fee),
        ] {
            assert_eq!(json[field], format!("{value:.8}"));
        }
    }
    let (mut market, schedule) = walkthrough();
    market.candles[1].open = dec!(10000000001);
    let result = run(&market, &schedule);
    let rejections = matching_events(&result, StrategyId::Scheduled, |kind| {
        matches!(kind, EventKind::PurchaseRejected { .. })
    });
    let json = serde_json::to_value(rejections[0]).unwrap();
    for field in ["quantity", "purchase_cost", "fee", "required"] {
        assert_eq!(json[field], "0.00000000");
    }
}

#[test]
fn scheduled_description_distinguishes_the_signal_and_fill_times() {
    let (market, schedule) = walkthrough();
    let result = run(&market, &schedule);
    let description = result.portfolios[0].description;
    assert!(description.contains("Request a buy at the first eligible candle close"));
    assert!(description.contains("next open"));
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
