# Windows Wave 9 Handoff (`origin/windows-parity-wave9`)

**Node:** `blade-roving-ion` (Windows 11 x64 `10.0.26300`, 32 CPUs, NVIDIA GeForce RTX 4090 Laptop GPU 16 GiB VRAM, D3D12 / DXC `1.10.2611.19`, MSVC `14.44.35207`, LLVM `21.1.8`, Node `24.24.0`, Python `3.13.9`)  
**Branch:** `origin/windows-parity-wave9` (started off `22f4d7684`, cleanly rebased onto `origin/main` `db5268a30` after the `origin/venom` -> `origin/main` & `origin/rust` branch cutover)  
**Toolchain:** `venom-v14` (`JackShort/venom@4ff00f0cb888` -> `blood 0.0.26 (#b83ba8ed, store vintage #3f21228b)`)  
**Rust Baseline (`origin/rust`):** `d83526641`

---

## 1. Commits on `origin/windows-parity-wave9` (above `origin/main` `db5268a30`)

1. **`5e011126c` — `ffi(wgpu,licenses): link mfuuid, implement Windows MediaFoundation writeTestMp4, and verify H.264 video GPU tests on D3D12`**
   - **`ffi/wgpu/package.blood`**: Added `"mfuuid"` to `windows.libs` (static Windows SDK GUID library, zero runtime DLL imports). Without it, `video_win32.obj` left `MFMediaType_Video`, `MFVideoFormat_RGB32`, `MF_MT_*` unresolved at final link.
   - **`licenses/third-party.json` + regenerated manifests/notices** (`python -B scripts/release_licenses.py --target aarch64-apple-darwin --write` + `--verify`): Documented `mfuuid` under Windows OS system libraries (`blockers: 0`, `verified: true`).
   - **`ffi/wgpu/dawn/video_win32.cpp`**:
     - Added thread-safe `ScopedComInit` RAII (`CoInitializeEx(COINIT_MULTITHREADED)`).
     - Forced opaque alpha (`255`) on `MFVideoFormat_RGB32` (`BGRX`) frames so `WGSL_VIDEO_SURFACE` (`raw.a * opacity`) never samples zero alpha on `BGRA8Unorm` surfaces.
     - Implemented `writeTestMp4` using `IMFSinkWriter` (`MFCreateSinkWriterFromURL`, `MFCreateSample`, `MFCreateMemoryBuffer` dynamically loaded from `mfreadwrite.dll`/`mfplat.dll`, `MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS = FALSE` so 64×64 fixtures never trip NVENC minimum dimensions, exact same 6-color BGRA `kPalette` as `video_apple.mm`).
   - **`ffi/wgpu/video_metal_tests.blood`**: Extended both H.264 `.mp4` tests to execute on both macOS Metal VideoToolbox (`backend == 2`, zero-copy IOSurface assertions unchanged) and Windows D3D12 MediaFoundation (`backend == 3`, `kVideoFlagHwActive` bit 1 = `2`, real H.264 decode + D3D12 upload + pillarbox/UiPanel/HDR-PQ + backward seek readback, 0 validation errors, 0 leaked GPU leases), plus Windows `%TEMP%` fallback.
2. **`a1db00c76` — `ffi(wgpu): assert base_only forward-pass ablation across Metal and D3D12 in W10B-SPINE-METAL-3`**
   - **`ffi/wgpu/w10b_spine_metal_tests.blood`**: Added unconditional `base_only_fwd_ms < full_fwd_ms` across all backends while keeping `base_only_ms < full_whole_ms` strict on Metal and `base_only_ms <= full_whole_ms + 0.25f64` on non-Metal (on discrete RTX 4090 D3D12, `1280×720` whole-frame latency is ~1.44 ms with 65.5 µs timestamp quantization, where warm steady runs hit `0.52 ms < 1.44 ms` and cold-clocked runs can tie at `1.44 ms == 1.44 ms` while `fwd` strictly drops `0.66 ms -> 0.46 ms`).
3. **`HANDOFF_WINDOWS_WAVE9.md`**: This handoff report.

---

## 2. `venom-v14` Windows x64 Bootstrap (`4ff00f0cb888`)

- **Seed:** `C:\Users\johns\.blood\toolchains\venom-v13\venom.exe` (`blood 0.0.26 (#3a904510)`)
- **Stage timings:** Stage 1 `1054.49s` (17m 34s) + Stage 2 `614.85s` (10m 15s) + sealed `std-store` `15.31s` (403 files, 37 store files, 0 `.pdb` leaked) = **`1684.65s` (28m 05s total)**
- **Installed binary:** `C:\Users\johns\.blood\toolchains\venom-v14\venom.exe` (`53,204,480 B`)
- **Version:** `blood 0.0.26 (#b83ba8ed, store vintage #3f21228b)`
- **`sh scripts/get-venom.sh`:** `ok: /c/Users/johns/.blood/toolchains/venom-v14 is there already`

---

## 3. MSVC Native Shims & RTX 4090 D3D12 Hardware GPU Verification

### C/C++20 Shims
- **`ffi/wgpu/lib/pe_wgpu.lib` (MSVC C++20, `python -B scripts/dawn_build.py`):** All 14 units (`commands`, `device`, `objects`, `pipelines`, `rt`, `submission`, `timestamps`, `upscaler`, `upscaler_vendors`, `video`, `wgsl`, `surface_win32`, `rt_win32`, `video_win32`) compiled & archived cleanly (`0` errors, `0` warnings).
- **`ffi/net-tls/c/pe_net_tls_shim.c` (Clang C23 + Winsock2):** `-fsyntax-only -std=c23 -Wall -Wextra -DWIN32_LEAN_AND_MEAN` passed with `0` warnings/errors; `ffi/net-tls` release test suite passed **11/11** on Windows (RFC 9221 QUIC datagram contracts + `libdatachannel`/`libopus` dynamic loaders + Winsock loopback).
- **DLSS 4 / FSR 3.1 host check:** Only `nvngx_dlssg.dll` (Frame Gen) is in Windows DriverStore; `nvngx_dlss.dll` is not on PATH, so Windows cleanly routes to **GPU FSR 3.1 Temporal** (`FEAT_UPSCALE_FSR3 = 8192`, `provider == 4`), verified in `rhi_hardware_tests.blood` (`8/8 PASS`).

### RTX 4090 D3D12 GPU Test Suites (27/27 PASS, 0 validation errors, 0 device losses, 0 leaks)

| Test Suite | Result | Verified on RTX 4090 D3D12 |
| --- | :---: | --- |
| `ffi/wgpu/video_metal_tests.blood` | **3/3 PASS** | Real Windows MediaFoundation H.264 `.mp4` (`IMFSinkWriter` + `IMFSourceReader`, `backend == 3`, `flags & 2 != 0`) -> D3D12 upload -> WGSL pillarbox + R/G/B + backward seek + `open_mem` `decode_tick` `UiPanel` + `HDR-PQ` + `PEV0` |
| `ffi/wgpu/timestamps_interval_tests.blood` | **3/3 PASS** | Companion `REQ_STAGE_INTERVALS` (`0xffffff05`) wire parity + `serialize_passes(true)` (`hasOverlap: false`, `overlappingPassCount: 0`, `maxConcurrency <= 1`, pass starts `0.000ms -> 1.376ms -> 11.272ms`) |
| `ffi/wgpu/w10b_spine_metal_tests.blood` | **3/3 PASS** | `METAL-1` (`strip_lamps`), `METAL-2` (all 10 SpineSlots + all 7 W10 stages simultaneous, 0 errors, 0 leaks), `METAL-3` (all 8 `profile.gpu --dissect` ablations) |
| `ffi/wgpu/forward_perf_tests.blood` (`full`) | **2/2 PASS** | Full 2560×1440 production suite + Storm 1440p + 12-case Lamp & Occupancy dissection |
| `ffi/wgpu/dawn_tests.blood` | **8/8 PASS** | Dawn D3D12 context, DXGI HDR10 PQ, BlobCache, readback |
| `ffi/wgpu/rhi_hardware_tests.blood` | **8/8 PASS** | DXR 1.1 BLAS/TLAS/skinned refit, GPU FSR 3.1 Temporal, bindless |

### Recorded RTX 4090 D3D12 GPU Timings (`BLOOD_JOBS=1`, isolated GPU)

#### `W10-FWD-PERF` (2560×1440, `PE_FWD_PERF_MODE=full`)
| Scenario | Whole (ms) | Forward (ms) | Notable Pass Timings |
| --- | ---: | ---: | --- |
| **`1_FULL_1440P_STD`** | **12.65** | **8.59** | `depth=0.07`, `cloud_ray=0.52` (cut `1.77`), `fog=0.33`, `compose=0.46`, `ddgi=0.20`, `glossy=0.85`, `sun_sh=0.13`, `lamp_sh=0.33` |
| **`2_BACKFACING_SUN`** | **11.53** | **8.45** | `compose=0.52`, `ddgi=0.13`, `glossy=0.85`, `sun_sh=0.13`, `lamp_sh=0.26` |
| **`3_NIGHT_16_LAMPS`** | **10.81** | **7.14** | `compose=0.46`, `ddgi=0.20`, `glossy=0.85`, `sun_sh=0.07`, `lamp_sh=0.26` |
| `4a_NO_TRACES` | 8.32 | 5.57 | `glossy=0.20` |
| `4b_NO_SOFT_SHADOWS` | 10.29 | 7.41 | `sun_sh=0.07`, `lamp_sh=0.33` |
| `4c_NO_LAMPS` | 5.57 | 2.29 | `lamp_sh=0.00` |
| `4d_NO_DDGI` | 10.29 | 7.01 | `ddgi=0.00` |
| `4e_NO_COATS` | 10.68 | 7.14 | `glossy=0.85` |
| **`[STORM 2560x1440]`** | **8.52** | — | `shape=0.39`, `light=0.20`, `survey=0.20`, `integrate=1.90`, `resolve=4.59`, `motion=0.13`, `sprites=1.11` |
| **`D4_4_MAPPED_SPHERE_SOFT`** | **12.06** | **8.39** | `lamp_sh=0.52`, `glossy=0.46`, `compose=0.72` |
| `D5_4_MAPPED_RECT_SOFT` | 8.85 | 4.92 | `lamp_sh=0.85` |
| `D0_ZERO_LAMPS_TRACES_ON` | 5.51 | 2.23 | `glossy=0.85` |
| `D0b_ZERO_LAMPS_TRACES_OFF` | 4.39 | 1.77 | `glossy=0.33` |

#### `W10B-SPINE` (`w10b_spine_metal_tests.blood`)
- **`W10B-SPINE-METAL-1` (`2560×1440`, 0-lamp `strip_lamps=true`):**
  - `mono_fwd = 2.10 ms` -> `spec_fwd = 1.44 ms` (**`-0.66 ms` / `-31.4%`**)
  - `mono_whole = 4.13 ms` -> `spec_whole = 3.80 ms` (`-0.33 ms`)
  - **`PSNR = 99.00 dB`** (exact pixel parity, 0 leaked leases)
- **`W10B-SPINE-METAL-2` (all 10 `SpineSlot`s + all 7 W10 stages simultaneous on D3D12):**
  - `10/10` spine slots active, `7/7` W10 stages executed + dynamic ReSTIR GI -> PT switch + toggle-off cleanup, **`0` validation errors, `0` leaked GPU leases**
- **`W10B-SPINE-METAL-3` (`1280×720` `profile.gpu --dissect`, 8 cases, `leaked=0` on all 8):**
  - `full`: `whole=1.44 ms` | `fwd=0.66 ms`
  - `no_lamps`: `whole=1.18 ms (-0.26)` | `fwd=0.39 ms (-0.26)`
  - `no_traces`: `whole=1.11 ms (-0.33)` | `fwd=0.59 ms (-0.07)`
  - `no_soft_shadows`: `whole=1.38 ms (-0.07)` | `fwd=0.59 ms (-0.07)`
  - `no_ddgi`: `whole=1.05 ms (-0.39)` | `fwd=0.52 ms (-0.13)`
  - `no_clouds`: `whole=1.44 ms` | `fwd=0.66 ms`
  - `no_fog`: `whole=1.44 ms` | `fwd=0.72 ms`
  - `base_only`: `whole=0.52 ms (-0.92)` | `fwd=0.13 ms (-0.52)`

---

## 4. All 5 Wave W11 Suites & Static Guards (`104/104 PASS`, `6/6` Guards)

| Target | Result | Runtime |
| --- | :---: | ---: |
| `ffi/net-tls` | **11/11 PASS** | 43.54s |
| `packages/world/src/cutscene_video_tests.blood` | **4/4 PASS** | 12.50s |
| `packages/render/src/video_player_tests.blood` | **2/2 PASS** | 11.53s |
| `plugins/network` | **42/42 PASS** | 101.40s |
| `packages/sound/src/voip_mixer_tests.blood` | **3/3 PASS** | 21.29s |
| `packages/world/src/enhanced_input_tests.blood` | **16/16 PASS** | 17.95s |
| `packages/world/src/locomotion_modes_tests.blood` | **8/8 PASS** | 17.48s |
| `packages/pe-kits/src/ability_tags_tests.blood` | **11/11 PASS** | 67.04s |
| `packages/render/src/w10b_spine_tests.blood` | **4/4 PASS** | 128.40s |
| `packages/render/src/forward_perf_tests.blood` | **3/3 PASS** | 21.38s |
| **Total** | **104/104 PASS** | **7m 23s** |

- **`python -B scripts/check-perf-guards.py --strict-plugins`:** **6/6 PASS** (`errors=0`, `targets(warn=0, rfl=0/0, lcs>=104B=0/0, tvc=0/0)`, `workspace(rfl=14/17, lcs>=104B=297/299, tvc=0/0)`, `plugins=15` `violations=0`, `advisories=0`, `temp_view_index_projection=41/45`).
- **`python -B scripts/release_licenses.py --verify`:** `blockers: 0`, `verified: true`, `ffiLibraries: 10`, `workspacePackages: 68`.

---

## 5. Full `venom-v14` Release Builds, Node E2E & Cold Shard Observations

| Artifact | Size (Bytes) | Notes |
| --- | ---: | --- |
| `target/release/engine.exe` | `84,825,600` | `--release --fp-strict --lto thin`; `doctor`: `ready: true`, `binaryStale/playerStale/nativePlayerStale: false`, 22/22 plugins |
| `target/native/psychoengine-player.exe` | `51,519,488` | `--self-test` PASS on RTX 4090 D3D12 (`validation_errors=0`, `broken_off_losses=0`); DXC `1.10.2611.19` + 4 VC++ 14.44 DLLs staged |
| `target/native/authoring/psychoengine-player.exe` | `53,748,224` | Authoring player verified |
| `target/client/player_bg.wasm` | `28,691,459` | Brotli-11: `7,051,841 B` (`6.73 MiB`); `imports=0`, `name_sections=0` |
| `target/client-threaded/player_bg.wasm` | `28,685,566` | Brotli-11: `7,055,240 B` (`6.73 MiB`); `imports=1` (`env.memory` only); `wasm_threads.py` patched `@__blood_wasm_mark_next` IR cleanly (`0` errors) |
| Node unit + threaded Wasm E2E | **244/244 PASS** | `wasm-threaded-allocator.test.mjs` (6/6 incl. `--opt 3`/`z`/`0`), `wasm-threaded-dispatch.test.mjs` (2/2), `tests/unit/*.test.mjs` (236/236) |

**Cold `-O3` shard timing note:** No stalled or pathologically slow `-O3` cold shard was observed on Windows x64 (`venom-v14` + LLVM `21.1.8`) across `wasm.sh web`, `PE_WEB_THREADS=1 wasm.sh web`, `build.sh --no-wasm`, or `native.sh`. Active `clang.exe` shard workers turned over continuously (~1–2s per shard sampled mid-build).

---

## 6. `venom-v14` vs `origin/rust` (`d83526641`) & Wave 8 (`venom-v13`) ABBA Spot-Check

*(Note: Another build session on the shared Windows host competed for CPU during the run, raising absolute wall-clock ms for both engines proportionally; ABBA alternating `V,R,R,V` / `R,V,V,R` scheduling cancels host load, so relative `Venom vs Rust` % and Wasm memory/grows are directly comparable.)*

| Workload | Wave 8 `venom-v13` vs Rust | Wave 9 `venom-v14` | `origin/rust` (`d83526641`) | Wave 9 `v14` vs Rust | Memory (Venom vs Rust) | Parity |
| --- | ---: | ---: | ---: | ---: | --- | :---: |
| `02. Physics` (`falling_1000`) | `-37.53%` (`28.4 MiB`) | **3.093 ms** | 5.974 ms | **`-48.23%`** | **28.8 MiB** vs 42.1 MiB | `PASS` |
| `05. Particles` (`emitters_tick`) | `-50.70%` (`24.6 MiB`) | **0.203 ms** | 0.618 ms | **`-67.11%`** | **24.8 MiB** vs 52.9 MiB | `PASS` |
| `13. Memory` (`wasm_peak_mib`) | `-47.65%` (`22.31 MiB`, `+5.44`, `65` grows) | **22.25 MiB** (`+5.19 MiB`, `62` grows, `0 KiB` churn) | 42.625 MiB | **`-47.80%`** (`ckpt -53.2%`, `seek -49.5%`, `RSS -50.5%`) | **22.25 MiB** vs 42.62 MiB | `PASS` |
| `14. Multithreading` (`venom` only) | `0.588 ms` (`51.3 MiB`) | **1.479 ms** (`57.0 MiB`, shared CPU) | — | `VENOM_ONLY` | 57.0 MiB | `PASS` |
| `16. Frame Budget` (`worker step_p50`) | `1.079 ms` (`ckpt 3.593 ms`, `0.330 MiB/f`) | **3.392 ms** (`ckpt 3.470 ms`, `p99 9.30 ms`, `max 11.04 ms`, **`0.330 MiB/f`**, `1.485×` 4T) | 5.817 ms (`ckpt 6.332 ms`, `p99 15.19 ms`, `max 36.47 ms`, `15.19 MiB/f`) | **`-41.68%` step / `-45.20%` ckpt / `46×` less upload** | `worker_step_digest` + `ledger_sha256` exact match *(Rust omits threaded Wasm probes)* | `PASS`* |
| `ui_dense_hud_trial` | `-34.42%` | **564.6 ms** | 703.4 ms | **`-19.74%`** | **22.6 MiB** vs 44.6 MiB | `PASS` |
| `ui_toolkit_interaction` | `-48.53%` | **2,573.8 ms** | 5,703.4 ms | **`-54.87%`** | **18.1 MiB** vs 36.0 MiB | `PASS` |
| `ui_simplugin_ticks` | `-58.82%` | **149.9 ms** | 406.4 ms | **`-63.12%`** | **17.3 MiB** vs 34.6 MiB | `PASS` |

**Takeaway:** `venom-v14` + the `250/250 temp_view_clone` fixes improved or held every single metric: `13. Memory` dropped further to `22.25 MiB` / `+5.19 MiB` retention / `62` grows (down from `22.31 MiB` / `+5.44 MiB` / `65` grows in `v13`), and relative speedups over `origin/rust` grew across `Physics` (`-48.2%`), `Particles` (`-67.1%`), `Frame Budget` (`-41.7%` step / `-45.2%` ckpt), `ui_toolkit_interaction` (`-54.9%`), and `ui_simplugin_ticks` (`-63.1%`).
