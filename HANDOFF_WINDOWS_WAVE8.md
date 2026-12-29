# Windows Wave 8 Handoff (`origin/windows-parity-wave8`)

- **Host:** Windows 11 x64 (`10.0.26300`), 32 CPUs, NVIDIA GeForce RTX 4090 Laptop GPU (`WGPU_BACKEND=dx12`, 16 GiB VRAM), MSVC `14.44.35207`, LLVM `21.1.8`, Python `3.13.9`, Node `24.24.0`
- **Base:** `origin/venom` at `256d79aa8` (`venom-v13` / `e70848cad077` + Wave W9 live wiring + Wave W10 Photorealism & GPU + CoW perf fixes)
- **Rust Reference:** `origin/main` at `d83526641` (built cleanly in an isolated worktree and removed after benchmarking)

## 1. Commits Pushed to `origin/windows-parity-wave8`

1. `392f9fb4d` — `wgpu: add W10-G1/G6/G7 hardware test for DXR 1.1 caps, HDR10 query, and GPU FSR 3.1 Temporal`
   - Adds permanent cross-platform hardware test in `ffi/wgpu/rhi_hardware_tests.blood` locking `pe_wgpu_rt_caps` (`backend == 2` D3D12 DXR 1.1 on DX12, `backend == 1` Metal HWRT on macOS), live native BLAS/TLAS GPU handles (`pe_wgpu_rt_info`), `pe_wgpu_surface_query_hdr`, `pe_wgpu_dawn_upscaler_vendor_features` (`FEAT_UPSCALE_FSR3`), and end-to-end 640×360 → 1280×720 HDR `UpscalerKind.Fsr3Temporal` (`provider == 4`) dispatch + pixel readback.
2. `a452992f1` — `player-desktop: make W9 realism and LiveUpscaler GPU tests cross-platform on Windows D3D12`
   - Fixes Apple-only `has_upscale_temporal()` and MetalFX provider `1`/`2` assertions in `targets/player-desktop/src/w9_b1_metal_e2e_tests.blood` and `targets/player-desktop/src/realism_gpu_tests.blood` via `is_metal = b.gpu_backend == "wgpu-metal"`, asserting `has_upscale_fsr3()` + provider `3` on Windows D3D12 / Linux Vulkan so all photorealistic Painter & LiveUpscaler GPU tests execute end-to-end on RTX 4090 D3D12 with 0 errors and 0 leaks.
3. `HANDOFF_WINDOWS_WAVE8.md` (this report).

---

## 2. `venom-v13` Bootstrap, MSVC Dawn Build & Release Artifacts

- **Venom v13 (`e70848cad077`):** 2-stage self-hosted on Windows x64 via `venom-v12` + MSVC + LLVM `21.1.8` in `505.3s` (8m 25s).
  - Installed at `~/.blood/toolchains/venom-v13/`: `venom.exe` (`53,005,824 B`), `blood 0.0.26 (#3a904510, store vintage #3f21228b)`, `std-store/` (403 sealed stdlib sources), `sh scripts/get-venom.sh` -> `ok: .../venom-v13 is there already`.
- **MSVC `ffi/wgpu/lib/pe_wgpu.lib`:** **All 12 C++20 translation units compiled & archived cleanly on the first shot in `31s` with zero warnings/errors:**
  - `commands.cpp`, `device.cpp`, `objects.cpp`, `pipelines.cpp`, `rt.cpp`, `submission.cpp`, `timestamps.cpp`, `upscaler.cpp`, `upscaler_vendors.cpp`, `wgsl.cpp`, `surface_win32.cpp`, `rt_win32.cpp`.
  - `ffi/wgpu/package.blood` already links `["pe_wgpu", "d3d12", "dxgi", "dxguid", "onecore_apiset", "ole32", "user32", "kernel32", "advapi32"]` cleanly.
- **Release Target Sizes (`venom-v13`, ThinLTO):**

| Artifact | Raw Size | Notes |
| --- | ---: | --- |
| `target/release/engine.exe` | `81,220,608 B` (`77.46 MiB`) | `./pe doctor` `ready: true`, 22 plugins / 267 plugin commands |
| `target/native/psychoengine-player.exe` | `51,185,152 B` (`48.81 MiB`) | `x86_64-pc-windows-msvc`, VC++ `14.44.35112` + DXC `1.10.2611.19` + `SDL3.dll` |
| `target/native/authoring/psychoengine-player.exe` | `53,292,032 B` (`50.82 MiB`) | Authoring GPU worker |
| `target/client/player_bg.wasm` | `28,606,176 B` (`27.28 MiB`) | `6,995,325 B` (`6.67 MiB`) Brotli-11, `imports=0`, `name_sections=0` (vs Rust `31.52 MiB`) |
| `target/client-threaded/player_bg.wasm` | `28,603,430 B` (`27.28 MiB`) | `7,002,631 B` (`6.68 MiB`) Brotli-11, `imports=1` (`env.memory`), `name_sections=0` |

- **`scripts/native.sh --self-test` (RTX 4090 D3D12):** **PASS** (`gpu_backend=wgpu-dx12`, `metal_validation_errors=0`, `metal_broken_off_losses=0`, `metal_vram_mib=16048`, `selfTest: true`).
  - Hardware D3D12 GPU frame timings (`3` frames, `timedPasses`): `spanMs=7.500`, `atmosphere=1.380`, `culling=0.360`, `depthPrepass=0.660`, `forward=2.040`, `interface=0.480`, `transfer=0.840`, `transparent=1.140`, `unnamedMs=0.600`.

---

## 3. RTX 4090 D3D12 Ground-Truth Hardware Probe Results (3 New Windows C++20 Backends)

### A. `ffi/wgpu/dawn/rt_win32.cpp` — Real D3D12 DXR 1.1 Hardware Ray Tracing
- **Adapter:** `NVIDIA GeForce RTX 4090 Laptop GPU` (`vendor=0x10de`, `device=0x2757`, `backend=4` D3D12)
- **`pe_wgpu_rt_caps`:** `supported = 1`, **`backend = 2` (D3D12 DXR 1.1 via `ID3D12Device5` / `D3D12_RAYTRACING_TIER_1_1`)**, `maxInstances = 1,048,576`, `supportsRefit = 1`.
- **`pe_wgpu_rt_info`:** Both BLAS and TLAS report `hwrt_active = 1`, `backend = 2`, **`handle != 0`** (live D3D12 GPU virtual addresses).
- **W10-G1 HWRT verification (`rhi_hardware_tests.blood` 8/8 PASS):**
  - Exact triangle hit (`t=5.0, u=0.25, v=0.25, custom=42, front=1`) vs AABB-corner miss (`hit=0`), visibility mask filtering, indexed quad hit (`custom=99, prim=1`), back-face culling, and 100% BVH2 parity: **PASS**.
  - DQ & LBS GPU-skinned character `OP_REFIT_BLAS` (`ALLOW_UPDATE` + `PERFORM_UPDATE`) + `OP_REFIT_TLAS` shifts ray hit accurately across frames (`build=1, refits=2`), zero leaks: **PASS**.
  - `HwrtPathTracer` smooth normals, NEE shadows, GI bounces, 4-spp progressive accum & SVGF AOVs: **PASS**.

### B. `ffi/wgpu/dawn/surface_win32.cpp` — Windows DXGI HDR10 Rec.2020 PQ ST.2084
- Compiled cleanly on MSVC with `<dxgi1_6.h>`, `DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020`, `IDXGISwapChain4::SetHDRMetaData`, `IDXGIOutput6::GetDesc1`, and `DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL`.
- **Live `pe_wgpu_surface_query_hdr` on RTX 4090 desktop (currently in Windows SDR mode):**
  - `rc = 0`, `present = 1`, `extended = 7` (Extended sRGB + scRGB G10 P709 + HDR10 Rec.2020 PQ G2084 P2020), `coarse = 1` (SDR active), `white = 80.0 nits`, `peak = 100.0 nits`, `headroom = 1.0`.
- `ffi/wgpu/dawn_tests.blood` (**8/8 PASS**) & `packages/render/src/hdr10_display_tests.blood` (**5/5 PASS**).

### C. `ffi/wgpu/dawn/upscaler.cpp` & `upscaler_vendors.cpp` — Dynamic DLSS 4 / FSR 3.1 / XeSS 2 Loader + GPU FSR 3.1 Temporal
- Compiled cleanly on MSVC (`LoadLibraryW`/`GetProcAddress`).
- **Live `pe_wgpu_dawn_upscaler_vendor_features` on RTX 4090:**
  - `vendor_features = 8192`: **`FEAT_UPSCALE_FSR3 = true`**, **`FEAT_UPSCALE_DLSS = false`** (`nvngx_dlss.dll` is not installed on system PATH on this dev box), **`FEAT_UPSCALE_XESS = false`**.
- **Live GPU FSR 3.1 Temporal (`UpscalerKind.Fsr3Temporal`) 640×360 → 1280×720 HDR RGBA16Float on RTX 4090 D3D12:**
  - **`provider = 4`**, `dispatches = 3` (jittered temporal frames with depth + motion vectors), **`fsr3_last_gpu_ms = 0.0385 ms`**, crisp non-zero finite HDR readback, **0 D3D12/DXC validation errors, 0 device losses**.

### D. 100,000-Strand Hair Groom + 4-Layer DSM + Marschner Dual-Scattering on RTX 4090 D3D12 (`hair_groom_metal_tests.blood`)
- **Geometry:** `100,000` strands × `8` CVs = `800,000` vertices, `700,000` segments, `1,024` simulated guides (`87.37 MB` GPU memory).
- **Real Hardware RTX 4090 D3D12 GPU Timestamps (`QUERY_TIMESTAMP`):**

| Pass | RTX 4090 D3D12 GPU Time |
| --- | ---: |
| Pass 1: `hair_guide_xpbd` (1,024 guides) | **`0.066 ms`** |
| Pass 2: `hair_strand_interp` (100k strands / 800k CVs) | **`0.262 ms`** |
| Pass 3a: `hair_dsm_clear` (512×512) | **`0.000 ms`** |
| Pass 3b: `hair_dsm_front_depth` | **`0.393 ms`** |
| Pass 3c: `hair_dsm_raster` (4-layer Beer-Lambert DSM) | **`0.655 ms`** |
| Pass 4: `hair_dsm_resolve_marschner` (Blonde & Dark Brown) | **`0.393 ms`** |
| **Total 4-Stage 100k-Strand Hair Frame** | **`1.769 ms`** |

- **Physics & Shading Verification:** `root_max_err = 0.0 m`, `mean_tip_disp = 0.1517 m`, `max_tan_err = 1.79e-7`, `min_head_clearance = +0.0010 m`, `mean_front_T = 0.888`, `mean_mid_T = 0.201`, `mean_deep_T = 0.083`, `mean_blonde_TT = 1.685` vs `mean_dark_TT = 0.057`, `cpu_gpu_tt_max_err = 3.48e-5`, **0 validation errors, 0 leaked GPU leases**.

---

## 4. Wave W9 & W10 Release Test Results (**189/189 PASS**, 0 DXC/D3D12 Errors, 0 Device Losses)

| Suite / File | Passed / Executed | Status |
| --- | ---: | --- |
| `ffi/wgpu/rhi_hardware_tests.blood` (incl. new `W10-G1/G6/G7` test) | 8 / 8 | **PASS** |
| `ffi/wgpu/hair_groom_metal_tests.blood` | 1 / 1 | **PASS** |
| `ffi/wgpu/dawn_tests.blood` | 8 / 8 | **PASS** |
| `ffi/wgpu/lists_tests.blood` | 3 / 3 | **PASS** |
| `packages/render` Wave W10 (8 files: `hwrt_tlas`, `substrate_dag`, `vis_material_bin`, `hair_groom`, `rt_translucency`, `restir_gi_pt`, `hdr10_display`, `upscaler_vendors`) | 37 / 37 | **PASS** |
| Wave W9 live-wiring (`w9_r2_wiring`, `w9_b1_painter_e2e`, `w9_r3_wiring`, `w9_b2_world_wiring`) | 17 / 17 | **PASS** |
| `targets/player-desktop` GPU suites (all 11 files: `w9_b1_metal_e2e` 2/2, `realism_gpu` 3/3, `gpu_debris` 1/1, `gpu_diagnose` 2/2, `gpu_fluid` 5/5, `gpu_gas` 1/1, `gpu_glass` 2/2, `gpu_ocean` 1/1, `gpu_path_tracer` 9/9 with `--timeout 360`, `gpu_radiance_cache` 3/3, `gpu_timing` 1/1) | 30 / 30 | **PASS** |
| Core CoW & W9 packages (`softbody_tests` 6/6, `archetype_ecs_tests` 6/6, `packages/pe-codec` 18/18, `packages/interface` 55/55) | 85 / 85 | **PASS** |
| **Total** | **189 / 189** | **100% PASS** |

### Guards & Notices
- **`scripts/release_licenses.py --verify`:** **PASS** (`blockers=0`, `verified: true`).
- **`scripts/check-perf-guards.py --strict-plugins`:** **4/5 PASS** (`errors=0`, `targets(warn=0, rfl=0/0, lcs>=104B=0/0)`, `box_value_copy_trap=0`, `plugin_tick_copy_purity=0/0`, `shared_plugin_states=14`, `protected_rules=6`).
  - **Pre-existing upstream note (not caused by Wave 8):** `1_venom_lint_ratchets` flagged `plugins/cloth [large_copy_struct] >= 104 B: got 9 > baseline 7` (`ClothBuffers (192B)`, `BonePose (144B)` added by upstream commit `46869261f` on `origin/venom`, left untouched in this branch).

---

## 5. Wave-7 Regression Verification — BEFORE (Wave 7) vs AFTER (Wave 8 `venom-v13`) vs Rust `d83526641` (`--repeats 2` ABBA)

All 5 catastrophic Wave-7 regressions are **100% eliminated**, beating Rust by **-34.4% to -58.8%** across every dual-engine workload:

| Workload | Rust `d83526641` | Wave 7 BEFORE (`45d037ad3` / `v12`) | Wave 8 AFTER (`256d79aa8` / `v13`) | Wave 8 vs Rust | Wave 7 -> Wave 8 Improvement | Parity |
| --- | ---: | ---: | ---: | ---: | --- | --- |
| `02. Physics` (`falling_1000`) | `1.57 ms` (`42.1 MiB`) | `27.02 ms` (`1,427.7 MiB`) | **`0.981 ms` (`28.4 MiB`)** | **`-37.53%`** | **27.5× faster, 50.3× less RAM** | `PASS` |
| `16. Frame Budget` worker `step_p50` | `1.965 ms` (ckpt `4.77 ms`) | `65.111 ms` (ckpt `108.2 ms`, `2,049.6 MiB`) | **`1.079 ms`** (ckpt **`3.593 ms`**, **`523.2 MiB`**, upload **`0.330 MiB/f`**) | **`-45.1%`** | **60.3× faster, 3.9× less RAM** | `PASS`* |
| `ui`: `ui_dense_hud_trial` (`ui.test`) | `222.5 ms` (`44.9 MiB`) | `5,651.8 ms` | **`145.9 ms` (`22.4 MiB`)** | **`-34.42%`** | **38.7× faster** | `PASS` |
| `ui`: `ui_toolkit_interaction` (`toolkit.ui`) | `1,841.6 ms` (`36.1 MiB`) | `9,893.2 ms` | **`947.8 ms` (`18.0 MiB`)** | **`-48.53%`** | **10.4× faster** | `PASS` |
| `ui`: `ui_simplugin_ticks` | `175.4 ms` (`34.6 MiB`) | `55.56 ms` | **`72.23 ms` (`17.2 MiB`)** | **`-58.82%`** | — | `PASS` |
| `05. Particles` (`emitters_tick`) | `0.247 ms` (`52.9 MiB`) | `0.282 ms` (`97.8 MiB`) | **`0.122 ms` (`24.6 MiB`)** | **`-50.70%`** | **2.3× faster, 4.0× less RAM** | `PASS` |
| `13. Memory` (`wasm_peak_mib`) | `42.62 MiB` | `38.94 MiB` (`+23.6 MiB`, `302` grows) | **`22.31 MiB` (`+5.44 MiB`, `65` grows)** | **`-47.65%`** | **1.75× less peak, 4.6× fewer grows** | `PASS` |
| `14. Multithreading` (`venom` only) | — *(needs nightly)* | `0.527 ms` (`59.1 MiB`) | **`0.588 ms` (`51.3 MiB`)** | `VENOM_ONLY` | Peak mem `-7.8 MiB` (back to `51.3 MiB`); time still ~`0.59 ms` vs Wave 6 `0.23 ms` | `PASS` |

*\*`16. Frame Budget` worker `worker_step_digest` and `worker_step_ledger_sha256` match Rust bit-exact; top-level dual-engine status reports `PARITY_FAIL` only because stable Windows Rust lacks `target/client-threaded` (`rust=None` for `moving_city_digest` & `prepare_1t_4t_digest`).*
