#!/bin/sh
# Build the graphics library behind `pe.ffi.wgpu` (ffi/wgpu/native -> ffi/wgpu/lib).
# It is wgpu with a small C interface, and the one part of the engine that needs Rust.
set -eu
cd "$(dirname "$0")/.."
root=$(pwd)
if ! command -v cargo >/dev/null 2>&1; then
  echo "error: ffi/wgpu/native needs Rust 1.88 or newer (https://rustup.rs)" >&2
  exit 1
fi
CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$root/target/wgpu}"
RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }--remap-path-prefix=$HOME=/user --remap-path-prefix=$root=/psychoengine"
export CARGO_TARGET_DIR RUSTFLAGS
cargo build --release --locked --quiet --manifest-path ffi/wgpu/native/Cargo.toml
mkdir -p ffi/wgpu/lib
for made in libpe_wgpu.a pe_wgpu.lib; do
  from="$CARGO_TARGET_DIR/${CARGO_BUILD_TARGET:+$CARGO_BUILD_TARGET/}release/$made"
  # A new file with old contents would link every player again.
  if [ -f "$from" ] && ! cmp -s "$from" "ffi/wgpu/lib/$made"; then
    cp "$from" "ffi/wgpu/lib/$made"
  fi
done
