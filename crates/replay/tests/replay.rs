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
use trellis_replay::{
    Builtins, CandleFile, Context, Decision, DepositFile, ReplayError, Strategies, Strategy, replay,
};

fn fixture() -> (CandleFile, DepositFile) {
    let market = include_str!("../../../fixtures/programmable-replay/candles.json");
    let schedule = include_str!("../../../fixtures/programmable-replay/deposits.json");
    (
        serde_json::from_str(market).unwrap(),
        serde_json::from_str(schedule).unwrap(),
    )
}

fn buy(value: &str) -> Decision {
    Decision::Buy {
        notional_usdt: value.into(),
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
    let result = replay(
        market,
        schedule,
        fee_rate,
        Strategies::Custom {
            id: "scripted",
            strategy: &mut script,
        },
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

fn verify_posting(result: &Value, event: &Value, link: &str, asset: &str, amount: &str) {
    let posting = linked(result, event, link);
    assert_eq!(posting["kind"], "posting");
    assert_eq!(posting["cause_id"], event["id"]);
    assert_eq!(posting["asset"], asset);
    assert_eq!(posting["amount"], amount);
    assert_eq!(posting["portfolio"], event["portfolio"]);
    assert_eq!(posting["time"], event["time"]);
}

#[test]
fn worked_strategy_reconciles_fills_and_postings_to_the_final_summary() {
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
    verify_posting(&result, deposits[0], "posting_id", "USDT", "250.00000000");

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
    assert_eq!(decisions[0]["notional_usdt"], "100");
    assert_eq!(decisions[2]["quantity_btc"], "0.004");

    verify_staged_fills(&result, &decisions);

    let postings = events(&result, "posting");
    assert_eq!(postings.len(), 10);
    let mut cash = Decimal::ZERO;
    let mut btc = Decimal::ZERO;
    for posting in postings {
        let balance = if posting["asset"] == "USDT" {
            &mut cash
        } else {
            &mut btc
        };
        *balance += number(&posting["amount"]);
        assert_eq!(*balance, number(&posting["balance_after"]));
    }
    assert_eq!(cash, dec!(146.02002424));
    assert_eq!(btc, dec!(0.01143478));
    assert_eq!(
        result["portfolios"][0],
        json!({
            "strategy_id": "scripted",
            "summary": {
                "cash_usdt": "146.02002424",
                "btc": "0.01143478",
                "btc_value_usdt": "125.78258000",
                "equity_usdt": "271.80260424",
                "total_deposited_usdt": "250.00000000",
                "total_fees_usdt": "1.97999976"
            }
        })
    );

    assert_eq!(contexts.len(), 4);
    assert_eq!(
        contexts[0]["portfolio"],
        json!({"cash_usdt": "250", "btc": "0"})
    );
    assert_eq!(contexts[0]["previous_order"], Value::Null);
    assert_eq!(contexts[0]["candle"]["close_time"], "2026-01-02T00:00:00Z");
    assert_eq!(contexts[0]["candle"]["volume"], "12.5");
    assert_eq!(contexts[0]["candle"]["high"], "10500");
    assert_eq!(
        contexts[1]["portfolio"],
        json!({"cash_usdt": "149", "btc": "0.01"})
    );
    assert_eq!(
        contexts[1]["previous_order"],
        json!({
            "status": "filled", "side": "buy", "price": "10000", "quantity_btc": "0.01",
            "gross_usdt": "100", "fee_usdt": "1"
        })
    );
    assert_eq!(
        contexts[2]["portfolio"],
        json!({"cash_usdt": "98.50002424", "btc": "0.01543478"})
    );
    assert_eq!(
        contexts[3]["portfolio"],
        json!({"cash_usdt": "146.02002424", "btc": "0.01143478"})
    );
    assert_eq!(contexts[3]["previous_order"]["side"], "sell");
}

fn verify_staged_fills(result: &Value, decisions: &[&Value]) {
    let fills = events(result, "fill");
    assert_eq!(fills.len(), 3);
    assert_eq!(events(result, "fee").len(), 3);
    for (index, (side, price, quantity, gross, fee, btc_change, gross_change, fee_change)) in [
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
        assert_eq!(fill["gross_usdt"], gross);
        assert_eq!(linked(result, fill, "decision_id"), decisions[index]);
        assert_eq!(
            linked(result, fill, "candle_open_id")["candle_index"],
            index + 1
        );
        verify_posting(result, fill, "gross_posting_id", "USDT", gross_change);
        verify_posting(result, fill, "btc_posting_id", "BTC", btc_change);
        let fee_event = linked(result, fill, "fee_id");
        assert_eq!(fee_event["fill_id"], fill["id"]);
        assert_eq!(fee_event["amount"], fee);
        verify_posting(result, fee_event, "posting_id", "USDT", fee_change);
    }
}

#[test]
fn rejections_and_the_final_unfilled_sell_emit_no_fee_or_postings() {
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
    assert_eq!(rejected[0]["reason"], "insufficient_cash");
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
    assert_eq!(events(&result, "posting").len(), 1);
    assert_eq!(
        contexts[1]["previous_order"],
        json!({
            "status": "rejected", "side": "buy", "reason": "insufficient_cash"
        })
    );
    assert_eq!(contexts[2]["previous_order"]["reason"], "zero_quantity");
    assert_eq!(contexts[3]["previous_order"], Value::Null);
    assert_eq!(
        result["portfolios"][0]["summary"]["cash_usdt"],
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
    assert_eq!(events(&result, "posting").len(), 4);
    assert_eq!(result["portfolios"][0]["summary"]["btc"], "0.01000000");
}

#[test]
fn satoshi_sale_rounds_gross_then_fee_and_rejects_zero_rounded_gross() {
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
    assert_eq!(fills[1]["gross_usdt"], "0.00000002");
    assert_eq!(linked(&result, fills[1], "fee_id")["amount"], "0.00000001");
    assert_eq!(
        result["portfolios"][0]["summary"]["cash_usdt"],
        "0.00000001"
    );
    assert_eq!(result["portfolios"][0]["summary"]["btc"], "0.00000000");

    market.candles[2].open = dec!(0.49);
    let (result, _) = scripted(&market, &schedule, dec!(0.25), decisions());
    assert_eq!(events(&result, "rejection")[0]["reason"], "zero_gross");
    assert_eq!(events(&result, "fill").len(), 1);
    assert_eq!(events(&result, "fee").len(), 1);
    assert_eq!(events(&result, "posting").len(), 4);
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
            "posting",
            "deposit",
            "posting",
            "candle_close",
            "decision",
            "candle_open",
            "fill",
            "fee",
            "posting",
            "posting",
            "posting"
        ]
    );
    assert_eq!(contexts[0]["portfolio"]["cash_usdt"], "102");
    assert_eq!(contexts[1]["portfolio"]["cash_usdt"], "11");
    assert_eq!(contexts[3]["portfolio"]["cash_usdt"], "14");
}

fn builtin_settings() -> Builtins {
    Builtins {
        buy_budget_usdt: dec!(100),
        scheduled_every: 7,
        drawdown_threshold: dec!(0.10),
    }
}

#[test]
fn both_builtins_reconcile_walkthrough_equity() {
    let market =
        serde_json::from_str(include_str!("../../../fixtures/walkthrough/candles.json")).unwrap();
    let schedule =
        serde_json::from_str(include_str!("../../../fixtures/walkthrough/deposits.json")).unwrap();
    let result = replay(
        &market,
        &schedule,
        dec!(0.01),
        Strategies::Builtins(builtin_settings()),
    )
    .unwrap();
    let result = serde_json::to_value(result).unwrap();
    assert_eq!(result["portfolios"][0]["strategy_id"], "scheduled");
    assert_eq!(
        result["portfolios"][0]["summary"]["equity_usdt"],
        "129.00000000"
    );
    assert_eq!(result["portfolios"][1]["strategy_id"], "drawdown");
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
    let result = replay(
        &market,
        &schedule,
        dec!(0.01),
        Strategies::Builtins(builtin_settings()),
    )
    .unwrap();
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
        result["portfolios"][0]["summary"]["cash_usdt"],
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
    verify_posting(&result, fees[0], "posting_id", "USDT", "0.00000000");
}

#[test]
fn invalid_strategy_decisions_name_the_candle_and_invalid_field() {
    let (market, schedule) = fixture();
    for (decision, message) in [
        (
            buy("0.000000001"),
            "notional_usdt must have at most 8 decimal places",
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
        let error = replay(
            &market,
            &schedule,
            dec!(0.01),
            Strategies::Custom {
                id: "test",
                strategy: &mut script,
            },
        )
        .unwrap_err();
        assert!(matches!(error, ReplayError::InvalidInput(_)));
        let text = error.to_string();
        assert!(
            text.contains("candle 0 close (2026-01-02T00:00:00Z)"),
            "{text}"
        );
        assert!(text.contains(message), "{text}");
    }
}

#[test]
fn invalid_settings_and_inexact_balances_fail_the_run() {
    let (market, mut schedule) = fixture();
    for fee in [dec!(-0.01), dec!(1), dec!(0.000000001)] {
        let error = replay(
            &market,
            &schedule,
            fee,
            Strategies::Builtins(builtin_settings()),
        )
        .unwrap_err();
        assert!(matches!(error, ReplayError::InvalidInput(_)));
        assert!(error.to_string().contains("fee_rate"));
    }

    for (settings, field) in [
        (
            Builtins {
                scheduled_every: 0,
                ..builtin_settings()
            },
            "scheduled_every",
        ),
        (
            Builtins {
                buy_budget_usdt: Decimal::ZERO,
                ..builtin_settings()
            },
            "buy_budget_usdt",
        ),
        (
            Builtins {
                drawdown_threshold: dec!(1.01),
                ..builtin_settings()
            },
            "drawdown_threshold",
        ),
    ] {
        let error = replay(
            &market,
            &schedule,
            dec!(0.01),
            Strategies::Builtins(settings),
        )
        .unwrap_err();
        assert!(matches!(error, ReplayError::InvalidInput(_)));
        assert!(error.to_string().contains(field));
    }

    schedule.deposits[0].amount = dec!(100000000000000000000000);
    schedule.deposits.push(trellis_replay::Deposit {
        id: "tick".into(),
        amount: dec!(0.00000001),
        ..schedule.deposits[0].clone()
    });
    let error = replay(
        &market,
        &schedule,
        Decimal::ZERO,
        Strategies::Builtins(builtin_settings()),
    )
    .unwrap_err();
    assert_eq!(error, ReplayError::Arithmetic("summing deposits"));
}

#[test]
fn validated_inputs_start_each_run_with_fresh_portfolios() {
    let (market, schedule) = fixture();
    let inputs = trellis_replay::ReplayInputs::new(&market, &schedule, dec!(0.01)).unwrap();
    let run = || {
        let result = inputs
            .run(Strategies::Builtins(builtin_settings()))
            .unwrap();
        assert_eq!(result.portfolios[0].summary.total_deposited_usdt, dec!(250));
        serde_json::to_vec(&result).unwrap()
    };
    assert_eq!(run(), run());
}
