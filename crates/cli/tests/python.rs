#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::arithmetic_side_effects
)]

use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::atomic::{AtomicUsize, Ordering},
};

use serde_json::Value;

const METADATA: &str =
    "TRELLIS_API_VERSION = 2\nSTRATEGY_ID = 'context-test'\nSTRATEGY_VERSION = '1.0.0'\n";

#[test]
fn callbacks_see_completed_candles_and_their_own_previous_order() {
    let files = TempFiles::new();
    let strategy = files.strategy(
        r"
from decimal import Decimal
import os
import sys

assert 'TRELLIS_TEST_ENV' not in os.environ
assert 'PATH' not in os.environ
assert os.environ['PYTHONHASHSEED'] == '0'
assert not any('trellis-test-imports' in path for path in sys.path)
assert sys.stdin.read() == ''
print('strategy stdout diagnostic')
os.write(1, b'strategy native diagnostic\n')

seen = []

def on_close(context):
    assert set(context) == {'candle_index', 'candle', 'portfolio', 'fee_rate', 'previous_order'}
    index = context['candle_index']
    assert index == len(seen)
    seen.append(index)
    candle = context['candle']
    assert set(candle) == {'open_time', 'close_time', 'open', 'high', 'low', 'close', 'volume'}
    assert candle['open_time'] == f'2026-01-0{index + 1}T00:00:00Z'
    assert candle['close_time'] == f'2026-01-0{index + 2}T00:00:00Z'
    assert all(isinstance(candle[key], str) for key in ('open', 'high', 'low', 'close', 'volume'))
    assert context['fee_rate'] == '0.01'
    portfolio = context['portfolio']
    assert set(portfolio) == {'position_usdt', 'position_btc'}
    usdt = Decimal(portfolio['position_usdt'])
    btc = Decimal(portfolio['position_btc'])
    order = context['previous_order']
    if index == 0:
        assert order is None
        assert usdt == 250 and btc == 0
        return {'action': 'buy', 'requested_notional_usdt': '250', 'reason': 'Fee rejects this buy'}
    if index == 1:
        assert set(order) == {'status', 'side', 'reason'}
        assert order['status'] == 'rejected' and order['side'] == 'buy'
        assert order['reason'] == 'insufficient_usdt'
        assert usdt == 250 and btc == 0
        return {'action': 'buy', 'requested_notional_usdt': '100', 'reason': 'Use available USDT'}
    if index == 2:
        assert set(order) == {'status', 'side', 'price', 'quantity_btc', 'gross_notional_usdt', 'fee_usdt'}
        assert order['status'] == 'filled' and order['side'] == 'buy'
        assert Decimal(order['price']) == 9200
        assert Decimal(order['quantity_btc']) == Decimal('0.01086956')
        assert Decimal(order['gross_notional_usdt']) == Decimal('99.99995200')
        assert Decimal(order['fee_usdt']) == Decimal('0.99999952')
        assert usdt == Decimal('149.00004848') and btc == Decimal('0.01086956')
    if index == 3:
        assert order is None
        assert seen == [0, 1, 2, 3]
    return {'action': 'hold', 'reason': 'Keep position'}
",
    );
    let output = backtest(&strategy, &fixture("candles.json"))
        .env("TRELLIS_TEST_ENV", "synthetic")
        .env("PYTHONHASHSEED", "random")
        .env("PYTHONPATH", "trellis-test-imports")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("strategy stdout diagnostic"), "{stderr}");
    assert!(stderr.contains("strategy native diagnostic"), "{stderr}");
    let trace = parse(&output);
    assert_eq!(
        events(&trace)
            .iter()
            .filter_map(|event| event["action"].as_str())
            .collect::<Vec<_>>(),
        ["buy", "buy", "hold", "hold"]
    );
}

#[test]
fn startup_validates_the_interface_and_requires_a_reply() {
    let files = TempFiles::new();
    let path = files.strategy(
        "TRELLIS_API_VERSION = 999\ndef on_close(context):\n    return {'action': 'hold', 'reason': 'Wait'}\n",
    );
    assert_failure(&path, &["unsupported TRELLIS_API_VERSION"]);
    let path = files.strategy("STRATEGY_VERSION = 'invalid'\ndef on_close(context):\n    pass\n");
    assert_failure(&path, &["STRATEGY_VERSION", "semantic version"]);
    let path = files.strategy("import time\ntime.sleep(60)\n");
    assert_failure(&path, &["starting Python strategy", "timed out"]);
}

#[test]
fn rejects_invalid_decisions_and_exceptions_at_the_callback_candle() {
    let files = TempFiles::new();
    for (command, diagnostic) in [
        ("return []", "expected a dictionary"),
        (
            "return {'action': 'buy', 'requested_notional_usdt': 100, 'reason': 'Entry'}",
            "invalid Python strategy decision",
        ),
        (
            "return {'action': 'hold', 'reason': 'x' * 1048576}",
            "exceeds the message limit",
        ),
        ("raise RuntimeError('boom')", "RuntimeError: boom"),
        ("import os; os._exit(5)", "exited without a complete reply"),
    ] {
        let path = files.strategy(&format!("def on_close(context):\n    {command}\n"));
        assert_failure(&path, &["candle", "2026-01-02", diagnostic]);
    }
}

#[test]
fn action_must_be_a_string_and_match_the_exact_decision_shape() {
    let files = TempFiles::new();
    for decision in [
        "{'action': 'buy', 'requested_notional_usdt': '100', 'extra': 'x', 'reason': 'entry'}",
        "{'action': 0, 'requested_notional_usdt': '100', 'reason': 'entry'}",
        "{'action': 1, 'quantity_btc': '0.01', 'reason': 'exit'}",
        "{'action': 2, 'reason': 'wait'}",
        "{'action': True, 'reason': 'wait'}",
        "{'action': 'hold', 'requested_notional_usdt': None, 'reason': 'wait'}",
        "{'action': 'buy', 'quantity_btc': '1', 'reason': 'entry'}",
        "{'action': 'sell', 'quantity_btc': '1', 'extra': 'x', 'reason': 'exit'}",
    ] {
        let path = files.strategy(&format!("def on_close(ctx):\n    return {decision}\n"));
        assert_failure(&path, &["candle 0", "invalid Python strategy decision"]);
    }
}

#[test]
fn uncaught_thread_exception_prevents_a_success_result() {
    let files = TempFiles::new();
    let path = files.strategy(
        r"
import threading

def calculate():
    raise ValueError('indicator failed')

def on_close(context):
    thread = threading.Thread(target=calculate)
    thread.start()
    thread.join()
    return {'action': 'hold', 'reason': 'Wait'}
",
    );
    assert_failure(&path, &["candle 0", "ValueError: indicator failed"]);
}

#[test]
fn bounds_callback_and_shutdown_time_and_publishes_no_result() {
    let files = TempFiles::new();
    let path = files.strategy("import time\ndef on_close(context):\n    time.sleep(60)\n");
    assert_failure(&path, &["candle", "2026-01-02", "timed out"]);

    let path = files.strategy(
        "import atexit, time\natexit.register(time.sleep, 60)\ndef on_close(context):\n    return {'action': 'hold', 'reason': 'Wait'}\n",
    );
    assert_failure(&path, &["timed out during shutdown"]);
}

#[test]
fn a_finalization_exception_prevents_a_success_result() {
    let files = TempFiles::new();
    let path = files.strategy(
        r"
import atexit

@atexit.register
def finalize():
    raise RuntimeError('strategy finalization failed')

def on_close(context):
    return {'action': 'hold', 'reason': 'Wait'}
",
    );
    assert_failure(
        &path,
        &[
            "RuntimeError: strategy finalization failed",
            "Python worker exited",
        ],
    );
}

#[cfg(unix)]
#[test]
fn bare_interpreter_skips_path_entries_without_execute_access() {
    use std::os::unix::fs::PermissionsExt;

    let files = TempFiles::new();
    let decoy = files.directory.join("python3");
    fs::write(&decoy, b"#!/bin/sh\nexit 42\n").unwrap();
    fs::set_permissions(&decoy, fs::Permissions::from_mode(0o010)).unwrap();
    // A privileged process can execute mode 0010 despite owning the file.
    if Command::new(&decoy).status().is_ok() {
        return;
    }

    let original_path = env::var_os("PATH").unwrap();
    let search_path = env::join_paths(
        std::iter::once(files.directory.clone()).chain(env::split_paths(&original_path)),
    )
    .unwrap();
    let strategy =
        files.strategy("def on_close(context):\n    return {'action': 'hold', 'reason': 'Wait'}\n");
    let output = backtest(&strategy, &fixture("candles.json"))
        .env("PATH", search_path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Two revisions of one strategy, and a built-in, each trade as they would alone.
#[test]
fn compares_python_strategies_that_share_an_id() {
    let revision = |notional: &str| {
        format!(
            r"
bought = False
def on_close(context):
    global bought
    if bought:
        return {{'action': 'hold', 'reason': 'Bought'}}
    bought = True
    return {{'action': 'buy', 'requested_notional_usdt': '{notional}', 'reason': 'Enter'}}
"
        )
    };
    let files = [TempFiles::new(), TempFiles::new()];
    let small = files[0].strategy(&revision("50"));
    let large = files[1].strategy(&revision("100"));
    let candles = fixture("candles.json");
    let compare = || {
        backtest(&small, &candles)
            .arg("--strategy")
            .arg(&large)
            .args(["--strategy", "builtin:scheduled"])
            .output()
            .unwrap()
    };
    let output = compare();
    assert_eq!(output.stdout, compare().stdout);
    let compared = parse(&output);
    let names = |list: &str| {
        compared[list]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["portfolio"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let expected = ["context-test#1", "context-test#2", "scheduled"];
    assert_eq!(names("strategies"), expected);
    assert_eq!(names("portfolios"), expected);
    assert_ne!(
        compared["strategies"][0]["source_sha256"],
        compared["strategies"][1]["source_sha256"]
    );
    for (index, strategy) in [small, large].iter().enumerate() {
        let alone = parse(&backtest(strategy, &candles).output().unwrap());
        assert_eq!(alone["portfolios"][0]["portfolio"], "context-test");
        for part in ["summary", "performance"] {
            assert_eq!(
                compared["portfolios"][index][part],
                alone["portfolios"][0][part]
            );
        }
    }
}

#[test]
fn an_id_that_matches_a_numbered_portfolio_is_explained() {
    let hold = "def on_close(context):\n    return {'action': 'hold', 'reason': 'Wait'}\n";
    let files = [TempFiles::new(), TempFiles::new()];
    let shared = files[0].strategy(hold);
    let numbered = files[1].strategy(&format!("STRATEGY_ID = 'context-test#1'\n{hold}"));
    let output = backtest(&shared, &fixture("candles.json"))
        .arg("--strategy")
        .arg(&shared)
        .arg("--strategy")
        .arg(&numbered)
        .output()
        .unwrap();
    assert!(!output.status.success() && output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(r#"strategy IDs "context-test" and "context-test#1""#),
        "{stderr}"
    );
}

/// Each buy spends as much as the next deposit adds, so cash alone looks unchanged.
#[test]
fn the_dip_reserve_example_invests_deposits_on_consecutive_candles() {
    let files = TempFiles::new();
    let mut candles: Value =
        serde_json::from_slice(&fs::read(fixture("candles.json")).unwrap()).unwrap();
    let mut deposits: Value =
        serde_json::from_slice(&fs::read(fixture("deposits.json")).unwrap()).unwrap();
    let mut schedule = Vec::new();
    for (candle, price) in candles["candles"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .zip(["10000", "6000", "6000", "6000"])
    {
        for field in ["open", "high", "low", "close"] {
            candle[field] = price.into();
        }
        let time = &candle["close_time"];
        schedule.push(serde_json::json!({"id": time, "time": time, "amount": "100"}));
    }
    deposits["deposits"] = schedule.into();
    let paths = ["candles.json", "deposits.json"].map(|name| files.directory.join(name));
    fs::write(&paths[0], candles.to_string()).unwrap();
    fs::write(&paths[1], deposits.to_string()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_trellis"))
        .args(["backtest", "--format", "json", "--fee-rate", "0"])
        .arg("--candles")
        .arg(&paths[0])
        .arg("--deposits")
        .arg(&paths[1])
        .arg("--strategy")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/dip_reserve_dca.py"))
        .output()
        .unwrap();
    let requested: Vec<_> = events(&parse(&output))
        .iter()
        .filter(|event| event["kind"] == "decision")
        .map(|event| event["requested_notional_usdt"].clone())
        .collect();
    // Half of the first deposit, then the reserve and every later deposit.
    assert_eq!(requested, ["50.00", "150.00", "100.00", "100.00"]);
}

#[test]
fn a_failing_strategy_is_named_and_prevents_the_comparison() {
    let files = [TempFiles::new(), TempFiles::new()];
    let hold = "def on_close(context):\n    return {'action': 'hold', 'reason': 'Wait'}\n";
    let good = files[0].strategy(hold);
    let bad = files[1].strategy("def on_close(context):\n    raise ValueError('broken')\n");
    let output = backtest(&good, &fixture("candles.json"))
        .arg("--strategy")
        .arg(&bad)
        .output()
        .unwrap();
    assert!(!output.status.success() && output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("context-test#2") && stderr.contains("broken"),
        "{stderr}"
    );
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/programmable-backtest")
        .join(name)
}

fn backtest(strategy: &Path, candles: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_trellis"));
    command
        .args(["backtest", "--format", "json", "--candles"])
        .arg(candles)
        .arg("--deposits")
        .arg(fixture("deposits.json"))
        .arg("--strategy")
        .arg(strategy);
    command
}

fn parse(output: &Output) -> Value {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn events(trace: &Value) -> &[Value] {
    trace["events"].as_array().unwrap()
}

fn assert_failure(path: &Path, messages: &[&str]) {
    let output = backtest(path, &fixture("candles.json")).output().unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    for message in messages {
        assert!(stderr.contains(message), "missing {message:?} in {stderr}");
    }
}

struct TempFiles {
    directory: PathBuf,
}

impl TempFiles {
    fn new() -> Self {
        static SEQUENCE: AtomicUsize = AtomicUsize::new(0);
        let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let directory =
            env::temp_dir().join(format!("trellis-python-{}-{sequence}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        Self { directory }
    }

    fn strategy(&self, body: &str) -> PathBuf {
        let strategy = self.directory.join("strategy.py");
        fs::write(&strategy, format!("{METADATA}{body}")).unwrap();
        strategy
    }
}

impl Drop for TempFiles {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
    }
}
