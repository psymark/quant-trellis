#!/usr/bin/env bash
# Run the checks that CI runs. Needs cargo-deny, cargo-machete and the
# minimum supported Rust toolchain:
#   cargo install --locked cargo-deny@0.22.3 cargo-machete@0.10.1
#   rustup toolchain install 1.88 --profile minimal
set -euo pipefail
cd "$(dirname "$0")/.."

if ! compgen -G 'crates/*/Cargo.toml' > /dev/null; then
  echo "No crates yet; skipping Rust checks."
  exit 0
fi

msrv=$(sed -n 's/^rust-version = "\(.*\)"/\1/p' Cargo.toml)

run() {
  echo "==> $*"
  "$@"
}

run cargo fmt --all --check
run cargo clippy --workspace --all-targets --locked -- -D warnings
run cargo test --workspace --locked
run env RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --locked
run cargo "+$msrv" check --workspace --all-targets --locked
run cargo deny --locked check
run cargo machete
echo "All checks passed."
