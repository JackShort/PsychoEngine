#!/bin/sh
# Build the graphics library behind `pe.ffi.wgpu` (ffi/wgpu/native -> ffi/wgpu/lib).
# It is wgpu with a small C interface, and the one part of the engine that needs Rust.
set -eu
cd "$(dirname "$0")/.."
root=$(pwd)
# GUI applications may run without the user's shell startup files. Prefer
# their existing PATH, then rustup's proxy and explicitly selected toolchain.
if ! command -v cargo >/dev/null 2>&1; then
  cargo_home=${CARGO_HOME:-${HOME:-}/.cargo}
  rustup_home=${RUSTUP_HOME:-${HOME:-}/.rustup}
  if [ -x "$cargo_home/bin/cargo" ]; then
    PATH="$cargo_home/bin:$PATH"
  elif [ -r "$rustup_home/settings.toml" ]; then
    name=$(sed -n 's/^default_toolchain = "\([a-zA-Z0-9_.-]*\)"$/\1/p' "$rustup_home/settings.toml")
    if [ -n "$name" ] && [ -x "$rustup_home/toolchains/$name/bin/cargo" ]; then
      PATH="$rustup_home/toolchains/$name/bin:$PATH"
    fi
  fi
  export PATH
fi
if ! command -v cargo >/dev/null 2>&1; then
  echo "error: ffi/wgpu/native needs Rust 1.88 or newer (https://rustup.rs)" >&2
  exit 1
fi
CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$root/target/wgpu}"
# The library goes into every exported game. rustc writes the paths of source files
# into it, and they would name whoever built it.
next=$(printf '\037')
line='
'
# Cargo reads one of the two only. In the first a flag may hold a space.
if [ -n "${CARGO_ENCODED_RUSTFLAGS+set}" ]; then
  flags=$CARGO_ENCODED_RUSTFLAGS
else
  flags=
  set -f
  for flag in ${RUSTFLAGS:-}; do flags="${flags:+$flags$next}$flag"; done
  set +f
fi
paths=
hide() {
  folder=${1%[/\\]}
  [ -n "$folder" ] || return 0
  # A path as it is written, and where a link in it leads.
  for path in "$folder" "$(cd "$folder" 2>/dev/null && pwd -P)"; do
    [ -n "$path" ] || continue
    paths="${paths:+$paths$line}$path/"
    if command -v cygpath >/dev/null 2>&1; then
      # Git Bash says /c/Users where rustc says C:\Users.
      path=$(cygpath -w "$path")
      paths="$paths$line$path\\$line$(cygpath -m "$path")/"
    fi
    flags="${flags:+$flags$next}--remap-path-prefix=$path=$2"
  done
}
hide "${HOME:-}" /user
hide "${USERPROFILE:-}" /user
hide "$root" /psychoengine
CARGO_ENCODED_RUSTFLAGS=$flags
# Or Git Bash may take /user for a folder of its own.
MSYS2_ENV_CONV_EXCL="CARGO_ENCODED_RUSTFLAGS${MSYS2_ENV_CONV_EXCL:+;$MSYS2_ENV_CONV_EXCL}"
export CARGO_TARGET_DIR CARGO_ENCODED_RUSTFLAGS MSYS2_ENV_CONV_EXCL
cargo build --release --locked --quiet --manifest-path ffi/wgpu/native/Cargo.toml
mkdir -p ffi/wgpu/lib
for made in libpe_wgpu.a pe_wgpu.lib; do
  from="$CARGO_TARGET_DIR/${CARGO_BUILD_TARGET:+$CARGO_BUILD_TARGET/}release/$made"
  [ -f "$from" ] || continue
  if LC_ALL=C grep -aqF -e "$paths" "$from"; then
    echo "error: $from holds a path of this computer, and every exported game would too" >&2
    exit 1
  fi
  # A new file with old contents would link every player again.
  if ! cmp -s "$from" "ffi/wgpu/lib/$made"; then
    tmp="ffi/wgpu/lib/$made.new.$$"
    cp "$from" "$tmp"
    mv -f "$tmp" "ffi/wgpu/lib/$made"
  fi
done
