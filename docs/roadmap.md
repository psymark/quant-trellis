# Roadmap

Quant Trellis aims to let people and agents ask a strategy question, reproduce the experiment locally, and inspect the reason for every decision. A tested strategy version can move through paper trading to human-authorized live trading. Local research should run without exchange keys, a paid service, or an LLM.

## Next implementation task

Run one offline BTC spot purchase from labeled synthetic inputs. The trace should show the contribution, strategy decision, fill, fee, balances, and final valuation. In the reference case, contribute 110 USDT, spend 100 USDT on BTC at 10,000 USDT/BTC, and pay a 1 USDT fee. The resulting balances are 0.01 BTC and 9 USDT. Mark BTC at 12,000 USDT/BTC for total equity of 129 USDT.

## Product milestones

1. **Trust one backtest.** Compare scheduled BTC purchases with a drawdown-based rule on pinned historical data using the same contributions and fee assumptions.
2. **Complete a research workflow.** Let a person in the web UI and an agent through MCP run, inspect, replay, and save findings for the same experiment.
3. **Broaden research.** Add validated strategy configuration, bounded parameter sweeps, and held-out evaluation. Retain the attempted variants and their results.
4. **Operate a paper portfolio.** Run a fixed strategy version on live prices with simulated fills and verify restart recovery and reconciliation.
5. **Deliver live execution.** Exercise the Binance Spot order lifecycle on testnet, then support bounded human activation and an independent stop control.

## Development infrastructure

When the project has local services, add a repeatable way to start and stop an isolated environment per ticket or Git worktree. Give each checkout collision-free loopback ports and its own writable service data. Verify that two checkouts can run side by side and that stopping one leaves the other running. Choose the tooling when the services are in place.
