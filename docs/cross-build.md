# Building the native CLI on a Mac

Use `scripts/cross_build.py` as a child of the release workflow or for a single local binary. It builds one architecture at a time and accepts a destination file. Packaging, signing identities, publishing and the browser player are separate steps.

| `--target` | Compiler target | Output name |
| --- | --- | --- |
| `macos-arm64` | `aarch64-apple-darwin` | `pe` |
| `linux-x64` | `x86_64-unknown-linux-gnu` | `pe` |
| `linux-arm64` | `aarch64-unknown-linux-gnu` | `pe` |
| `windows-x64` | `x86_64-pc-windows-gnu` | `pe.exe` |
| `wasm32` | `wasm32-unknown-unknown` | `player_bg.wasm` |

On Windows itself `windows-x64` is built for `x86_64-pc-windows-msvc`. Elsewhere the script plans it but refuses to build it: the compiler makes programs for Windows with Microsoft's libraries only and knows no `-windows-gnu` target. `wasm32` always builds the browser player, with `scripts/wasm.sh`.

Start with Python 3.9 or later, the Mac SDK and the Venom that this branch names in `scripts/venom.pin`. `scripts/get-venom.sh` installs it. Put Zig on `PATH` for Linux. Use `scripts/with-env` to select the workspace tools when needed.

## Inspect and prepare

Run from the engine workspace. Inspect the plan first to see the compiler, its standard library, the target, the destination and the command.

```sh
python3 -B scripts/cross_build.py \
  --target windows-x64 --output target/windows-x64/pe.exe --dry-run
python3 -B scripts/cross_build.py \
  --target windows-x64 --output target/windows-x64/pe.exe --prepare-only
```

`--dry-run` checks the tools and prints the plan without creating files. `--prepare-only` checks the same and also takes the lock of the build folder. Neither compiles. `--bootstrap` is accepted and does nothing.

The compiler is the one that `VENOM_BIN` names, and its standard library the one in `BLOOD_STD_STORE`. Without them the script takes the toolchain of `scripts/venom.pin` in `~/.blood/toolchains`. A build stops when either is missing. `scripts/wgpu.sh` makes the graphics library, only for the system it runs on. To link for another system, put the library of that system in `ffi/wgpu/lib` first.

## Build a target

```sh
python3 -B scripts/cross_build.py \
  --target linux-x64 --output target/linux-x64/pe
```

The internal executable is named `engine`, after the default of `--package`. The requested file is the distributable CLI. Use a fresh destination or explicitly pass `--replace` to replace an existing binary after a successful build and validation. The child stages a complete file next to its destination before the final operation. A failed compile leaves the previous destination intact.

A file lock rejects a second build using the same lab. Use one target at a time. The linked files lie in `target/cross-lab`. Neither `target/release` nor `target/client` serves as a compilation directory, except that `wasm32` builds in `target/client`.

On success, stdout is a single JSON object. Compiler output goes to stderr. A nonzero exit means there is no accepted result. For portable receipts, retain `target`, `triple`, `format`, `bytes`, `sha256` and `workspaceSha256`. Keep the full plan local because the diagnostic fields include absolute tool and workspace paths.

The child checks the architecture in each executable's header, then scans for leaked build roots. A desktop player that holds an authoring tool is refused as well.

## The desktop player

`--package desktop` builds the [desktop player](native-player.md), `psychoengine-player`, in place of the CLI. `--check` runs `venom check --all-errors` on the package: it type-checks for the system it runs on, whatever `--target` says, links nothing and delivers no file. For Windows it is refused elsewhere, because it would say nothing about Windows. The JSON plan reports the mode as `check`.

```sh
python3 -B scripts/cross_build.py --package desktop \
  --target linux-x64 --output target/linux-x64/psychoengine-player
python3 -B scripts/cross_build.py --package desktop --check \
  --target linux-x64 --output target/linux-x64/psychoengine-player
```

To export games, use `scripts/native.sh --target linux-x64`. It calls this command, then writes the notices and the receipt that `export.native` checks. For Windows, [take the player from a PC](native-player.md#export-for-windows-from-a-mac).

A Windows player also needs Microsoft's `dxcompiler.dll` beside it for Direct3D 12. To use one of your own, unpack a DXC release and name its folder in `PSYCHOENGINE_DXC_DIR` when you build the player. The script reads the DLL without running it. Without that folder the script takes the release it names itself, from its cache or from the net. [The desktop player](native-player.md#direct3d-12-and-its-shader-compiler) says which release to use.

**Main-thread stack.** Windows reads its size from the executable. A Mac and Linux give 8 MiB. The child reads the reserve from the PE header and refuses a file with less than 8 MiB. `scripts/build.sh` and `scripts/native.sh` do the same for an MSVC build. To read it yourself, run `python3 -B scripts/release_env.py stack FILE.exe`.

Results of the Rust build from this Mac on 2026-12-19, with Rust 1.99.1 and Zig 0.17.1:

| Package | `linux-x64` | `windows-x64` |
| --- | --- | --- |
| `engine` | Built and linked: static ELF, 66,074,864 bytes, 9 min 27 s at one job | Built and linked: PE32+, 67,396,096 bytes, 8 min 51 s |
| `desktop` | Type-checks with ALSA and udev stubbed, 52 s. Not linked. | Built and linked: PE32+, 29,910,016 bytes, system DLLs only |

On 2026-12-22 `scripts/native.sh --target windows-x64 --jobs 4` built the Windows player in about 6 minutes: 39,534,592 bytes, system DLLs only. It is larger than the row above because it keeps the release profile's eight code generation units.

None of these binaries has run on its target. [Windows and Linux checks](platform-checks.md) lists what a person must check on each.

## Tests

```sh
python3 -B tests/unit/cross_build.py -v
```

These tests run offline without compiling. They cover the plan of every target, architecture checks, the lock and atomic publication. They also check that a failed compile cannot replace an existing binary, that a desktop check plans no delivery, and what a Windows or Linux executable may load.

The inspection command reads the full binary without running it.

```sh
python3 -B tests/unit/cross_build.py --inspect linux-x64 target/linux-x64/pe
```

Inspection reports SHA-256, byte count and linkage. For a Mac executable it lists the libraries that `otool` finds. For Linux it reads the newest glibc version that the file needs and refuses one above the limit, which `--max-glibc` sets. For Windows it reads the PE import table, rejects compiler runtime DLLs that do not lie beside the file and checks for high-entropy ASLR, dynamic base and NX compatibility.

Use `--inspect` on each new build to verify the result.

Run the native binary with `ENGINE_HOME="$PWD" target/macos-arm64/pe version` on an Apple Silicon development host. A standalone installation also needs the corresponding runtime bundle. Validate the application on its destination OS before claiming runtime compatibility.

## Runtime inventory for release review

Keep the compiler version and `workspaceSha256` with the binary checks. An import table identifies dynamic dependencies. For static runtime inputs, also review the compiler and build cache. With Zig 0.17.1 the following local files are available.

| Component | Where to look |
| --- | --- |
| Zig and runtime support | `LICENSE` at the Zig installation prefix. Use the `lib_dir` from `zig env` for the following rows |
| Windows CRT and thread support | `libc/mingw/COPYING` plus individual source notices, including `libc/mingw/winpthreads/` |
| Zig C++ and unwinding | Separate `LICENSE.TXT` files in `libcxx/`, `libcxxabi/` and `libunwind/` |

The Zig cache contained archives for C, C++, ABI, unwinding, compiler and sanitizer support. A cached archive can serve a probe or supply only selected objects to a build. Its presence alone cannot establish which objects ended up in the CLI. The Windows `COPYING` file points to additional source-specific terms.
