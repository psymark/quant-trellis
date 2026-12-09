# First walkthrough: compare two offline BTC spot purchases

## Problem Statement

The owner needs to be able to explain why a strategy bought BTC, which price it could act on, and where every unit of cash went. A single purchase gives the owner an accounting example to check on paper. A second strategy that sees the same prices and initially waits lets the owner check which decisions belong to the strategy and which financial rules the strategies share. An agent needs the same evidence in a form it can read programmatically.

## Solution

Run two independent simulated portfolios from one local Rust command, using the same labeled synthetic BTC/USDT candles and dated contribution schedule. Render the result as a readable trace or as JSON. In the walkthrough, each portfolio receives 110 USDT before the first close, budgets 100 USDT for BTC, and pays a 1% fee in USDT on top of the purchase.

| Event, in replay order | Scheduled purchase | Drawdown purchase |
| --- | --- | --- |
| Candle A closes at 10,000 USDT/BTC | Requests a buy | Records a peak of 10,000 and waits |
| Candle B opens at 10,000 | Buys 0.01 BTC and pays a 1 USDT fee, leaving 9 USDT | Holds 110 USDT |
| Candle B closes at 9,000 | Holds its position | Observes a 10% drawdown from 10,000 and requests a buy |
| Candle C opens at 9,200 | Holds its position | Fills at 9,200 and pays the fee in USDT |
| Candle C closes at 12,000 | Reports 9 + 0.01 × 12,000 = **129 USDT** | Reports its BTC, remaining USDT, and equity at the same mark |

## User Stories

1. As the owner, I want one command that runs from a fresh checkout with synthetic inputs, so that I can reproduce the walkthrough without exchange keys, paid data, or an LLM.
2. As the owner, I want to see when each portfolio receives its contribution, so that I can distinguish deposited cash from trading gains.
3. As the owner, I want both strategies to receive the same cash, candles, and fee assumptions, so that I can attribute their first differing decision to the purchase rule.
4. As the owner, I want to see the observed close, running peak, and reason for waiting, so that I can check when the drawdown condition first becomes true.
5. As the owner, I want the decision and the fill to show their respective event times and prices, so that I can tell what the strategy knew and what it actually paid.
6. As the owner, I want to follow the purchase amount and fee into the cash and BTC balances, so that I can reconcile both portfolios on paper.
7. As the owner, I want to see why a buy was rejected when cash covers the purchase alone, so that I can check that fees are included in the funds check.
8. As an agent, I want to follow a decision to its fill, fee, and ledger postings in JSON, so that I can explain a purchase and independently recompute equity.
9. As an engine developer, I want a replay with one changed future price, so that I can verify which decisions and balances that price can affect.
10. As a contributor, I want a short reading path, a test command, and an exercise with a checkable answer, so that I can follow the engine through its first two strategies.

## Implementation Decisions

- Use a Cargo workspace and implement the deterministic replay, strategy evaluation, execution, and ledger in Rust. Both portfolios use the same market events, simulated fill rules, fee calculation, and ledger logic. Each strategy owns its buy-or-wait rule.
- Credit the dated contribution before evaluating its purchase budget. The scheduled rule requests a purchase at the first eligible completed close. The drawdown rule keeps the budget in cash until a completed close is at least 10% below the highest completed close observed since replay start. Equality qualifies. Each budget can fund one purchase. If the condition never occurs, the budget stays in cash.
- A buy requested at one candle's close first becomes eligible at the next candle's open. Use explicit event time and document the order of events that share a timestamp. The completed close precedes the following open even when the two share a timestamp.
- The 100 USDT budget covers BTC principal. Charge the 1% fee separately in USDT. Check available cash for principal plus fee before posting a fill. A rejected purchase leaves both balances intact.
- Use decimal or fixed-point arithmetic for prices, quantities, fees, and balances. Document the BTC and USDT precision, how a fractional quantity is rounded at 9,200, how fees are rounded, and how residual cash is accounted for. Derive final balances from the posted amounts and value BTC at the final close.
- Expose one replay result through the CLI. The human and JSON views use the same financial events. The JSON identifies each strategy, orders events deterministically, and lets a consumer link decisions, fills, fees, and postings. Include the observed values behind a wait and the final mark used for valuation.

## Testing Decisions

Use the local CLI with fixture inputs as the acceptance boundary. Check observable decisions, financial events, and balances. This is the repository's first runnable replay.

| Check | Expected observation |
| --- | --- |
| Scheduled purchase | The trace shows the 110 USDT credit, 100 USDT principal, 1 USDT fee, 0.01 BTC, 9 USDT remaining, and 129 USDT final equity. |
| Drawdown boundary | At the first close the drawdown rule waits. At exactly 10% below the running peak it requests a buy. The 9,000 signal fills at 9,200. If prices stay above the trigger throughout, the portfolio finishes with 110 USDT and zero BTC. |
| Insufficient funds | With 100 USDT credited, a scheduled purchase of 100 USDT plus the fee is rejected. There is no fill or fee posting. The portfolio retains 100 USDT and zero BTC. |
| Future price change | Change only candle C's open from 9,200 to 9,400. Both strategies' traces through candle B's close match the originals, including the decision at 9,000. The drawdown fill uses 9,400 and receives less BTC. |
| Determinism | Repeating the same inputs produces the same ordered financial trace and balances. |
| Agent walkthrough | Give a coding agent only the JSON result. It can identify the first differing decision, cite the observed close and peak, follow the later buy to its fill and fee, and recompute each portfolio's equity from the evidence. The automated tests can run offline without an agent. |

## Out of Scope

Historical data ingestion, strategy tuning, a general strategy configuration language, HTTP, MCP, a web UI, paper trading, and live execution belong to later milestones.

## Further Notes

The implementation handoff includes one command to run the example, one to run the tests, the observed results of both, and a short reading path through the actual code. Update the README and roadmap when the replay works. For the owner's exercise, change the final mark to 11,000 USDT/BTC. The scheduled portfolio should then report 9 + 0.01 × 11,000 = **119 USDT**.
