#!/bin/sh
# Unified tiered test and lint gate for PsychoEngine.
#
# Usage:
#   ./scripts/check.sh              # Tier 1: fast CPU checks (default)
#   ./scripts/check.sh --fast       # Tier 1: clippy correctness, Rust tests, CPU Node + Python suites, privacy
#   ./scripts/check.sh --verify     # Run isolated verify/ PBT + stateful MBT workspace (fmt, clippy -D warnings, tests)
#   ./scripts/check.sh --faults     # Mutation-testing guard: verify every #[cfg(fault = "...")] breaks its test
#   ./scripts/check.sh --tasks      # Hidden-test benchmark proof: confirm every tasks/* check fails before & passes after solution.psy
#   ./scripts/check.sh --headless   # Tier 1 + verify/ + release build + core headless CLI/daemon/Wasm checks
#   ./scripts/check.sh --gpu        # Tier 3: hardware WebGPU / Playwright browser checks
#   ./scripts/check.sh --strict-lint # Full workspace cargo fmt --check + cargo clippy -D warnings report
set -eu

ROOT=$(CDPATH='' cd -P -- "$(dirname -- "$0")/.." && pwd)
cd "$ROOT"

mode="${1:---fast}"
mkdir -p "$ROOT/target/test-state"
export ENGINE_STATE="${ENGINE_STATE:-$ROOT/target/test-state}"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"

run_fast() {
  echo "==> [fast] cargo clippy correctness gate (workspace + strict contract tests)"
  ./scripts/with-env cargo clippy --locked --workspace --all-targets -- -A clippy::all -D clippy::correctness -A clippy::approx_constant

  echo "==> [fast] cargo test --locked --workspace --no-fail-fast"
  ./scripts/with-env cargo test --locked --workspace --no-fail-fast

  # The workspace builds the player that ships. The authoring player has the
  # path tracer too, and the films it draws. The tracer's shader tests run in
  # the line above, because the renderer's own tests always include it.
  echo "==> [fast] authoring player (features path-tracer and fluid-studio)"
  ./scripts/with-env cargo clippy --locked -p desktop --features path-tracer,fluid-studio --all-targets -- -A clippy::all -D clippy::correctness -A clippy::approx_constant
  ./scripts/with-env cargo test --locked -p desktop --features path-tracer preview_worker
  ./scripts/with-env cargo test --locked -p pe-fluid-studio --features worker

  echo "==> [fast] unit-node + unit-py offline suites (via tests/manifest.json)"
  ./scripts/with-env python3 -B scripts/run-tests.py --tier unit-node --tier unit-py

  echo "==> [fast] privacy check (staged tree)"
  ./scripts/with-env python3 -B scripts/check-privacy.py --staged
}

run_verify() {
  if [ ! -f "$ROOT/verify/Cargo.toml" ]; then
    echo "verify/Cargo.toml not found" >&2
    exit 1
  fi
  echo "==> [verify] cargo fmt --manifest-path verify/Cargo.toml --check"
  ./scripts/with-env cargo fmt --manifest-path verify/Cargo.toml -- --check

  echo "==> [verify] cargo clippy --no-deps --manifest-path verify/Cargo.toml --all-targets -- -D warnings"
  ./scripts/with-env cargo clippy --locked --no-deps --manifest-path verify/Cargo.toml --all-targets -- -D warnings

  echo "==> [verify] cargo test --locked --manifest-path verify/Cargo.toml"
  ./scripts/with-env cargo test --locked --manifest-path verify/Cargo.toml
}

run_headless() {
  run_fast
  run_verify

  echo "==> [headless] build release engine and Wasm player"
  ./scripts/build.sh

  echo "==> [headless] reference recipe & schema check"
  ./scripts/with-env python3 -B tests/e2e/reference.py

  echo "==> [headless] daemon socket CLI + MCP acceptance (native)"
  ./scripts/with-env python3 -B tests/e2e/agent.py --socket

  echo "==> [headless] SDK native acceptance"
  sdk_dir=$(mktemp -d "$ROOT/target/sdk-headless-XXXXXX")
  trap 'rm -rf "$sdk_dir"' EXIT INT TERM
  ./scripts/with-env python3 -B tests/e2e/sdk.py --native --folder "$sdk_dir"
  rm -rf "$sdk_dir"
  trap - EXIT INT TERM

  echo "==> [headless] Native <-> Wasm parity check"
  ./scripts/with-env node tests/e2e/parity.mjs
}

run_gpu() {
  echo "==> [gpu] daemon socket CLI + MCP + browser acceptance"
  ./scripts/with-env python3 -B tests/e2e/agent.py --socket --browser

  echo "==> [gpu] live play/edit Playwright + WebGPU test"
  ./scripts/with-env node --test tests/e2e/live-play-edit.test.mjs

  echo "==> [gpu] SDK browser acceptance"
  sdk_dir=$(mktemp -d "$ROOT/target/sdk-gpu-XXXXXX")
  trap 'rm -rf "$sdk_dir"' EXIT INT TERM
  ./scripts/with-env python3 -B tests/e2e/sdk.py --folder "$sdk_dir"
  rm -rf "$sdk_dir"
  trap - EXIT INT TERM

  if [ -d "$ROOT/target/play" ]; then
    echo "==> [gpu] browser smoke test"
    ./scripts/with-env node tests/plugins/browser.mjs
  fi
}

run_strict_lint() {
  echo "==> [strict-lint] cargo fmt --all -- --check"
  ./scripts/with-env cargo fmt --all -- --check
  echo "==> [strict-lint] cargo clippy --locked --workspace --all-targets -- -D warnings"
  ./scripts/with-env cargo clippy --locked --workspace --all-targets -- -D warnings
}

run_faults() {
  echo "==> [faults] planted fault mutation check"
  shift_flag="${2:-}"
  if [ "$shift_flag" = "--no-gpu" ]; then
    ./scripts/with-env python3 -B scripts/check-faults.py --no-gpu
  else
    ./scripts/with-env python3 -B scripts/check-faults.py
  fi
}

run_tasks() {
  echo "==> [tasks] hidden-test benchmark proof"
  ./scripts/with-env python3 -B scripts/tasks.py prove all
}

case "$mode" in
  --fast) run_fast ;;
  --verify) run_verify ;;
  --faults) run_faults "$@" ;;
  --tasks) run_tasks ;;
  --headless) run_headless ;;
  --gpu) run_gpu ;;
  --strict-lint) run_strict_lint ;;
  -h|--help)
    sed -n '2,12p' "$0"
    ;;
  *)
    echo "Unknown mode: $mode (use --fast, --verify, --faults, --tasks, --headless, --gpu, or --strict-lint)" >&2
    exit 2
    ;;
esac
