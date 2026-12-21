#!/bin/bash
# tear/run.sh [--gpu] [TEAR TEST FLAGS...]: build PsychoEngine's release binary (engine)
# and the Tear host binary (pe-tear) into one target folder, then run `tear test` with the
# tear CLI built from the exact revision pinned in tear/Cargo.toml.
#   tear/run.sh                              # every GPU-free model at default count
#   tear/run.sh --test store-concurrent --runs 200 --time 4m
#   tear/run.sh --test store-concurrent --plant-bug
#   tear/run.sh --test store-concurrent --replay tpbt1_...
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"

gpu=0
args=()
for a in "$@"; do
  if [ "$a" = "--gpu" ]; then gpu=1; else args+=("$a"); fi
done

export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
export CARGO_NET_GIT_FETCH_WITH_CLI=true

rev=$(sed -n 's/^tear-host = .*rev = "\([0-9a-f]*\)".*/\1/p' tear/Cargo.toml)
if [ -z "$rev" ]; then
  echo "tear/run.sh: failed to parse tear-host rev from tear/Cargo.toml" >&2
  exit 3
fi
tear="$HOME/.cache/tear-cli-${rev:0:7}/bin/tear"
[ -x "$tear" ] || cargo install --locked --git https://github.com/anomalyco/tear --rev "$rev" --root "$HOME/.cache/tear-cli-${rev:0:7}" tear-cli

./scripts/with-env cargo build --release -q --bin engine
./scripts/with-env cargo build --release -q --manifest-path tear/Cargo.toml --bin pe-tear

export PE_TEAR_BIN="$CARGO_TARGET_DIR/release/engine"
export PE_TEAR_GPU="$gpu"
export TEAR_CALL_TIMEOUT_MS="${TEAR_CALL_TIMEOUT_MS:-20000}"

host="$CARGO_TARGET_DIR/release/pe-tear"
count=$("$host" --count)
if [ "$count" -eq 0 ]; then
  echo "tear/run.sh: pe-tear serves 0 model-based tests (PE_TEAR_GPU=$gpu)" >&2
  exit 3
fi

exec "$tear" test --host "$host" --progress ${args[@]+"${args[@]}"}
