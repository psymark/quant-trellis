# Offline BTC replay

The replay compares two independent simulated BTC/USDT portfolios using the same synthetic candles, contribution schedule, and fee. The scheduled rule requests a buy at the first candle close at or after the contribution time. The drawdown rule requests a buy for a waiting purchase when the close is at least 10% below the highest close so far, including the current close in that peak. Run either format from the [README](../README.md#run-the-offline-replay). See the [walkthrough spec](specs/offline-btc-replay.md) for the acceptance cases.

## Replay rules

This section is the authoritative statement of the replay's ordering and accounting rules. The code comments point here.

- At a shared timestamp, credit contributions at their exact amounts first, then process the completed candle's close and its decisions, then process the next candle's open and its fill attempts. Each phase visits the scheduled portfolio before the drawdown portfolio and handles purchases in contribution credit order. Contributions with the same time follow their input order.
- Each contribution creates one planned purchase per portfolio. The drawdown rule updates its peak at every close, including closes before any contribution arrives or after all purchases finish. Each strategy makes a decision only when it has a waiting purchase and applies that decision to all its waiting purchases.
- When deciding, the drawdown rule computes the trigger price exactly as the peak multiplied by one minus the threshold. It requests a buy when the close is at or below that price. The displayed drawdown is the fraction lost from the peak, rounded down to eight decimal places. It is at or above the threshold exactly when the rule requests a buy.
- The engine attempts a requested buy at the next candle's open using the open price, even if the close and open share a timestamp.
- Divide the purchase budget by the open price and round the BTC quantity down to eight decimal places. Multiply that quantity by the open price for the cost. Round the cost half up to eight USDT decimal places, then apply the separate 1% USDT fee to the rounded cost and round the fee the same way.
- Cash is pooled within each portfolio. A budget only sizes its own purchase. Each fill attempt checks the portfolio's cash immediately before that attempt, after any earlier fills at the same open, against cost plus fee. An earlier fill can pay its cost or fee with cash from another contribution. A fill debits cost and fee and credits BTC. Insufficient cash or a quantity that rounds to zero ends that purchase with a final rejection. The rejection reports the attempted quantity, cost, fee, total required, and available cash. It makes no postings and charges no fee.
- A buy request at the final close is unfilled at end of replay. It makes no postings and incurs no fee. A purchase that is still waiting at the end makes no postings of its own.
- Sum the ledger postings to get cash and BTC balances. Multiply BTC by the final close and round the value half up to eight USDT decimal places. Add cash to get final equity.

## Limits

Use JSON strings for amounts, purchase budgets, and prices. Each string must be ASCII digits with an optional leading minus and an optional fractional part, such as `100`, `9200.5`, or `0.01`. The replay rejects a plus sign, exponents, underscores, whitespace, and a missing whole or fractional part such as `.5` or `110.`. It also rejects JSON numbers for those fields, unknown fields anywhere in the input, nonzero digits beyond eight decimal places, nonzero fractional-second digits beyond the ninth in timestamps, and leap seconds. Trailing zeros are accepted. Timestamps must use the RFC 3339 form, such as `2026-01-01T00:00:00Z` or `2026-01-01T02:00:00+02:00`, with an offset from `-23:59` to `+23:59`.

The practical ceiling for USDT amounts at full eight-place precision is about 7.9 × 10^20 USDT. Larger amounts can fit when they need fewer decimal places. If a calculation cannot preserve the required precision, the replay stops with an error naming the step.

## Walkthrough output

Selected lines from the text output show the decisions, fills, and final valuation.

```text
Candles: Synthetic walkthrough: three daily BTC/USDT candles (synthetic)
Contributions: Walkthrough: one 110 USDT contribution with a 100 USDT purchase budget
Fee rate 0.01 (USDT) | drawdown threshold 0.10 | fills at next candle open
Rounding: BTC down to 8 places, USDT half up to 8 places
Sizing: floor(purchase_budget / open) to 8 BTC places
Fee basis: fee_rate x rounded purchase_cost
Drawdown peak: highest close since replay start, including the current close
Valuation price: final candle close

  #1  [scheduled] Contribution c1: 110.00000000 USDT | budget 100.00000000 USDT | posting #2
  #3  [drawdown] Contribution c1: 110.00000000 USDT | budget 100.00000000 USDT | posting #4

  #6  [market] Candle A close 10000
  #7  [scheduled] buy c1 (credit #1, close #6) | close 10000 | This is the first eligible candle close for the scheduled purchase.
  #8  [drawdown] wait c1 (credit #3, close #6) | close 10000 | peak 10000 | drawdown 0.00000000 (threshold 0.10) | trigger 9000.00 | The close is above the drawdown trigger price.
  #9  [market] Candle B open 10000
  #10 [scheduled] Fill c1 (credit #1, decision #7, open #9) at 10000: 0.01000000 BTC | cost 100.00000000 USDT | fee #11

  #15 [market] Candle B close 9000
  #16 [drawdown] buy c1 (credit #3, close #15) | close 9000 | peak 10000 | drawdown 0.10000000 (threshold 0.10) | trigger 9000.00 | The close is at or below the drawdown trigger price.
  #17 [market] Candle C open 9200
  #18 [drawdown] Fill c1 (credit #3, decision #16, open #17) at 9200: 0.01086956 BTC | cost 99.99995200 USDT | fee #19

Final valuation
  [scheduled] 9.00000000 USDT cash + 0.01000000 BTC x 12000 USDT/BTC = 129.00000000 USDT equity
  [drawdown] 9.00004848 USDT cash + 0.01086956 BTC x 12000 USDT/BTC = 139.43476848 USDT equity
```

- **Scheduled.** The rule requests a buy at A's close. The 100 USDT budget buys 0.01 BTC at B's open of 10000. Cost and fee leave `110 − 100 − 1 = 9` USDT in cash. At candle C's close, equity is `9 + 0.01 × 12000 = 129.00000000` USDT.
- **Drawdown.** Candle A closes above the 9000 trigger, so the rule waits. It requests a buy when B closes at the trigger, and the purchase fills at C's open of 9200. Dividing the 100 USDT budget by 9200 and rounding down gives 0.01086956 BTC. Cost and fee leave `110 − 99.99995200 − 0.99999952 = 9.00004848` USDT. Equity is `9.00004848 + 0.01086956 × 12000 = 139.43476848` USDT.

## Read the JSON

The `settings` object holds the two inputs that can vary, `fee_rate` and `drawdown_threshold`. Its nested `rules` object describes the fixed rules, including `sizing` (budget divided by the open, rounded down), `fee_basis` (fee rate times the rounded purchase cost), `drawdown_peak` (highest close so far, including the current close), and `valuation_price` (final candle close). The text header shows the same settings and rules. The scheduled strategy's `description` distinguishes the request at the first eligible close from the fill at the next open.

Read `events` in array order. Each numeric `id` is the event's one-based position in that array, and every `*_id` link uses it. Use `portfolio` to identify each strategy's events. The shared market events, `candle_opened` and `candle_closed`, have a null portfolio. The other kinds are `contribution_credited`, `decision`, `fill`, `fee`, `posting`, `purchase_rejected`, and `purchase_unfilled`. Financial values are strings that you can read with a decimal parser.

Each contribution creates exactly one planned purchase per portfolio, so `portfolio` and `contribution_id` together identify a planned purchase. Every event about a purchase also carries `contribution_event_id`, the ID of the credit event that created it in that portfolio. The same input contribution, `c1`, is credited by event 1 in the scheduled portfolio and by event 3 in the drawdown portfolio.

1. The first drawdown `decision` (event 8) has an `action`, a `reason` code, the `observed_close`, and an `observation` object. A decision's `reason` is `first_eligible_close` for the scheduled rule, and `above_trigger` or `at_or_below_trigger` for the drawdown rule. Its `observation` names the deciding rule in `strategy`. For `drawdown`, it also holds the `peak`, the floored `drawdown`, the `threshold`, and the exact `trigger_price`. The scheduled rule observes nothing beyond the close, so its observation is `{"strategy": "scheduled"}`. The later buy decision (event 16) has the same `contribution_id` and `contribution_event_id`. Its `candle_closed_id` points to candle B's close.
2. Find the `fill` whose `decision_id` equals the buy decision's `id`. Fill 18 points to candle C's open via `candle_opened_id`, to fee 19 via `fee_id`, to the cost debit (posting 20) via `cost_posting_id`, and to the BTC credit (posting 21) via `btc_posting_id`. Fee 19 points back via `fill_id` and to its own debit (posting 22) via `posting_id`.
3. On the buy decision or fill, follow `contribution_event_id` to credit 3. Credit 3 carries the schedule's `contribution_id` (`c1`) and links to posting 4 via `posting_id`. Each posting records its source in `cause` and `cause_id` and its resulting balance in `balance_after`.
4. For a rejected or unfilled buy, follow `decision_id` back from the outcome event. A rejection's `quantity`, `purchase_cost`, and `fee` describe the attempted trade. Compare `required` (cost plus fee) with `available` (the portfolio's cash immediately before this attempt).
5. Each portfolio's `summary` lists `planned_purchases` and their outcomes, including purchases still waiting. To reconcile `equity`, sum posting `amount` by portfolio and `asset`, then use `final_close_price` to value BTC.

## Scenario fixtures

Each directory supplies a candle file and a contribution file for the same CLI command, and the exact output in `expected.txt` and `expected.json`. The CLI tests compare both byte for byte. After an intended output change, regenerate them with `TRELLIS_BLESS=1 cargo test -p trellis-cli` and review the diff.

| Fixture | What to look for |
| --- | --- |
| [walkthrough](../fixtures/walkthrough) | Scheduled requests a buy at A's close and fills at B's open. Drawdown waits at A, requests a buy at B's close exactly at the threshold, and fills at C's open. |
| [above-trigger](../fixtures/above-trigger) | Drawdown waits through every close and finishes entirely in cash. |
| [final-close-buy](../fixtures/final-close-buy) | Drawdown first requests a buy at the last close and finishes unfilled with no fee. |
| [insufficient-funds](../fixtures/insufficient-funds) | Each portfolio has 100 USDT. The text shows the attempted cost and fee, including 100.00000000 USDT cost and 1.00000000 USDT fee for scheduled. Both attempts exceed available cash once the fee is included. |
| [future-price-change](../fixtures/future-price-change) | A higher C open leaves the trace through B's close intact and gives the drawdown fill less BTC. |
| [two-purchases-same-time](../fixtures/two-purchases-same-time) | Both portfolios fill in input order, `c2` then `c1`. Each fill has its own fee and contribution link. |
| [two-purchases](../fixtures/two-purchases) | Staggered contributions are credited by time, `c1` then `c2`. The scheduled purchases fill at different opens and the drawdown purchases fill together in credit order. |

## Reading path

1. [crates/cli/src/main.rs](../crates/cli/src/main.rs) — `run` reads both files, calls the engine with default settings, and chooses the output format. In [crates/cli/src/text.rs](../crates/cli/src/text.rs), `render` takes a typed replay result and `render_event` matches every event variant. Text uses the same values and event numbers as JSON for the events it prints. JSON carries every link field.
2. [crates/replay/src/input.rs](../crates/replay/src/input.rs) — `read_decimal` checks the decimal grammar and precision, then parses exact decimals. `read_timestamp` checks the RFC 3339 shape, the offset range, excess precision, and leap seconds before parsing the timestamp.
3. [crates/replay/src/market.rs](../crates/replay/src/market.rs) — `CandleFile::validate` checks price precision and candle order. In [crates/replay/src/schedule.rs](../crates/replay/src/schedule.rs), `ContributionFile::validate` checks amounts and budgets, and `ContributionFile::credit_order` keeps input order for ties.
4. [crates/replay/src/replay.rs](../crates/replay/src/replay.rs) — `replay` and `credit_through` interleave credits, opens, and closes across the two portfolios. Follow two candles that share a boundary.
5. [crates/replay/src/strategy.rs](../crates/replay/src/strategy.rs) — `Drawdown` updates its peak in `Strategy::observe_close`. `Scheduled` requests a buy in `Strategy::decide`, while `Drawdown` uses that method to check its trigger. In [crates/replay/src/arithmetic.rs](../crates/replay/src/arithmetic.rs), `exact_product` computes the trigger without rounding, and `floor_drawdown` rounds the reported drawdown down.
6. [crates/replay/src/replay.rs](../crates/replay/src/replay.rs) — `Portfolio::decide_at_close` passes every close to the strategy and asks for a decision only when a purchase is waiting. It records that decision for each waiting purchase. `Portfolio::fill_at_open` resolves buy requests, and `record_fill` and `record_rejection` record each outcome and its links.
7. [crates/replay/src/execution.rs](../crates/replay/src/execution.rs) — `attempt_fill` computes the attempted trade before checking cash. In [crates/replay/src/arithmetic.rs](../crates/replay/src/arithmetic.rs), `floor_btc_quantity` handles sizing and `round_usdt` applies half-up rounding to cost and fee. The public `format_eight_places` displays exact amounts and quantities in both output formats.
8. [crates/replay/src/ledger.rs](../crates/replay/src/ledger.rs) — `Ledger::post` applies each signed change and records the resulting balance. Back in [crates/replay/src/replay.rs](../crates/replay/src/replay.rs), `Portfolio::into_result` uses those balances at the final mark.
9. [crates/replay/src/result.rs](../crates/replay/src/result.rs) — `EventKind` and `PurchaseLinks` define the event fields and how purchases connect to their contributions. Follow those links in [crates/cli/tests/replay.rs](../crates/cli/tests/replay.rs) with `json_links_and_postings_reconcile_in_every_fixture`.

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
