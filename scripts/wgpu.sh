#!/bin/sh
# Build the Dawn graphics library behind pe.ffi.wgpu for the current desktop host.
set -eu
cd "$(dirname "$0")/.."
if python3 -c "import sys; raise SystemExit(0 if sys.version_info[0] >= 3 else 1)" >/dev/null 2>&1; then
  exec python3 -B scripts/dawn_build.py "$@"
elif python -c "import sys; raise SystemExit(0 if sys.version_info[0] >= 3 else 1)" >/dev/null 2>&1; then
  exec python -B scripts/dawn_build.py "$@"
else
  echo "error: scripts/wgpu.sh requires Python 3 to run scripts/dawn_build.py" >&2
  exit 1
fi
