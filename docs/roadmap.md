# Roadmap

Local research should run without exchange keys, a paid service, or an LLM.

The [backtest guide](backtest.md) starts with bundled synthetic data. It compares built-in and user-written strategies over a chosen period, on synthetic candles or imported Binance prices, and exposes the decisions, accounting and performance in text and JSON.

## Next milestone

Build a [local web platform](https://github.com/psymark/quant-trellis/issues/7) for comparing strategies. A person writes or uploads two strategies, picks a backtest period, and follows any trade from the chart to its reason and ledger entries. The platform uses the same engine and result as the CLI.

## Product milestones

1. **Run a programmable spot backtest.** Compare any strategies through the CLI with the same pinned candles, deposits and fee assumptions. This works today. See the [backtester spec](specs/programmable-spot-backtester.md) and the [guide](backtest.md).
2. **Complete a research workflow.** Let a person in the web UI and an agent through MCP run, inspect, reproduce, and save findings for the same experiment.
3. **Broaden research.** Add validated strategy configuration, bounded parameter sweeps, and held-out evaluation. Retain the attempted variants and their results.
4. **Operate a paper portfolio.** Run a fixed strategy version on live prices with simulated fills and verify restart recovery and reconciliation.
5. **Deliver live execution.** Exercise the Binance Spot order lifecycle on testnet, then support bounded human activation and an independent stop control.

## Development infrastructure

When the project has local services, add a repeatable way to start and stop an isolated environment per ticket or Git worktree. Give each checkout collision-free loopback ports and its own writable service data. Verify that two checkouts can run side by side and that stopping one leaves the other running. Choose the tooling when the services are in place.
