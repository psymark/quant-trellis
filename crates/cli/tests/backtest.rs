//! Golden outputs omit only the build-specific executable digest, checked separately.
//! Regenerate with `TRELLIS_BLESS=1 cargo test -p trellis-cli --test backtest`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::arithmetic_side_effects
)]

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use serde_json::{Value, json};
use trellis_backtest::sha256;

const BIN: &str = env!("CARGO_BIN_EXE_trellis");

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures")
        .join(name)
}

fn backtest(name: &str) -> Command {
    let mut command = Command::new(BIN);
    command
        .arg("backtest")
        .arg("--candles")
        .arg(fixture(name).join("candles.json"))
        .arg("--deposits")
        .arg(fixture(name).join("deposits.json"));
    command
}

fn output(command: &mut Command) -> String {
    let run = command.output().unwrap();
    assert!(
        run.status.success(),
        "{command:?}: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(run.stderr, Vec::<u8>::new());
    String::from_utf8(run.stdout).unwrap()
}

fn golden(path: &Path, actual: &str) {
    if std::env::var("TRELLIS_BLESS").as_deref() == Ok("1") {
        fs::write(path, actual).unwrap();
    }
    assert_eq!(
        fs::read_to_string(path).unwrap(),
        actual,
        "{}",
        path.display()
    );
}

#[test]
fn builtins_match_both_formats() {
    let digest = sha256(&fs::read(BIN).unwrap());
    for name in [
        "walkthrough",
        "above-trigger",
        "final-close-buy",
        "future-price-change",
        "insufficient-funds",
        "same-time-deposits",
        "staggered-deposits",
    ] {
        let dir = fixture(name);
        let text = output(&mut backtest(name));
        golden(&dir.join("expected.txt"), &text);
        let json = output(backtest(name).args(["--format", "json"]));
        let report: Value = serde_json::from_str(&json).unwrap();
        assert_eq!(report["engine"]["executable_sha256"], digest);
        assert_eq!(report["schema"], "quant-trellis.backtest.v4");
        golden(
            &dir.join("expected.json"),
            &json.replace(&digest, "<executable_sha256>"),
        );
        let ids: Vec<_> = text
            .lines()
            .filter_map(|l| l.strip_prefix('#'))
            .map(|l| {
                l.split_whitespace()
                    .next()
                    .unwrap()
                    .parse::<usize>()
                    .unwrap()
            })
            .collect();
        let events = report["events"].as_array().unwrap();
        assert_eq!(ids.len(), events.len());
        for (i, event) in events.iter().enumerate() {
            assert_eq!(ids[i], i + 1);
            assert_eq!(event["id"], ids[i]);
        }
        if name == "walkthrough" {
            assert_eq!(
                report["portfolios"][0]["summary"]["equity_usdt"],
                "129.00000000"
            );
            assert_eq!(
                report["portfolios"][1]["summary"]["equity_usdt"],
                "139.43476848"
            );
        }
    }
}

#[test]
fn settings_and_modes() {
    let report: Value = serde_json::from_str(&output(backtest("walkthrough").args([
        "--format",
        "json",
        "--fee-rate",
        "0",
        "--scheduled-every",
        "2",
        "--price-drawdown-threshold",
        "1",
        "--requested-notional-usdt",
        "50",
    ])))
    .unwrap();
    assert_eq!(report["settings"], json!({"fee_rate":"0"}));
    assert_eq!(
        report["strategies"],
        json!([
            {
                "portfolio":"scheduled", "id":"scheduled", "version":"2.0.0",
                "settings":{"requested_notional_usdt":"50","scheduled_every":2}
            },
            {
                "portfolio":"drawdown", "id":"drawdown", "version":"2.0.0",
                "settings":{"requested_notional_usdt":"50","price_drawdown_threshold":"1"}
            }
        ])
    );
    assert_eq!(
        report["portfolios"][0]["summary"]["equity_usdt"],
        "120.00000000"
    );
    for args in [
        &["--scheduled-every", "0"][..],
        &["--fee-rate", "1"],
        &["--fee-rate", "1e-3"],
        &["--price-drawdown-threshold", "1.01"],
        &["--requested-notional-usdt", "0"],
        &["--python", "python3"],
        &["--strategy", "unused", "--scheduled-every", "7"],
        &["--strategy", "unused", "--price-drawdown-threshold", "0.10"],
        &["--strategy", "unused", "--requested-notional-usdt", "100"],
        &["--strategy", "builtin:unknown"],
        &["--strategy", "builtin:drawdown", "--scheduled-every", "7"],
        &["--strategy", "builtin:scheduled", "--python", "python3"],
        &["--from", "2026-01-01T12:00:00Z"],
        &["--from", "2026-01-03", "--to", "2026-01-02"],
    ] {
        let run = backtest("walkthrough").args(args).output().unwrap();
        assert!(
            !run.status.success() && run.stdout.is_empty() && !run.stderr.is_empty(),
            "{args:?}"
        );
        assert!(!String::from_utf8_lossy(&run.stderr).contains("reading unused"));
    }
}

#[test]
fn import_can_feed_backtest() {
    let dir = std::env::temp_dir().join(format!("trellis-import-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let csv = dir.join("data.csv");
    let bytes = b"1735689600000000,10000,11000,8900,9000,1.23,1735775999999999,0,1,0,0,0\n";
    fs::write(&csv, bytes).unwrap();
    let raw = output(
        Command::new(BIN)
            .args([
                "import-candles",
                "binance-spot",
                "--interval",
                "1d",
                "--timestamp-unit",
                "us",
                "--csv",
            ])
            .arg(&csv),
    );
    let market: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(market["source"]["csv_sha256"], sha256(bytes));
    assert_eq!(market["candles"][0]["close_time"], "2025-01-02T00:00:00Z");
    let candles = dir.join("candles.json");
    let deposits = dir.join("deposits.json");
    fs::write(&candles, raw).unwrap();
    fs::write(
        &deposits,
        r#"{"schema":"quant-trellis.deposits.v2","asset":"USDT","deposits":[]}"#,
    )
    .unwrap();
    let mut command = Command::new(BIN);
    command
        .args(["backtest", "--candles"])
        .arg(&candles)
        .arg("--deposits")
        .arg(&deposits);
    assert!(output(&mut command).contains("unfilled"));
    let invalid = json!({
        "schema":"quant-trellis.deposits.v2",
        "asset":"USDT",
        "deposits":[{"id":"bad","time":"2026-01-01T00:00:00Z","amount":"1"}]
    });
    fs::write(&deposits, invalid.to_string()).unwrap();
    let error = command.output().unwrap();
    assert!(!error.status.success() && error.stdout.is_empty());
    assert!(String::from_utf8_lossy(&error.stderr).contains("deposits.json"));
    let mut malformed = market;
    malformed["candles"][0]["volume"] = json!(1);
    fs::write(&candles, malformed.to_string()).unwrap();
    let error = command.output().unwrap();
    assert!(!error.status.success() && error.stdout.is_empty());
    let diagnostic = String::from_utf8_lossy(&error.stderr);
    assert!(diagnostic.contains("candles.json") && diagnostic.contains("candles[0].volume"));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn import_joins_csvs_across_the_change_of_timestamp_unit() {
    let dir = std::env::temp_dir().join(format!("trellis-join-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let files = [
        (
            "2024-12.csv",
            "1735603200000,10000,11000,8900,9000,1,1735689599999,0,1,0,0,0\n",
        ),
        (
            "2025-01.csv",
            "1735689600000000,9000,11000,8900,9500,1,1735775999999999,0,1,0,0,0\n",
        ),
    ];
    for (name, content) in files {
        fs::write(dir.join(name), content).unwrap();
    }
    let import = |names: [&str; 2]| {
        Command::new(BIN)
            .current_dir(&dir)
            .args(["import-candles", "binance-spot", "--interval", "1d"])
            .args(["--timestamp-unit", "auto", "--csv"])
            .args(names)
            .output()
            .unwrap()
    };
    let joined = import(["2024-12.csv", "2025-01.csv"]);
    let reversed = import(["2025-01.csv", "2024-12.csv"]);
    fs::remove_dir_all(&dir).unwrap();
    let market: Value = serde_json::from_slice(&joined.stdout).unwrap();
    assert_eq!(market["candles"].as_array().unwrap().len(), 2);
    assert_eq!(market["source"]["parts"][0]["timestamp_unit"], "ms");
    assert_eq!(market["source"]["parts"][1]["timestamp_unit"], "us");
    assert!(!reversed.status.success() && reversed.stdout.is_empty());
    let error = String::from_utf8_lossy(&reversed.stderr);
    assert!(
        error.contains("2024-12.csv opens at") && error.contains("2025-01.csv closes at"),
        "{error}"
    );
}

#[test]
fn a_period_limits_the_comparison() {
    let report: Value = serde_json::from_str(&output(backtest("walkthrough").args([
        "--from",
        "2026-01-02",
        "--format",
        "json",
    ])))
    .unwrap();
    assert_eq!(
        report["period"],
        json!({"from":"2026-01-02T00:00:00Z","to":"2026-01-04T00:00:00Z","deposits_outside":1})
    );
    assert_eq!(report["events"][0]["candle"], "B");
}

#[test]
fn programmable_workflow() {
    let status = Command::new("python3")
        .args(["-I", "tests/acceptance.py", BIN])
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
fn dca_examples_differ_only_in_the_cash_they_hold_back() {
    let example = |name: &str| {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples")
            .join(name)
    };
    let report: Value = serde_json::from_str(&output(
        backtest("walkthrough")
            .args(["--format", "json", "--strategy"])
            .arg(example("plain_dca.py"))
            .arg("--strategy")
            .arg(example("dip_reserve_dca.py")),
    ))
    .unwrap();
    let requested: Vec<_> = report["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| event["action"] == "buy")
        .map(|event| (&event["portfolio"], &event["requested_notional_usdt"]))
        .collect();
    // 110 / 1.01 and half of it, rounded down to whole cents.
    assert_eq!(
        requested,
        [
            (&json!("plain-dca"), &json!("108.91")),
            (&json!("dip-reserve-dca"), &json!("54.45"))
        ]
    );
}

#[test]
fn python_text_includes_the_partial_sale_and_final_positions() {
    let text = output(
        backtest("programmable-backtest")
            .arg("--strategy")
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/staged_entry.py")),
    );
    assert!(text.contains(r#"Strategy "staged-entry" v1.0.0"#));
    assert!(text.contains("decision action=sell candle_close_id=#"));
    assert!(text.contains(r#"quantity_btc=0.004 reason="Reduce after recovery""#));
    assert!(text.contains("price=12000 quantity_btc=0.00400000 side=sell"));
    assert!(text.contains("position_usdt=146.02002424 equity_usdt=271.80260424"));
}
