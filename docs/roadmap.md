# Roadmap

Local research should run without exchange keys, a paid service, or an LLM.

The [offline walkthrough](replay.md) works with bundled synthetic data. It compares a scheduled BTC purchase with a drawdown-based purchase and exposes the decisions and accounting in text and JSON.

## Next suggested task

Run both rules on the same public historical BTC/USDT spot candles with identical contributions and fee assumptions. Pin the dataset, engine version, and strategy versions so the comparison can be reproduced.

## Product milestones

1. **Trust one backtest.** Compare scheduled BTC purchases with a drawdown-based rule on pinned historical data using the same contributions and fee assumptions.
2. **Complete a research workflow.** Let a person in the web UI and an agent through MCP run, inspect, replay, and save findings for the same experiment.
3. **Broaden research.** Add validated strategy configuration, bounded parameter sweeps, and held-out evaluation. Retain the attempted variants and their results.
4. **Operate a paper portfolio.** Run a fixed strategy version on live prices with simulated fills and verify restart recovery and reconciliation.
5. **Deliver live execution.** Exercise the Binance Spot order lifecycle on testnet, then support bounded human activation and an independent stop control.

## Development infrastructure

When the project has local services, add a repeatable way to start and stop an isolated environment per ticket or Git worktree. Give each checkout collision-free loopback ports and its own writable service data. Verify that two checkouts can run side by side and that stopping one leaves the other running. Choose the tooling when the services are in place.
