# Quant Trellis

Build a self-hosted platform where people and agents can reproduce strategy experiments, inspect each decision, and promote a tested strategy from backtest to paper trading and human-authorized live trading. See the [roadmap](docs/roadmap.md) for milestones.

## Development

- For runnable changes, verify a concrete expected result through the normal entry point. In the handoff, report the checks you ran and their results.
- Run `scripts/check.sh` before pushing. Follow the lint rules in the [checks section](CONTRIBUTING.md#checks).
- Keep the Rust engine deterministic. Use explicit event time and decimal or fixed-point arithmetic for money and quantities. Keep strategy decisions, fills, and ledger entries traceable.
- Surface changes to financial semantics, live permissions, or project scope with the trade-off and a recommendation. Make routine, reversible choices within the assigned task.
- Follow the [commit convention](CONTRIBUTING.md) when committing.

## Operating boundaries

- Use local development and simulation by default. Use public data and synthetic test credentials. Keep personal and production credentials outside the workspace and agent process. Bind development services to loopback by default.
- Research agents may propose live deployments. Only a separately authenticated human operator may activate an exact strategy version for an approved account, instrument (the trading pair for spot), and limits. Keep live trading off by default and enforce authorization in the execution service.
