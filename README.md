# Quant Trellis

Quant Trellis is a self-hosted quantitative research and trading project in Rust. The current CLI runs offline, long-only BTC/USDT spot backtests. It traces deposits, decisions, simulated fills, fees and balances. Paper and live trading are future milestones.

[Roadmap](docs/roadmap.md) · [Contributing](CONTRIBUTING.md) · [Replay guide](docs/replay.md)

## Run the offline replay

From the repository root, use Rust 1.88 or newer with Cargo. The first build downloads locked dependencies. After that, the synthetic examples run offline without exchange keys.

Compare scheduled and drawdown buys on the same candles and deposits.

```sh
cargo run --locked -q -p trellis-cli -- replay \
  --candles fixtures/walkthrough/candles.json --deposits fixtures/walkthrough/deposits.json
```

Run the [example Python strategy](examples/staged_entry.py) with CPython 3.11 or newer. Only run trusted strategies. They have your local user privileges.

```sh
cargo run --locked -q -p trellis-cli -- replay \
  --candles fixtures/programmable-replay/candles.json \
  --deposits fixtures/programmable-replay/deposits.json \
  --strategy examples/staged_entry.py --format json
cargo test --locked --workspace
```

The example makes two buys and a partial sale. Its final equity is **271.80260424 USDT**. The [guide](docs/replay.md) walks through the accounting, strategy interface, data import and reproducibility checks.
