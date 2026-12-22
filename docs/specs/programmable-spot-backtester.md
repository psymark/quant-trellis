# Programmable BTC/USDT spot backtester

This [roadmap milestone](../roadmap.md#product-milestones) extends `trellis backtest` into an offline, long-only BTC/USDT spot backtester. A user can write a versioned Python strategy, run it against synthetic or imported candles, and inspect how each decision affects the portfolio. The web UI, MCP, and broader research workflow follow this milestone. The versioned strategy interface leaves room for a Wasm runner.

## CLI and inputs

- `backtest --candles PATH --deposits PATH --strategy PATH [--python PATH] [--fee-rate RATE] [--format text|json]` runs a local Python strategy. Repeat `--strategy` to [compare several](../backtest.md#compare-strategies), including the built-ins. Add `--from` and `--to` to [choose the backtest period](../backtest.md#choose-the-backtest-period). `--python` defaults to `python3` and selects CPython 3.11 or newer. The simulation fee defaults to `0.01` on each side. Record the resolved settings in the result.
- Omitting `--strategy` compares the scheduled and drawdown built-ins on the same input in separate portfolios. Both use the same execution and accounting as Python strategies. The built-in comparison takes `--requested-notional-usdt` (default `100`), `--scheduled-every` (default `7` candles), and `--price-drawdown-threshold` (default `0.10`). The scheduled cadence must be a positive integer. The threshold is a fraction from zero through one. Reject a built-in setting or `--python` when no selected strategy uses it.
- Use `quant-trellis.candles.v2` for `candles.json`. The file declares `trading_pair: "BTC/USDT"`, one UTC-aligned `interval` (`1m`, `1h`, or `1d`), a `source` object, and a nonempty `candles` array. A candle has RFC 3339 `open_time` and `close_time`, plus `open`, `high`, `low`, `close`, and `volume`. Volume is base volume in BTC. A source has a `kind` such as `synthetic` or `binance_spot_csv`. The file and candles may have display labels.
- Use `quant-trellis.deposits.v2` for `deposits.json`. The file declares `asset: "USDT"` and a `deposits` array, which may be empty. Each deposit has a unique nonempty `id`, RFC 3339 `time`, and positive USDT `amount`. Deposits at or before the final close are valid, including deposits before the first open. A requested period bound leaves out the deposits beyond it, including any after the final close when `--to` is given. Sort by event time and preserve file order for ties. The file may have a display label.
- Use exact decimal strings for prices, volume, amounts, quantities, and rates. Reuse the existing decimal and timestamp grammar. Reject excess nonzero precision beyond eight decimal places in decimals, unknown fields, nonpositive OHLC prices, negative volume, and candles whose high or low excludes their open or close. Normalize timestamps to UTC. Require ordered, adjacent, interval-aligned candles with `close_time = open_time + interval`. Report invalid input with the relevant file and row or field.

### Binance Spot importer

```sh
cargo run --locked -q -p trellis-cli -- import-candles binance-spot \
  --csv BTCUSDT-1d-2025-01.csv --interval 1d --timestamp-unit us > candles.json
```

Accept the extracted, headerless, 12-column CSV from the Binance Vision BTCUSDT Spot kline archive. Read the first seven columns in order as open time, open, high, low, close, base volume, and close time. The user supplies the interval and the timestamp unit (`ms` or `us`), or `auto` to detect the unit of each file from its first open time. Binance Vision Spot archives use milliseconds before 2025-01-01 and microseconds from that date. Add one source tick to the inclusive close time to get the exclusive candle boundary. Validate the normalized result with the same rules as backtest. Reject duplicate, gapped, overlapping, and incomplete rows or intervals. [Binance Spot public data format](https://github.com/binance/binance-public-data#spot)

Record the input CSV's SHA-256, timestamp unit, and source kind in the normalized file. Several CSVs given in time order become one file, with the digest and unit of each under `source.parts`. Reject a file that does not open when the previous one closes. Document how to obtain a specific public archive, verify the ZIP with Binance's published checksum, and keep its URL and checksum with the experiment. Binance can replace historical archives, so keep the verified input bytes. The CLI imports local files and the repository ships synthetic fixtures. [Binance archive checksums and updates](https://github.com/binance/binance-public-data#checksum)

## Strategy interface v2

A strategy file declares `TRELLIS_API_VERSION = 2`, `STRATEGY_ID`, and `STRATEGY_VERSION`, and defines `on_close(context)`. Use a nonempty string for the ID and a semantic version for the strategy. A new worker loads the exact source bytes once per run and preserves strategy state across callbacks. The runner uses a versioned JSON Lines exchange with the Rust CLI, one request and one matching reply at a time. The Python author only implements the callback.

Each callback receives a dictionary with the following fields.

| Field | Value |
| --- | --- |
| `candle_index` | Zero-based index of the completed candle |
| `candle` | The completed candle's timestamps and OHLCV fields. Timestamps are UTC and financial values are decimal strings. |
| `portfolio` | `position_usdt` and `position_btc` as decimal strings after deposits through this close and before the next open |
| `fee_rate` | The resolved simulation fee rate as a decimal string |
| `previous_order` | The preceding candle decision's order outcome, or `null` after a hold or at the first callback |

A filled `previous_order` contains `status: "filled"`, `side`, `price`, `quantity_btc`, `gross_notional_usdt`, and `fee_usdt`. A rejected outcome contains `status: "rejected"`, `side`, and the engine's `reason` code. Each callback sees only completed market data. Strategies can keep their own rolling history or indicators.

Return exactly one of these dictionaries. Every decision carries a nonblank, single-line reason. Trade amounts are positive decimal strings.

```python
{"action": "buy", "requested_notional_usdt": "100", "reason": "Entry signal"}
{"action": "sell", "quantity_btc": "0.004", "reason": "Reduce position"}
{"action": "hold", "reason": "No entry or exit signal"}
```

Use standard-library imports, `Decimal` constructed from strings for money calculations, and stable ordering. A reproducible strategy uses the callback inputs and its own deterministic state. Wall time, external files and services, environment values, and unseeded randomness can all change its decisions. The CLI starts the selected CPython with a controlled environment and import path. The worker runs explicitly selected trusted code with the local user's privileges. [CPython command-line options](https://docs.python.org/3.11/using/cmdline.html)

Keep the worker's protocol output separate from diagnostics. Bound messages and apply a deadline to startup and each exchange. Unsupported interface versions, invalid responses, exceptions, worker exits, and timeouts fail the run with a diagnostic and nonzero exit. Include the candle in callback errors, reap the worker, and publish a financial result only after successful completion. Rust validates the decision and controls the clock, order execution, and ledger.

## Backtest, fills, and accounting

At a shared timestamp, credit deposits in file order, record the completed candle close and its decisions, then record the next open and resolve the pending orders. A deposit within a candle becomes available by its close. Each strategy decides once at every completed close. A hold creates a decision event without an order. A buy or sell is attempted once at the next candle's open, even when the open and decision share a timestamp. A trade requested on the final close is unfilled with zero fees and no ledger entries.

Each portfolio starts with zero BTC and zero USDT. Every deposit credits its full amount to pooled USDT in that portfolio. The strategy sets order size independently of deposit amounts and times. Deposit IDs link to their USDT ledger entries. Decision IDs link orders to outcomes. Deposits and sale proceeds fund the same USDT position.

1. **Size.** For a buy, divide the requested notional in USDT by the open price and round down to eight BTC decimal places. For a sell, use the requested eight-place BTC quantity, which can be less than the open position.
2. **Price.** Multiply quantity by the open price and round half up to eight USDT decimal places for gross notional. Apply the fee rate to that rounded gross notional, then round the fee half up to eight USDT decimal places. Accept fee rates from zero up to, but excluding, one. This is a fixed candle-open simulation with a single fee rate.
3. **Check.** Reject a zero calculated quantity or zero rounded gross notional. Check that a buy's gross notional plus fee is at most the available USDT and a sell's quantity is at most the available BTC. Apply the checks to positions at the fill attempt. A rejection is terminal for that order and records the reason and the relevant attempted and available amounts. It produces no fee or ledger entries. A fresh strategy decision can place another order.
4. **Record ledger entries.** A buy debits the gross notional in USDT and credits BTC. A sell credits the gross notional in USDT and debits BTC. Both debit the fee in USDT. Group the ledger entries together with the fill and fee, including a zero-valued fee when applicable. Apply the group atomically with checked arithmetic. On arithmetic failure, return a run error. Both positions stay nonnegative.
5. **Value.** Use the last completed close to mark remaining BTC, rounded half up to eight USDT decimal places. Equity is that value plus USDT. Report total deposited and fees separately so a USDT injection is visible without being counted as a trading gain.

### Built-in strategies

The scheduled rule requests one fixed-notional buy at the first close and every configured number of candles thereafter. The drawdown strategy measures price drawdown from the highest completed close so far. It requests one fixed-notional buy when the close first reaches or falls below `peak × (1 − threshold)`. It rearms when a close recovers above the trigger. An attempt, including a rejection, consumes that entry into the trigger range. Both rules return a hold with a reason at other closes.

Record the requested notional in the strategy settings and link each order outcome to its decision. In the three-candle built-in walkthrough, use a 110 USDT deposit and 100 USDT trade size. The expected final equity is `129.00000000` USDT for scheduled and `139.43476848` USDT for drawdown. [Current built-in walkthrough](../backtest.md)

## Trace and reproducibility

Emit `quant-trellis.backtest.v4` in JSON. Use ordered events with one-based IDs and explicit event times. Preserve the same event IDs in text. Each decision links to the closed candle and records the strategy's action, size, and reason. A fill links to its decision and opening candle, the fee, and the USDT and BTC ledger entries. A fee links to the fill and its debit. Rejections link to the decision and attempted open. An order unfilled at end of backtest links to the decision. Each ledger entry records its asset, signed amount, cause ID, and resulting position. Deposit credits link to the source deposit ID and the corresponding USDT ledger entry. Sum ledger entries by portfolio and asset to reproduce the summary.

Record the schema, trading pair, resolved settings, engine version and executable SHA-256, and exact candle and deposit file SHA-256s in the JSON result. For Python, record the strategy ID and version, API version, SHA-256 of the source bytes that ran, and the CPython version, build identity, and interpreter executable SHA-256. Pin the CPython distribution, including its standard library, for reruns. For built-ins, record each strategy ID and version. Hashes identify inputs by content, so file paths can change without changing the result. Keep host paths, wall-clock times, process IDs, and elapsed durations out of successful results. The same executable, input bytes, strategy and runtime, and settings must produce byte-identical JSON for strategies that meet the determinism contract.

## Fresh-checkout acceptance workflow

The implementation ships the following synthetic inputs as `fixtures/programmable-backtest/candles.json` and `fixtures/programmable-backtest/deposits.json`.

```json
{
  "schema": "quant-trellis.candles.v2",
  "trading_pair": "BTC/USDT",
  "interval": "1d",
  "source": {"kind": "synthetic"},
  "candles": [
    {"open_time":"2026-01-01T00:00:00Z","close_time":"2026-01-02T00:00:00Z","open":"10000","high":"10500","low":"9800","close":"10000","volume":"12.5"},
    {"open_time":"2026-01-02T00:00:00Z","close_time":"2026-01-03T00:00:00Z","open":"10000","high":"10100","low":"8900","close":"9000","volume":"15"},
    {"open_time":"2026-01-03T00:00:00Z","close_time":"2026-01-04T00:00:00Z","open":"9200","high":"11300","low":"9100","close":"11000","volume":"10"},
    {"open_time":"2026-01-04T00:00:00Z","close_time":"2026-01-05T00:00:00Z","open":"12000","high":"12200","low":"10900","close":"11000","volume":"20"}
  ]
}
```

```json
{
  "schema": "quant-trellis.deposits.v2",
  "asset": "USDT",
  "deposits": [
    {"id": "d1", "time": "2026-01-02T00:00:00Z", "amount": "250"}
  ]
}
```

From the repository root, create a local strategy and run it through the proposed CLI. The first build uses the locked Rust dependencies. The example needs CPython and the checked-in fixtures.

```sh
run_dir=$(mktemp -d)
cat > "$run_dir/strategy.py" <<'PY'
from decimal import Decimal

TRELLIS_API_VERSION = 2
STRATEGY_ID = "staged-entry"
STRATEGY_VERSION = "1.0.0"


def on_close(context):
    close = Decimal(context["candle"]["close"])
    usdt = Decimal(context["portfolio"]["position_usdt"])
    btc = Decimal(context["portfolio"]["position_btc"])

    if btc == 0 and usdt >= 101 and close >= 10000:
        return {"action": "buy", "requested_notional_usdt": "100", "reason": "Open position"}
    if btc == Decimal("0.01") and usdt >= Decimal("50.50") and close <= 9000:
        return {"action": "buy", "requested_notional_usdt": "50", "reason": "Add after decline"}
    if btc >= Decimal("0.015") and close >= 11000:
        return {"action": "sell", "quantity_btc": "0.004", "reason": "Reduce after recovery"}
    return {"action": "hold", "reason": "Keep remaining position"}
PY

backtest_example() {
  cargo run --locked -q -p trellis-cli -- backtest \
    --candles fixtures/programmable-backtest/candles.json \
    --deposits fixtures/programmable-backtest/deposits.json \
    --strategy "$run_dir/strategy.py" --python python3 --fee-rate 0.01 --format json
}

backtest_example > "$run_dir/first.json" &&
  backtest_example > "$run_dir/second.json" &&
  cmp "$run_dir/first.json" "$run_dir/second.json"
```

The deposit shares candle A's close and candle B's open. It increases the USDT position before the first decision, so the strategy sees 250 USDT and zero BTC. For each subsequent row, apply the gross notional and fee to the previous USDT position and the BTC change to the previous BTC position.

| Event | Open price | BTC change | Gross notional (USDT) | Fee USDT | USDT after | BTC after |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Deposit `d1` | | | | | 250.00000000 | 0.00000000 |
| Buy at B open | 10000 | +0.01000000 | 100.00000000 | 1.00000000 | 149.00000000 | 0.01000000 |
| Buy at C open | 9200 | +0.00543478 | 49.99997600 | 0.49999976 | 98.50002424 | 0.01543478 |
| Sell at D open | 12000 | −0.00400000 | 48.00000000 | 0.48000000 | 146.02002424 | 0.01143478 |

The second buy uses `floor_to_8(50 / 9200) = 0.00543478` BTC. The sell credits `48.00000000 − 0.48000000 = 47.52000000` USDT net. At D close the strategy holds. Total fees are `1.97999976` USDT. At a final close of `11000`, remaining BTC is worth `125.78258000` USDT, giving equity of `271.80260424` USDT. The event stream must contain one deposit, four decisions in `buy, buy, sell, hold` order, three fills, three fees, and ten ledger entries. Each ledger entry group and the summary must reconcile to the table.

## Implementation order and acceptance checks

1. **Define and validate the canonical files.** Add the OHLCV and deposit readers, then the local Binance CSV converter. Check that `1735603200000` and `1735689599999` in milliseconds normalize to 2024-12-31 and 2025-01-01 midnight UTC. Check that `1735689600000000` and `1735775999999999` in microseconds normalize to 2025-01-01 and 2025-01-02 midnight UTC. Verify OHLCV values survive conversion exactly and the recorded digest matches the raw CSV. Reject wrong units, gaps, overlaps, duplicate opens, nonpositive prices, invalid high or low, negative volume, deposit ID duplicates, and deposits beyond the final close.
2. **Generalize the Rust backtest and ledger.** Share the same loop for all strategies, add USDT-only deposit ledger entries, implement order sizing and both fill sides, and emit the linked trace. Exercise the worked fixture first with scripted decisions in Rust. Check that a 100 USDT buy at 10000 with 100 USDT available and a 1% fee rejects with 101 USDT required. Check that a sell of `0.01000001` BTC against `0.01000000` BTC rejects. Verify a buy of `0.00009999` USDT at 10000 rounds to zero BTC and a final-close sell is unfilled. Confirm these outcomes create no fee or ledger entries. For a sale of one satoshi at 1.50 with a fee rate of `0.25`, verify gross notional, fee, and net proceeds of `0.00000002`, `0.00000001`, and `0.00000001` USDT. Validate deposit ordering with two IDs at the same timestamp.
3. **Verify the built-ins and walkthrough.** Check the text and JSON fixtures against the same backtest rules. Check the two walkthrough equities above. Use a sequence with consecutive closes below the price drawdown trigger to verify one buy attempt in the episode, followed by a later recovery and a second crossing. Verify that depositing between scheduled signals changes USDT but creates no buy decision. Update the README, walkthrough guide and its exercise, and examples to use `--deposits` and explain the scheduled cadence and order links.
4. **Wire the Python runner and provenance into the CLI.** Verify that it observes both positions after the preceding fill or rejection. Check that changing only B's open from `10000` to `10050` gives an identical decision at A's close and changes the first fill from `0.01000000` to `0.00995024` BTC. Compare the event prefix through the first decision, since the input digest has changed. Exercise an unsupported API version, a malformed return, a raised exception, and a stalled worker through the CLI. Each must report a specific error, exit nonzero, and produce no success result.
5. **Ship and verify the fresh-checkout workflow.** Run the commands above using a user-created strategy file. Compare the three fill prices, quantities, fees, ten signed ledger entries, and final positions with the table. Walk the links from each fill to its decision, open, fee, and ledger entries. Confirm that every provenance hash matches its artifact and that `cmp` succeeds for a second process with the same pins. Include the CLI checks in CI and run `scripts/check.sh` before pushing the implementation.
