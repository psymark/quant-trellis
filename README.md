# Quant Trellis

Quant Trellis is a self-hosted quantitative research and trading project in Rust. The goal is to let people and agents run reproducible strategy experiments, inspect every decision, and take a tested strategy from backtest to paper trading and human-authorized live trading.

[Roadmap](docs/roadmap.md) · [Contributing](CONTRIBUTING.md)

## Run the offline replay

Run these commands from the repository root with Rust 1.88 or newer and Cargo. The first build downloads dependencies from crates.io. Once they are cached, the replay runs offline with bundled synthetic data and requires no exchange keys, paid data, or LLM.

```sh
cargo run -q -p trellis-cli -- replay --candles fixtures/walkthrough/candles.json --contributions fixtures/walkthrough/contributions.json
cargo run -q -p trellis-cli -- replay --candles fixtures/walkthrough/candles.json --contributions fixtures/walkthrough/contributions.json --format json
cargo test --workspace
```

The [replay guide](docs/replay.md) explains the output, traces it through the code, and includes a short exercise.
