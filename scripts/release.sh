#!/bin/sh
# Maintainer's Mac entry point. No hosted builder is involved.
set -eu
cd "$(dirname "$0")/.."
exec scripts/with-env python3 -B scripts/release/driver.py "$@"
