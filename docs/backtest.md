# Offline BTC/USDT spot backtest

Start with the [commands in the README](../README.md#run-the-offline-backtest). Every strategy uses the same Rust clock, execution rules and ledger. Use `--format json` for the full `quant-trellis.backtest.v4` record. Text uses the same one-based event IDs.

## File and strategy contracts

| Contract | Version | Key fields |
| --- | --- | --- |
| Candles | `quant-trellis.candles.v2` | `trading_pair` identifies BTC/USDT. |
| Deposits | `quant-trellis.deposits.v2` | `asset` identifies USDT. |
| Python strategy | `TRELLIS_API_VERSION = 2` | Read `position_btc` and `position_usdt` from `portfolio`. Specify `requested_notional_usdt` for buys and `quantity_btc` for sells. |
| Backtest result | `quant-trellis.backtest.v4` | `period` records what the run covered. `strategies` and `portfolios` share the `portfolio` names used in the trace. Fills and rejections report `gross_notional_usdt`. Each `ledger_entry` records its `asset`, signed `amount` and `position_after`. |

## Backtest rules

Each portfolio starts with zero USDT and zero BTC. Each deposit increases the USDT position by its full amount. Deposits and proceeds from sales can fund later buys. The strategy chooses the order size independently.

At a shared timestamp the engine does the following, in order.

1. Credit deposits in file order. A deposit inside a candle is available by its close.
2. Record the completed candle, then one decision per portfolio. A hold has a reason and creates no order.
3. Record the next open and attempt each pending trade once at that open price. A trade on the final close stays unfilled.

For a buy, divide the requested notional in USDT by the open and round down to eight BTC places. A sell specifies a BTC quantity and may close part or all of a position. Multiply quantity by price and round half up to eight USDT places. Apply `--fee-rate` (default `0.01`, from zero inclusive to one exclusive) to this rounded gross notional and round half up again. This simulation assumes fixed open prices with no slippage or volume limits.

A zero quantity, zero rounded gross notional, insufficient USDT for gross notional plus fee, or insufficient BTC ends the attempt with a rejection. Rejections and unfilled orders make no ledger entries and charge no fee. On a rejection, `fee_usdt` shows the attempted fee used in the affordability check. Each fill produces three ledger entries for the gross notional in USDT, the change in BTC and the fee in USDT, even when the fee is zero. Arithmetic errors fail the run. The final mark values remaining BTC at the last close, rounded half up to eight places. Final equity is the sum of the BTC and USDT position values. Compare equity with total deposits to distinguish funding from gains.

## Compare strategies

Pass `--strategy` once per strategy. Each value is a Python file, `builtin:scheduled` or `builtin:drawdown`. Without it, the CLI compares the two built-ins. Every strategy gets its own portfolio and the full deposit schedule, so it trades exactly as it would alone.

A portfolio takes the `STRATEGY_ID` of its strategy. When strategies share an ID, such as two revisions of one file, their portfolios are named `id#1`, `id#2` and so on in command order.

### Choose the backtest period

`--from` and `--to` take a UTC date or an RFC 3339 timestamp and must match a candle open and a candle close. `--to` is exclusive, so `--from 2022-01-01 --to 2023-01-01` covers 2022. Without a bound, the period extends to that end of the candles.

A requested bound leaves out the deposits beyond it, and `deposits_outside` counts them. A deposit exactly at `--to` belongs to the next period, even when `--to` is the final close, where omitting it would credit the deposit. Without `--from`, deposits before the first open still count. Without `--to`, a deposit after the final close is an error. Strategies see only candles inside the period, starting at index 0, so an indicator has to warm up within it.

### Read the performance

All four measurements are decimals rounded to eight places. Ratios are fractions, so `0.25` is 25%. They are `null` in JSON and `none` in text when there is nothing to measure.

| Field | Meaning |
| --- | --- |
| `time_weighted_return` | Equity growth compounded over each candle, with deposits removed |
| `max_portfolio_drawdown` | The largest fall from a peak of that return |
| `average_buy_price_usdt` | USDT spent on buys divided by BTC bought, before fees |
| `average_cash_share` | The mean of USDT divided by equity across candles |

Each candle runs from the equity at the previous close, plus the deposits credited there, to the equity at its own close before new deposits. In the walkthrough below, scheduled equity goes 110, 99, 129. Its return is 129 / 110 − 1 = `0.17272727` and its drawdown is 1 − 99 / 110 = `0.10000000`.

Portfolios in one comparison receive the same deposits, so **final equity shows which one ended with more**. The time-weighted return counts every candle equally. With regular deposits, the early candles of a small portfolio weigh as much as the later ones of a large portfolio, so the two can rank strategies differently.

## Walk through the built-ins

The built-ins trade two independent portfolios. Both request `--requested-notional-usdt` (default `100`) per entry.

- Scheduled buys at close index 0 and every `--scheduled-every` candles after that (default 7, positive integers only).
- The drawdown strategy measures price drawdown from the highest completed close. It buys on entry into the range at or below peak × (1 − `--price-drawdown-threshold`). The default threshold is `0.10` and the range is zero through one. Even a rejected attempt consumes that entry. A close above the trigger rearms the rule.

In the [walkthrough](../fixtures/walkthrough), each portfolio receives 110 USDT. Scheduled requests 100 USDT at A close and buys 0.01 BTC at B open for 100 plus 1 in fees. Drawdown waits for B to close at 9000, exactly 10% below the peak of 10000. It buys at C open for 9200 per BTC. C closes at 12000.

| Portfolio | BTC | Gross notional (USDT) | Fee USDT | USDT position | Equity USDT |
| --- | ---: | ---: | ---: | ---: | ---: |
| Scheduled | 0.01000000 | 100.00000000 | 1.00000000 | 9.00000000 | 129.00000000 |
| Drawdown | 0.01086956 | 99.99995200 | 0.99999952 | 9.00004848 | 139.43476848 |

In the [text trace](../fixtures/walkthrough/expected.txt), find a fill. Follow `decision_id` to the reason and `candle_close_id` to the observation. Follow `candle_open_id` to the price. Follow `usdt_ledger_entry_id` and `btc_ledger_entry_id` to the two position changes. The fee links to its own USDT ledger entry. Every ledger entry refers back to its cause. Sum signed amounts by portfolio and asset to recover both positions.

### Check the walkthrough

- **Order outcomes.** Add `--scheduled-every 1`. At C open, the scheduled strategy has 9 USDT and needs 100.99995152, so the second order is rejected. The final buy is unfilled. Equity stays at 129 USDT.
- **Deposits.** Try the [staggered deposits](../fixtures/staggered-deposits) with the default cadence. The USDT position increases without triggering a new scheduled buy.
- **Decision timing.** Compare the [walkthrough trace](../fixtures/walkthrough/expected.txt) with the [future price change trace](../fixtures/future-price-change/expected.txt). The decisions through B close are identical. At C open, the drawdown strategy buys less BTC at 9400 than it did at 9200 for the same requested notional.
- **Valuation.** In a copy of [the walkthrough candles](../fixtures/walkthrough/candles.json), change only C’s closing price to `11000` and pass the copy to `--candles`. The scheduled portfolio still holds 9 USDT and 0.01 BTC. Its final equity is 9 + 0.01 × 11000 = **119 USDT**.

## Write a strategy

Copy [plain_dca.py](../examples/plain_dca.py) or [staged_entry.py](../examples/staged_entry.py) and pass its path with `--strategy`. Select a CPython 3.11+ executable for all of them with `--python` (default `python3`). The CLI rejects a built-in setting that no selected strategy uses.

Declare `TRELLIS_API_VERSION = 2`, a nonempty string `STRATEGY_ID`, and a semantic version string `STRATEGY_VERSION`. A fresh worker loads the source once per run. Module state persists between calls. Each `on_close(context)` receives a dictionary with a zero-based `candle_index`, completed `candle` (UTC times and OHLCV), `portfolio` (`position_usdt`, `position_btc`), `fee_rate` and `previous_order`. Financial values are strings. The previous outcome is `None` on the first call or after a hold. Otherwise inspect `status` and `side`, plus `reason` for a rejection or `price`, `quantity_btc`, `gross_notional_usdt` and `fee_usdt` for a fill.

Return one dictionary with a nonblank single-line reason and positive trade sizes.

```python
{"action": "buy", "requested_notional_usdt": "100", "reason": "Entry signal"}
{"action": "sell", "quantity_btc": "0.004", "reason": "Reduce position"}
{"action": "hold", "reason": "Wait for recovery"}
```

Use trusted code only. The worker runs with your privileges. Use standard-library imports, `Decimal` from strings, stable ordering and deterministic state. Avoid wall time, external data, environment-dependent behavior and unseeded randomness. Keep diagnostics on stderr. Startup, callbacks and shutdown have a two-second deadline per exchange and a 1 MiB message limit. Worker errors fail the backtest without publishing a result.

The [worked example](specs/programmable-spot-backtester.md#fresh-checkout-acceptance-workflow) deposits 250 USDT at A close, buys twice, sells 0.004 BTC, then holds. Its ten ledger entries leave 146.02002424 USDT and 0.01143478 BTC. At 11000 per BTC that gives 271.80260424 USDT equity after 1.97999976 USDT in fees.

## Prepare inputs

Use [candles.json](../fixtures/programmable-backtest/candles.json) and [deposits.json](../fixtures/programmable-backtest/deposits.json) as templates. Candles must be adjacent, UTC-aligned `1m`, `1h` or `1d` intervals with exclusive close times. Prices must be positive, high and low must include open and close, and BTC volume must be nonnegative. Deposits may be empty, precede the first open or arrive through the final close. Use unique nonempty IDs and positive USDT amounts.

Use RFC 3339 timestamps with an offset or Z, up to nanosecond precision and no leap seconds. Decimal strings require whole digits and optional fractional digits, with no exponent, plus sign or spaces. At most eight fractional digits may be significant after trimming trailing zeros. Unknown fields are rejected.

### Import Binance Spot data

For example, download the January 2025 daily BTCUSDT Spot archive and its [published checksum](https://github.com/binance/binance-public-data#checksum) in a separate experiment directory. Keep the URL, checksum, verified ZIP and extracted CSV together because archives can be revised.

```sh
set -e
archive=BTCUSDT-1d-2025-01.zip
url=https://data.binance.vision/data/spot/monthly/klines/BTCUSDT/1d/$archive
printf '%s\n' "$url" > archive-url.txt
curl -fSLO "$url"
curl -fSLO "$url.CHECKSUM"
sha256sum -c "$archive.CHECKSUM"
unzip "$archive"
```

From the repository root, point the local importer at the extracted headerless 12-column CSV.

```sh
cargo run --locked -q -p trellis-cli -- import-candles binance-spot \
  --csv /path/to/BTCUSDT-1d-2025-01.csv --interval 1d --timestamp-unit us > candles.json
```

Use `ms` before 2025-01-01 and `us` from that date for Binance Vision Spot, or `auto` to detect the unit of each file. The converter adds one source tick to the inclusive close, validates the candles and records the raw CSV SHA-256 and unit. Supply deposits dated for the imported period.

Pass several CSVs to `--csv` in time order to join them. Each must start where the previous one ends. The result lists the digest and unit of each file under `source.parts`.

### Compare strategies on real prices

This compares two ways to invest 100 USDT a week from 2021 through 2024. [plain_dca.py](../examples/plain_dca.py) spends each deposit at the next open. [dip_reserve_dca.py](../examples/dip_reserve_dca.py) invests half of its cash and holds the rest until the price is 30% below its peak. In a separate experiment directory, download the 48 monthly archives and create the deposits.

```bash
set -e
base=https://data.binance.vision/data/spot/monthly/klines/BTCUSDT/1d
for month in 202{1..4}-{01..12}; do
  archive=BTCUSDT-1d-$month.zip
  curl -fsSO "$base/$archive" -O "$base/$archive.CHECKSUM"
  sha256sum -c "$archive.CHECKSUM"
  unzip -q "$archive"
done
python3 - > deposits.json <<'PY'
from datetime import date, timedelta
import json

weeks = [date(2021, 1, 1) + timedelta(weeks=n) for n in range(209)]
print(json.dumps({"schema": "quant-trellis.deposits.v2", "asset": "USDT", "deposits": [
    {"id": f"week-{day}", "time": f"{day}T00:00:00Z", "amount": "100"} for day in weeks]}))
PY
```

From the repository root, import the candles and compare the strategies with a 0.1% fee.

```sh
data=/path/to/experiment
cargo run --locked -q -p trellis-cli -- import-candles binance-spot \
  --csv "$data"/BTCUSDT-1d-*.csv --interval 1d --timestamp-unit auto > "$data/candles.json"
cargo run --locked -q -p trellis-cli -- backtest \
  --candles "$data/candles.json" --deposits "$data/deposits.json" --fee-rate 0.001 \
  --strategy examples/plain_dca.py --strategy examples/dip_reserve_dca.py | tail -n 7
```

Both portfolios receive 20,900 USDT.

| Portfolio | Final equity (USDT) | Time-weighted return | Max portfolio drawdown | Average buy price (USDT) | Average cash share |
| --- | ---: | ---: | ---: | ---: | ---: |
| plain-dca | 55827.46822176 | 2.17163040 | 0.76653354 | 34996.82923327 | 0.00068539 |
| dip-reserve-dca | 55750.22634183 | 1.78299700 | 0.76514741 | 34940.29702405 | 0.01490807 |

Holding a reserve bought BTC slightly cheaper but ended with slightly less, because 100 USDT was still uninvested. The returns differ far more than the final equity because the reserve missed part of the early 2021 rise, when both portfolios were small. Add `--from 2022-01-01 --to 2023-01-01` to see the order change in a falling market.

## Reproduce and inspect

Keep the exact input bytes, strategy, CLI binary, settings and CPython distribution including its standard library. Pin the distribution with an immutable image or archived environment. The JSON identifies the CLI and input files by SHA-256, includes strategy versions, and records the Python source digest, API version, interpreter build and executable digest when applicable. The interpreter digest alone cannot identify the standard library. Compare two saved JSON runs with `cmp`. The checked-in built-in JSON snapshots use `<executable_sha256>` for the build-specific digest, which the CLI tests check separately.

Read [the CLI](../crates/cli/src/main.rs), [callback contract](../crates/backtest/src/contract.rs), [backtest loop](../crates/backtest/src/backtest.rs), [execution](../crates/backtest/src/execution.rs) and [ledger](../crates/backtest/src/ledger.rs) in that order. Run `cargo test --locked --workspace` with CPython available to exercise both modes.

## Benchmark the CLI

On Linux with GNU time at `/usr/bin/time` and CPython 3.11+, build once and run the benchmark from the repository root.

```sh
cargo build --locked --release -p trellis-cli
python3 scripts/benchmark-backtest.py --candles 10000 100000 --repeat 3
```

The [benchmark](../scripts/benchmark-backtest.py) writes flat, synthetic one-minute candles and an empty deposit file before timing. The built-ins exercise scheduled rejections and drawdown holds. A Python strategy holds on every candle to measure the cost of the callback protocol with minimal strategy work. Both modes produce the full trace. Each case gets one warm-up, then the script reports median wall time and the largest peak resident set size reported by GNU time across the measured runs. This memory metric is not a sum of simultaneous process sizes.

Timing includes process startup, hashing, parsing, validation, backtest and output formatting. Output goes to `/dev/null`. Use `--mode builtins` or `--mode python` and `--format json` or `--format text` to isolate a case. To compare revisions, pass `--binary PATH` for each release executable on the same machine with the same interpreter. The two modes produce different numbers of events, so compare each mode against itself. The engine retains the trace until the run succeeds, and memory grows with event count.
