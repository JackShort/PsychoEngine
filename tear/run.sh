#!/bin/sh
# tear/run.sh [FLAGS...]: run Pure-Venom `pe-verify` PBT, exhaustive BFS MBT, concurrent
# SimPool CAS, fail-first `verify.breaks` mutation gates, and the 15-WorldPlugin + 22-AuthorPlugin gauntlet
# (zero Cargo / zero Rust!).
#
# Examples:
#   ./tear/run.sh                         # full pe-verify suite in --release
#   ./tear/run.sh --test M-STORE          # filter by substring (-k)
#   ./tear/run.sh --plant-bug             # run all 8/8 fail-first verify.breaks mutation checks
#   ./tear/run.sh --list                  # list all pe-verify tests
set -eu

ROOT=$(CDPATH='' cd -P -- "$(dirname -- "$0")/.." && pwd)
cd "$ROOT"

if [ "${_PE_WITH_ENV:-0}" != "1" ]; then
  exec "$ROOT/scripts/with-env" "$0" "$@"
fi

if [ ! -x "$VENOM_BIN" ]; then
  echo "tear/run.sh: Venom compiler not found at VENOM_BIN=$VENOM_BIN" >&2
  exit 1
fi
if [ ! -d "$BLOOD_STD_STORE" ]; then
  echo "tear/run.sh: Venom std-store not found at BLOOD_STD_STORE=$BLOOD_STD_STORE" >&2
  exit 1
fi

DB_DIR="${VENOM_DB:-$ROOT/target/venom-db}"
mkdir -p "$DB_DIR"

plant_bug=0
list_only=0
filter=""
seed=""
trials=""

while [ "$#" -gt 0 ]; do
  case "$1" in
    -h|--help)
      sed -n '2,10p' "$0"
      exit 0
      ;;
    --gpu)
      # Pure-Venom pe-verify models run deterministically without a GPU adapter.
      ;;
    --plant-bug)
      plant_bug=1
      ;;
    --list)
      list_only=1
      ;;
    --test|-k)
      shift
      filter="${1:-}"
      ;;
    --seed)
      shift
      seed="${1:-}"
      ;;
    --runs|--trials)
      shift
      trials="${1:-}"
      ;;
    --time)
      # Accepted for backward compatibility with Tear CLI invocations.
      shift
      ;;
    --replay)
      shift
      exec sh -c 'cd "$1" && exec "$VENOM_BIN" test --release --db "$2" packages/pe-verify --replay "$3"' _ "$ROOT" "$DB_DIR" "${1:-}"
      ;;
    *)
      echo "tear/run.sh: unknown option '$1' (try --help)" >&2
      exit 2
      ;;
  esac
  shift
done

if [ "$plant_bug" -eq 1 ]; then
  exec python3 -B "$ROOT/scripts/check-faults.py"
fi

if [ "$list_only" -eq 1 ]; then
  set -- test --db "$DB_DIR" packages/pe-verify --list
else
  set -- test --release --db "$DB_DIR" packages/pe-verify
fi
if [ -n "$filter" ]; then
  set -- "$@" -k "$filter"
fi
if [ -n "$seed" ]; then
  set -- "$@" --seed "$seed"
fi
if [ -n "$trials" ]; then
  set -- "$@" --trials "$trials"
fi

cd "$ROOT"
exec "$VENOM_BIN" "$@"
