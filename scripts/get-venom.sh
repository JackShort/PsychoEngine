#!/bin/sh
# scripts/get-venom.sh: install the Venom named in scripts/venom.pin into ~/.blood/toolchains.
# scripts/with-env and `pe` use it from then on. Other installed versions stay as they are.
# A folder of that name with another compiler stays too: the script says so and fails.
#
#   scripts/get-venom.sh                          # fetches from cached mirror (or prebuilt release if pinned)
#   VENOM_SRC=~/Documents/venom scripts/get-venom.sh   # reads from a local checkout that has the commit
#   VENOM_TWO_STAGE=1 scripts/get-venom.sh        # force a 2-stage upstream Blood bootstrap
#
# Speed paths tried in order:
#   1. Already installed with matching `compiler` stamp -> instant no-op.
#   2. Prebuilt release tarball when `sha256.<platform>=<64hex>` is pinned in scripts/venom.pin -> ~3s.
#   3. Matching installed compiler (library-only pin bump) -> builds only std-store (~5-15s).
#   4. 1-stage cached bootstrap using the newest installed Venom as VENOM_SEED
#      (auto-falls back to 2-stage upstream Blood with --opt 1 stage1 when needed), and then a build of the
#      compiler with a profile of its own work. Takes about ten minutes, once per version. VENOM_PGO=0
#      leaves the profile out: one to three minutes, and a compiler that is a fifth slower at `check`.
set -eu
die() { printf 'get-venom.sh: %s\n' "$*" >&2; exit 1; }

case "$(uname -s)" in
  MINGW*|MSYS*|CYGWIN*) is_win=1; exe=.exe ;;
  *) is_win=0; exe="" ;;
esac

host_platform() {
  sys=$(uname -s)
  arch=$(uname -m)
  case "$sys" in
    Darwin) os_tag=macos ;;
    Linux) os_tag=linux ;;
    MINGW*|MSYS*|CYGWIN*) os_tag=windows ;;
    *) os_tag=unknown ;;
  esac
  case "$arch" in
    arm64|aarch64) arch_tag=arm64 ;;
    x86_64|amd64) arch_tag=x64 ;;
    *) arch_tag=unknown ;;
  esac
  printf '%s-%s\n' "$os_tag" "$arch_tag"
}

sha256_file() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | awk '{print $1}'
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$1" | awk '{print $1}'
  elif command -v python3 >/dev/null 2>&1; then
    python3 -B -c 'import hashlib, sys; print(hashlib.sha256(open(sys.argv[1], "rb").read()).hexdigest())' "$1"
  else
    die 'need sha256sum, shasum, or python3 to verify prebuilt archive'
  fi
}

here=$(CDPATH='' cd -P -- "$(dirname -- "$0")" && pwd)
field() { sed -n "s/^$1=//p" "$here/venom.pin" | tr -d '\r'; }
name=$(field name) pin=$(field library) want=$(field compiler)
[ -n "$name" ] && [ -n "$pin" ] && [ -n "$want" ] || die 'scripts/venom.pin is incomplete'
out=$HOME/.blood/toolchains/$name
if [ -x "$out/venom$exe" ] && [ -d "$out/std-store" ]; then
  # The name alone says nothing about what somebody put there.
  has=""
  if [ -f "$out/compiler" ]; then has=$(tr -d '\r\n' < "$out/compiler" || true); fi
  [ "$has" = "$want" ] || die "$out is another Venom: its compiler is ${has:-not named}, and scripts/venom.pin wants $want.
Rename or delete that folder, then run scripts/get-venom.sh again to install the right one."
  echo "ok: $out is there already"
  exit 0
fi

# Help older seeds discover Homebrew keg-only libLLVM on macOS and keep BLOOD_CACHE_DIR outside checkouts.
if [ "$(uname -s)" = "Darwin" ] && [ -z "${BLOOD_LIBLLVM:-}" ]; then
  for cand in \
    "/opt/homebrew/opt/llvm@23/lib/libLLVM.23.1.dylib" \
    "/opt/homebrew/opt/llvm@22/lib/libLLVM.dylib" \
    "/opt/homebrew/opt/llvm/lib/libLLVM.23.1.dylib" \
    "/opt/homebrew/opt/llvm/lib/libLLVM.dylib" \
    "/usr/local/opt/llvm@23/lib/libLLVM.23.1.dylib" \
    "/usr/local/opt/llvm@22/lib/libLLVM.dylib" \
    "/usr/local/opt/llvm/lib/libLLVM.dylib"; do
    if [ -f "$cand" ]; then
      export BLOOD_LIBLLVM="$cand"
      break
    fi
  done
fi
if [ -z "${BLOOD_CACHE_DIR:-}" ]; then
  if [ "$is_win" -eq 1 ]; then
    cache_dir="$(cygpath -u "${LOCALAPPDATA:-$HOME/AppData/Local}")/psychoengine-blood"
    mkdir -p "$cache_dir"
    export BLOOD_CACHE_DIR="$(cygpath -m "$cache_dir")"
  else
    cache_dir="$HOME/.cache/psychoengine-blood"
    mkdir -p "$cache_dir"
    chmod 700 "$cache_dir" 2>/dev/null || true
    export BLOOD_CACHE_DIR="$cache_dir"
  fi
fi

# The compiler cuts its cache down to 10 GiB after a build unless told otherwise, and this is the cache
# of the engine. Leave it as it is: the next run of scripts/with-env applies the engine's own limit.
export BLOOD_CACHE_MAX_GB="${BLOOD_CACHE_MAX_GB:-0}"

work=$(mktemp -d "${TMPDIR:-/tmp}/$name.XXXXXX")
trap 'rm -rf "$work"' EXIT

# Fast path: SHA-256-verified prebuilt release archive (when pinned in scripts/venom.pin).
plat=$(host_platform)
prebuilt_sha=$(field "sha256.$plat" || true)
if [ -n "$prebuilt_sha" ] && [ -z "${VENOM_SRC:-}" ] && [ "${VENOM_NO_PREBUILT:-0}" != "1" ]; then
  archive="venom-$name-$plat.tar.gz"
  base_url="${VENOM_RELEASE_BASE:-https://github.com/JackShort/venom/releases/download/$name}"
  if command -v curl >/dev/null 2>&1 && curl -fsSL --retry 3 --retry-delay 2 -o "$work/$archive" "$base_url/$archive"; then
    actual_sha=$(sha256_file "$work/$archive")
    [ "$actual_sha" = "$prebuilt_sha" ] || die "$archive has SHA-256 $actual_sha, expected $prebuilt_sha"
    mkdir -p "$work/prebuilt"
    tar -xzf "$work/$archive" -C "$work/prebuilt"
    if [ -x "$work/prebuilt/venom$exe" ] && [ -d "$work/prebuilt/std-store" ]; then
      mkdir -p "$out"
      mv "$work/prebuilt/std-store" "$out/std-store"
      mv "$work/prebuilt/venom$exe" "$out/venom$exe"
      printf '%s\n' "$want" > "$out/compiler"
      echo "ok: $out ($("$out/venom$exe" --version)) [prebuilt]"
      exit 0
    fi
  fi
fi

src=$work/src
if [ -n "${VENOM_SRC:-}" ]; then
  mkdir -p "$src"
  git -C "$VENOM_SRC" archive "$pin" | tar -x -C "$src" || die "$VENOM_SRC has no commit $pin"
else
  # Reuse a cached blobless bare mirror instead of downloading full git history every run.
  repo="${VENOM_REPO:-https://github.com/JackShort/venom.git}"
  mirror="$HOME/.blood/cache/venom-repo.git"
  mkdir -p "$(dirname -- "$mirror")"
  if [ ! -d "$mirror/objects" ]; then
    rm -rf "$mirror"
    git clone --quiet --bare --filter=blob:none "$repo" "$mirror"
  fi
  if ! git -C "$mirror" cat-file -e "$pin^{commit}" 2>/dev/null; then
    git -C "$mirror" fetch --quiet --filter=blob:none origin '+refs/heads/*:refs/heads/*' '+refs/tags/*:refs/tags/*' || \
      git -C "$mirror" fetch --quiet origin
  fi
  git -C "$mirror" cat-file -e "$pin^{commit}" 2>/dev/null || die "$repo has no commit $pin"
  mkdir -p "$src"
  git -C "$mirror" archive "$pin" | tar -x -C "$src"
fi

# The compiler starts clang and lld-link by name. scripts/with-env finds them for every other script, but
# it needs an installed Venom, so look here in the same places.
if [ "$is_win" -eq 1 ] && { ! command -v clang >/dev/null 2>&1 || ! command -v lld-link >/dev/null 2>&1; }; then
  # A linked worktree lies elsewhere, so look beside the main checkout as well.
  root=$(dirname -- "$here")
  common=$(git -C "$here" rev-parse --path-format=absolute --git-common-dir 2>/dev/null || true)
  main_root=$root
  if [ -n "$common" ]; then main_root=$(dirname -- "$(cygpath -u "$common")"); fi
  found=""
  for dir in \
    "$root/../PsychoEngine-tools"/llvm-*/bin \
    "$root/../PsychoEngine-tools/llvm/bin" \
    "$main_root/../PsychoEngine-tools"/llvm-*/bin \
    "$main_root/../PsychoEngine-tools/llvm/bin" \
    "/c/Program Files/LLVM/bin" \
    "$(cygpath -u "${USERPROFILE:-$HOME}")/scoop/apps/llvm/current/bin"; do
    if [ -x "$dir/clang.exe" ] && [ -x "$dir/lld-link.exe" ]; then
      found=$dir
      break
    fi
  done
  if [ -n "$found" ]; then
    PATH="$found:$PATH"
  else
    echo 'get-venom.sh: found no clang.exe and lld-link.exe on PATH, in ../PsychoEngine-tools/llvm-*/bin or in C:/Program Files/LLVM/bin; the build may need them' >&2
  fi
  if [ -n "$found" ] && [ -z "${BLOOD_LIBLLVM:-}" ] && [ -f "$found/LLVM-C.dll" ]; then
    export BLOOD_LIBLLVM="$(cygpath -m "$found/LLVM-C.dll")"
    export BLOOD_LLVM_DLL="${BLOOD_LLVM_DLL:-$BLOOD_LIBLLVM}"
  fi
fi

# An installed version whose compiler is the wanted one. venom-v5 was made before versions said so.
compiler=""
newest_venom=""
newest_num=-1
for old in "$HOME"/.blood/toolchains/venom-*; do
  [ -d "$old" ] || continue
  has=""
  if [ -f "$old/compiler" ]; then has=$(tr -d '\r\n' < "$old/compiler" || true); fi
  if [ "${old##*/}" = venom-v5 ]; then has=b817c0b2; fi
  if [ -x "$old/venom$exe" ]; then
    if [ "$has" = "$want" ]; then compiler="$old/venom$exe"; fi
    num=${old##*/venom-v}
    case "$num" in
      ''|*[!0-9]*) ;;
      *)
        if [ "$num" -gt "$newest_num" ] && "$old/venom$exe" --version >/dev/null 2>&1; then
          newest_venom="$old/venom$exe"
          newest_num="$num"
        fi
        ;;
    esac
  fi
done

if [ -n "$compiler" ]; then
  if [ "$is_win" -eq 1 ]; then
    db_arg=$(cygpath -m "$work/db")
    store_arg=$(cygpath -m "$work/std-store")
  else
    db_arg=$work/db
    store_arg=$work/std-store
  fi
  (cd "$src" && BLOOD_STD_STORE=0 "$compiler" --db "$db_arg" build --std-store "$store_arg")
  cp "$compiler" "$work/venom$exe"
else
  if [ -z "${VENOM_SEED:-}" ] && [ -n "$newest_venom" ] && [ "${VENOM_TWO_STAGE:-0}" != "1" ]; then
    export VENOM_SEED="$newest_venom"
  fi
  sh "$src/tools/bootstrap-venom.sh" "$work/built"
  if [ -f "$work/built/bin/venom$exe" ]; then
    mv "$work/built/bin/venom$exe" "$work/venom$exe"
  else
    mv "$work/built/bin/venom" "$work/venom$exe"
  fi
  mv "$work/built/std-store" "$work/std-store"
fi

mkdir -p "$out"
mv "$work/std-store" "$out/std-store"
mv "$work/venom$exe" "$out/venom$exe"
printf '%s\n' "$want" > "$out/compiler"
echo "ok: $out ($("$out/venom$exe" --version))"
