# Offline BTC replay

The replay compares two independent simulated BTC/USDT portfolios using the same synthetic candles, contribution schedule, and fee. The scheduled rule requests a buy at the first candle close at or after the contribution time. The drawdown rule waits until a close is at least 10% below the highest close seen so far, including the current close in that peak. Run either format from the [README](../README.md#run-the-offline-replay). See the [walkthrough spec](specs/offline-btc-replay.md) for the acceptance cases.

## Replay rules

- At a shared timestamp, credit contributions first, then process the completed candle's close and its decisions, then process the next candle's open and its fill attempts. Each phase visits the scheduled portfolio before the drawdown portfolio and handles purchases in contribution credit order. Contributions with the same time follow their input order.
- Each contribution creates one planned purchase. The strategy sees completed candles and requests a buy at a close. The engine attempts that buy at the next candle's open using the open price, even if the close and open share a timestamp.
- Divide the purchase budget by the open price and round the BTC quantity down to eight decimal places. Multiply that quantity by the open price for the cost. Round the cost half up to eight USDT decimal places, then apply the separate 1% USDT fee to the rounded cost and round the fee the same way.
- Cash is pooled within each portfolio. A budget only sizes its own purchase. Each fill attempt checks the portfolio's entire available cash balance against cost plus fee. An earlier fill can pay its cost or fee with cash from another contribution. A fill debits cost and fee and credits BTC. Insufficient cash or a quantity that rounds to zero ends that purchase with a final rejection and leaves both balances intact.
- A buy request at the final close is unfilled at end of replay. It makes no postings and incurs no fee. A purchase that is still waiting at the end makes no postings of its own.
- Sum the ledger postings to get cash and BTC balances. Multiply BTC by the final close and round the value half up to eight USDT decimal places. Add cash to get final equity.

## Walkthrough output

Selected lines from the text output show the decisions, fills, and final valuation.

```text
Candles: Synthetic walkthrough: three daily BTC/USDT candles (synthetic)
Contributions: Walkthrough: one 110 USDT contribution with a 100 USDT purchase budget

  #6  [market] Candle A close 10000
  #7  [scheduled] buy purchase-1 (c1 #1, close #6) | close 10000 | This is the first eligible candle close for the scheduled purchase.
  #8  [drawdown] wait purchase-3 (c1 #3, close #6) | close 10000 | peak 10000 | drawdown 0.00000000 (threshold 0.10) | trigger 9000.00 | The close is above the drawdown trigger price.
  #9  [market] Candle B open 10000
  #10 [scheduled] Fill purchase-1 (c1 #1, decision #7, open #9) at 10000: 0.01000000 BTC | cost 100.00000000 USDT | fee 1.00000000 USDT #11 | cash 9.00000000 USDT | BTC 0.01000000

  #15 [market] Candle B close 9000
  #16 [drawdown] buy purchase-3 (c1 #3, close #15) | close 9000 | peak 10000 | drawdown 0.10000000 (threshold 0.10) | trigger 9000.00 | The close is at or below the drawdown trigger price.
  #17 [market] Candle C open 9200
  #18 [drawdown] Fill purchase-3 (c1 #3, decision #16, open #17) at 9200: 0.01086956 BTC | cost 99.99995200 USDT | fee 0.99999952 USDT #19 | cash 9.00004848 USDT | BTC 0.01086956

Final valuation
  [scheduled] 9.00000000 USDT cash + 0.01000000 BTC x 12000 USDT/BTC = 129.00000000 USDT equity
  [drawdown] 9.00004848 USDT cash + 0.01086956 BTC x 12000 USDT/BTC = 139.43476848 USDT equity
```

- **Scheduled.** The rule requests a buy at A's close. The 100 USDT budget buys 0.01 BTC at B's open of 10000. Cost and fee leave `110 − 100 − 1 = 9` USDT in cash. At candle C's close, equity is `9 + 0.01 × 12000 = 129.00000000` USDT.
- **Drawdown.** Candle A closes above the 9000 trigger, so the rule waits. It requests a buy when B closes at the trigger, and the purchase fills at C's open of 9200. Dividing the 100 USDT budget by 9200 and rounding down gives 0.01086956 BTC. Cost and fee leave `110 − 99.99995200 − 0.99999952 = 9.00004848` USDT. Equity is `9.00004848 + 0.01086956 × 12000 = 139.43476848` USDT.

## Read the JSON

Read `events` in `seq` order, index them by numeric `id`, and use `portfolio` to identify each strategy's events. The shared market events, `candle_opened` and `candle_closed`, have a null portfolio. The other kinds are `contribution_credited`, `decision`, `fill`, `fee`, `posting`, `purchase_rejected`, and `purchase_unfilled`. Financial values are strings that you can read with a decimal parser.

1. The first drawdown `decision` (event 8) has a `reason`, `observed_close`, `peak`, `drawdown`, `threshold`, and `trigger_price`. The later buy decision (event 16) has the same `planned_purchase_id`. Its `candle_closed_id` points to candle B's close.
2. Find the `fill` whose `decision_id` equals the buy decision's `id`. Fill 18 points to candle C's open via `candle_opened_id`, fee 19 via `fee_id`, and the cost debit, BTC credit, and fee debit via `posting_ids` (20, 21, 22). The fee points back via `fill_id` and to its debit via `posting_id`.
3. On the buy decision or fill, follow `contribution_event_id` to credit 3. Credit 3 carries the schedule's `contribution_id` (`c1`) and links to posting 4 via `posting_id`. Each posting records its source in `cause` and `cause_id` and its resulting balance in `balance_after`.
4. For a rejected or unfilled buy, follow `decision_id` back from the outcome event. Each portfolio's `summary` lists `planned_purchases` and their outcomes, including purchases still waiting. To reconcile `equity`, sum posting `amount` by portfolio and `asset`, then use `final_close_price` to value BTC.

## Scenario fixtures

Each directory supplies a candle file and a contribution file for the same CLI command.

| Fixture | What to look for |
| --- | --- |
| [walkthrough](../fixtures/walkthrough) | Scheduled requests a buy at A's close and fills at B's open. Drawdown waits at A, requests a buy at B's close exactly at the threshold, and fills at C's open. |
| [above-trigger](../fixtures/above-trigger) | Drawdown waits through every close and finishes entirely in cash. |
| [final-close-buy](../fixtures/final-close-buy) | Drawdown first requests a buy at the last close and finishes unfilled with no fee. |
| [insufficient-funds](../fixtures/insufficient-funds) | Both buy attempts can cover cost alone. Cost plus fee exceeds available cash, so both are rejected. |
| [future-price-change](../fixtures/future-price-change) | A higher C open leaves the trace through B's close intact and gives the drawdown fill less BTC. |
| [two-purchases-same-time](../fixtures/two-purchases-same-time) | Both portfolios fill in input order, `c2` then `c1`. Each fill has its own fee and contribution link. |
| [two-purchases](../fixtures/two-purchases) | Staggered contributions are credited by time, `c1` then `c2`. The scheduled purchases fill at different opens and the drawdown purchases fill together in credit order. |

## Reading path

1. [crates/cli/src/main.rs](../crates/cli/src/main.rs) — `run` reads both files, calls the engine with default settings, and chooses the output format. In [crates/cli/src/text.rs](../crates/cli/src/text.rs), `render` uses the same values and event numbers as JSON for the events it prints. JSON carries every link field.
2. [crates/replay/src/market.rs](../crates/replay/src/market.rs) — `CandleFile::validate` checks prices and candle order. In [crates/replay/src/schedule.rs](../crates/replay/src/schedule.rs), `ContributionFile::credit_order` validates the schedule and keeps input order for ties.
3. [crates/replay/src/replay.rs](../crates/replay/src/replay.rs) — `replay` and `credit_through` interleave credits, opens, and closes across the two portfolios. Follow two candles that share a boundary.
4. [crates/replay/src/strategy.rs](../crates/replay/src/strategy.rs) — `Scheduled` and `Drawdown` implement `Strategy::observe_close`. Notice where the running peak changes and how the exact threshold comparison determines whether to buy.
5. [crates/replay/src/replay.rs](../crates/replay/src/replay.rs) — `Portfolio::decide_at_close` records a wait, requests a buy, or records a final-close buy as unfilled. `Portfolio::fill_at_open` resolves buy requests and records the outcome and its links.
6. [crates/replay/src/execution.rs](../crates/replay/src/execution.rs) — `attempt_fill` sizes the trade and checks cash. In [crates/replay/src/arithmetic.rs](../crates/replay/src/arithmetic.rs), `round_usdt_product` applies half-up rounding to cost and fee.
7. [crates/replay/src/ledger.rs](../crates/replay/src/ledger.rs) — `Ledger::post` applies each signed change and records the resulting balance. Back in [crates/replay/src/replay.rs](../crates/replay/src/replay.rs), `Portfolio::into_result` uses those balances at the final mark.
8. [crates/replay/src/result.rs](../crates/replay/src/result.rs) — `EventKind` and `PurchaseLinks` define the event fields and how purchases connect to their contributions. Follow those links in [crates/cli/tests/replay.rs](../crates/cli/tests/replay.rs) with `walkthrough_reconciles_the_two_portfolios`.

## Exercise

From the repository root, copy the walkthrough candles to a scratch directory.

```sh
replay_scratch=$(mktemp -d /tmp/trellis-exercise.XXXXXX)
cp fixtures/walkthrough/candles.json "$replay_scratch/candles.json"
```

In the copy, change only candle C's `close` to the JSON string `"11000"`. Predict the effect on the fills, cash, and final equity for both portfolios, then run this in the same shell.

```sh
cargo run -q -p trellis-cli -- replay --candles "$replay_scratch/candles.json" --contributions fixtures/walkthrough/contributions.json
```

Both fills have already happened by candle C's close, so both portfolios keep the same cash and BTC balances. Compare the final valuation with these calculations.

- **Scheduled** — `9 + 0.01 × 11000 = 119.00000000` USDT.
- **Drawdown** — `9.00004848 + 0.01086956 × 11000 = 128.56520848` USDT.
