"""Bundle the pinned authoring SDK for macOS arm64 without Xcode or Homebrew at runtime.

The sealed standard store is taken from the same toolchain as the compiler.
Compiler, libraries, startup shims and every notice enter the signed inventory.
"""
from pathlib import Path
import re
import shutil
import subprocess

import macos_runtime
import release_env


SDK = r'''#!/bin/sh
# Start the pinned release compiler with only its own assembler and linker.
set -eu
here=${0%/*}
export BLOOD_STD_STORE="$here/std-store" BLOOD_CC="$here/bin/clang" PATH="$here/bin"
export SDKROOT="$here/bin"
exec "$here/venom" "$@"
'''
CLANG = r'''#!/bin/sh
# ld64.lld's -alias produces null absolute symbols for LLVM bitcode targets.
# Compile native objects to machine code so the five per-library trap and
# thread entry points bind to real definitions. Keep Wasm ThinLTO enabled.
set -eu
here=${0%/*}
case " $* " in
  *" -c "*" --target=arm64-apple-"*)
    for arg in "$@"; do
       shift
       case "$arg" in -flto=thin|-flto) ;; *) set -- "$@" "$arg" ;; esac
    done
    exec "$here/clang-22" "$@"
    ;;
esac
for arg in "$@"; do
  case "$arg" in
    -dynamiclib|-shared)
      exec "$here/clang-22" "$@" --ld-path="$here/ld64.lld" -nostdlib \
          -L"$here" -lSystem "$here/libclang_rt.osx.a"
      ;;
  esac
done
exec "$here/clang-22" "$@"
'''

# The runtime ABI used by pe-script dynamic libraries. Keep this list explicit
# instead of copying Apple SDK headers, frameworks or stub files.
SYSTEM_ABI = """--- !tapi-tbd
tbd-version: 4
targets: [ arm64-macos ]
install-name: '/usr/lib/libSystem.B.dylib'
current-version: 1.0
compatibility-version: 1.0
exports:
  - targets: [ arm64-macos ]
    symbols: [ __NSGetEnviron, ___error, __exit, __longjmp, __setjmp,
      __tlv_atexit, __tlv_bootstrap, _atexit, _bzero, _calloc, _dlerror, _dlsym,
      _dprintf, _fcntl, _free, _getpagesize, _getpid, _getppid, _issetugid, _madvise,
      _malloc, _memchr, _memcmp, _memcpy, _memmove, _memset, _mmap, _mprotect,
      _munmap, _nanosleep, _os_sync_wait_on_address, _os_sync_wake_by_address_all,
      _posix_memalign, _pthread_atfork, _pthread_is_threaded_np, _pthread_main_np,
      _pthread_self, _realloc, _sched_yield, _snprintf, _strlen, _sysctl, _write,
      ___chkstk_darwin, ___stack_chk_fail, ___stack_chk_guard, _abort, _bcmp,
      _ceil, _ceilf, _floor, _floorf, _round, _roundf, _trunc, _truncf, _fmod,
      _fmodf, _sqrt, _sqrtf, _fma, _fmaf, _copysign, _copysignf, _fabs, _fabsf,
      _exp, _expf, _exp2, _exp2f, _log, _logf, _log2, _log2f, _pow, _powf,
      _cos, _cosf, _sin, _sinf, _tan, _tanf, _asin, _asinf, _acos, _acosf,
      _atan, _atanf, _atan2, _atan2f, _hypot, _hypotf, _ldexp, _ldexpf ]
...
"""

# Names accepted in the pinned Venom K2 store. Do not ship compiler caches,
# user files, or additional toolchains from the machine assembling a release.
STORE_ITEM = re.compile(
    r"(?:std\.(?:catalog(?:\.index)?|names|pack|paths|sources)|genesis\.k2|backing\.pack"
    r"|proofs/[a-f0-9]{72,78}/(?:behavior-[0-9]+|intern\.pack|memo\.pack|std\.front|std\.proof)"
    r"|std-archive/arm64-apple-macosx[0-9.]+/[a-f0-9]{64}/(?:libblood_std-[a-f0-9]{64}\.a|index\.pack))"
)


def _install(source, target, *, executable=False):
    if not source.is_file() or source.is_symlink():
        raise ValueError(f"Expected regular SDK input {source}")
    target.parent.mkdir(parents=True, exist_ok=True)
    with source.open("rb") as src, target.open("xb") as dst:
        shutil.copyfileobj(src, dst)
    target.chmod(0o755 if executable else 0o644)


def _store(source, target):
    root = source / "k2-std"
    if source.is_symlink() or not root.is_dir() or root.is_symlink():
        raise ValueError("Expected a sealed Venom standard library store")
    versions = list(root.iterdir())
    if len(versions) != 1 or not re.fullmatch(r"[a-f0-9]{76}", versions[0].name):
        raise ValueError("Expected one pinned Venom standard library")
    std = versions[0]
    if std.is_symlink() or not std.is_dir():
        raise ValueError("Expected a regular Venom library directory")
    sysroot = source / "sysroot.k2"
    if sysroot.is_symlink() or bytes.fromhex(std.name) not in sysroot.read_bytes():
        raise ValueError("Standard library does not match sysroot.k2")
    _install(sysroot, target / "sysroot.k2")
    for path in sorted(std.rglob("*")):
        if path.is_symlink():
            raise ValueError("Unexpected symlink in standard store")
        if path.is_dir():
            continue
        if not STORE_ITEM.fullmatch(path.relative_to(std).as_posix()):
            raise ValueError(f"Unreviewed Venom standard library input {path}")
        _install(path, target / path.relative_to(source))


def stage(home, pin):
    compiler, store = map(Path, release_env.resolve_venom())
    record = compiler.parent / "compiler"
    if (not pin or not record.is_file() or record.is_symlink()
            or record.read_text().strip() != pin["compiler"]
            or (compiler.parent / "std-store").resolve() != store.resolve()):
        raise ValueError("Expected the pinned compiler and its own standard library")
    llvm = macos_runtime.prefix("llvm@22")
    lld = macos_runtime.prefix("lld@22")
    zstd = macos_runtime.prefix("zstd")
    sdk = home / "toolchain"
    tools = sdk / "bin"
    _install(record, sdk / "compiler")
    _install(compiler, sdk / "venom", executable=True)
    if macos_runtime._loads(sdk / "venom") or macos_runtime._rpaths(sdk / "venom"):
        raise ValueError("Venom requires external runtime libraries")
    _store(store, sdk / "std-store")
    for source, name in ((llvm / "bin/clang-22", "clang-22"), (lld / "bin/lld", "ld64.lld")):
        _install(source, tools / name, executable=True)
        macos_runtime.relocate(tools / name, compiler=True)
    # LLD chooses its output format by its executable name.
    _install(tools / "ld64.lld", tools / "wasm-ld", executable=True)
    _install(llvm / "lib/clang/22/lib/darwin/libclang_rt.osx.a", tools / "libclang_rt.osx.a")
    for file, script in ((tools / "clang", CLANG), (sdk / "sdk", SDK)):
        file.write_text(script)
        file.chmod(0o755)
    (tools / "libSystem.tbd").write_text(SYSTEM_ABI)
    for path, name in ((llvm / "LICENSE.TXT", "llvm"), (lld / "LICENSE.TXT", "lld"),
                       (zstd / "LICENSE", "zstd")):
        _install(path, sdk / "licenses" / (name + ".txt"))
    for exe in ("clang", "ld64.lld", "wasm-ld"):
        subprocess.run([tools / exe, "--version"], cwd=sdk, check=True,
                       env={"PATH": str(tools)}, stdout=subprocess.DEVNULL)
