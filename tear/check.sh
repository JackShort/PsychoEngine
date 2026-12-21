#!/bin/bash
# tear/check.sh: CI-style Tear verification gate.
# Runs all tear-pbt properties (cargo test in tear/), all pe-tear host models (tear/run.sh),
# and all JS/TS Tear models in tear/web/.
#   tear/check.sh
#   MBT_RUNS=100 MBT_TIME=8m PBT_PROFILE=nightly tear/check.sh
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
export CARGO_NET_GIT_FETCH_WITH_CLI=true
# Failures found in CI/gate runs are not persisted: fix them and keep their pinned regression.
export PBT_FAILURE_DIR="${PBT_FAILURE_DIR:-none}"

# Use a dedicated target subdir for tear/ debug tests so root workspace's cdylib
# `libplayer.rlib` (without `verification`) cannot shadow tear's `player/verification` build.
./scripts/with-env cargo test --manifest-path tear/Cargo.toml --target-dir "$CARGO_TARGET_DIR/tear" -- --test-threads=4
tear/run.sh --runs "${MBT_RUNS:-20}" --time "${MBT_TIME:-4m}"

if [ -f tear/web/package.json ]; then
  (cd tear/web && npx tear test --runs "${WEB_MBT_RUNS:-50}")
fi
