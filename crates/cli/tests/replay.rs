//! Acceptance checks through the `trellis` binary. Each fixture directory
//! holds its inputs and the expected text and JSON output. Regenerate the
//! expected files after an intended output change with
//! `TRELLIS_BLESS=1 cargo test -p trellis-cli`, then review the diff.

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
    sync::atomic::{AtomicUsize, Ordering},
};

use rust_decimal::{Decimal, RoundingStrategy};
use serde_json::{Value, json};
use trellis_replay::ReplaySettings;

const SCHEDULED: &str = "scheduled";
const DRAWDOWN: &str = "drawdown";
const GOLDEN_FILES: [(&str, &str); 2] = [("text", "expected.txt"), ("json", "expected.json")];

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Every directory under `fixtures/`, in name order.
fn scenarios() -> Vec<String> {
    let mut names = fs::read_dir(repository().join("fixtures"))
        .unwrap()
        .map(|entry| entry.unwrap())
        .filter(|entry| entry.file_type().unwrap().is_dir())
        .map(|entry| entry.file_name().into_string().unwrap())
        .collect::<Vec<_>>();
    names.sort();
    assert!(names.len() >= 7, "{names:?}");
    names
}

fn fixture(scenario: &str, file: &str) -> PathBuf {
    repository().join("fixtures").join(scenario).join(file)
}

fn replay_command(candles: &Path, contributions: &Path, format: &str) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_trellis"));
    command
        .arg("replay")
        .arg("--candles")
        .arg(candles)
        .arg("--contributions")
        .arg(contributions)
        .args(["--format", format]);
    command
}

fn run(candles: &Path, contributions: &Path, format: &str) -> Output {
    replay_command(candles, contributions, format)
        .output()
        .unwrap()
}

fn fixture_command(scenario: &str, format: &str) -> Command {
    replay_command(
        &fixture(scenario, "candles.json"),
        &fixture(scenario, "contributions.json"),
        format,
    )
}

fn run_fixture(scenario: &str, format: &str) -> String {
    stdout(fixture_command(scenario, format).output().unwrap())
}

fn stdout(output: Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    assert_eq!(stderr, "");
    String::from_utf8(output.stdout).unwrap()
}

fn replay(scenario: &str) -> Value {
    serde_json::from_str(&run_fixture(scenario, "json")).unwrap()
}

fn events(trace: &Value) -> &[Value] {
    trace["events"].as_array().unwrap()
}

fn event<'a>(trace: &'a Value, id: &Value) -> &'a Value {
    let index = id
        .as_u64()
        .unwrap_or_else(|| panic!("expected an event ID, got {id}"));
    let event = &events(trace)[usize::try_from(index).unwrap() - 1];
    assert_eq!(event["id"], *id);
    event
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

fn decimal(record: &Value, key: &str) -> Decimal {
    let text = record[key].as_str();
    Decimal::from_str_exact(text.unwrap_or_else(|| panic!("{key} in {record}"))).unwrap()
}

fn fields(value: &Value, expected: &[(&str, &str)]) {
    for &(key, expected) in expected {
        assert_eq!(value[key], expected, "{key} in {value}");
    }
}

fn assert_mark(summary: &Value, cash: &str, btc: &str, equity: &str) {
    fields(summary, &[("cash", cash), ("btc", btc), ("equity", equity)]);
}

#[test]
fn reports_output_errors_when_the_reader_closes_the_pipe() {
    for (format, _) in GOLDEN_FILES {
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        let output = fixture_command("walkthrough", format)
            .stdout(writer)
            .output()
            .unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert_eq!(output.status.code(), Some(1), "{format}: {stderr}");
        assert!(
            stderr.starts_with("error: writing replay output:"),
            "{format}: {stderr}"
        );
    }
}

#[test]
fn every_fixture_matches_its_expected_output() {
    let bless = std::env::var_os("TRELLIS_BLESS").is_some();
    for scenario in scenarios() {
        for (format, file) in GOLDEN_FILES {
            let actual = run_fixture(&scenario, format);
            let path = fixture(&scenario, file);
            if bless {
                fs::write(&path, &actual).unwrap();
                continue;
            }
            let expected = fs::read_to_string(&path).unwrap_or_else(|error| {
                panic!(
                    "{}: {error}; create it with TRELLIS_BLESS=1",
                    path.display()
                )
            });
            if actual != expected {
                let line = actual
                    .lines()
                    .zip(expected.lines())
                    .position(|(actual, expected)| actual != expected)
                    .unwrap_or_else(|| actual.lines().count().min(expected.lines().count()));
                panic!(
                    "{} differs from the {format} output at line {}:\n  expected: {:?}\n  actual:   {:?}\n\
                     If the change is intended, rerun with TRELLIS_BLESS=1 and review the diff.",
                    path.display(),
                    line + 1,
                    expected.lines().nth(line),
                    actual.lines().nth(line),
                );
            }
        }
    }
}

/// What an agent does with the JSON alone: follow every link to an event of
/// the right kind and portfolio, then recompute balances and equity from the
/// postings.
#[test]
fn json_links_and_postings_reconcile_in_every_fixture() {
    for scenario in scenarios() {
        let trace = replay(&scenario);
        let all = events(&trace);
        for (index, event) in all.iter().enumerate() {
            assert_eq!(event["id"], index + 1, "{scenario}: IDs are positions");
            if let Some(previous) = index.checked_sub(1) {
                assert!(
                    all[previous]["time"].as_str() <= event["time"].as_str(),
                    "{scenario}: time order"
                );
            }
        }

        for fill in all.iter().filter(|event| event["kind"] == "fill") {
            let decision = event(&trace, &fill["decision_id"]);
            fields(decision, &[("kind", "decision"), ("action", "buy")]);
            let credit = event(&trace, &fill["contribution_event_id"]);
            assert_eq!(credit["kind"], "contribution_credited");
            assert_eq!(credit["contribution_id"], fill["contribution_id"]);
            assert_eq!(
                decision["contribution_event_id"],
                fill["contribution_event_id"]
            );
            let open = event(&trace, &fill["candle_opened_id"]);
            assert_eq!(open["open"], fill["price"], "{scenario}");
            let fee = event(&trace, &fill["fee_id"]);
            assert_eq!(fee["fill_id"], fill["id"], "{scenario}");
            for related in [decision, credit, fee] {
                assert_eq!(related["portfolio"], fill["portfolio"], "{scenario}");
            }

            let cost = format!("-{}", fill["purchase_cost"].as_str().unwrap());
            let quantity = fill["quantity"].as_str().unwrap().to_owned();
            let fee_amount = format!("-{}", fee["amount"].as_str().unwrap());
            for (id, cause_id, asset, amount) in [
                (&fill["cost_posting_id"], &fill["id"], "USDT", cost),
                (&fill["btc_posting_id"], &fill["id"], "BTC", quantity),
                (&fee["posting_id"], &fee["id"], "USDT", fee_amount),
            ] {
                let posting = event(&trace, id);
                fields(posting, &[("asset", asset), ("amount", &amount)]);
                assert_eq!(posting["cause_id"], *cause_id, "{scenario}");
            }
        }

        for portfolio in [SCHEDULED, DRAWDOWN] {
            let (mut cash, mut btc) = (Decimal::ZERO, Decimal::ZERO);
            for posting in all
                .iter()
                .filter(|event| event["portfolio"] == portfolio && event["kind"] == "posting")
            {
                let cause = event(&trace, &posting["cause_id"]);
                let expected_kind = match posting["cause"].as_str().unwrap() {
                    "contribution" => "contribution_credited",
                    other => other,
                };
                assert_eq!(cause["kind"], expected_kind, "{scenario}");
                let balance = match posting["asset"].as_str().unwrap() {
                    "USDT" => &mut cash,
                    "BTC" => &mut btc,
                    asset => panic!("{scenario}: unexpected asset {asset}"),
                };
                *balance += decimal(posting, "amount");
                assert_eq!(*balance, decimal(posting, "balance_after"), "{scenario}");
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
    }
}

#[test]
fn future_price_change_keeps_the_trace_through_b_close() {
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
    assert_eq!(summary(&original, SCHEDULED), summary(&changed, SCHEDULED));
    let quantity = |trace| decimal(summary(trace, DRAWDOWN), "btc");
    assert!(quantity(&changed) < quantity(&original));
}

#[test]
fn repeated_runs_produce_identical_bytes() {
    for scenario in scenarios() {
        for (format, _) in GOLDEN_FILES {
            assert_eq!(
                run_fixture(&scenario, format),
                run_fixture(&scenario, format),
                "{scenario} {format}"
            );
        }
    }
}

#[test]
fn json_matches_the_engine_result_and_ends_with_a_newline() {
    let read = |file| fs::read(fixture("walkthrough", file)).unwrap();
    let candles = serde_json::from_slice(&read("candles.json")).unwrap();
    let contributions = serde_json::from_slice(&read("contributions.json")).unwrap();
    let result =
        trellis_replay::replay(&candles, &contributions, ReplaySettings::default()).unwrap();
    let output = run_fixture("walkthrough", "json");
    assert!(output.ends_with("}\n"));
    let actual: Value = serde_json::from_str(&output).unwrap();
    assert_eq!(actual, serde_json::to_value(result).unwrap());
}

#[test]
fn replay_guide_sample_matches_the_walkthrough_output() {
    let guide = fs::read_to_string(repository().join("docs/replay.md")).unwrap();
    let (_, section) = guide.split_once("## Walkthrough output").unwrap();
    let (_, sample) = section.split_once("```text\n").unwrap();
    let (sample, _) = sample.split_once("```").unwrap();
    let output = run_fixture("walkthrough", "text");
    let mut lines = sample.lines().filter(|line| !line.is_empty()).peekable();
    assert!(lines.peek().is_some());
    for line in lines {
        assert!(
            output.lines().any(|actual| actual == line),
            "docs/replay.md shows a line that the walkthrough does not print:\n{line}"
        );
    }
}

#[derive(Clone, Copy)]
enum InputFile {
    Candles,
    Contributions,
}

/// A walkthrough input written to a temporary file that is unique to this
/// test process and call.
struct TempInput {
    path: PathBuf,
    kind: InputFile,
}

impl TempInput {
    fn new(name: &str, kind: InputFile) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let file = format!("trellis-cli-{}-{number}-{name}.json", std::process::id());
        Self {
            path: std::env::temp_dir().join(file),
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
                format,
            ),
            InputFile::Contributions => {
                run(&fixture("walkthrough", "candles.json"), &self.path, format)
            }
        }
    }
}

impl Drop for TempInput {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

#[test]
fn owner_exercise_marks_both_portfolios_at_11000() {
    let market = TempInput::with_change("exercise", InputFile::Candles, |input| {
        input["candles"][2]["close"] = json!("11000");
    });
    let trace: Value = serde_json::from_str(&stdout(market.run("json"))).unwrap();
    assert_eq!(summary(&trace, SCHEDULED)["final_close_price"], "11000");
    assert_mark(
        summary(&trace, SCHEDULED),
        "9.00000000",
        "0.01000000",
        "119.00000000",
    );
    assert_mark(
        summary(&trace, DRAWDOWN),
        "9.00004848",
        "0.01086956",
        "128.56520848",
    );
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
fn input_errors_report_the_path_and_field() {
    let numeric = TempInput::with_change("numeric", InputFile::Candles, |input| {
        input["candles"][0]["open"] = json!(10000);
    });
    assert_error(&numeric, &["expected a string"]);
    let precision = TempInput::with_change("precision", InputFile::Contributions, |input| {
        input["contributions"][0]["amount"] = json!("110.000000001");
    });
    assert_error(
        &precision,
        &["contribution \"c1\": amount must have at most 8 decimal places"],
    );
}

#[test]
fn invalid_engine_input_reports_its_path_and_reason() {
    let market = TempInput::with_change("invalid", InputFile::Candles, |input| {
        input["candles"] = json!([]);
    });
    assert_error(&market, &["candle list is empty"]);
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
    let run_format = |format| stdout(run(&market.path, &contributions.path, format));
    let trace: Value = serde_json::from_str(&run_format("json")).unwrap();
    let text = run_format("text");
    assert_eq!(events(&trace)[0]["amount"], expected);
    assert_eq!(events(&trace)[1]["balance_after"], expected);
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
    let run_format = |format| stdout(run(&market.path, &contributions.path, format));
    let trace: Value = serde_json::from_str(&run_format("json")).unwrap();
    let text = run_format("text");
    for portfolio in [SCHEDULED, DRAWDOWN] {
        let summary = summary(&trace, portfolio);
        assert_eq!(summary["planned_purchases"][0]["outcome"], "filled");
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
    let trace: Value = serde_json::from_str(&stdout(market.run("json"))).unwrap();
    let decision = events(&trace)
        .iter()
        .find(|event| {
            event["kind"] == "decision"
                && event["portfolio"] == DRAWDOWN
                && event["observed_close"] == "0.90000001"
        })
        .unwrap();
    fields(decision, &[("action", "wait"), ("reason", "above_trigger")]);
    fields(
        &decision["observation"],
        &[
            ("strategy", "drawdown"),
            ("drawdown", "0.09999999"),
            ("trigger_price", "0.9000000090"),
        ],
    );
    let text = stdout(market.run("text"));
    assert!(
        text.contains("drawdown 0.09999999 (threshold 0.10) | trigger 0.9000000090"),
        "{text}"
    );
}
