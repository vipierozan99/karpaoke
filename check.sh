#!/bin/sh
# Everything a change should pass before it is committed: formatting, lints,
# type checks and tests, for the Rust workspace and the Python worker.
#
# Needs rustfmt and clippy (`sudo dnf install rustfmt clippy`, or
# `rustup component add rustfmt clippy`) and uv.
set -eu
cd "$(dirname "$0")"

cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --quiet

uv run --project worker ruff format --check worker
uv run --project worker ruff check worker
uv run --project worker ty check worker
