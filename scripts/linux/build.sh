#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT"

echo "==> Building iarsee (release)"
cargo build --locked --release

echo "==> Building SDK native examples (poll, spark)"
cargo build --manifest-path sdk/Cargo.toml --locked --release --examples

echo "==> Building Tailcat beacon native plugin"
cargo build --manifest-path sdk/beacon/Cargo.toml --locked --release

echo "==> Build complete"
ls -lh \
  target/release/iarsee \
  sdk/target/release/examples/poll \
  sdk/target/release/examples/spark \
  sdk/beacon/target/release/beacon
