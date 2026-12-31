#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT"

echo "==> Building iarsee (release, including host Tailcat)"
cargo build --locked --release --target-dir target

echo "==> Building SDK native examples (poll, spark)"
cargo build --manifest-path sdk/Cargo.toml --locked --release --target-dir sdk/target --examples

echo "==> Building Tailcat beacon native plugin"
cargo build --manifest-path sdk/beacon/Cargo.toml --locked --release --target-dir sdk/beacon/target

echo "==> Build complete"
ls -lh \
  target/release/iarsee \
  sdk/target/release/examples/poll \
  sdk/target/release/examples/spark \
  sdk/beacon/target/release/beacon
