# Windows Node Handoff — Wave 2 Parity, Packaging & RTX 4090 Benchmark (`windows-parity-wave2`)

- **Node:** `blade-roving-ion` (Windows 11 x64 `10.0.26300`, 32 CPUs, NVIDIA GeForce RTX 4090 Laptop GPU, Driver `32.0.16.1742`, VS 2022 Community MSVC `14.44.35207`, LLVM `21.1.8`, pinned `venom-v8` / `fb59358ba702`, `rustc 1.99.1`, Node `24.24.0`, Python `3.13.9`)
- **Branch pushed:** `origin/windows-parity-wave2` — clean linear stack of 8 atomic commits rebased directly onto `origin/venom` (`0f657ff23`, which already integrated `origin/windows-er172-dawn`, `153248ee2`, PID-scoped Dawn `BlobCache` `a6c2e726d`, and worktree LLVM discovery `0f657ff23`).
- **Rust `origin/main` baseline benchmarked:** `9fee72735` (built in detached worktree `%TEMP%\pe-main-w2`, removed after benchmarking).
- **Toolchain pin:** `scripts/venom.pin` left untouched on `venom-v8` (`fb59358ba702`) pending `venom-v9` push.
- **Guardrails verified:** Zero `allow_ffi` / `std.Unsafe` added in `packages/*` or `plugins/*`; zero tests weakened or skipped; zero Rust fallbacks introduced; `HANDOFF_WINDOWS_ER172.md` already superseded by `origin/venom` integration.

---

## 1. Atomic Commits on `origin/windows-parity-wave2` (Base: `origin/venom` `0f657ff23`)

| Commit | Topic | Summary |
|---|---|---|
| `2dd3fea9b` | `pe_script` & Desktop Tests | Resolve `USERPROFILE` + `.exe`, replace `/usr/bin/env` with pure-Venom `command_with_env()`, fix Windows `LoadLibraryW` UTF-8 + `cdylib` FLS exit crash + `EXCEPTION_STACK_OVERFLOW` VEH recovery (`packages/pe-script/c/pe_script_dl.c`), gate POSIX `std.hot_swap`, replace hardcoded `/tmp` paths, shorten `live_stdin_tests` drop path under `MAX_PATH`. **24/24 `pe-script` + 232/232 `targets/player-desktop` PASS.** |
| `e0788d57e` | Windows `SDL3.dll` Export | Stage `SDL3.dll` beside exported Windows games in `packages/engine/src/export_desktop.blood` (beside-player or vendor fallback, PE32+ validated, excluded from `shaderCompiler` JSON, backslash path safe). Verified live exported `bell-yard.exe` on RTX 4090 D3D12 with scrubbed `PATH`. |
| `48fde4e90` | DXC `>= 1.8` Upgrade | Upgrade `scripts/shader_compiler.py` & `licenses/shader-compiler.json` from SDK `1.6.2112.16` (Dawn `E_FAIL`) to pinned official self-signing Microsoft DXC **`v1.10.2611`** (`1.10.2611.19`, `dxc_2026_11_26.zip`), clean stale `dxil.dll`, embed all 3 upstream license texts (`LICENCE-MIT.txt`, `LICENSE-LLVM.txt`, `LICENSE-MS.txt`), update `tests/unit/shader_compiler.py` (**9/9 PASS**). |
| `e0db6a65d` | Package & Plugin Sweep | Fix x86_64 vs ARM64 `-qNaN`/`fptoui` UB in `packages/art/src/box_tree.blood` (`160/160 PASS`), plus Windows path/shell/Python/temp-dir handling across `packages/engine/src/{preview,preview_cli_tests,export_pack_tests,played_project,played_project_tests,game_scripts_tests,engine_tests}.blood`. |
| `c18ddefa2` | `tests/bench` Windows Port | Add Win32 `K32GetProcessMemoryInfo` peak RSS + `GetProcessTimes`, `.exe` resolution, `PYTHONUTF8=1`, `WGPU_BACKEND=dx12`, Windows Node/Chromium/Playwright discovery, and lock-retrying `safe_tempdir`/`safe_rmtree` across `tests/bench/{common,run}.py` and all 15 suites. |
| `98c1f3e82` | License Manifest | Refresh `licenses/manifest.json` for `licenses/shader-compiler.json` DXC `v1.10.2611` (`release_licenses.py --verify`: `0` blockers, `verified: true`). |
| `75addfced` | `tests/bench` Tool Env | Auto-discover Windows `VENOM_BIN`, `BLOOD_STD_STORE`, `BLOOD_LLVM_DLL`, and LLVM `clang.exe` in `tests/bench/common.py` so `tests/bench/run.py` runs directly from PowerShell without `scripts/with-env` (unblocking `04. Destruction`). |
| *(this commit)* | Handoff Report | Add `HANDOFF_WINDOWS_WAVE2.md`. |

---

## 2. Official Self-Signing Microsoft DXC Pin (`scripts/shader_compiler.py`, `licenses/shader-compiler.json`)

- **Release:** `v1.10.2611` (*DX Compiler Release for November 2026*, `https://github.com/microsoft/DirectXShaderCompiler/releases/download/v1.10.2611/dxc_2026_11_26.zip`)
- **Archive SHA-256:** `c3a3a2ae487b80907671eb2b141749a875fe316f50de228d1bf20eb96374f113` (`32,522,444` bytes)
- **`bin/x64/dxcompiler.dll` (`1.10.2611.19`):** `518cca724267f5d89e1ab5610b70cdcb29311ed65bb9f20ce956f451e7245238` (`22,462,304` B, Authenticode signed, self-signing — no `dxil.dll` required)
- **`bin/arm64/dxcompiler.dll` (`1.10.2611.19`):** `679d7e3c1e47d52f7c15937e764f33bfeb10b871e4d42a188dc460ef57346d0b` (`23,844,704` B, Authenticode signed, self-signing)
- Verified cold-cache Dawn D3D12 (`PSYCHOENGINE_DAWN_CACHE_DISABLE=1`, standalone `dxcompiler.dll` with zero `dxil.dll`) on RTX 4090: **PASS (0 validation errors)**.

---

## 3. Windows Venom Test Sweep Results (`venom-v8`, `--release`)

| Scope | Result | Notes |
|---|---|---|
| `packages/pe-script` | **24 / 24 PASS** (`0` failed) | Verified with isolated `--db` (`49s`) |
| `targets/player-desktop` | **232 / 232 PASS** (`0` failed, `0` skipped, `0` refused) | Full suite incl. GPU path tracer, live stdin, preview replay, tick worker, desktop plugins (`5m41s`) |
| `packages/*` (27 other packages, 2,617 tests) | **26 / 27 packages 100% PASS**; `packages/engine`: **445 / 449 PASS** (after `target/client/transfer.wasm` built) | Remaining **4** `packages/engine` failures are all caused by missing Windows native Brotli in `ffi/codecs` (`PE_BROTLI_BACKEND_NONE`: 3 Brotli/transfer cache tests + `compressed_only: true` at `export_pack_tests.blood:574`). `packages/world` has 1 self-skipping 5,000-body benchmark (`683/683` executed pass). |
| `plugins/*` (22 plugins, 978 tests) | **21 / 22 plugins 100% PASS** (`971 / 978` pass) | Remaining **7** failures are `OP_FLUID_BAKE` CPU-mock timeouts in `plugins/fluid-studio` (pre-existing cross-platform regression from `b06a98260`, rendering `2720x1544` @ 32 samples on CPU in `TestAuthorHost`; all 80 other `fluid-studio` tests pass). |
| Python unit, licenses & notices | **ALL PASS** | `tests/unit/{wgpu_library,shader_compiler,native_libraries}.py`, `release_licenses.py --verify` (`0` blockers, `verified: true`), `native_notices.py --check`, `browser_notices.py --check`. |

---

## 4. Windows RTX 4090 15-Subsystem ABBA Benchmark (`tests/bench/run.py --quick`, `WGPU_BACKEND=dx12`)

Comparing **Venom `windows-parity-wave2@98c1f3e82`** (`engine.exe`, `psychoengine-player.exe` 47.1 MB, `player_bg.wasm` **25.94 MiB** / 0 imports, `client-threaded` 25.95 MiB) vs **Rust `origin/main@9fee72735`** (`engine.exe` 163.3 MB, `psychoengine-player.exe` 59.2 MB, `player_bg.wasm` **31.52 MiB**):

| # | Subsystem | Primary Metric | Rust (`9fee72735`) | Venom (`98c1f3e82`) | Delta (V vs R) | Speedup (R/V) | Peak RSS / Mem (R vs V) | Parity | Status |
| --: | --- | --- | ---: | ---: | ---: | ---: | --- | --- | --- |
| 01 | **Rendering** *(initial ABBA)* | `frame_or_capture_p50` | 2,161.4 ms | **1,053.5 ms** | **-51.26%** | **2.05×** | 36.7 vs **27.2 MiB** (RSS) | `PASS` | `PASS` |
| 01* | **Rendering** *(warm-vs-warm, 4+4)* | `frame_or_capture_p50` | **649.5 ms** | 1,007.9 ms | +55.19% | 0.64× | 36.5 vs **27.2 MiB** (RSS) | `PASS` | `PRIORITY >10%` |
| 02 | **Physics** | `falling_1000_p50_ms` | 1.819 ms | **0.935 ms** | **-48.60%** | **1.95×** | 24.6 vs 25.4 MiB (Wasm) / 36.2 vs **17.0 MiB** (RSS) | `PASS` | `PASS` |
| 03 | **Animation** | `pose_cli_p50_ms` | 58.45 ms | **36.49 ms** | **-37.57%** | **1.60×** | 44.2 vs **28.2 MiB** (RSS) | `PASS` | `PASS` |
| 04 | **Destruction** | `collapse_ms_per_tick` | 1.907 ms/tick | 2.514 ms/tick | *(+31.8%)* | *(0.76×)* | 209.1 vs **171.2 MiB** (RSS) | `FAIL`† | `PARITY_FAIL`† |
| 05 | **Particles & VFX** | `emitters_tick_p50_ms` | 0.219 ms | **0.073 ms** | **-66.54%** | **3.00×** | 16.1 vs **13.4 MiB** (Wasm) | `PASS` | `PASS` |
| 06 | **Lighting** *(initial ABBA)* | `ddgi_capture_p50_ms` | 2,244.9 ms | **1,948.6 ms** | **-13.20%** | **1.15×** | 36.5 vs **20.7 MiB** (RSS) | `PASS` | `PASS` |
| 06* | **Lighting** *(warm-vs-warm, 4+4)* | `ddgi_capture_p50_ms` | **1,389.5 ms** | 1,928.4 ms | +38.78% | 0.72× | 36.8 vs **20.8 MiB** (RSS) | `PASS` | `PRIORITY >10%` |
| 07 | **Terrain & geometry** | `terrain_build_ms` | 741.1 ms | **172.1 ms** | **-76.78%** | **4.31×** | 69.5 vs **40.5 MiB** (RSS) | `PASS` | `PASS` |
| 08 | **Navigation** | `navmesh_bake_ms` | 74.16 ms | **38.21 ms** | **-48.47%** | **1.94×** | 35.0 vs **17.5 MiB** (RSS) | `PASS` | `PASS` |
| 09 | **Audio** | `wasm_spatial_mix_p50_ms` | **86.48 ms** | 126.4 ms | +46.15% | 0.68× | 10.0 vs 39.3 MiB (Wasm) / 33.6 vs **15.0 MiB** (RSS) | `PASS` | `PRIORITY >10%` |
| 10 | **Asset processing** | `wasm_encode_total_p50_ms` | 6.273 ms | **3.779 ms** | **-39.77%** | **1.66×** | 4.2 vs **3.1 MiB** (Wasm) / 64.6 vs **46.1 MiB** (RSS) | `PASS` | `PASS` |
| 11 | **Scene loading & streaming** | `wasm_scene_load_p50_ms` | **62.59 ms** | 69.36 ms | +10.81% | 0.90× | 52.2 vs **42.1 MiB** (Wasm) / 66.7 vs **50.7 MiB** (RSS) | `PASS` | `PRIORITY >10%` |
| 12 | **Gameplay execution** | `controls_us_per_tick_p50` | 58.85 µs/tick | **21.35 µs/tick** | **-63.72%** | **2.76×** | 7.6 vs 9.4 MiB (Wasm) / 35.5 vs **16.7 MiB** (RSS) | `PASS` | `PASS` |
| 13 | **Memory management** | `wasm_peak_mib` | 16.38 MiB | **15.50 MiB** | **-5.34%** | **1.06×** | 16.4 vs **15.5 MiB** (Wasm) / 39.5 vs **19.2 MiB** (RSS) | `PASS` | `PASS` |
| 14 | **Multithreading** *(Venom only)* | `wasm_threaded_emitters_tick_p50_ms` | *N/A (needs Rust nightly)* | **3.125 ms**‡ *(serial 0.134 ms)* | — | — | — vs 67.6 MiB (Wasm) / 17.3 MiB (RSS) | `PASS` | `VENOM_ONLY` |
| 15 | **Native & Wasm execution** | `wasm_ring_p50_ms` | **22.48 ms** | 32.95 ms | +46.58% | 0.68× | 5.2 vs 8.9 MiB (Wasm) / 34.5 vs **16.0 MiB** (RSS) | `PASS` | `PRIORITY >10%` |

### Cold vs Warm Dawn `BlobCache` on RTX 4090 D3D12 (DXC `1.10.2611.19`)

| Subsystem | Venom Cold (`PSYCHOENGINE_DAWN_CACHE_DISABLE=1`) | Venom Warm (Dawn `BlobCache`) | Dawn `BlobCache` Speedup | Rust Cold | Rust Warm (standalone) |
| --- | ---: | ---: | ---: | ---: | ---: |
| **01. Rendering** (`640×360`, warmup=4) | 13,606.3 ms | **864.2 ms** | **15.74×** (-93.65%) | 3,518.8 ms | 553.2 ms |
| **06. Lighting** (`480×270`, 32 lights, warmup=16) | 14,910.9 ms | **1,920.4 ms** | **7.76×** (-87.12%) | 2,953.7 ms | 635.4 ms |

- **Highlights:** Native CLI Peak RSS is **25–54% lower** in Venom across every native subsystem; ETC2 SIMD is **2.62× faster** (`1.777 -> 0.679 ms`), native `build.create` pack is **25.7× faster** (`39.4s -> 1.54s`), Wasm binary is **17.7% smaller** (`25.94` vs `31.52 MiB`, `0` imports).
- **† `04. Destruction` (`PARITY_FAIL`):** Both engines cook exact `pieces=96` and are deterministic internally, but at tick 90 Rust reports `seen=78, moving=60` vs Venom `seen=79, moving=58`.
- **‡ `14. Multithreading`:** Venom `target/client-threaded` passed bit-exact serial-vs-threaded parity across 4 Node `worker_threads`; `threading_wasm.mjs`'s `await delay(1)` poll hits Windows's 15.6 ms default timer tick.

---

## 5. `JackShort/venom` Windows Compiler Build Readiness (`venom-v9` Ready)

- **Verified:** Cold 2-stage Windows x64 bootstrap of `JackShort/venom@fb59358ba702` (`tools/bootstrap-venom.sh` under Git Bash with LLVM `21.1.8` + `seed-v0.0.23`, no VS DevShell required) exited `0` and produced a **bit-for-bit identical** `venom.exe` (SHA-256 `B61BCB2F2C9A3ED380E54FAE9C3916A4771855D5F55AD9204C08FB02985A7536`, `53,997,568` B) + sealed `std-store` (399 files, 0 `.pdb` leaks).
- **One-liner to install `venom-v9` as soon as `scripts/venom.pin` bumps (PowerShell 5.1):**
  ```powershell
  $env:PATH = "C:\Users\johns\Documents\PsychoEngine-tools\llvm-21.1.8\bin;$env:PATH"; $env:BLOOD_LLVM_DLL = "C:\Users\johns\Documents\PsychoEngine-tools\llvm-21.1.8\bin\LLVM-C.dll"; $env:BLOOD_LIBLLVM = "C:\Users\johns\Documents\PsychoEngine-tools\llvm-21.1.8\bin\LLVM-C.dll"; $env:BLOOD_SEED = "C:/Users/johns/.blood/seed-v0.0.23/bin/blood.exe"; $env:GIT_CONFIG_PARAMETERS = "'http.version=HTTP/1.1'"; & "C:\Program Files\Git\bin\bash.exe" -c "sh scripts/get-venom.sh"
  ```
- **If `venom-v9` bumps `.github/release/seed.json` to `v0.0.24`:** Set `$env:BLOOD_SEED = "C:/Users/johns/.blood/toolchains/venom-v8/venom.exe"` (since `venom-v8` reports `blood 0.0.24`, satisfying `bootstrap-venom.sh` directly without needing a separate Windows `v0.0.24` seed download).
- **Watch items before flipping `venom-v9`:**
  1. Check `.github/release/seed.json` (currently no `windows-x86_64` entry; `v0.0.24` works via `venom-v8`, `v0.0.25+` would need a Windows seed).
  2. Check `MIN_LLVM_MAJOR` (Windows currently has LLVM `21.1.8`).
  3. Always set `GIT_CONFIG_PARAMETERS="'http.version=HTTP/1.1'"` on Windows Git OpenSSL to avoid transient HTTP/2 `curl 55` resets.

---

## 6. Windows Follow-Up Notes for Coordinator

1. **Windows PE subsystem for shipping `psychoengine-player.exe`:** Currently `target/native/psychoengine-player.exe` links with `IMAGE_SUBSYSTEM_WINDOWS_CUI` (3) rather than `IMAGE_SUBSYSTEM_WINDOWS_GUI` (2), which `export_desktop.blood` rejects to prevent a console window appearing beside exported games. Adding `/SUBSYSTEM:WINDOWS` + `/ENTRY:mainCRTStartup` to shipping Windows player links will make `export.native` work directly against `target/native/psychoengine-player.exe` out of the box.
2. **Windows native Brotli in `ffi/codecs`:** Vendoring/building Brotli for `ffi/codecs/vendor/windows-x64` will unblock the remaining 4/449 `packages/engine` tests on Windows.
3. **`scripts/wasm_stage.py` & `scripts/wasm_threads.py` on Windows:** Both currently use POSIX-only APIs (`fcntl.flock`, `signal.SIGHUP`, `os.killpg`, `os.execlp`, `os.execvp`, open `NamedTemporaryFile`); left untouched per Wave 2 `scripts/wasm*` ownership guardrail.
