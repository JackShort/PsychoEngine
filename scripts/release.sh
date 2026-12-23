#!/bin/sh
# Maintainer's Mac entry point. No hosted builder is involved.
# Usage: ./scripts/release.sh [engine] [VERSION | --bump patch|minor|major] [flags...]
# Omitting the subcommand defaults to `engine` for backward compatibility.
set -eu
cd "$(dirname "$0")/.."
exec scripts/with-env python3 -B scripts/release/driver.py "$@"
