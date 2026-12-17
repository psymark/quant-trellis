# Roadmap

Local research should run without exchange keys, a paid service, or an LLM.

The [offline walkthrough](backtest.md) works with bundled synthetic data. It compares a scheduled BTC purchase with a drawdown-based purchase and exposes the decisions and accounting in text and JSON.

## Next milestone

Build a [programmable BTC/USDT spot backtester](specs/programmable-spot-backtester.md) through the existing CLI. Run a versioned local Python strategy on completed OHLCV candles, with pooled USDT deposits and long-only buys and sells at the next open. Migrate the built-in comparison to the same backtest rules and support offline import of Binance Spot candle CSVs.

The milestone is complete when a fresh checkout can backtest a user-authored strategy that uses one deposit to buy at two different opens and later sell part of its BTC. The run must reconcile to the worked example, and repeating it with the same pinned inputs, versions, and settings must produce the same trace and positions.

## Product milestones

1. **Run a programmable spot backtest.** Complete the CLI milestone above. Use the imported candles to compare the built-ins with the same pinned deposits and fee assumptions.
2. **Complete a research workflow.** Let a person in the web UI and an agent through MCP run, inspect, reproduce, and save findings for the same experiment.
3. **Broaden research.** Add validated strategy configuration, bounded parameter sweeps, and held-out evaluation. Retain the attempted variants and their results.
4. **Operate a paper portfolio.** Run a fixed strategy version on live prices with simulated fills and verify restart recovery and reconciliation.
5. **Deliver live execution.** Exercise the Binance Spot order lifecycle on testnet, then support bounded human activation and an independent stop control.

## Development infrastructure

When the project has local services, add a repeatable way to start and stop an isolated environment per ticket or Git worktree. Give each checkout collision-free loopback ports and its own writable service data. Verify that two checkouts can run side by side and that stopping one leaves the other running. Choose the tooling when the services are in place.
