# Quant Trellis

Quant Trellis is a self-hosted quantitative research and trading project in Rust. The current CLI runs offline, long-only BTC/USDT spot backtests. It compares any strategies over the same candles and deposits, and traces deposits, decisions, simulated fills, fees and positions. Paper and live trading are future milestones.

[Glossary](GLOSSARY.md) · [Roadmap](docs/roadmap.md) · [Contributing](CONTRIBUTING.md) · [Backtest guide](docs/backtest.md)

## Run the offline backtest

From the repository root, use Rust 1.88 or newer with Cargo. The first build downloads locked dependencies. After that, the synthetic examples run offline without exchange keys.

Compare scheduled and drawdown buys on the same candles and deposits.

```sh
cargo run --locked -q -p trellis-cli -- backtest \
  --candles fixtures/walkthrough/candles.json --deposits fixtures/walkthrough/deposits.json
```

Compare two Python strategies with CPython 3.11 or newer. Only run trusted strategies. They have your local user privileges.

```sh
cargo run --locked -q -p trellis-cli -- backtest \
  --candles fixtures/walkthrough/candles.json --deposits fixtures/walkthrough/deposits.json \
  --strategy examples/plain_dca.py --strategy examples/dip_reserve_dca.py
```

The guide shows how to [compare them on four years of Binance prices](docs/backtest.md#compare-strategies-on-real-prices).

Run the worked [example strategy](examples/staged_entry.py) and the tests.

```sh
cargo run --locked -q -p trellis-cli -- backtest \
  --candles fixtures/programmable-backtest/candles.json \
  --deposits fixtures/programmable-backtest/deposits.json \
  --strategy examples/staged_entry.py --format json
cargo test --locked --workspace
```

The example makes two buys and a partial sale. Its final equity is **271.80260424 USDT**. The [guide](docs/backtest.md) walks through the accounting, strategy interface, data import and reproducibility checks.
