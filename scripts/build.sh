#!/bin/sh
set -eu
cd "$(dirname "$0")/.."

build_plugins=0
plugins_only=0
single_plugin=""

while [ "$#" -gt 0 ]; do
  case "$1" in
    --plugins)
      build_plugins=1
      ;;
    --plugins-only)
      build_plugins=1
      plugins_only=1
      ;;
    --plugin)
      shift
      if [ "$#" -eq 0 ]; then
        echo "Missing plugin ID after --plugin" >&2
        exit 2
      fi
      build_plugins=1
      single_plugin="$1"
      ;;
    -h|--help)
      cat <<'EOF'
Usage: ./scripts/build.sh [--plugins] [--plugins-only] [--plugin ID]

  (no flags)      Build the native release CLI and WebGPU player.
  --plugins       Also rebuild and re-stage any stale local plugins into target/plugins.
  --plugins-only  Rebuild and re-stage stale local plugins without recompiling the engine.
  --plugin ID     Rebuild and re-stage one local plugin ID into target/plugins.
EOF
      exit 0
      ;;
    *)
      echo "Unknown option: $1 (try --help)" >&2
      exit 2
      ;;
  esac
  shift
done

if [ "$plugins_only" -eq 0 ]; then
  scripts/with-env python3 -B scripts/release_env.py cargo build --locked --release -p engine
  scripts/with-env python3 -B scripts/release_env.py host target/release/engine
  scripts/with-env scripts/wasm.sh web
  ./engine --version
fi

if [ "$build_plugins" -eq 1 ]; then
  if [ -n "$single_plugin" ]; then
    scripts/with-env python3 -B scripts/release/local_plugins.py --id "$single_plugin"
  else
    scripts/with-env python3 -B scripts/release/local_plugins.py
  fi
fi
