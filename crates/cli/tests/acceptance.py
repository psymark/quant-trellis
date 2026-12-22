"""Independently reconcile the worked backtest through the compiled CLI."""

import hashlib
import json
from decimal import Decimal
from pathlib import Path
from subprocess import check_output
import sys
from tempfile import TemporaryDirectory


ROOT = Path(__file__).resolve().parents[3]
FIXTURE = ROOT / "fixtures/programmable-backtest"
BINARY = Path(sys.argv[1])


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def reconcile(result):
    events = result["events"]
    assert [event["id"] for event in events] == list(range(1, len(events) + 1))

    def select(kind):
        return [event for event in events if event["kind"] == kind]

    def follow(origin, field, kind):
        target = events[origin[field] - 1]
        assert target["id"] == origin[field] and target["kind"] == kind
        if "portfolio" in target:
            assert target["portfolio"] == "staged-entry"
        return target

    decisions = select("decision")
    assert [d["action"] for d in decisions] == ["buy", "buy", "sell", "hold"]
    assert [follow(d, "candle_close_id", "candle_close")["candle_index"]
            for d in decisions] == [0, 1, 2, 3]
    deposit, = select("deposit")
    assert deposit["deposit_id"] == "d1"
    positions = {"USDT": Decimal(0), "BTC": Decimal(0)}
    ledger_entries = iter(select("ledger_entry"))

    def check_entry(cause, field, asset, amount):
        row = follow(cause, field, "ledger_entry")
        assert next(ledger_entries) == row
        assert row["cause_id"] == cause["id"] and row["asset"] == asset
        assert Decimal(row["amount"]) == amount and row["time"] == cause["time"]
        positions[asset] += amount
        assert Decimal(row["position_after"]) == positions[asset]

    check_entry(deposit, "ledger_entry_id", "USDT", Decimal("250"))
    expected = [
        ("10000", "0.01000000", "100.00000000", "1.00000000", "149", "0.01"),
        ("9200", "0.00543478", "49.99997600", "0.49999976", "98.50002424", "0.01543478"),
        ("12000", "0.00400000", "48.00000000", "0.48000000", "146.02002424", "0.01143478"),
    ]
    assert len(select("fee")) == len(select("fill")) == 3
    for i, (fill, values) in enumerate(zip(select("fill"), expected, strict=True)):
        price, quantity, gross_notional, fee, usdt, btc = values
        decision = follow(fill, "decision_id", "decision")
        assert decision == decisions[i] and decision["action"] == fill["side"]
        opened = follow(fill, "candle_open_id", "candle_open")
        assert opened["candle_index"] == i + 1
        assert decision["time"] == opened["time"] == fill["time"]
        assert opened["open"] == fill["price"] == price
        assert fill["quantity_btc"] == quantity and fill["gross_notional_usdt"] == gross_notional
        charged = follow(fill, "fee_id", "fee")
        assert charged["amount"] == fee and charged["fill_id"] == fill["id"]
        assert charged["asset"] == "USDT"
        sign = 1 if fill["side"] == "buy" else -1
        check_entry(fill, "usdt_ledger_entry_id", "USDT", -sign * Decimal(gross_notional))
        check_entry(fill, "btc_ledger_entry_id", "BTC", sign * Decimal(quantity))
        check_entry(charged, "ledger_entry_id", "USDT", -Decimal(fee))
        assert positions == {"USDT": Decimal(usdt), "BTC": Decimal(btc)}
    assert next(ledger_entries, None) is None
    portfolio, = result["portfolios"]
    assert portfolio["portfolio"] == "staged-entry"
    assert portfolio["summary"] == {
        "position_usdt": "146.02002424", "position_btc": "0.01143478",
        "btc_position_value_usdt": "125.78258000", "equity_usdt": "271.80260424",
        "total_deposited_usdt": "250.00000000", "total_fees_usdt": "1.97999976",
    }


def check(directory):
    strategy = directory / "strategy.py"
    strategy.write_bytes((ROOT / "examples/staged_entry.py").read_bytes())
    deposits = FIXTURE / "deposits.json"
    candles = FIXTURE / "candles.json"

    def run(market, source):
        return check_output([
            BINARY, "backtest", "--candles", market, "--deposits", deposits,
            "--strategy", source, "--python", sys.executable, "--fee-rate", "0.01",
            "--format", "json",
        ])

    raw = run(candles, strategy)
    renamed = strategy.rename(directory / "renamed.py")
    assert raw == run(candles, renamed)
    result = json.loads(raw)
    assert result["schema"] == "quant-trellis.backtest.v4"
    assert result["trading_pair"] == "BTC/USDT"
    assert result["settings"] == {"fee_rate": "0.01"}
    assert result["candles_sha256"] == digest(candles)
    assert result["deposits_sha256"] == digest(deposits)
    assert result["engine"]["executable_sha256"] == digest(BINARY)
    meta, = result["strategies"]
    assert meta["portfolio"] == "staged-entry"
    assert (meta["id"], meta["version"], meta["api_version"]) == ("staged-entry", "1.0.0", 2)
    assert meta["source_sha256"] == digest(renamed)
    assert meta["python"]["executable_sha256"] == digest(Path(sys.executable))
    assert meta["python"]["version"] and meta["python"]["build"]
    reconcile(result)

    market = json.loads(candles.read_bytes())
    market["candles"][1]["open"] = "10050"
    changed = directory / "changed.json"
    changed.write_text(json.dumps(market))
    other = json.loads(run(changed, renamed))
    stop = next(e["id"] for e in result["events"] if e["kind"] == "decision")
    assert result["events"][:stop] == other["events"][:stop]
    fill = next(e for e in other["events"] if e["kind"] == "fill")
    assert fill["quantity_btc"] == "0.00995024"


with TemporaryDirectory() as tmp:
    check(Path(tmp))
