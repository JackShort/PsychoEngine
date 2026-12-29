#!/bin/sh
# scripts/get-venom.sh: install the Venom named in scripts/venom.pin into ~/.blood/toolchains.
# scripts/with-env and `pe` use it from then on. Other installed versions stay as they are.
# A folder of that name with another compiler stays too: the script says so and fails.
#
#   scripts/get-venom.sh                          # fetches the sources from GitHub
#   VENOM_SRC=~/Documents/venom scripts/get-venom.sh   # reads them from a checkout that has the commit
#
# If an installed version has the same compiler, only the library is built, in about a minute.
# Otherwise the compiler is built from the pinned Blood as well: put `blood` on PATH or set
# BLOOD_SEED.
set -eu
die() { printf 'get-venom.sh: %s\n' "$*" >&2; exit 1; }

case "$(uname -s)" in
  MINGW*|MSYS*|CYGWIN*) is_win=1; exe=.exe ;;
  *) is_win=0; exe="" ;;
esac

here=$(CDPATH='' cd -P -- "$(dirname -- "$0")" && pwd)
field() { sed -n "s/^$1=//p" "$here/venom.pin" | tr -d '\r'; }
name=$(field name) pin=$(field library) want=$(field compiler)
[ -n "$name" ] && [ -n "$pin" ] && [ -n "$want" ] || die 'scripts/venom.pin is incomplete'
out=$HOME/.blood/toolchains/$name
if [ -x "$out/venom$exe" ] && [ -d "$out/std-store" ]; then
  # The name alone says nothing about what somebody put there.
  has=$(tr -d '\r\n' < "$out/compiler" 2>/dev/null || true)
  [ "$has" = "$want" ] || die "$out is another Venom: its compiler is ${has:-not named}, and scripts/venom.pin wants $want.
Rename or delete that folder, then run scripts/get-venom.sh again to install the right one."
  echo "ok: $out is there already"
  exit 0
fi

work=$(mktemp -d "${TMPDIR:-/tmp}/$name.XXXXXX")
trap 'rm -rf "$work"' EXIT
src=$work/src
if [ -n "${VENOM_SRC:-}" ]; then
  mkdir "$src"
  git -C "$VENOM_SRC" archive "$pin" | tar -x -C "$src" || die "$VENOM_SRC has no commit $pin"
else
  git clone -q "${VENOM_REPO:-https://github.com/JackShort/venom.git}" "$src"
  git -C "$src" checkout -q "$pin"
fi

# An installed version whose compiler is the wanted one. venom-v5 was made before versions said so.
compiler=
for old in "$HOME"/.blood/toolchains/venom-*; do
  has=$(tr -d '\r\n' < "$old/compiler" 2>/dev/null || true)
  if [ "${old##*/}" = venom-v5 ]; then has=b817c0b2; fi
  if [ -x "$old/venom$exe" ] && [ "$has" = "$want" ]; then compiler=$old/venom$exe; fi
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
echo "$want" > "$out/compiler"
echo "ok: $out ($("$out/venom$exe" --version))"
