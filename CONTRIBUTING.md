# Contributing

Use Conventional Commits with optional scopes. Write the subject as `<type>(<scope>): <imperative summary>` or `<type>: <imperative summary>`.

- `chore: initialize repository`
- `feat(backtest): add offline BTC purchase backtest`
- `fix(ledger): include fees in the USDT check`
- `docs: explain backtest event ordering`

Use `!` after the type or scope, or a `BREAKING CHANGE:` footer, when a change breaks an existing interface. Use the body to explain decisions that the subject and diff cannot explain on their own.

## Checks

Run `scripts/check.sh` before you push. It runs the same checks as CI: formatting, Clippy, tests, docs, a build on the minimum supported Rust version, `cargo deny` and `cargo machete`.

Each crate opts into the shared lints in the root `Cargo.toml` with `[lints] workspace = true`. Production code returns errors where a panic or silent wraparound could corrupt money or state:

- Use `checked_*` arithmetic and return an error on overflow. Use `wrapping_*` or `saturating_*` only when that is the intended result. The arithmetic lint sees operators only, so `clippy.toml` also disallows `pow`, `abs`, `sum` and `product`.
- `clippy.toml` disallows floats, float conversions, the system clock and hash collections, whose iteration order is nondeterministic. Use `Decimal`, explicit event time and `BTreeMap` or `BTreeSet`.
- Test code may panic. `clippy.toml` allows `unwrap`, `expect`, `panic!` and printing inside `#[test]` functions and `#[cfg(test)]` modules, but not in helpers in `tests/*.rs`. Start each integration test file with `#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::arithmetic_side_effects)]`, and add `clippy::arithmetic_side_effects` to the allows on `#[cfg(test)]` modules that need plain arithmetic.
- A binary crate allows `clippy::print_stdout` and `clippy::print_stderr` at its root. Libraries return data for the binary to print.
