# Building the native CLI on a Mac

Use `scripts/cross_build.py` as a child of the release workflow or for a single local binary. It builds one architecture at a time and accepts a destination file. Packaging, signing identities, publishing and the browser player are separate steps.

| `--target` | Rust target | Toolchain | Output name |
| --- | --- | --- | --- |
| `macos-arm64` | `aarch64-apple-darwin` | Xcode | `pe` |
| `macos-x64` | `x86_64-apple-darwin` | Xcode | `pe` |
| `linux-x64` | `x86_64-unknown-linux-musl` | Zig | `pe` |
| `windows-x64` | `x86_64-pc-windows-gnu` | Zig | `pe.exe` |

Start with a stable rustup Rust toolchain, Cargo, Python 3.9 or later and the Mac SDK. Put Zig on `PATH` for Linux or Windows. Keep the lockfile and project registry available. Use `scripts/with-env` to select the workspace tools when needed.

## Inspect and prepare

Run from the engine workspace. Inspect the plan first to see the resolved Rust revision, SDK, target, destination and standard library state.

```sh
python3 -B scripts/cross_build.py \
  --target windows-x64 --output target/windows-x64/pe.exe --dry-run
python3 -B scripts/cross_build.py \
  --target windows-x64 --output target/windows-x64/pe.exe --bootstrap --prepare-only
```

`--dry-run` checks tool versions and reads the local rustup component manifest without creating files. It takes precedence over `--bootstrap`. `--prepare-only` stages tools and dependencies without compiling. Use `--bootstrap` to permit a missing Rust standard library download. For a first build you can also pass `--bootstrap` directly with the build command.

The child prefers a matching installed target. Otherwise it reads the precise dated `rust-std` archive URL and SHA-256 from the compiler's own rustup manifest. Only `static.rust-lang.org` component URLs matching that release and target are eligible. The downloader verifies the archive before copying regular files out of its target library directory. It does not run an installer. The private sysroot is keyed by compiler commit. Once prepared, a build needs no network.

All Cargo builds use `--locked --offline`. Populate the project registry for the current `Cargo.lock` before using the child. `scripts/with-env` can find a checked-out workspace cache. The child copies the sparse metadata and checksum-verified archives it needs into its own Cargo home, and the clone of our Psychoscript fork that has the pinned commit. It excludes user configuration and credentials. A missing or modified dependency stops preparation. Changing the lockfile during a build stops delivery.

## Build a target

```sh
python3 -B scripts/cross_build.py \
  --target linux-x64 --output target/linux-x64/pe --jobs 1 --bootstrap
```

The existing workspace package and internal executable are named `engine`. The requested file is the distributable CLI. Use a fresh destination or explicitly pass `--replace` to replace an existing binary after a successful build and validation. The child stages a complete file next to its destination before the final operation. A failed compile leaves the previous destination intact.

The default is one Cargo job. `--jobs` takes up to 16 for a quiet machine. The child limits Rayon workers to the same count, and for the CLI also Rust code generation units. Zig can launch its own workers on a cold cache while building target runtime libraries. A file lock rejects a second build using the same lab. Use one target at a time. Cached Rust libraries and tools, Cargo registry data, target object files and Zig caches live in `target/cross-lab`. Neither `target/release` nor `target/client` serves as a compilation directory.

On success, stdout is a single JSON object. Compiler output goes to stderr. A nonzero exit means there is no accepted result. For portable receipts, retain `target`, `triple`, `format`, `bytes`, `sha256` and `lockSha256`. Keep the full plan local because the diagnostic fields include absolute tool and workspace paths.

The Mac builds use Xcode's compiler and linker, with an 11.0 minimum target by default. Set `MACOSX_DEPLOYMENT_TARGET` to override it. The Zig wrappers select the target for C, C++, archives and the Rust linker. Zig supplies the target C startup objects and C++ runtime. The Windows wrapper also supplies `dlltool` and maps the MinGW runtime library names to their Zig equivalents. Release path remapping uses the workspace helper. The child checks each executable's architecture, checks the Linux image has no interpreter or `DT_NEEDED` dependencies, then scans for leaked build roots.

## The desktop player

`--package desktop` builds the [desktop player](native-player.md), `psychoengine-player`, in place of the CLI. `--check` runs `cargo check` for the target: it type-checks, links nothing and delivers no file. The JSON plan reports the mode as `check`.

```sh
python3 -B scripts/cross_build.py --package desktop \
  --target windows-x64 --output target/windows-x64/psychoengine-player.exe
python3 -B scripts/cross_build.py --package desktop --check \
  --target linux-x64 --output target/linux-x64/psychoengine-player
```

To export games, use [`scripts/native.sh --target windows-x64`](native-player.md#export-for-windows-from-a-mac). It calls this command, then writes the notices and the receipt that `export.native` checks.

The Windows player links. Its bytes depend on the source and the tools, not on the clock or `--jobs`: it is linked with `-Brepro`, and keeps the profile's code generation units. The CLI's units follow `--jobs`, as described above.

A build of the Linux player loads ALSA and udev through `pkg-config`, which has no target files on a Mac. So a check of the Linux player puts a stub `pkg-config` first on the path, which answers only for those two libraries. The plan lists them under `stubbed`. A stubbed check compiles everything else but proves nothing about those libraries. The Linux player cannot be linked here. It loads the system's ALSA, udev, X11 and Wayland libraries, which a static musl image cannot take. Build it on Linux against glibc.

Two Windows link inputs reach Zig as files rather than flags. rustc passes a DLL's export list as `-Wl,<file>.def`, which Zig refuses as an argument but accepts as an input file. The `windows` and `winapi` crates ship import libraries as `lib<name>.a` and name them with `-l`, under which Zig does not look for them. The wrapper passes each archive's path from the `-L` folders.

A Windows player also needs Microsoft's `dxcompiler.dll` beside it for Direct3D 12. A Mac has no copy of it. Unpack a DXC release and name its folder when you build the player. The script reads the DLL without running it.

```sh
PSYCHOENGINE_DXC_DIR=path/to/unpacked-dxc ./scripts/native.sh --target windows-x64
```

Without the DLL a 3D game runs only through Vulkan. [The desktop player](native-player.md#direct3d-12-and-its-shader-compiler) says which release to use.

**Main-thread stack.** Windows reads its size from the executable. The build scripts of both packages ask for 8 MiB, what a Mac and Linux give: `/STACK` for MSVC and `-Wl,--stack` for this route. Zig 0.17.1 reserves 16 MiB when told nothing, so earlier cross-built files had enough. The child reads the reserve from the PE header and refuses a file with less than 8 MiB. `scripts/build.sh` and `scripts/native.sh` do the same for an MSVC build. To read it yourself, run `python3 -B scripts/release_env.py stack FILE.exe`.

Results from this Mac on 2026-12-19, with Rust 1.99.1 and Zig 0.17.1:

| Package | `linux-x64` | `windows-x64` |
| --- | --- | --- |
| `engine` | Built and linked: static ELF, 66,074,864 bytes, 9 min 27 s at one job | Built and linked: PE32+, 67,396,096 bytes, 8 min 51 s |
| `desktop` | Type-checks with ALSA and udev stubbed, 52 s. Not linked. | Built and linked: PE32+, 29,910,016 bytes, system DLLs only |

On 2026-12-22 `scripts/native.sh --target windows-x64 --jobs 4` built the Windows player in about 6 minutes: 39,534,592 bytes, system DLLs only. It is larger than the row above because it keeps the release profile's eight code generation units.

None of these binaries has run on its target. A build made on Windows with MSVC has. [Windows and Linux checks](platform-checks.md) lists what a person must check on each.

## Tests

```sh
python3 -B tests/unit/cross_build.py -v
```

These tests run offline without compiling. They cover plan isolation, toolchain provenance, archive paths and checksums, dependency cache integrity, compiler argument translation, architecture checks, cache locking and atomic publication. They also check that a failed compile cannot replace an existing binary, that a desktop check plans no delivery, that the stub answers only for the stubbed libraries, and the two Windows link inputs above.

After preparing a target, use the optional link probe to compile a tiny Rust executable that calls C and C++ through the same wrappers. It runs the resulting program only if the target matches the host. The inspection command reads the full binary without running it.

```sh
python3 -B tests/unit/cross_build.py --probe linux-x64
python3 -B tests/unit/cross_build.py --inspect linux-x64 target/linux-x64/pe
```

Inspection reports SHA-256, byte count and linkage. For a Mac executable it checks for system libraries using `otool`. For Linux it checks the ELF program headers and dynamic table. For Windows it reads the PE import table, rejects common external compiler runtime DLLs and checks for high-entropy ASLR, dynamic base and NX compatibility.

Zig 0.17.1 reported an ignored legacy linker optimization setting on both foreign targets and an ignored auto-image-base option on Windows. The Windows image retained the expected relocation and memory-protection flags. Use `--inspect` on each new build to verify the result. Native extension guests currently require Unix process support. The Windows CLI deliberately returns `native_unavailable` for those launches.

Run the native binary with `ENGINE_HOME="$PWD" target/macos-arm64/pe version` on an Apple Silicon development host. A standalone installation also needs the corresponding runtime bundle. Validate the application on its destination OS before claiming runtime compatibility.

## Runtime inventory for release review

Keep the compiler versions and `Cargo.lock` digest with the binary checks. An import table identifies dynamic dependencies. For static runtime inputs, also review the compiler and build cache. During the Rust 1.99.1 and Zig 0.17.1 trials the following local files were available.

| Component | Where to look |
| --- | --- |
| Rust standard library | `share/doc/rust/COPYRIGHT-library.html` and `share/doc/rust/licenses/` under `rustc --print sysroot` |
| Zig and runtime support | `LICENSE` at the Zig installation prefix. Use the `lib_dir` from `zig env` for the following rows |
| Linux C runtime | `libc/musl/COPYRIGHT` |
| Windows CRT and thread support | `libc/mingw/COPYING` plus individual source notices, including `libc/mingw/winpthreads/` |
| Zig C++ and unwinding | Separate `LICENSE.TXT` files in `libcxx/`, `libcxxabi/` and `libunwind/` |
| Bundled Cargo dependencies | Inspect `ring` and its nested notices, `libsqlite3-sys/sqlite3/sqlite3.c`, `meshopt/vendor/src/meshoptimizer.h`, and the matching Rust wrapper packages |

The Zig cache contained archives for C, C++, ABI, unwinding, compiler and sanitizer support. A cached archive can serve a probe or supply only selected objects to a build. Its presence alone cannot establish which objects ended up in the CLI. The Windows `COPYING` file points to additional source-specific terms. The locked `meshopt 0.6.2` and `ufbx 0.11.8` archives declared licenses in their manifests and lacked standalone license files for their Rust wrappers. Keep those gaps visible in the release inventory.
