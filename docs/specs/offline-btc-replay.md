# First walkthrough: compare two offline BTC spot purchases

## Problem Statement

The owner needs to be able to explain why a strategy bought BTC, which price it could act on, and where every unit of cash went. A single purchase gives the owner an accounting example to check on paper. A second strategy that sees the same prices and initially waits lets the owner check which decisions belong to the strategy and which financial rules the strategies share. An agent needs the same evidence in a form it can read programmatically.

## Solution

The **command-line interface (CLI)** reads the labeled synthetic BTC/USDT candles and the contribution schedule. Each candle gives the opening and closing prices for a time interval. The **replay engine** calculates what happens to two independent simulated portfolios using those same inputs. The CLI displays the result as a readable sequence of events (the trace) or as JSON.

Each portfolio receives a **scheduled contribution** of 110 USDT before the first candle closes. This is cash added on the date given in the schedule. Of that cash, 100 USDT is the **purchase budget**, the amount set aside to buy BTC. Each strategy decides when to request its **planned purchase**. A planned purchase can wait until the strategy's condition is met. When the simulated trade takes place (the fill), the amount spent on BTC before fees is the **purchase cost**. The portfolio pays a separate fee of 1% of that cost in USDT.

| Event, in replay order | Scheduled purchase | Drawdown purchase |
| --- | --- | --- |
| Candle A closes at 10,000 USDT/BTC | Requests a buy | Records a peak of 10,000 and waits |
| Candle B opens at 10,000 | Buys 0.01 BTC and pays a 1 USDT fee, leaving 9 USDT | Holds 110 USDT |
| Candle B closes at 9,000 | Holds its position | Observes a 10% drawdown from 10,000 and requests a buy |
| Candle C opens at 9,200 | Holds its position | Buys 0.01086956 BTC. The purchase cost is 99.99995200 USDT and the fee is 0.99999952 USDT, leaving 9.00004848 USDT |
| Candle C closes at 12,000 | Reports 9 + 0.01 × 12,000 = **129 USDT** | Reports 9.00004848 + 0.01086956 × 12,000 = **139.43476848 USDT** |

The final row gives each portfolio's equity, the cash remaining plus the value of its BTC at the final closing price.

## User Stories

1. As the owner, I want one command that runs from a fresh checkout with synthetic inputs, so that I can reproduce the walkthrough without exchange keys, paid data, or an LLM.
2. As the owner, I want to see when each portfolio receives its contribution, so that I can distinguish deposited cash from trading gains.
3. As the owner, I want both strategies to receive the same cash, candles, and fee assumptions, so that I can attribute their first differing decision to the purchase rule.
4. As the owner, I want to see the observed close, running peak, and reason for waiting, so that I can check when the drawdown condition first becomes true.
5. As the owner, I want the decision and the fill to show their respective event times and prices, so that I can tell what the strategy knew and what it actually paid.
6. As the owner, I want to follow the purchase cost and fee into the cash and BTC balances, so that I can reconcile both portfolios on paper.
7. As the owner, I want to see why a buy was rejected when cash covers the purchase alone, so that I can check that fees are included in the funds check.
8. As an agent, I want to follow a decision to its fill, fee, and ledger postings in JSON, so that I can explain a purchase and independently recompute equity.
9. As an engine developer, I want a replay with one changed future price, so that I can verify which decisions and balances that price can affect.
10. As a contributor, I want a short reading path, a test command, and an exercise with a checkable answer, so that I can follow the engine through its first two strategies.

## Implementation Decisions

- Use a Cargo workspace with one deterministic replay engine module in Rust. The CLI passes the candles, scheduled contributions, and replay settings to the engine and receives one ordered result. Each strategy sees only facts available at the current candle's close and returns a buy or wait decision with its reason. The engine owns event order, simulated fills, fee calculations, and ledger postings (the changes it records to cash and BTC balances) for both portfolios.
- Credit each scheduled contribution before evaluating its planned purchase. The scheduled rule requests a buy at the first eligible candle close. The drawdown rule waits until a close is at least 10% below the highest closing price observed since replay start. If that condition never occurs, the purchase budget stays in cash.
- Each purchase budget can fund one purchase. If several planned purchases qualify at the same close, process them in the order their contributions were credited. For contributions at the same timestamp, use their order in the input schedule. At the next open, check funds separately for each purchase, using the cash then available. Each fill has its own fee and links back to its scheduled contribution.
- A buy requested at one candle's close first becomes eligible at the next candle's open. Use explicit event time and document the order of events that share a timestamp. The completed close precedes the following open even when the two share a timestamp. If the final close triggers a buy, record the decision as *unfilled at end of replay*. It incurs zero fee and the portfolio retains its cash and BTC.
- Use decimal or fixed-point arithmetic for prices, quantities, fees, and balances. Divide the purchase budget by the fill price and round the BTC quantity down to eight decimal places. For USDT postings, use eight decimal places and round half up. Multiply the rounded BTC quantity by the fill price and round the purchase cost to the stated USDT precision. Calculate the 1% fee on that rounded purchase cost and round the fee to the same precision.
- Check that available cash covers the purchase cost plus the fee before posting the fill. Debit only those two amounts, leaving any unspent part of the purchase budget in cash. A rejected purchase leaves both balances intact. Derive final balances from the ledger postings and value BTC at the final close.
- The CLI renders the same financial events in the human and JSON views. The JSON identifies each strategy, orders events deterministically, and lets a consumer link decisions, fills, fees, and postings. Include the observed values behind a wait and the final closing price used for valuation.

## Testing Decisions

Run the acceptance checks through the local CLI with fixture inputs. Check the decisions, financial events, and balances it reports. This is the repository's first runnable replay.

| Check | Expected observation |
| --- | --- |
| Scheduled purchase | The trace shows the 110 USDT contribution, 100 USDT purchase cost, 1 USDT fee, 0.01 BTC, 9 USDT remaining, and 129 USDT final equity. |
| Drawdown purchase | At the first close the drawdown rule waits. At exactly 10% below the running peak it requests a buy. The 9,000 signal fills at 9,200. The quantity, purchase cost, fee, and cash match the walkthrough, giving final equity of 139.43476848 USDT. If prices stay above the trigger throughout, the portfolio finishes with 110 USDT and zero BTC. |
| Two planned purchases | Two scheduled contributions of 110 USDT fund separate planned purchases with a purchase budget of 100 USDT each. Both wait for the same drawdown. At the next open the trace shows two fills in contribution order, each with its own fee and link to its contribution. With equal contribution timestamps, the fills follow input schedule order. |
| Buy at the final close | Make the final close the first to reach the 10% drawdown. The trace records the buy decision as *unfilled at end of replay*. The portfolio finishes with the original 110 USDT, zero BTC, and zero fees. |
| Insufficient funds | With 100 USDT credited, a scheduled purchase of 100 USDT plus the fee is rejected. There is no fill or fee posting. The portfolio retains 100 USDT and zero BTC. |
| Future price change | Change only candle C's open from 9,200 to 9,400. Both strategies' traces through candle B's close match the originals, including the decision at 9,000. The drawdown fill uses 9,400 and receives less BTC. |
| Determinism | Repeating the same inputs produces the same ordered financial trace and balances. |
| Agent walkthrough | Give a coding agent only the JSON result. It can identify the first differing decision, cite the observed close and peak, follow the later buy to its fill and fee, and recompute each portfolio's equity from the evidence. The automated tests can run offline without an agent. |

## Out of Scope

Historical data ingestion, strategy tuning, a general strategy configuration language, HTTP, MCP, a web UI, paper trading, and live execution belong to later milestones.

## Further Notes

The implementation handoff includes one command to run the example, one to run the tests, the observed results of both, and a short reading path through the actual code. Update the README and roadmap when the replay works. For the owner's exercise, change the final mark to 11,000 USDT/BTC. The scheduled portfolio should then report 9 + 0.01 × 11,000 = **119 USDT**.
