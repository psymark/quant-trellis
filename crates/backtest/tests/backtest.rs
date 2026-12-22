#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::arithmetic_side_effects
)]

use std::collections::VecDeque;

use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use serde_json::{Value, json};
use trellis_backtest::{
    BacktestError, BacktestInputs, BacktestResult, CandleFile, Context, Decision, DepositFile,
    Drawdown, DrawdownSettings, Period, Scheduled, ScheduledSettings, Strategy, StrategyRun,
    backtest,
};

fn fixture() -> (CandleFile, DepositFile) {
    let market = include_str!("../../../fixtures/programmable-backtest/candles.json");
    let schedule = include_str!("../../../fixtures/programmable-backtest/deposits.json");
    (
        serde_json::from_str(market).unwrap(),
        serde_json::from_str(schedule).unwrap(),
    )
}

fn buy(value: &str) -> Decision {
    Decision::Buy {
        requested_notional_usdt: value.into(),
        reason: "Enter".into(),
    }
}

fn sell(value: &str) -> Decision {
    Decision::Sell {
        quantity_btc: value.into(),
        reason: "Exit".into(),
    }
}

fn hold() -> Decision {
    Decision::Hold {
        reason: "Wait".into(),
    }
}

#[derive(Default)]
struct Script {
    decisions: VecDeque<Decision>,
    contexts: Vec<Value>,
}

impl Strategy for Script {
    fn on_close(&mut self, context: &Context<'_>) -> Result<Decision, String> {
        self.contexts
            .push(serde_json::to_value(context).map_err(|error| error.to_string())?);
        Ok(self.decisions.pop_front().unwrap_or_else(hold))
    }
}

fn scripted<const N: usize>(
    market: &CandleFile,
    schedule: &DepositFile,
    fee_rate: Decimal,
    decisions: [Decision; N],
) -> (Value, Vec<Value>) {
    let mut script = Script {
        decisions: decisions.into(),
        ..Script::default()
    };
    let result = backtest(
        market,
        schedule,
        fee_rate,
        vec![StrategyRun {
            portfolio: "scripted",
            strategy: &mut script,
        }],
    )
    .unwrap();
    assert!(script.decisions.is_empty());
    (serde_json::to_value(result).unwrap(), script.contexts)
}

fn events<'a>(result: &'a Value, kind: &str) -> Vec<&'a Value> {
    result["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| event["kind"] == kind)
        .collect()
}

fn linked<'a>(result: &'a Value, parent: &Value, link: &str) -> &'a Value {
    let id = parent[link].as_u64().unwrap();
    let event = &result["events"][usize::try_from(id - 1).unwrap()];
    assert_eq!(event["id"], id);
    event
}

fn number(value: &Value) -> Decimal {
    value.as_str().unwrap().parse().unwrap()
}

fn verify_ledger_entry(result: &Value, event: &Value, link: &str, asset: &str, amount: &str) {
    let ledger_entry = linked(result, event, link);
    assert_eq!(ledger_entry["kind"], "ledger_entry");
    assert_eq!(ledger_entry["cause_id"], event["id"]);
    assert_eq!(ledger_entry["asset"], asset);
    assert_eq!(ledger_entry["amount"], amount);
    assert_eq!(ledger_entry["portfolio"], event["portfolio"]);
    assert_eq!(ledger_entry["time"], event["time"]);
}

#[test]
fn worked_strategy_reconciles_fills_and_ledger_entries_to_the_final_summary() {
    let (market, schedule) = fixture();
    let (result, contexts) = scripted(
        &market,
        &schedule,
        dec!(0.01),
        [buy("100"), buy("50"), sell("0.004"), hold()],
    );

    let trace = result["events"].as_array().unwrap();
    for (index, event) in trace.iter().enumerate() {
        assert_eq!(event["id"], index + 1);
    }
    assert!(trace.windows(2).all(|pair| {
        let time = |event: &Value| {
            event["time"]
                .as_str()
                .unwrap()
                .parse::<jiff::Timestamp>()
                .unwrap()
        };
        time(&pair[0]) <= time(&pair[1])
    }));

    let deposits = events(&result, "deposit");
    assert_eq!(deposits.len(), 1);
    assert_eq!(deposits[0]["deposit_id"], "d1");
    verify_ledger_entry(
        &result,
        deposits[0],
        "ledger_entry_id",
        "USDT",
        "250.00000000",
    );

    let decisions = events(&result, "decision");
    assert_eq!(
        decisions
            .iter()
            .map(|decision| decision["action"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["buy", "buy", "sell", "hold"],
    );
    for (index, decision) in decisions.iter().enumerate() {
        assert_eq!(
            linked(&result, decision, "candle_close_id")["candle_index"],
            index
        );
    }
    assert_eq!(decisions[0]["requested_notional_usdt"], "100");
    assert_eq!(decisions[2]["quantity_btc"], "0.004");

    verify_staged_fills(&result, &decisions);

    let ledger_entries = events(&result, "ledger_entry");
    assert_eq!(ledger_entries.len(), 10);
    let mut position_usdt = Decimal::ZERO;
    let mut position_btc = Decimal::ZERO;
    for ledger_entry in ledger_entries {
        let position = if ledger_entry["asset"] == "USDT" {
            &mut position_usdt
        } else {
            &mut position_btc
        };
        *position += number(&ledger_entry["amount"]);
        assert_eq!(*position, number(&ledger_entry["position_after"]));
    }
    assert_eq!(position_usdt, dec!(146.02002424));
    assert_eq!(position_btc, dec!(0.01143478));
    assert_eq!(
        result["portfolios"][0],
        json!({
            "portfolio": "scripted",
            "summary": {
                "position_usdt": "146.02002424",
                "position_btc": "0.01143478",
                "btc_position_value_usdt": "125.78258000",
                "equity_usdt": "271.80260424",
                "total_deposited_usdt": "250.00000000",
                "total_fees_usdt": "1.97999976"
            },
            // The deposit arrives at the first close, so three candles are funded.
            "performance": {
                "time_weighted_return": "0.08721042",
                "max_portfolio_drawdown": "0.04400000",
                "average_buy_price_usdt": "9718.30994676",
                "average_cash_share": "0.50926980"
            }
        })
    );

    verify_staged_contexts(&contexts);
}

fn verify_staged_contexts(contexts: &[Value]) {
    assert_eq!(contexts.len(), 4);
    assert_eq!(
        contexts[0]["portfolio"],
        json!({"position_usdt": "250", "position_btc": "0"})
    );
    assert_eq!(contexts[0]["previous_order"], Value::Null);
    assert_eq!(contexts[0]["candle"]["close_time"], "2026-01-02T00:00:00Z");
    assert_eq!(contexts[0]["candle"]["volume"], "12.5");
    assert_eq!(contexts[0]["candle"]["high"], "10500");
    assert_eq!(
        contexts[1]["portfolio"],
        json!({"position_usdt": "149", "position_btc": "0.01"})
    );
    assert_eq!(
        contexts[1]["previous_order"],
        json!({
            "status": "filled", "side": "buy", "price": "10000", "quantity_btc": "0.01",
            "gross_notional_usdt": "100", "fee_usdt": "1"
        })
    );
    assert_eq!(
        contexts[2]["portfolio"],
        json!({"position_usdt": "98.50002424", "position_btc": "0.01543478"})
    );
    assert_eq!(
        contexts[3]["portfolio"],
        json!({"position_usdt": "146.02002424", "position_btc": "0.01143478"})
    );
    assert_eq!(contexts[3]["previous_order"]["side"], "sell");
}

fn verify_staged_fills(result: &Value, decisions: &[&Value]) {
    let fills = events(result, "fill");
    assert_eq!(fills.len(), 3);
    assert_eq!(events(result, "fee").len(), 3);
    for (
        index,
        (side, price, quantity, gross_notional, fee, btc_change, usdt_change, fee_change),
    ) in [
        (
            "buy",
            "10000",
            "0.01000000",
            "100.00000000",
            "1.00000000",
            "0.01000000",
            "-100.00000000",
            "-1.00000000",
        ),
        (
            "buy",
            "9200",
            "0.00543478",
            "49.99997600",
            "0.49999976",
            "0.00543478",
            "-49.99997600",
            "-0.49999976",
        ),
        (
            "sell",
            "12000",
            "0.00400000",
            "48.00000000",
            "0.48000000",
            "-0.00400000",
            "48.00000000",
            "-0.48000000",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let fill = fills[index];
        assert_eq!(fill["side"], side);
        assert_eq!(fill["price"], price);
        assert_eq!(fill["quantity_btc"], quantity);
        assert_eq!(fill["gross_notional_usdt"], gross_notional);
        assert_eq!(linked(result, fill, "decision_id"), decisions[index]);
        assert_eq!(
            linked(result, fill, "candle_open_id")["candle_index"],
            index + 1
        );
        verify_ledger_entry(result, fill, "usdt_ledger_entry_id", "USDT", usdt_change);
        verify_ledger_entry(result, fill, "btc_ledger_entry_id", "BTC", btc_change);
        let fee_event = linked(result, fill, "fee_id");
        assert_eq!(fee_event["fill_id"], fill["id"]);
        assert_eq!(fee_event["amount"], fee);
        assert_eq!(fee_event["asset"], "USDT");
        verify_ledger_entry(result, fee_event, "ledger_entry_id", "USDT", fee_change);
    }
}

#[test]
fn rejections_and_the_final_unfilled_sell_emit_no_fee_or_ledger_entries() {
    let (mut market, mut schedule) = fixture();
    schedule.deposits[0].amount = dec!(100);
    market.candles[2].open = dec!(10000);
    let (result, contexts) = scripted(
        &market,
        &schedule,
        dec!(0.01),
        [buy("100"), buy("0.00009999"), hold(), sell("0.01")],
    );
    let rejected = events(&result, "rejection");
    assert_eq!(rejected.len(), 2);
    assert_eq!(rejected[0]["reason"], "insufficient_usdt");
    assert_eq!(rejected[0]["required"], "101.00000000");
    assert_eq!(rejected[0]["available"], "100.00000000");
    assert_eq!(rejected[0]["asset"], "USDT");
    assert_eq!(rejected[1]["reason"], "zero_quantity");
    assert_eq!(rejected[1]["quantity_btc"], "0.00000000");
    let unfilled = events(&result, "unfilled");
    assert_eq!(unfilled.len(), 1);
    assert_eq!(unfilled[0]["side"], "sell");
    assert_eq!(
        linked(&result, unfilled[0], "decision_id")["action"],
        "sell"
    );
    assert_eq!(events(&result, "fee"), [] as [&Value; 0]);
    assert_eq!(events(&result, "fill"), [] as [&Value; 0]);
    assert_eq!(events(&result, "ledger_entry").len(), 1);
    assert_eq!(
        contexts[1]["previous_order"],
        json!({
            "status": "rejected", "side": "buy", "reason": "insufficient_usdt"
        })
    );
    assert_eq!(contexts[2]["previous_order"]["reason"], "zero_quantity");
    assert_eq!(contexts[3]["previous_order"], Value::Null);
    assert_eq!(
        result["portfolios"][0]["summary"]["position_usdt"],
        "100.00000000"
    );

    schedule.deposits[0].amount = dec!(101);
    let (result, _) = scripted(
        &market,
        &schedule,
        dec!(0.01),
        [buy("100"), sell("0.01000001")],
    );
    let rejected = events(&result, "rejection");
    assert_eq!(rejected.len(), 1);
    assert_eq!(rejected[0]["reason"], "insufficient_btc");
    assert_eq!(rejected[0]["asset"], "BTC");
    assert_eq!(rejected[0]["required"], "0.01000001");
    assert_eq!(rejected[0]["available"], "0.01000000");
    assert_eq!(
        linked(&result, rejected[0], "candle_open_id")["candle_index"],
        2
    );
    assert_eq!(
        linked(&result, rejected[0], "decision_id")["action"],
        "sell"
    );
    assert_eq!(events(&result, "fee").len(), 1);
    assert_eq!(events(&result, "ledger_entry").len(), 4);
    assert_eq!(
        result["portfolios"][0]["summary"]["position_btc"],
        "0.01000000"
    );
}

#[test]
fn satoshi_sale_rounds_gross_notional_before_fees_and_rejects_zero_gross_notional() {
    let (mut market, mut schedule) = fixture();
    schedule.deposits[0].amount = dec!(0.00000003);
    for candle in &mut market.candles {
        candle.open = dec!(1.50);
        candle.close = dec!(1.50);
        candle.high = dec!(1.50);
        candle.low = dec!(0.49);
    }
    let decisions = || [buy("0.00000002"), sell("0.00000001")];
    let (result, _) = scripted(&market, &schedule, dec!(0.25), decisions());
    let fills = events(&result, "fill");
    assert_eq!(fills[1]["gross_notional_usdt"], "0.00000002");
    assert_eq!(linked(&result, fills[1], "fee_id")["amount"], "0.00000001");
    assert_eq!(
        result["portfolios"][0]["summary"]["position_usdt"],
        "0.00000001"
    );
    assert_eq!(
        result["portfolios"][0]["summary"]["position_btc"],
        "0.00000000"
    );

    market.candles[2].open = dec!(0.49);
    let (result, _) = scripted(&market, &schedule, dec!(0.25), decisions());
    assert_eq!(
        events(&result, "rejection")[0]["reason"],
        "zero_gross_notional"
    );
    assert_eq!(events(&result, "fill").len(), 1);
    assert_eq!(events(&result, "fee").len(), 1);
    assert_eq!(events(&result, "ledger_entry").len(), 4);
}

#[test]
fn deposits_are_credited_in_time_and_file_order_before_close_and_open() {
    let (market, mut schedule) = fixture();
    schedule.deposits = serde_json::from_value(json!([
        {"id":"second-in-file-tie", "time":"2026-01-02T00:00:00Z", "amount":"50"},
        {"id":"before-market", "time":"2025-12-31T23:00:00Z", "amount":"1"},
        {"id":"inside-candle", "time":"2026-01-02T12:00:00Z", "amount":"10"},
        {"id":"last-in-file-tie", "time":"2026-01-02T00:00:00Z", "amount":"51"},
        {"id":"final-close", "time":"2026-01-05T00:00:00Z", "amount":"3"}
    ]))
    .unwrap();
    let (result, contexts) = scripted(&market, &schedule, dec!(0.01), [buy("100")]);

    let credits = events(&result, "deposit");
    for (event, id) in credits.iter().zip([
        "before-market",
        "second-in-file-tie",
        "last-in-file-tie",
        "inside-candle",
        "final-close",
    ]) {
        assert_eq!(event["deposit_id"], id);
    }
    assert_eq!(credits.len(), 5);
    let boundary: Vec<_> = result["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| event["time"] == "2026-01-02T00:00:00Z")
        .map(|event| event["kind"].as_str().unwrap())
        .collect();
    assert_eq!(
        boundary,
        [
            "deposit",
            "ledger_entry",
            "deposit",
            "ledger_entry",
            "candle_close",
            "decision",
            "candle_open",
            "fill",
            "fee",
            "ledger_entry",
            "ledger_entry",
            "ledger_entry"
        ]
    );
    assert_eq!(contexts[0]["portfolio"]["position_usdt"], "102");
    assert_eq!(contexts[1]["portfolio"]["position_usdt"], "11");
    assert_eq!(contexts[3]["portfolio"]["position_usdt"], "14");
}

const SCHEDULED: ScheduledSettings = ScheduledSettings {
    requested_notional_usdt: dec!(100),
    scheduled_every: 7,
};
const DRAWDOWN: DrawdownSettings = DrawdownSettings {
    requested_notional_usdt: dec!(100),
    price_drawdown_threshold: dec!(0.10),
};

fn run_builtins(inputs: &BacktestInputs<'_>) -> Result<BacktestResult, BacktestError> {
    inputs.run(vec![
        StrategyRun {
            portfolio: "scheduled",
            strategy: &mut Scheduled::new(SCHEDULED).unwrap(),
        },
        StrategyRun {
            portfolio: "drawdown",
            strategy: &mut Drawdown::new(DRAWDOWN).unwrap(),
        },
    ])
}

fn builtins(
    market: &CandleFile,
    schedule: &DepositFile,
    fee_rate: Decimal,
) -> Result<BacktestResult, BacktestError> {
    run_builtins(&BacktestInputs::new(
        market,
        schedule,
        fee_rate,
        Period::default(),
    )?)
}

fn walkthrough() -> (CandleFile, DepositFile) {
    let market = include_str!("../../../fixtures/walkthrough/candles.json");
    let schedule = include_str!("../../../fixtures/walkthrough/deposits.json");
    (
        serde_json::from_str(market).unwrap(),
        serde_json::from_str(schedule).unwrap(),
    )
}

#[test]
fn both_builtins_reconcile_walkthrough_equity() {
    let (market, schedule) = walkthrough();
    let result = builtins(&market, &schedule, dec!(0.01)).unwrap();
    let result = serde_json::to_value(result).unwrap();
    assert_eq!(result["portfolios"][0]["portfolio"], "scheduled");
    assert_eq!(
        result["portfolios"][0]["summary"]["equity_usdt"],
        "129.00000000"
    );
    assert_eq!(result["portfolios"][1]["portfolio"], "drawdown");
    assert_eq!(
        result["portfolios"][1]["summary"]["equity_usdt"],
        "139.43476848"
    );
}

#[test]
fn a_drawdown_rejection_consumes_the_crossing_and_deposits_do_not_trigger_scheduled_buys() {
    let (market, mut schedule) = fixture();
    let mut source = serde_json::to_value(market).unwrap();
    source["candles"] = Value::Array(
        [
            "10000",
            "9000.00000001",
            "9000",
            "8900",
            "9200",
            "8999",
            "8950",
        ]
        .into_iter()
        .enumerate()
        .map(|(i, close)| {
            json!({
                "open_time": format!("2026-02-{:02}T00:00:00Z", i + 1),
                "close_time": format!("2026-02-{:02}T00:00:00Z", i + 2),
                "open":"10000", "high":"10000", "low":"8000", "close":close, "volume":"10"
            })
        })
        .collect(),
    );
    let market = serde_json::from_value(source).unwrap();
    schedule.deposits[0].time = "2026-02-04T12:00:00Z".parse().unwrap();
    let result = builtins(&market, &schedule, dec!(0.01)).unwrap();
    let result = serde_json::to_value(result).unwrap();
    let decisions = events(&result, "decision");
    let actions = |id| {
        decisions
            .iter()
            .filter(|event| event["portfolio"] == id)
            .map(|event| event["action"].as_str().unwrap())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        actions("scheduled"),
        ["buy", "hold", "hold", "hold", "hold", "hold", "hold"]
    );
    assert_eq!(
        actions("drawdown"),
        ["hold", "hold", "buy", "hold", "hold", "buy", "hold"]
    );
    assert_eq!(events(&result, "rejection").len(), 2);
    let fills = events(&result, "fill");
    assert_eq!(fills.len(), 1);
    assert_eq!(fills[0]["portfolio"], "drawdown");
    assert_eq!(
        result["portfolios"][0]["summary"]["position_usdt"],
        "250.00000000"
    );
}

#[test]
fn zero_fee_fill_has_a_fee_event_and_a_zero_debit() {
    let (market, schedule) = fixture();
    let (result, _) = scripted(&market, &schedule, Decimal::ZERO, [buy("100")]);
    let fees = events(&result, "fee");
    assert_eq!(fees.len(), 1);
    assert_eq!(fees[0]["amount"], "0.00000000");
    verify_ledger_entry(&result, fees[0], "ledger_entry_id", "USDT", "0.00000000");
}

#[test]
fn invalid_strategy_decisions_name_the_candle_and_invalid_field() {
    let (market, schedule) = fixture();
    for (decision, message) in [
        (
            buy("0.000000001"),
            "requested_notional_usdt must have at most 8 decimal places",
        ),
        (sell("-1"), "quantity_btc must be positive"),
        (
            Decision::Hold {
                reason: " \t ".into(),
            },
            "reason must be nonblank and single-line",
        ),
        (
            Decision::Hold {
                reason: "a\u{2028}b".into(),
            },
            "reason must be nonblank and single-line",
        ),
    ] {
        let mut script = Script {
            decisions: [decision].into(),
            ..Script::default()
        };
        let error = backtest(
            &market,
            &schedule,
            dec!(0.01),
            vec![StrategyRun {
                portfolio: "test",
                strategy: &mut script,
            }],
        )
        .unwrap_err();
        assert!(matches!(error, BacktestError::InvalidInput(_)));
        let text = error.to_string();
        assert!(
            text.contains("candle 0 close (2026-01-02T00:00:00Z)"),
            "{text}"
        );
        assert!(text.contains(message), "{text}");
    }
}

#[test]
fn invalid_settings_and_inexact_positions_fail_the_run() {
    let (market, mut schedule) = fixture();
    for fee in [dec!(-0.01), dec!(1), dec!(0.000000001)] {
        let error = builtins(&market, &schedule, fee).unwrap_err();
        assert!(matches!(error, BacktestError::InvalidInput(_)));
        assert!(error.to_string().contains("fee_rate"));
    }

    let scheduled = |settings| Scheduled::new(settings).err();
    let drawdown = |settings| Drawdown::new(settings).err();
    for (error, field) in [
        (
            scheduled(ScheduledSettings {
                scheduled_every: 0,
                ..SCHEDULED
            }),
            "scheduled_every",
        ),
        (
            scheduled(ScheduledSettings {
                requested_notional_usdt: Decimal::ZERO,
                ..SCHEDULED
            }),
            "requested_notional_usdt",
        ),
        (
            drawdown(DrawdownSettings {
                price_drawdown_threshold: dec!(1.01),
                ..DRAWDOWN
            }),
            "price_drawdown_threshold",
        ),
    ] {
        let error = error.unwrap();
        assert!(matches!(error, BacktestError::InvalidInput(_)));
        assert!(error.to_string().contains(field));
    }

    schedule.deposits[0].amount = dec!(100000000000000000000000);
    schedule.deposits.push(trellis_backtest::Deposit {
        id: "tick".into(),
        amount: dec!(0.00000001),
        ..schedule.deposits[0].clone()
    });
    let error = builtins(&market, &schedule, Decimal::ZERO).unwrap_err();
    assert_eq!(error, BacktestError::Arithmetic("summing deposits"));
}

#[test]
fn validated_inputs_start_each_run_with_fresh_portfolios() {
    let (market, schedule) = fixture();
    let inputs = BacktestInputs::new(&market, &schedule, dec!(0.01), Period::default()).unwrap();
    let run = || {
        let result = run_builtins(&inputs).unwrap();
        assert_eq!(result.portfolios[0].summary.total_deposited_usdt, dec!(250));
        serde_json::to_vec(&result).unwrap()
    };
    assert_eq!(run(), run());
}

#[test]
fn performance_matches_the_hand_worked_walkthrough() {
    let (market, schedule) = walkthrough();
    let result = serde_json::to_value(builtins(&market, &schedule, dec!(0.01)).unwrap()).unwrap();
    // Scheduled equity at each close is 110, 99, 129 and its USDT is 110, 9, 9.
    assert_eq!(
        result["portfolios"][0]["performance"],
        json!({
            "time_weighted_return": "0.17272727",       // 129 / 110 - 1
            "max_portfolio_drawdown": "0.10000000",     // 1 - 99 / 110
            "average_buy_price_usdt": "10000.00000000",
            "average_cash_share": "0.38689218",         // (1 + 9/99 + 9/129) / 3
        })
    );
    // Drawdown equity is 110, 110, 139.43476848. It never falls below its peak.
    assert_eq!(
        result["portfolios"][1]["performance"],
        json!({
            "time_weighted_return": "0.26758880",
            "max_portfolio_drawdown": "0.00000000",
            "average_buy_price_usdt": "9200.00000000",
            "average_cash_share": "0.68818222",         // (1 + 1 + 9.00004848/139.43476848) / 3
        })
    );
}

#[test]
fn a_deposit_is_not_a_gain_and_does_not_hide_a_loss() {
    let (market, mut schedule) = walkthrough();
    let before = builtins(&market, &schedule, dec!(0.01)).unwrap();
    // Arrives at the close of B, after the scheduled portfolio has fallen 10%.
    schedule.deposits.push(trellis_backtest::Deposit {
        id: "late".into(),
        time: market.candles[1].close_time,
        amount: dec!(1000),
    });
    let after = builtins(&market, &schedule, dec!(0.01)).unwrap();
    let [before, after] = [before, after].map(|result| result.portfolios[0].performance);
    assert_eq!(before.max_portfolio_drawdown, Some(dec!(0.1)));
    assert_eq!(after.max_portfolio_drawdown, Some(dec!(0.1)));
    // 99 / 110 over the first two candles, then 1129 / 1099 with the deposit in place.
    assert_eq!(after.time_weighted_return, Some(dec!(-0.07543221)));
}

#[test]
fn a_loss_after_a_deposit_is_a_drawdown_even_when_equity_rises() {
    let (market, mut schedule) = walkthrough();
    // Equity goes 110, then 1110 with the deposit, then 1099 after the fall in B.
    schedule.deposits.push(trellis_backtest::Deposit {
        id: "early".into(),
        time: market.candles[0].close_time,
        amount: dec!(1000),
    });
    let result = builtins(&market, &schedule, dec!(0.01)).unwrap();
    let performance = result.portfolios[0].performance;
    // 1 - 1099 / 1110
    assert_eq!(performance.max_portfolio_drawdown, Some(dec!(0.00990991)));
}

#[test]
fn unfunded_portfolios_have_no_performance() {
    let (market, mut schedule) = walkthrough();
    schedule.deposits[0].time = market.candles[2].close_time;
    let result = builtins(&market, &schedule, dec!(0.01)).unwrap();
    let performance = serde_json::to_value(result.portfolios[0].performance).unwrap();
    assert_eq!(
        performance,
        json!({
            "time_weighted_return": null, "max_portfolio_drawdown": null,
            "average_buy_price_usdt": null, "average_cash_share": null,
        })
    );
}

#[test]
fn a_period_selects_whole_candles_and_the_deposits_inside_it() {
    let (market, mut schedule) = walkthrough();
    let [first, second, third] = [0, 1, 2].map(|index| market.candles[index].open_time);
    let end = market.candles[2].close_time;
    // Deposits at the open of each candle and at the final close.
    schedule.deposits = [("a", first), ("b", second), ("c", third), ("end", end)]
        .map(|(id, time)| trellis_backtest::Deposit {
            id: id.into(),
            time,
            amount: dec!(10),
        })
        .into();
    for (from, to, covers, deposited, outside) in [
        (None, None, (first, end), dec!(40), 0),
        (Some(second), None, (second, end), dec!(30), 1),
        // The end is exclusive for deposits, so adjacent periods never share one.
        (None, Some(third), (first, third), dec!(20), 2),
        (Some(third), Some(end), (third, end), dec!(10), 3),
    ] {
        let period = Period { from, to };
        let inputs = BacktestInputs::new(&market, &schedule, dec!(0.01), period).unwrap();
        let result = run_builtins(&inputs).unwrap();
        assert_eq!((result.period.from, result.period.to), covers);
        assert_eq!(result.period.deposits_outside, outside);
        let summary = &result.portfolios[0].summary;
        assert_eq!(summary.total_deposited_usdt, deposited);
        let result = serde_json::to_value(&result).unwrap();
        assert_eq!(events(&result, "candle_open")[0]["candle_index"], 0);
    }

    let noon = "2026-01-02T12:00:00Z".parse().unwrap();
    for (from, to, message) in [
        (Some(noon), None, "must match a candle open"),
        (None, Some(noon), "must match a candle close"),
        (Some(end), None, "must match a candle open"),
        (Some(third), Some(second), "from must be before to"),
        (Some(second), Some(second), "from must be before to"),
    ] {
        let period = Period { from, to };
        let error = BacktestInputs::new(&market, &schedule, dec!(0.01), period)
            .err()
            .unwrap()
            .to_string();
        assert!(error.contains(message), "{error}");
    }

    // Later deposits are an error only when no end was requested.
    schedule.deposits[3].time = "2027-01-01T00:00:00Z".parse().unwrap();
    let with_end =
        |to| BacktestInputs::new(&market, &schedule, dec!(0.01), Period { from: None, to }).is_ok();
    assert!(with_end(Some(end)) && !with_end(None));
}

#[test]
fn compared_strategies_trade_as_they_would_alone() {
    let (market, schedule) = fixture();
    let decisions = || Script {
        decisions: [buy("100"), sell("0.004"), buy("500")].into(),
        ..Script::default()
    };
    let compared = {
        let (mut script, mut other) = (decisions(), Scheduled::new(SCHEDULED).unwrap());
        let runs = vec![
            StrategyRun {
                portfolio: "other",
                strategy: &mut other,
            },
            StrategyRun {
                portfolio: "scripted",
                strategy: &mut script,
            },
        ];
        let result = backtest(&market, &schedule, dec!(0.01), runs).unwrap();
        (serde_json::to_value(result).unwrap(), script.contexts)
    };
    let alone = scripted(
        &market,
        &schedule,
        dec!(0.01),
        [buy("100"), sell("0.004"), buy("500")],
    );
    assert_eq!(compared.1, alone.1);
    assert_eq!(compared.0["portfolios"][1], alone.0["portfolios"][0]);
}

#[test]
fn portfolio_names_must_be_distinct_and_nonempty() {
    let (market, schedule) = fixture();
    for (names, message) in [
        (&["same", "same"][..], "used more than once"),
        (&[""], "must be nonempty"),
        (&[], "at least one strategy"),
    ] {
        let mut scripts: Vec<_> = names.iter().map(|_| Script::default()).collect();
        let runs = names
            .iter()
            .zip(&mut scripts)
            .map(|(portfolio, strategy)| StrategyRun {
                portfolio,
                strategy,
            })
            .collect();
        let error = backtest(&market, &schedule, dec!(0.01), runs).unwrap_err();
        assert!(error.to_string().contains(message), "{error}");
    }
}
