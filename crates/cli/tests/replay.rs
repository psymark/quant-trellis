#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::arithmetic_side_effects
)]

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

use rust_decimal::{Decimal, RoundingStrategy};
use serde_json::{Value, json};
use trellis_replay::ReplaySettings;

const SCHEDULED: &str = "scheduled";
const DRAWDOWN: &str = "drawdown";
const SCENARIOS: [&str; 7] = [
    "walkthrough",
    "above-trigger",
    "final-close-buy",
    "insufficient-funds",
    "future-price-change",
    "two-purchases",
    "two-purchases-same-time",
];

fn fixture(scenario: &str, file: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures")
        .join(scenario)
        .join(file)
}

fn run(candles: &Path, contributions: &Path, format: Option<&str>) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_trellis"));
    command
        .arg("replay")
        .arg("--candles")
        .arg(candles)
        .arg("--contributions")
        .arg(contributions);
    if let Some(format) = format {
        command.args(["--format", format]);
    }
    command.output().unwrap()
}

fn run_fixture(scenario: &str, format: Option<&str>) -> Output {
    run(
        &fixture(scenario, "candles.json"),
        &fixture(scenario, "contributions.json"),
        format,
    )
}

fn stdout(output: Output) -> Vec<u8> {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr),
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    output.stdout
}

fn replay(scenario: &str) -> Value {
    serde_json::from_slice(&stdout(run_fixture(scenario, Some("json")))).unwrap()
}

fn events(trace: &Value) -> &[Value] {
    trace["events"].as_array().unwrap()
}

fn event<'a>(trace: &'a Value, id: &Value) -> &'a Value {
    assert!(id.is_number(), "expected an event ID, got {id}");
    events(trace)
        .iter()
        .find(|event| event["id"] == *id)
        .unwrap_or_else(|| panic!("missing event #{id}"))
}

fn summary<'a>(trace: &'a Value, portfolio: &str) -> &'a Value {
    let portfolio = trace["portfolios"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["strategy"] == portfolio)
        .unwrap();
    &portfolio["summary"]
}

fn purchases(summary: &Value) -> &[Value] {
    summary["planned_purchases"].as_array().unwrap()
}

fn fields(value: &Value, expected: &[(&str, &str)]) {
    for &(key, expected) in expected {
        assert_eq!(value[key], expected, "{key} in {value}");
    }
}

fn assert_mark(summary: &Value, cash: &str, btc: &str, equity: &str) {
    fields(summary, &[("cash", cash), ("btc", btc), ("equity", equity)]);
}

fn assert_candle(trace: &Value, related: &Value, phase: &str, candle: &str, price: &str) {
    let kind = if phase == "open" {
        "candle_opened"
    } else {
        "candle_closed"
    };
    let market_event = event(trace, &related[format!("{kind}_id")]);
    fields(
        market_event,
        &[("kind", kind), ("candle", candle), (phase, price)],
    );
    assert_eq!(market_event["time"], related["time"]);
    assert!(market_event["seq"].as_u64() < related["seq"].as_u64());
}

fn assert_purchase_link(related: &Value, purchase: &Value) {
    for key in [
        "planned_purchase_id",
        "contribution_id",
        "contribution_event_id",
    ] {
        assert_eq!(related[key], purchase[key], "{key} in {related}");
    }
}

fn assert_buy(trace: &Value, purchase: &Value, portfolio: &str, candle: &str, signal: &str) {
    let decision = event(trace, &purchase["decision_id"]);
    fields(
        decision,
        &[
            ("kind", "decision"),
            ("portfolio", portfolio),
            ("action", "buy"),
            ("observed_close", signal),
        ],
    );
    assert_purchase_link(decision, purchase);
    assert_candle(trace, decision, "close", candle, signal);
}

fn assert_fill(
    trace: &Value,
    purchase: &Value,
    candle: &str,
    price: &str,
    quantity: &str,
    cost: &str,
    fee_amount: &str,
) {
    assert_eq!(purchase["outcome"], "filled");
    let fill = event(trace, &purchase["fill_id"]);
    fields(
        fill,
        &[
            ("kind", "fill"),
            ("price", price),
            ("quantity", quantity),
            ("purchase_cost", cost),
        ],
    );
    assert_purchase_link(fill, purchase);
    assert_eq!(fill["decision_id"], purchase["decision_id"]);
    assert_candle(trace, fill, "open", candle, price);

    let fee = assert_fill_links(trace, fill);
    assert_eq!(fee["amount"], fee_amount);
}

fn assert_fill_links<'a>(trace: &'a Value, fill: &Value) -> &'a Value {
    let portfolio = fill["portfolio"].as_str().unwrap();
    let decision = event(trace, &fill["decision_id"]);
    fields(
        decision,
        &[
            ("kind", "decision"),
            ("portfolio", portfolio),
            ("action", "buy"),
        ],
    );
    assert_purchase_link(decision, fill);
    let credit = event(trace, &decision["contribution_event_id"]);
    fields(
        credit,
        &[("kind", "contribution_credited"), ("portfolio", portfolio)],
    );
    assert_eq!(credit["planned_purchase_id"], fill["planned_purchase_id"]);
    assert_eq!(credit["contribution_id"], fill["contribution_id"]);

    let fee = event(trace, &fill["fee_id"]);
    fields(fee, &[("kind", "fee"), ("currency", "USDT")]);
    assert_eq!(fee["fill_id"], fill["id"]);
    assert_eq!(fee["portfolio"], fill["portfolio"]);
    assert_eq!(fee["time"], fill["time"]);

    let [cash_posting, btc_posting, fee_posting] =
        fill["posting_ids"].as_array().unwrap().as_slice()
    else {
        panic!("fill must link to three postings: {fill}");
    };
    assert_eq!(*fee_posting, fee["posting_id"]);
    let cost = fill["purchase_cost"].as_str().unwrap();
    let quantity = fill["quantity"].as_str().unwrap();
    let fee_amount = fee["amount"].as_str().unwrap();
    for (id, cause, cause_id, asset, amount) in [
        (
            cash_posting,
            "fill",
            &fill["id"],
            "USDT",
            format!("-{cost}"),
        ),
        (btc_posting, "fill", &fill["id"], "BTC", quantity.to_owned()),
        (
            fee_posting,
            "fee",
            &fee["id"],
            "USDT",
            format!("-{fee_amount}"),
        ),
    ] {
        let posting = event(trace, id);
        fields(
            posting,
            &[
                ("kind", "posting"),
                ("cause", cause),
                ("asset", asset),
                ("amount", &amount),
            ],
        );
        assert_eq!(posting["cause_id"], *cause_id);
        assert_eq!(posting["portfolio"], fill["portfolio"]);
        assert_eq!(posting["time"], fill["time"]);
    }
    fee
}

fn assert_no_trade(trace: &Value, portfolio: &str) {
    for event in events(trace)
        .iter()
        .filter(|event| event["portfolio"] == portfolio)
    {
        assert!(event["kind"] != "fill" && event["kind"] != "fee", "{event}");
        if event["kind"] == "posting" {
            assert_eq!(event["cause"], "contribution", "{event}");
        }
    }
}

#[test]
fn walkthrough_reconciles_the_two_portfolios() {
    let trace = replay("walkthrough");
    let scheduled = summary(&trace, SCHEDULED);
    let drawdown = summary(&trace, DRAWDOWN);
    for (strategy, summary) in [(SCHEDULED, scheduled), (DRAWDOWN, drawdown)] {
        fields(
            summary,
            &[
                ("total_contributed", "110.00000000"),
                ("final_close_price", "12000"),
            ],
        );
        let [purchase] = purchases(summary) else {
            panic!("expected one planned purchase");
        };
        let credit = event(&trace, &purchase["contribution_event_id"]);
        fields(
            credit,
            &[
                ("kind", "contribution_credited"),
                ("portfolio", strategy),
                ("contribution_id", "c1"),
                ("amount", "110.00000000"),
                ("purchase_budget", "100.00000000"),
            ],
        );
        let posting = event(&trace, &credit["posting_id"]);
        fields(
            posting,
            &[("asset", "USDT"), ("balance_after", "110.00000000")],
        );
        assert_eq!(posting["cause_id"], credit["id"]);
    }

    let planned = &purchases(scheduled)[0];
    assert_buy(&trace, planned, SCHEDULED, "A", "10000");
    assert_fill(
        &trace,
        planned,
        "B",
        "10000",
        "0.01000000",
        "100.00000000",
        "1.00000000",
    );
    assert_mark(scheduled, "9.00000000", "0.01000000", "129.00000000");
    fields(
        scheduled,
        &[("total_fees", "1.00000000"), ("btc_value", "120.00000000")],
    );

    let planned = &purchases(drawdown)[0];
    let wait = events(&trace)
        .iter()
        .find(|event| event["portfolio"] == DRAWDOWN && event["kind"] == "decision")
        .unwrap();
    fields(
        wait,
        &[
            ("action", "wait"),
            ("observed_close", "10000"),
            ("peak", "10000"),
            ("drawdown", "0.00000000"),
            ("threshold", "0.10"),
            ("trigger_price", "9000.00"),
            ("reason", "The close is above the drawdown trigger price."),
        ],
    );
    assert_purchase_link(wait, planned);
    assert_candle(&trace, wait, "close", "A", "10000");
    assert_buy(&trace, planned, DRAWDOWN, "B", "9000");
    let buy = event(&trace, &planned["decision_id"]);
    fields(
        buy,
        &[
            ("peak", "10000"),
            ("drawdown", "0.10000000"),
            ("threshold", "0.10"),
        ],
    );
    assert_fill(
        &trace,
        planned,
        "C",
        "9200",
        "0.01086956",
        "99.99995200",
        "0.99999952",
    );
    assert_mark(drawdown, "9.00004848", "0.01086956", "139.43476848");
    fields(
        drawdown,
        &[("total_fees", "0.99999952"), ("btc_value", "130.43472000")],
    );
}

#[test]
fn text_shows_the_walkthrough_accounting_and_wait() {
    let text = String::from_utf8(stdout(run_fixture("walkthrough", None))).unwrap();
    for expected in [
        "Sizing: floor(purchase_budget / open) to 8 BTC places",
        "Fee basis: fee_rate x rounded purchase_cost",
        "Drawdown peak: highest close since replay start, including the current close",
        "Valuation price: final candle close",
        "Contribution c1: 110.00000000 USDT",
        "0.01000000 BTC | cost 100.00000000 USDT | fee 1.00000000 USDT",
        "cash 9.00000000 USDT",
        "129.00000000 USDT equity",
        "139.43476848 USDT equity",
    ] {
        assert!(text.contains(expected), "missing {expected:?}");
    }
    assert!(text.lines().any(|line| {
        line.contains("[drawdown] wait purchase-")
            && line.contains("close 10000 | peak 10000")
            && line.contains("The close is above the drawdown trigger price.")
    }));
}

#[test]
fn above_trigger_drawdown_keeps_waiting() {
    let trace = replay("above-trigger");
    let drawdown = summary(&trace, DRAWDOWN);
    let decisions: Vec<_> = events(&trace)
        .iter()
        .filter(|event| event["portfolio"] == DRAWDOWN && event["kind"] == "decision")
        .collect();
    assert_eq!(decisions.len(), 3);
    for (decision, (candle, price)) in
        decisions
            .iter()
            .zip([("A", "10000"), ("B", "9500"), ("C", "12000")])
    {
        assert_eq!(decision["action"], "wait");
        assert_candle(&trace, decision, "close", candle, price);
    }
    let planned = &purchases(drawdown)[0];
    assert_eq!(planned["outcome"], "waiting_at_end_of_replay");
    assert_eq!(planned["last_decision_id"], decisions[2]["id"]);
    assert_no_trade(&trace, DRAWDOWN);
    assert_mark(drawdown, "110.00000000", "0.00000000", "110.00000000");
}

#[test]
fn final_close_buy_leaves_drawdown_cash_and_marks_scheduled_btc() {
    let trace = replay("final-close-buy");
    let drawdown = summary(&trace, DRAWDOWN);
    let planned = &purchases(drawdown)[0];
    assert_buy(&trace, planned, DRAWDOWN, "C", "9000");
    assert_eq!(planned["outcome"], "unfilled_at_end_of_replay");
    let unfilled = event(&trace, &planned["unfilled_id"]);
    fields(
        unfilled,
        &[
            ("kind", "purchase_unfilled"),
            ("reason", "Unfilled at end of replay."),
        ],
    );
    assert_purchase_link(unfilled, planned);
    assert_eq!(unfilled["decision_id"], planned["decision_id"]);
    assert_no_trade(&trace, DRAWDOWN);
    assert_mark(drawdown, "110.00000000", "0.00000000", "110.00000000");
    assert_eq!(drawdown["total_fees"], "0.00000000");

    let scheduled = summary(&trace, SCHEDULED);
    assert_fill(
        &trace,
        &purchases(scheduled)[0],
        "B",
        "10000",
        "0.01000000",
        "100.00000000",
        "1.00000000",
    );
    assert_eq!(scheduled["final_close_price"], "9000");
    assert_mark(scheduled, "9.00000000", "0.01000000", "99.00000000");
}

#[test]
fn insufficient_funds_rejects_cost_plus_fee_without_posting_either() {
    let trace = replay("insufficient-funds");
    let text = String::from_utf8(stdout(run_fixture("insufficient-funds", Some("text")))).unwrap();
    for (portfolio, signal_candle, signal, fill_candle, open, [quantity, cost, fee, required]) in [
        (
            SCHEDULED,
            "A",
            "10000",
            "B",
            "10000",
            ["0.01000000", "100.00000000", "1.00000000", "101.00000000"],
        ),
        (
            DRAWDOWN,
            "B",
            "9000",
            "C",
            "9200",
            ["0.01086956", "99.99995200", "0.99999952", "100.99995152"],
        ),
    ] {
        let summary = summary(&trace, portfolio);
        let planned = &purchases(summary)[0];
        assert_buy(&trace, planned, portfolio, signal_candle, signal);
        assert_eq!(planned["outcome"], "rejected");
        let rejection = event(&trace, &planned["rejection_id"]);
        fields(
            rejection,
            &[
                ("kind", "purchase_rejected"),
                ("reason", "insufficient_funds"),
                ("quantity", quantity),
                ("purchase_cost", cost),
                ("fee", fee),
                ("required", required),
                ("available", "100.00000000"),
            ],
        );
        assert_purchase_link(rejection, planned);
        assert_eq!(rejection["decision_id"], planned["decision_id"]);
        assert_candle(&trace, rejection, "open", fill_candle, open);
        assert_no_trade(&trace, portfolio);
        assert_mark(summary, "100.00000000", "0.00000000", "100.00000000");
        assert_eq!(summary["total_fees"], "0.00000000");
        let text_detail = format!(
            "insufficient funds | attempted {quantity} BTC, cost {cost} USDT, fee {fee} USDT | required {required} USDT, available 100.00000000 USDT"
        );
        assert!(
            text.lines()
                .any(|line| line.contains(&format!("[{portfolio}] Rejected"))
                    && line.ends_with(&text_detail)),
            "{portfolio}: {text}"
        );
    }
}

#[test]
fn future_price_change_preserves_every_event_before_c_open() {
    fn through_b_close(trace: &Value) -> &[Value] {
        let events = events(trace);
        let c_open = events
            .iter()
            .position(|event| event["kind"] == "candle_opened" && event["candle"] == "C")
            .unwrap();
        &events[..c_open]
    }

    let original = replay("walkthrough");
    let changed = replay("future-price-change");
    assert_eq!(through_b_close(&original), through_b_close(&changed));

    let drawdown = summary(&changed, DRAWDOWN);
    let planned = &purchases(drawdown)[0];
    assert_buy(&changed, planned, DRAWDOWN, "B", "9000");
    assert_fill(
        &changed,
        planned,
        "C",
        "9400",
        "0.01063829",
        "99.99992600",
        "0.99999926",
    );
    assert_mark(drawdown, "9.00007474", "0.01063829", "136.65955474");
    let scheduled = summary(&changed, SCHEDULED);
    assert_eq!(scheduled, summary(&original, SCHEDULED));
    assert_eq!(scheduled["equity"], "129.00000000");
}

fn assert_two_purchases<'a>(
    trace: &'a Value,
    portfolio: &str,
    expected_order: [&str; 2],
) -> (&'a Value, &'a [Value]) {
    let summary = summary(trace, portfolio);
    let planned = purchases(summary);
    assert_eq!(planned.len(), 2);
    let mut fills = events(trace)
        .iter()
        .filter(|event| event["kind"] == "fill" && event["portfolio"] == portfolio);
    let first = fills.next().unwrap();
    let second = fills.next().unwrap();
    assert!(fills.next().is_none());
    assert_eq!(first["contribution_id"], expected_order[0]);
    assert_eq!(second["contribution_id"], expected_order[1]);
    assert_ne!(first["fee_id"], second["fee_id"]);
    assert_ne!(first["planned_purchase_id"], second["planned_purchase_id"]);
    for purchase in planned {
        let credit = event(trace, &purchase["contribution_event_id"]);
        assert_eq!(credit["contribution_id"], purchase["contribution_id"]);
        fields(
            credit,
            &[
                ("amount", "110.00000000"),
                ("purchase_budget", "100.00000000"),
            ],
        );
    }
    assert_eq!(summary["total_contributed"], "220.00000000");
    (summary, planned)
}

fn assert_two_drawdown_fills(trace: &Value, expected_order: [&str; 2]) {
    let (drawdown, planned) = assert_two_purchases(trace, DRAWDOWN, expected_order);
    for purchase in planned {
        assert_buy(trace, purchase, DRAWDOWN, "B", "9000");
        assert_fill(
            trace,
            purchase,
            "C",
            "9200",
            "0.01086956",
            "99.99995200",
            "0.99999952",
        );
    }
    assert_mark(drawdown, "18.00009696", "0.02173912", "278.86953696");
    assert_eq!(drawdown["total_fees"], "1.99999904");
}

#[test]
fn same_time_purchases_follow_input_schedule_order_through_each_phase() {
    let trace = replay("two-purchases-same-time");
    let input_order = ["c2", "c1"];
    for (portfolio, decision_order) in [
        (SCHEDULED, input_order.as_slice()),
        (DRAWDOWN, ["c2", "c1", "c2", "c1"].as_slice()),
    ] {
        for (kind, expected_order) in [
            ("contribution_credited", input_order.as_slice()),
            ("decision", decision_order),
        ] {
            let contribution_ids: Vec<_> = events(&trace)
                .iter()
                .filter(|event| event["portfolio"] == portfolio && event["kind"] == kind)
                .map(|event| event["contribution_id"].as_str().unwrap())
                .collect();
            assert_eq!(contribution_ids, expected_order, "{portfolio} {kind}");
        }
    }

    assert_two_drawdown_fills(&trace, input_order);
    let (scheduled, planned) = assert_two_purchases(&trace, SCHEDULED, input_order);
    for purchase in planned {
        assert_buy(&trace, purchase, SCHEDULED, "A", "10000");
        assert_fill(
            &trace,
            purchase,
            "B",
            "10000",
            "0.01000000",
            "100.00000000",
            "1.00000000",
        );
    }
    assert_mark(scheduled, "18.00000000", "0.02000000", "258.00000000");
    assert_eq!(scheduled["total_fees"], "2.00000000");
}

#[test]
fn staggered_purchases_fill_in_credit_order_at_the_first_eligible_open() {
    let trace = replay("two-purchases");
    let credit_order = ["c1", "c2"];
    assert_two_drawdown_fills(&trace, credit_order);
    let (scheduled, planned) = assert_two_purchases(&trace, SCHEDULED, credit_order);
    assert_buy(&trace, &planned[0], SCHEDULED, "A", "10000");
    assert_fill(
        &trace,
        &planned[0],
        "B",
        "10000",
        "0.01000000",
        "100.00000000",
        "1.00000000",
    );
    assert_buy(&trace, &planned[1], SCHEDULED, "B", "9000");
    assert_fill(
        &trace,
        &planned[1],
        "C",
        "9200",
        "0.01086956",
        "99.99995200",
        "0.99999952",
    );
    assert_mark(scheduled, "18.00004848", "0.02086956", "268.43476848");
    assert_eq!(scheduled["total_fees"], "1.99999952");
}

#[test]
fn json_postings_independently_reconcile_every_scenario() {
    fn decimal(record: &Value, key: &str) -> Decimal {
        Decimal::from_str_exact(record[key].as_str().unwrap()).unwrap()
    }

    for scenario in SCENARIOS {
        let trace = replay(scenario);
        for portfolio in [SCHEDULED, DRAWDOWN] {
            let mut cash = Decimal::ZERO;
            let mut btc = Decimal::ZERO;
            for posting in events(&trace)
                .iter()
                .filter(|event| event["portfolio"] == portfolio && event["kind"] == "posting")
            {
                let amount = decimal(posting, "amount");
                match posting["asset"].as_str() {
                    Some("USDT") => cash += amount,
                    Some("BTC") => btc += amount,
                    asset => panic!("{scenario} {portfolio}: unexpected posting asset {asset:?}"),
                }
            }

            let summary = summary(&trace, portfolio);
            let btc_value = (btc * decimal(summary, "final_close_price"))
                .round_dp_with_strategy(8, RoundingStrategy::MidpointAwayFromZero);
            for (key, expected) in [
                ("cash", cash),
                ("btc", btc),
                ("btc_value", btc_value),
                ("equity", cash + btc_value),
            ] {
                assert_eq!(
                    decimal(summary, key),
                    expected,
                    "{scenario} {portfolio} {key}"
                );
            }
        }

        for fill in events(&trace)
            .iter()
            .filter(|event| event["kind"] == "fill")
        {
            assert_fill_links(&trace, fill);
        }
    }
}

#[test]
fn both_formats_produce_identical_bytes_on_repeated_runs() {
    for format in ["text", "json"] {
        assert_eq!(
            stdout(run_fixture("walkthrough", Some(format))),
            stdout(run_fixture("walkthrough", Some(format))),
        );
    }
}

#[test]
fn json_matches_the_engine_result_and_ends_with_a_newline() {
    let read = |file| fs::read(fixture("walkthrough", file)).unwrap();
    let candles = serde_json::from_slice(&read("candles.json")).unwrap();
    let contributions = serde_json::from_slice(&read("contributions.json")).unwrap();
    let result =
        trellis_replay::replay(&candles, &contributions, ReplaySettings::default()).unwrap();
    let output = stdout(run_fixture("walkthrough", Some("json")));
    assert_eq!(output.last(), Some(&b'\n'));
    let actual: Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(actual, serde_json::to_value(result).unwrap());
}

#[test]
fn every_fixture_succeeds_in_both_formats() {
    for scenario in SCENARIOS {
        let text = String::from_utf8(stdout(run_fixture(scenario, Some("text")))).unwrap();
        assert!(text.contains("Final valuation"), "{scenario}");
        assert_eq!(replay(scenario)["instrument"], "BTC/USDT", "{scenario}");
    }
}

#[derive(Clone, Copy)]
enum InputFile {
    Candles,
    Contributions,
}

struct TempInput {
    path: PathBuf,
    kind: InputFile,
}

impl TempInput {
    fn new(name: &str, kind: InputFile) -> Self {
        Self {
            path: std::env::temp_dir()
                .join(format!("trellis-cli-{}-{name}.json", std::process::id())),
            kind,
        }
    }

    fn with_change(name: &str, kind: InputFile, change: impl FnOnce(&mut Value)) -> Self {
        let file = Self::new(name, kind);
        let filename = match kind {
            InputFile::Candles => "candles.json",
            InputFile::Contributions => "contributions.json",
        };
        let input = fs::read(fixture("walkthrough", filename)).unwrap();
        let mut data = serde_json::from_slice(&input).unwrap();
        change(&mut data);
        fs::write(&file.path, serde_json::to_vec_pretty(&data).unwrap()).unwrap();
        file
    }

    fn run(&self, format: &str) -> Output {
        match self.kind {
            InputFile::Candles => run(
                &self.path,
                &fixture("walkthrough", "contributions.json"),
                Some(format),
            ),
            InputFile::Contributions => run(
                &fixture("walkthrough", "candles.json"),
                &self.path,
                Some(format),
            ),
        }
    }
}

impl Drop for TempInput {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

#[test]
fn owner_exercise_marks_scheduled_btc_at_11000() {
    let market = TempInput::with_change("exercise", InputFile::Candles, |input| {
        input["candles"][2]["close"] = json!("11000");
    });
    let trace: Value = serde_json::from_slice(&stdout(market.run("json"))).unwrap();
    let scheduled = summary(&trace, SCHEDULED);
    assert_eq!(scheduled["final_close_price"], "11000");
    assert_mark(scheduled, "9.00000000", "0.01000000", "119.00000000");
}

fn assert_error(input: &TempInput, messages: &[&str]) {
    let output = input.run("json");
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    assert!(!stderr.contains("panicked"), "{stderr}");
    assert!(stderr.contains(input.path.to_str().unwrap()), "{stderr}");
    for message in messages {
        assert!(stderr.contains(message), "missing {message:?} in {stderr}");
    }
}

#[test]
fn missing_file_reports_its_path() {
    assert_error(&TempInput::new("missing", InputFile::Candles), &["reading"]);
}

#[test]
fn malformed_json_reports_its_path() {
    let market = TempInput::new("malformed", InputFile::Candles);
    fs::write(&market.path, br#"{"label": }"#).unwrap();
    assert_error(&market, &["expected value"]);
}

#[test]
fn numeric_json_decimal_reports_its_path() {
    let market = TempInput::with_change("numeric", InputFile::Candles, |input| {
        input["candles"][0]["open"] = json!(10000);
    });
    assert_error(&market, &["expected a string"]);
}

#[test]
fn invalid_engine_input_reports_its_path_and_reason() {
    let market = TempInput::with_change("invalid", InputFile::Candles, |input| {
        input["candles"] = json!([]);
    });
    assert_error(&market, &["candle list is empty"]);
}

#[test]
fn rejects_nonzero_ninth_decimal_digits_by_field() {
    for (kind, collection, field, value) in [
        (InputFile::Candles, "candles", "open", "10000.000000001"),
        (InputFile::Candles, "candles", "close", "10000.000000001"),
        (
            InputFile::Contributions,
            "contributions",
            "amount",
            "110.000000001",
        ),
        (
            InputFile::Contributions,
            "contributions",
            "purchase_budget",
            "100.000000001",
        ),
    ] {
        let input = TempInput::with_change(field, kind, |input| {
            input[collection][0][field] = json!(value);
        });
        assert_error(
            &input,
            &[&format!("{field} must have at most 8 decimal places")],
        );
    }
}

#[test]
fn rejects_subnanosecond_timestamps_by_field() {
    for (kind, collection, subject, field) in [
        (InputFile::Candles, "candles", "candle A", "open_time"),
        (InputFile::Candles, "candles", "candle A", "close_time"),
        (
            InputFile::Contributions,
            "contributions",
            "contribution \"c1\"",
            "time",
        ),
    ] {
        let input = TempInput::with_change(field, kind, |input| {
            input[collection][0][field] = json!("2026-01-01T00:00:00.0000000001Z");
        });
        assert_error(
            &input,
            &[&format!(
                "{subject}: {field} has a nonzero fractional-second digit beyond the ninth place"
            )],
        );
    }
}

#[test]
fn rejects_unknown_fields_in_each_input_object() {
    for (kind, collection) in [
        (InputFile::Candles, "candles"),
        (InputFile::Contributions, "contributions"),
    ] {
        let file = TempInput::with_change(collection, kind, |input| {
            input["unexpected_file_field"] = json!(true);
        });
        assert_error(&file, &["unknown field `unexpected_file_field`"]);

        let item = TempInput::with_change(&format!("{collection}-item"), kind, |input| {
            input[collection][0]["unexpected_item_field"] = json!(true);
        });
        assert_error(&item, &["unknown field `unexpected_item_field`"]);
    }
}

#[test]
fn accepts_decimal_trailing_zeros() {
    let contributions =
        TempInput::with_change("trailing-zeros", InputFile::Contributions, |input| {
            input["contributions"][0]["purchase_budget"] = json!("100.0000000000");
        });
    let trace: Value = serde_json::from_slice(&stdout(contributions.run("json"))).unwrap();
    assert_eq!(trace, replay("walkthrough"));
}

#[test]
fn large_contribution_in_one_candle_reports_exact_cash() {
    let market = TempInput::with_change("one-candle", InputFile::Candles, |input| {
        input["candles"].as_array_mut().unwrap().truncate(1);
    });
    let contributions =
        TempInput::with_change("large-contribution", InputFile::Contributions, |input| {
            input["contributions"][0]["amount"] = json!("100000000000000000000000");
        });
    let expected = "100000000000000000000000.00000000";
    let run_format = |format| stdout(run(&market.path, &contributions.path, Some(format)));
    let trace: Value = serde_json::from_slice(&run_format("json")).unwrap();
    let text = String::from_utf8(run_format("text")).unwrap();
    for portfolio in [SCHEDULED, DRAWDOWN] {
        assert_eq!(summary(&trace, portfolio)["cash"], expected);
        assert!(
            text.contains(&format!("[{portfolio}] {expected} USDT cash")),
            "{text}"
        );
    }
}

#[test]
fn fully_invested_portfolios_report_exact_equity_at_a_large_final_close() {
    // Both 100 USDT budgets buy 1 BTC at their respective next opens.
    // The extra 1 USDT per portfolio goes to the fee.
    let final_close = "100000000000000000000.00000001";
    let market = TempInput::with_change("large-final-close", InputFile::Candles, |input| {
        input["candles"][0]["close"] = json!("200");
        input["candles"][1]["open"] = json!("100");
        input["candles"][1]["close"] = json!("100");
        input["candles"][2]["open"] = json!("100");
        input["candles"][2]["close"] = json!(final_close);
    });
    let contributions =
        TempInput::with_change("fully-invested", InputFile::Contributions, |input| {
            input["contributions"][0]["amount"] = json!("101");
        });
    let run_format = |format| stdout(run(&market.path, &contributions.path, Some(format)));
    let trace: Value = serde_json::from_slice(&run_format("json")).unwrap();
    let text = String::from_utf8(run_format("text")).unwrap();
    for portfolio in [SCHEDULED, DRAWDOWN] {
        let summary = summary(&trace, portfolio);
        assert_eq!(purchases(summary)[0]["outcome"], "filled");
        assert_eq!(summary["final_close_price"], final_close);
        assert_mark(summary, "0.00000000", "1.00000000", final_close);
        let expected = format!(
            "  [{portfolio}] 0.00000000 USDT cash + 1.00000000 BTC x {final_close} USDT/BTC = {final_close} USDT equity"
        );
        assert!(text.lines().any(|line| line == expected), "{text}");
    }
}

#[test]
fn reports_the_exact_drawdown_trigger_and_floored_observation() {
    let market = TempInput::with_change("drawdown-precision", InputFile::Candles, |input| {
        input["candles"][0]["close"] = json!("1.00000001");
        input["candles"][1]["close"] = json!("0.90000001");
    });
    let trace: Value = serde_json::from_slice(&stdout(market.run("json"))).unwrap();
    let decision = events(&trace)
        .iter()
        .find(|event| {
            event["kind"] == "decision"
                && event["portfolio"] == DRAWDOWN
                && event["observed_close"] == "0.90000001"
        })
        .unwrap();
    fields(
        decision,
        &[
            ("action", "wait"),
            ("drawdown", "0.09999999"),
            ("trigger_price", "0.9000000090"),
        ],
    );
    let text = String::from_utf8(stdout(market.run("text"))).unwrap();
    assert!(
        text.contains("drawdown 0.09999999 (threshold 0.10) | trigger 0.9000000090"),
        "{text}"
    );
}
