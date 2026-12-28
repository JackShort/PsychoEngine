# Windows Node Handoff — ER-172 Cross-Platform Dawn Cutover (`windows-er172-dawn`)

- **Node:** `blade-roving-ion` (Windows x64, NVIDIA GeForce RTX 4090 Laptop GPU, Driver `32.0.16.1742`, VS 2022 Community MSVC `14.44.35207` / `19.44.35221`, LLVM `21.1.8`, pinned `venom-v8` / `fb59358ba702`)
- **Branch pushed:** `origin/windows-er172-dawn` (branched off `origin/venom` at `91b57158e`)
- **Rust `origin/main` baseline compared:** `adb7c552a` (*Retire ER-258 after verifying the paired terrain fixes*)
- **Scope guardrail verification:** Zero edits in `packages/*`, `plugins/*`, `targets/player-web/*`, `scripts/wasm*`, or `tests/bench/*`. Only `web/THIRD-PARTY-NOTICES.txt` has a 1-line auto-generated `workspaceSha256` refresh from `scripts/release_licenses.py --write` (required by `scripts/browser_notices.py --check` and `scripts/release_licenses.py --verify`).

---

## 1. Commits on `origin/windows-er172-dawn`

| Commit | Summary |
|---|---|
| `bd56aa978` | Port Dawn C++ core cross-platform (`ffi/wgpu/dawn/*.cpp`) with thin OS surface shims (`surface_apple.mm`, `surface_win32.cpp`, `surface_linux.cpp`), 94/94 `pe_wgpu_*` ABI parity, all 3 ER-188 startup wins, Windows DXC `>= 1.7` discovery/preloading + DXGI VRAM + VS2022 STL shims, and fast-GPU 0-tick stage timestamp support (`start > 0 && end >= start`). |
| `7312a468c` | Delete `ffi/wgpu/native/` completely (22 files, `-17,402` lines), add cross-platform `scripts/dawn_build.py` (with `scripts/dawn_apple.py` kept as a compatibility wrapper), remove all Cargo/Rust dependencies from `scripts/wgpu.sh`, `scripts/release/driver.py`, `scripts/native_notices.py`, delete `scripts/wgpu_notices.py` & `licenses/ffi/wgpu-*.txt`, update notices & unit tests. |
| `4868e5fae` | Fix Windows `venom-v8` toolchain & native build scripts: `ffi/sdl3/package.blood` Windows include/lib dirs + `/DELAYLOAD:SDL3.dll`, `.exe`/mixed-path/LLVM/SDL3.dll support in `scripts/{with-env,get-venom.sh,build.sh,native.sh,native_player.py,cross_build.py,release_env.py}`, Windows `/MD` CRT alignment in `scripts/native_libraries.py`, and LF preservation in `scripts/link_game.py`. |
| `3413ec662` | Enable all `ffi/wgpu` Dawn/Tint WGSL/shader/render tests across non-Apple platforms and update `targets/player-desktop/src/{native_backend,play_project,window_image,gpu_fluid_host}.blood` for cross-platform Dawn `REQ_GPU_TIMINGS` (`0xffffff01`), physical-core worker cap bits, `dawn_defer_present`/`dawn_capture`, and 2-in-flight frame pacing. |
| *(this commit)* | Add `HANDOFF_WINDOWS_ER172.md`. |

---

## 2. Pinned Google Dawn Release Archives (`scripts/dawn_build.py`)

All platforms use the exact same official Google Dawn release **`v20261225.195847`** (revision **`2dbf4a96a139011949c7c57d096c4302482131f5`**):

| Platform | Archive Name & URL | SHA-256 | Output Static Lib |
|---|---|---|---|
| `macos-arm64` | `https://github.com/google/dawn/releases/download/v20261225.195847/Dawn-2dbf4a96a139011949c7c57d096c4302482131f5-macos-latest-Release.tar.gz` | `bf50b43a5d7cc0d0b3323d0e2ebc284a6643a5658dd88c5ce09109411b377751` | `ffi/wgpu/lib/libpe_wgpu.a` |
| `macos-x64` | `https://github.com/google/dawn/releases/download/v20261225.195847/Dawn-2dbf4a96a139011949c7c57d096c4302482131f5-macos-15-intel-Release.tar.gz` | `b6c639b2e1facf0da823b572fb17d702d0a7379d35acb17c21ee677db7941c4d` | `ffi/wgpu/lib/libpe_wgpu.a` |
| `linux-x64` | `https://github.com/google/dawn/releases/download/v20261225.195847/Dawn-2dbf4a96a139011949c7c57d096c4302482131f5-ubuntu-latest-Release.tar.gz` | `97e5aa81472450534f95624d8fe9ad416fdd0b3524849cb9371b258170095742` | `ffi/wgpu/lib/libpe_wgpu.a` |
| `windows-x64` | `https://github.com/google/dawn/releases/download/v20261225.195847/Dawn-2dbf4a96a139011949c7c57d096c4302482131f5-windows-latest-Release.tar.gz` | `a986598d238df113ccbce2101ba32a7106398a98bcecb7457f4e4f05bf127359` | `ffi/wgpu/lib/pe_wgpu.lib` |

- Fallback platform headers verified by SHA-256 (`ffi/wgpu/dawn/include/dawn/platform/`):
  - `DawnPlatform.h`: `e40a208fde1c27520d15515655ad48a0fc7f84e6cd344644b9debf0cb32277e7`
  - `dawn_platform_export.h`: `8a4572e603a646777c230d25ba4141bc2112ed80ab37cf5f00c5b48b370a8f53`
- Windows `pe_wgpu.lib` is built with MSVC `/MD` (matching `webgpu_dawn.lib` `MD_DynamicRelease` and Venom's `-fms-runtime-lib=dll`), RTTI enabled (no `/GR-`), `/Zc:preprocessor` (for Tint `__VA_OPT__`), `/experimental:deterministic /pathmap:...`, and `lib.exe /Brepro` — zero warnings, zero embedded local checkout/home paths.

---

## 3. ER-188 Startup Wins Folded into `ffi/wgpu/dawn/`

1. **`dawn::platform::CachingInterface` (`BlobCache`) on `PlayerPlatform` (`ffi/wgpu/dawn/device.cpp`)**:
   - Thread-safe (`std::shared_mutex`) in-memory map (bounded at 4,096 entries / 128 MiB; 32 MiB max blob) backed by persistent atomic disk files (`<sha256>.bin`, `"PEDC"` v1 header + exact key verification; `MoveFileExW` on Windows, `std::filesystem::rename` on POSIX).
   - Preserves `574244d9e` physical-core-bounded `WorkerTaskPool::CreateDawnDefault(workers)`.
   - Honors `PSYCHOENGINE_DAWN_CACHE_DISABLE=1` and `PSYCHOENGINE_DAWN_CACHE_DIR`.
   - Verified on RTX 4090: populated `1,227+` persistent pipeline blobs under `%LOCALAPPDATA%\PsychoEngine\dawn-cache`.
2. **Per-device WGSL `CreateShaderModule` deduplication (`ffi/wgpu/dawn/objects.cpp`)**:
   - Caches compiled `wgpu::ShaderModule` keyed by exact WGSL source bytes on `Context::shaderCache` (mutex-protected, capped at 512 entries, never caches error modules, cleared before `device.Destroy()`). Intrusively refcounted so releasing one Venom ID never destroys a module held by another ID.
3. **Blocking `WaitAny(UINT64_MAX)` (`device.cpp`, `pipelines.cpp`, `submission.cpp`)**:
   - Enabled `wgpu::InstanceFeatureName::TimedWaitAny` and replaced all 4 `WaitAny(0) + sleep_for(50us)` busy-poll loops (`Job::waitFor`, `RequestAdapter`, `RequestDevice`, pixel readback `MapAsync`) with blocking `Context::waitFuture`.

---

## 4. Windows D3D12 Verification Results (`origin/windows-er172-dawn` vs Rust `origin/main`)

### A. Venom Dawn D3D12 Build & Test Results (RTX 4090 Laptop GPU, DXC `1.9.2609.0`)

| Check / Suite | Command | Result |
|---|---|---|
| Cross-platform Dawn C++ build | `python -B scripts/dawn_build.py` | **PASS** (28s, 0 warnings, 0 errors, `pe_wgpu.lib` path-scrubbed) |
| **`ffi/wgpu` full GPU/Dawn suite** (all 34 `*_tests.blood` files) | `scripts/with-env venom test --release --db <tmp> --timeout 'pe.ffi.wgpu.a running game brings the finer maps of what it shows, and a broken file changes nothing=90' ffi/wgpu` | **94 / 94 PASSED** (`0 failed, 0 skipped, 0 refused`, 1m17s) |
| Cold-cache DXC timestamp test | `PSYCHOENGINE_DAWN_CACHE_DISABLE=1 scripts/with-env venom test --release --db <tmp> -k 'Metal timestamps sample' ffi/wgpu` | **1 / 1 PASSED** (DXC `1.9.2609.0` active, 0 validation errors) |
| **`targets/player-desktop` GPU/renderer/audio/input/window tests** | `scripts/with-env venom test --release --db <tmp> targets/player-desktop` (+ warm/extended-timeout reruns for 19 cold-cache 30s timeouts, incl. `gpu_path_tracer_baked_light_e2e_room_parity` mean=1.44) | **227 / 227 GPU & runtime tests PASSED** (5 non-GPU `pe_script` compiled-guest / `/tmp` path failures noted below) |
| **Desktop player build & headless self-test** | `VENOM_DB=<tmp> scripts/native.sh --self-test` | **PASS** (`wgpu-dx12`, `RTX 4090`, `metal_vram_mib=16048`, `metal_wgsl_compiled=11`, `preserved_wgsl=6`, `metal_compute_ok=true`, `metal_validation_errors=0`, `512x512 non_black=262144 unique_colors=98`, `audio_ring_samples=1600 pcm_match=true`, `net_loopback=true`) |
| **Live windowed D3D12 & Vulkan + HiDPI + WASAPI** | `target\native\psychoengine-player.exe --max-frames 5 --size 960x540` & `WGPU_BACKEND=dx12 ... --play tests\fixtures\first-game --size 960x540 --max-frames 8` | **PASS** (`SDL3 3.4.22 + wgpu-dx12`, 125% HiDPI `960x540 -> 1200x675` swapchain, `sound=running` WASAPI, live hardware GPU pass timings, ~3.5ms frame time; Vulkan default also **PASS**) |
| **Headless & project screenshots** | `--headless --self-test --screenshot <png>` & `--project tests\fixtures\first-game --screenshot <png>` | **PASS** (verified non-black `512x512` island & `320x180` PBR terrain PNGs) |
| **Non-wgpu FFI smoke suites** | `venom test` on `pe-math`, `ffi/codecs`, `ffi/sdl3`, `ffi/crash`, `ffi/net-tls`, `ffi/pipe`, `ffi/sqlite` | **98 / 98 PASSED** (`63+9+7+5+8+2+4`) |
| **CLI release build & doctor** | `VENOM_DB=<tmp> scripts/build.sh --no-wasm` + `./pe --version` + `./pe doctor` | **PASS** (`engine.exe` 8 MiB stack, 0 leaked paths, 22 plugins / 267 commands, `"ready": true`) |
| **Python unit, license, notice & privacy checks** | `tests/unit/{wgpu_library,native_player,native_libraries,shader_compiler}.py`, `tests/unit/release_licenses.py --matrix`, `release_licenses.py --verify`, `native_notices.py --check`, `browser_notices.py --check`, `check-privacy.py --all` | **ALL PASSED** (35/35 unit tests, 9/9 license matrix, `0` blockers, `verified: true`, 32,999 privacy blobs clean) |

### B. Rust `origin/main` (`adb7c552a`) Windows D3D12 Baseline (Detached Read-Only Worktree, Removed After Test)

| Check / Suite | Command | Result |
|---|---|---|
| Release build (`pe`, `desktop`) | `cargo build --release -p pe -p desktop` | **PASS** (17m 46s; `engine.exe` 165 MB, `psychoengine-player.exe` 102 MB) |
| `crates/render` (`WGPU_BACKEND=dx12`, DXC 1.6) | `cargo test --locked -p render --tests` | **943 passed, 0 failed, 5 ignored** (includes 625 Naga WGSL->HLSL/SPIR-V translations, DXIL cache, DXGI VRAM `16827547648` B / budget `16022241280` B, multi-process Vulkan<->D3D12 failover) |
| `crates/desktop` (`WGPU_BACKEND=dx12`) | `cargo test --locked -p desktop` | **197 passed, 0 failed, 6 ignored** |
| `bell-yard` D3D12 cold vs warm & failover smoke | `engine render.capture`, `dev.route`, windowed `dx12-cold`, `dx12-warm`, `vulkan`, `dx12-no-dxc-fallback`, `vulkan-fail-to-dx12` | **ALL PASSED** (`dx12-cold`: pipelines `3862.8ms`, 113 DXIL files -> `dx12-warm`: pipelines `322.5ms`, **12.0x** speedup; Vulkan<->D3D12 failover clean) |

### C. Key Rust `origin/main` vs Venom Dawn D3D12 Comparison Notes
- **Pipeline caching:** Rust `origin/main` intercepts `DxcCreateInstance` exported from the `.exe` (`dxil_cache.rs`) to achieve 12x warm-start speedup; Venom Dawn now uses Dawn's native `CachingInterface` (`BlobCache`) directly without exe export hooks, caching compiled DXIL + PSO blobs natively across runs.
- **DXC version sensitivity (important!):** Rust `origin/main` (`wgpu 31.0.1`) works with Windows SDK `10.0.22621.0` DXC `1.6.2112.16`. Dawn `v20261225.195847` fails every shader with `E_FAIL` on DXC `1.6` (and DXC `1.5` lacks `IDxcCompiler3`), while working cleanly on DXC `>= 1.7` (such as Windows 10/11's built-in `System32\Microsoft-Edge-WebView\dxcompiler.dll` `1.9.2609.0`). `surface_win32.cpp` gates DXC candidates to `>= 1.7` and pre-loads before `CreateInstance`.
- **Binary size & zero Rust:** Shipping Venom `psychoengine-player.exe` is `46.6 MB` vs Rust `origin/main`'s `101.7 MB` (`wgpu` + `naga`), with zero Cargo/Rust dependencies in `origin/venom`.

---

## 5. Checklist for macOS Coordinator Immediately After Pulling `origin/windows-er172-dawn`

1. **Compile & verify `ffi/wgpu/dawn/` on macOS Apple Silicon (`scripts/dawn_build.py`):**
   - `scripts/dawn_build.py` compiles the 7 shared `*.cpp` files with `xcrun clang++ -std=c++20 -fno-rtti -arch arm64 -mmacosx-version-min=26.0 -fvisibility=hidden -O2 -DNDEBUG -Wall -Wextra -DDAWN_HAVE_UTILS_BUILD_CONFIG=1` and `surface_apple.mm` with the same flags plus `-fobjc-arc`, archived via `xcrun libtool -static` with `libwebgpu_dawn.a` into `ffi/wgpu/lib/libpe_wgpu.a`.
   - Double-check `surface_apple.mm` compiles with zero warnings/errors under `-fobjc-arc` and links cleanly with `ffi/wgpu/package.blood` (`macos` Link block was left unchanged).
   - Verify `ffi/wgpu/dawn/device.cpp` (`prepareD3D12Compiler` pre-`CreateInstance` no-op on macOS), `ffi/wgpu/dawn/timestamps.cpp` (`start > 0 && end >= start`), `objects.cpp` shader deduplication, and `BlobCache` (`~/Library/Caches/PsychoEngine/dawn-cache`) on Apple Silicon Metal.
2. **Run macOS suites:**
   - `scripts/wgpu.sh` (dispatches to `python3 -B scripts/dawn_build.py`)
   - `python3 -B -m unittest tests/unit/wgpu_library.py tests/unit/release_venom.py`
   - `python3 -B scripts/release_licenses.py --verify`
   - `scripts/with-env venom test --release ffi/wgpu targets/player-desktop`
   - Note: `targets/player-desktop/src/native_backend.blood`'s unit test for `metal_worker_bits` now expects non-zero worker bits for all live surfaces (including Win32) and `0` only for headless (`surface == 0u32`).
3. **Optional follow-ups outside this branch's ownership:**
   - **Windows DXC packaging (`scripts/shader_compiler.py` / `licenses/shader-compiler.json`):** Upgrade the staged Windows DXC from SDK `1.6.2112.16` to self-signing DXC `>= 1.8.2505` for future Windows distribution archives.
   - **5 non-GPU `pe_script` compiled-guest tests in `targets/player-desktop` on Windows:** `tick_worker_tests.blood:87`, `desktop_plugins` compiled guest test, `live_stdin_tests.blood:{289,949}`, and `preview_replay_tests.blood:48` fail on Windows due to `/tmp/...` paths and Windows `pe_script` guest cdylib loading (`packages/pe-script/src/compile.blood` also checks `HOME` + `/venom` without `.exe`, and `packages/engine/src/export_desktop.blood` does not yet stage `SDL3.dll` beside exported Windows games).
   - **Stale comments mentioning `ffi/wgpu/native` in non-owned directories:** Zero code/script dependencies remain (`git grep "ffi/wgpu/native"` has 0 hits in `scripts/`, `ffi/`, `licenses/`, `THIRD-PARTY-NOTICES.txt`, `targets/`). Only stale doc/code comments remain in `docs/gaps.md`, `packages/pe-gpu-abi/src/{lists,wide}.blood`, `packages/render/src/{readback,render_tests,shader_files_tests}.blood`, and `web/player.mjs` (plus negative assertions in `tests/unit/{wgpu_library,release_venom}.py`).
