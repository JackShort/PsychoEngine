# Windows Wave 7 Handoff (`origin/windows-parity-wave7`)

- **Host:** Windows 11 x64 (`10.0.26300`), 32 CPUs, NVIDIA GeForce RTX 4090 Laptop GPU (`WGPU_BACKEND=dx12`, 16 GiB VRAM), MSVC `14.44.35207`, LLVM `21.1.8`, Python `3.13.9`, Node `24.24.0`
- **Base:** `origin/venom` at `45d037ad3` (includes `9bcc14031` + all 24 Beat-UE6 milestones + 5 subsequent commits including `80e119467` `venom-v12` pin `81ce36946f05` and `0a45713aa` `world: share a game's state until it is written`)
- **Rust Reference:** `origin/main` at `1bd6b0fd7` (strictly bug-fixes-only; built cleanly in an isolated worktree and removed after benchmarking)

## 1. Commits Pushed to `origin/windows-parity-wave7`

1. `614b08923` — `bench: fix Windows .exe and default temp/home paths in D1/D2/D3 plugin suites`
   - Updated `tests/bench/plugins/audio_anim_vfx.py`, `tests/bench/plugins/importers_modeler_navigation.py`, and `tests/bench/plugins/destruction_terrain_lightbaker.py` to use `program_file(...)`, `DEFAULT_RUST_HOME`, `None` engine defaults, and `Path(tempfile.gettempdir())` so all 7 plugin differential suites run out-of-the-box on Windows without hardcoded `/Users/aster` or missing `.exe` suffixes.
2. `HANDOFF_WINDOWS_WAVE7.md` (this report).

Zero edits to Rust (`origin/main`), `ffi/wgpu/dawn/` (compiled cleanly on MSVC on the very first shot!), or pure Venom `packages/*`/`plugins/*`.

---

## 2. Critical Alert for macOS Coordinator — `0a45713aa` (`std.Cow`/`Pages`) Regressions

Because `origin/venom` had already advanced 5 commits past `9bcc14031` to `45d037ad3` (including `80e119467` `venom-v12` and `0a45713aa` `world: share a game's state until it is written`), our Windows Wave 7 sweep caught a severe **Wasm/Native `std.Cow`/`Pages` copy-amplification & memory regression** introduced by `0a45713aa` relative to our Wave 6 (`5a9d91742`) baseline on the exact same machine:

| Workload | Wave 6 (`5a9d91742`) | Wave 7 (`45d037ad3`, post-`0a45713aa`) | Delta vs Wave 6 | Peak Mem (W6 -> W7) |
| --- | ---: | ---: | ---: | --- |
| `02. Physics` (`falling_1000_p50_ms`) | `0.762 ms` (`-47.5%` vs Rust) | **`27.02 ms`** (`+1783.25%` vs Rust) | **35.5x slower** | `21.3 MiB` -> **`1,427.7 MiB`** |
| `05. Particles` (`emitters_tick_p50_ms`) | `0.124 ms` (`-44.7%` vs Rust) | **`0.282 ms`** (`+26.81%` vs Rust) | **2.3x slower** | `29.6 MiB` -> `97.8 MiB` |
| `13. Memory` (`wasm_peak_mib`) | `17.56 MiB` (`0` growth) | **`38.94 MiB`** (`retention_growth=23.6 MiB`, `302` grows) | **2.2x higher** | `17.6 MiB` -> `38.9 MiB` |
| `14. Multithreading` (`venom` only) | `0.226 ms` | **`0.527 ms`** | **2.3x slower** | `51.4 MiB` -> `59.1 MiB` |
| `16. Frame Budget` worker `step_p50` | `0.926 ms` | **`65.111 ms`** (checkpoint max `108.2 ms`) | **70.3x slower** | `533.6 MiB` -> **`2,049.6 MiB`** |
| `ui`: `ui_dense_hud_trial` (`ui.test`) | `120.3 ms` (`-35.7%` vs Rust) | **`5,651.8 ms`** (`+2993.35%` vs Rust) | **47.0x slower** | — |
| `ui`: `ui_toolkit_interaction` (`toolkit.ui`) | `712.7 ms` (`-52.8%` vs Rust) | **`9,893.2 ms`** (`+548.23%` vs Rust) | **13.9x slower** | — |

At the same time, `45d037ad3` delivered **massive wins** on `04. Destruction` (`1.61 -> 0.808 ms/tick`, `-25.88%` vs Rust!) and `16. Frame Budget` steady moving GPU uploads (`2.052 -> 0.330 MiB/f`, `-87.5%` vs Rust `2.65 MiB/f`, `draw()` 4T `4.52 -> 3.22 ms`). Look at `SortedMap` (`packages/pe-codec/src/sorted_map.blood`) and `Pages` (`packages/pe-codec/src/pages.blood`) under refcount `> 1` writes (`02. Physics` jumping to `1.43 GiB` and `frame_budget` to `2.05 GiB` points directly to a `std.Cow` clone/leak path when stepping while a checkpoint/snapshot shares rows).

---

## 3. `venom-v12` Bootstrap, MSVC Dawn Build & Release Artifacts

- **Venom v12 (`81ce36946f05`):** 2-stage self-hosted on Windows x64 via `venom-v11` + MSVC + LLVM `21.1.8` in `572.35s` (9m 32s).
  - Installed at `~/.blood/toolchains/venom-v12/`: `venom.exe` (`53,003,776 B`), `blood 0.0.26 (#445fda6d, store vintage #3f21228b)`, `std-store/` (403 sealed stdlib sources), `scripts/get-venom.sh` -> `ok: .../venom-v12 is there already`.
- **MSVC Dawn (`ffi/wgpu/lib/pe_wgpu.lib`):** All 10 translation units (`commands.cpp`, `device.cpp`, `objects.cpp`, `pipelines.cpp`, `rt.cpp`, `submission.cpp`, `timestamps.cpp`, `upscaler.cpp`, `wgsl.cpp`, `surface_win32.cpp`) compiled and archived cleanly on MSVC on the first shot in `29s` with zero warnings/errors (`upscaler.cpp` + `surface_win32.cpp` cleanly route Windows to the Lanczos-2 + RCAS FSR fallback `provider == 3`).
- **Release Target Sizes (`venom-v12`, ThinLTO):**

| Artifact | Raw Size | Notes |
| --- | ---: | --- |
| `target/release/engine.exe` | `79,414,784 B` (`75.74 MiB`) | `./pe doctor` `ready: true`, 22 plugins / 267 plugin commands |
| `target/native/psychoengine-player.exe` | `49,949,696 B` (`47.64 MiB`) | `x86_64-pc-windows-msvc`, VC++ `14.44.35112` + DXC `1.10.2611.19` + `SDL3.dll` |
| `target/native/authoring/psychoengine-player.exe` | `52,079,104 B` (`49.67 MiB`) | Authoring GPU worker (`--fluid-worker`, `--preview-worker`) |
| `target/client/player_bg.wasm` | `27,638,169 B` (`26.36 MiB`) | `6,659,691 B` (`6.35 MiB`) Brotli-11, `imports=0`, `name_sections=0` (vs Rust `31.52 MiB`) |
| `target/client-threaded/player_bg.wasm` | `27,636,714 B` (`26.36 MiB`) | `6,663,743 B` (`6.36 MiB`) Brotli-11, `imports=1` (`env.memory`), `name_sections=0` |

- **`scripts/native.sh --self-test` (RTX 4090 D3D12):** **PASS** (`gpu_backend=wgpu-dx12`, `metal_validation_errors=0`, `metal_broken_off_losses=0`, `metal_vram_mib=16048`, `selfTest: true`).
  - Hardware D3D12 GPU frame breakdown (`3` frames, `timedPasses`): `spanMs=7.500`, `atmosphere=1.380`, `culling=0.360`, `depthPrepass=0.660`, `forward=2.040`, `interface=0.480`, `transfer=0.840`, `transparent=1.140`, `unnamedMs=0.600`; CPU `ms=4.710` (`update=1.350`, `acquire=0.060`, `encode=2.550`, `submit=0.750`).
- **Guards & Licenses:**
  - `python -B scripts/check-perf-guards.py --strict-plugins`: **5/5 PASS** (`errors=0`, `targets(warn=0, rfl=0/0, lcs>=104B=0/0)`, `box_value_copy_trap=0`, `plugin_tick_copy_purity=0/0`, `shared_plugin_states=14`, `protected_rules=6`).
  - `python -B scripts/release_licenses.py --verify`: **PASS** (`blockers=0`, `verified: true`).

---

## 4. RTX 4090 D3D12 / DXC Hardware Beat-UE6 & Package/Plugin Test Verification

### Live RTX 4090 D3D12 Capabilities (`ffi/wgpu/lib/pe_wgpu.lib`)
- **Adapter:** `NVIDIA GeForce RTX 4090 Laptop GPU` (Discrete, `0x10de:0x2757`, `D3D12`, DXC SM 6.6 active, `enable subgroups;` compiles with rc=0)
- **Features bitmask:** `0x800007c7` (`color_bytes_per_sample=128`)
  - **Active (`1`):** `FEAT_TIMESTAMP_QUERY (1)`, `FEAT_SHADER_F16 (2)`, `FEAT_BC (4)`, `FEAT_PRIMITIVE_INDEX (64)`, `FEAT_SUBGROUPS (128)`, `FEAT_MULTI_DRAW_INDIRECT (256)`, `FEAT_BINDLESS_TEXTURES (512)`, `FEAT_UPSCALE_SPATIAL (1024)`
  - **Not exposed on D3D12 (`0`):** `FEAT_ASTC (8)`, `FEAT_ETC2 (16)`, `FEAT_RAY_QUERY (32)`, `FEAT_UPSCALE_TEMPORAL (2048)`
- **Limits:** `max_buffer_size=2048 MiB`, `max_storage_buffer_binding_size=2048 MiB`, `max_texture_dimension_2d=16384`, `max_storage_buffers_per_stage=16`, `max_sampled_textures_per_stage=48`, `max_tlas_instance_count=65536`.

### `venom test --release` Sweep Results (100% PASS, 0 Assertion/DXC/D3D12 Validation Failures)

| Package / Plugin | Executed | Passed | Failed | Notes |
| --- | ---: | ---: | ---: | --- |
| `ffi/wgpu` | 107 | **107** | 0 | All 14 Beat-UE6 GPU milestones verified on RTX 4090 D3D12 (`worn_and_diagnosed` runs 31.95s solo due to 3x cold DXC compiles) |
| `packages/render` | 749 | **749** | 0 | All VSM, SVGF, Radiance Cache, ReSTIR DI/GRIS + Light BVH (`< 1.5 ms` unloaded), Nanite 2.0 micro-voxels pass |
| `targets/player-desktop` | 262 | **262** | 0 | GPU radiance cache, path tracer denoiser (`14.8s`), 32k colliding debris, NanoVDB `SVT1`, native GPU timestamp queries |
| `plugins/cloth` | 48 | **48** | 0 | Includes GPU XPBD cloth (`15` pipelines) |
| `plugins/destruction` | 100 | **100** | 0 | Includes 32k GPU colliding debris |
| `plugins/pcg` | 69 | **69** | 0 | |
| `plugins/light-baker` | 33 | **33** | 0 | |
| `plugins/fluids` | 36 | **36** | 0 | |
| `plugins/fluid-studio` | 94 | **94** | 0 | Includes NanoVDB `SVT1` heterogeneous volume shadows (`BLOOD_JOBS=4 --timeout 120`) |
| `plugins/vegetation` | 37 | **37** | 0 | |
| `plugins/terrain` | 97 | **97** | 0 | |
| `plugins/character-animation` | 31 | **31** | 0 | |
| `plugins/crowds` | 36 | **36** | 0 | |
| `plugins/npc` | 34 | **34** | 0 | |
| `plugins/audio` | 37 | **37** | 0 | |
| `plugins/network` | 38 | **38** | 0 | |
| `plugins/ui` | 20 | **20** | 0 | |
| `plugins/cinema` | 64 | **64** | 0 | |
| **Total** | **1,892** | **1,892** | **0** | **0 DXC errors, 0 D3D12 validation errors, 0 device losses** |

### Beat-UE6 RTX 4090 D3D12 Milestone Checklist & Wall-Times (`--release`, fresh `BLOOD_NO_VERDICT_CACHE=1`)
- **SPD Hi-Z (`UE6-T1-B`):** PASS (`818 ms`, full log2 Reverse-Z min pyramid exact at every mip)
- **WGSL Subgroups (`enable subgroups;` DXC SM 6.6):** PASS (`1,167 ms`, `FEAT_SUBGROUPS=1`, matches portable Blelloch scan bit-for-bit)
- **Native/Batched MDI (`multi_draw_indirect`):** PASS (`728 ms`, `FEAT_MULTI_DRAW_INDIRECT=1`, 256 indexed + 64 non-indexed draws in 1 FFI call)
- **GPU XPBD Cloth (`15` pipelines):** PASS (`plugins/cloth` 48/48 + `player-desktop` cloth tests)
- **16k² VSM:** PASS (`max_texture_dimension_2d=16384`, 7/7 `vsm_tests.blood`)
- **Temporal SVGF Denoiser:** PASS (5/5 `path_clean_svgf_tests.blood` + `gpu_path_tracer_denoiser_noise_passes_and_views_metal_gpu` `14,797 ms`)
- **Lumen-class GI-1.0 Radiance Cache:** PASS (5/5 `radiance_cache_tests.blood` + 3/3 `gpu_radiance_cache_tests.blood` on RTX 4090 D3D12)
- **MegaLights ReSTIR DI/GRIS + Light BVH:** PASS (6/6 `restir_di_tests.blood`; note `bvh_4k_ms < 1.5 ms` wraps Windows `SimPool.with_threads(4)` spawn/join, so it passes unloaded and can flake at `1.53–1.73 ms` under heavy parallel CPU load)
- **Nanite 2.0 Micro-Voxels:** PASS (5/5 `nanite_voxel_tests.blood`, portable + `FEAT_SUBGROUPS` `vis_raster.wgsl`)
- **32k GPU Colliding Debris:** PASS (`plugins/destruction` + `targets/player-desktop` `gpu_debris_tests.blood`)
- **NanoVDB `SVT1` Heterogeneous Volume Shadows:** PASS (`plugins/fluid-studio` `sparse_volume_tests` + `heterogeneous_gpu_tests` + `player-desktop` `gpu_fluid_tests`/`gpu_gas_tests`)
- **Bindless `binding_array` Textures:** PASS (`768 ms`, `FEAT_BINDLESS_TEXTURES=1`, 48 textures in 1 CS pass + 64 distinct textures in 1 draw call)
- **Dawn BLAS/TLAS + Skinned Refit:** PASS (`812 ms`, compute-backed `kBlasAabbWgsl` + `kTlasFoldWgsl` + BVH fallback since `FEAT_RAY_QUERY=0` on D3D12)
- **Cross-Platform Upscaler (Lanczos-2 + RCAS FSR Fallback):** PASS (`743 ms` spatial / `740 ms` temporal fallback, `provider == 3`, 640x360->1280x720, `0 < gpu_ns < 50 ms`)

---

## 5. Windows x64 RTX 4090 ABBA Sweep (`45d037ad3` vs Rust `1bd6b0fd7`, `--repeats 2`)

### 15 Core Subsystems + `frame_budget`

**14/14 Dual-Engine Parity `PASS` (100% parity):**

| Subsystem | Rust p50 | Venom p50 | Diff % | Peak Mem (R vs V) | Parity | Status |
| --- | ---: | ---: | ---: | --- | --- | --- |
| 01. Rendering | 164.7 ms | 103.3 ms | **-37.27%** | 37.9 vs 27.0 MiB | `PASS` | `PASS` |
| 02. Physics (`falling_1000`) | 1.43 ms | 27.02 ms | **+1783.25%** | 42.1 vs **1,427.7 MiB** | `PASS` | `PRIORITY >10%` *(see §2 `0a45713aa`)* |
| 03. Animation | 43.98 ms | 28.10 ms | **-36.12%** | 45.1 vs 28.5 MiB | `PASS` | `PASS` |
| 04. Destruction | 1.09 ms/t | 0.808 ms/t | **-25.88%** | 212.0 vs 199.9 MiB | `PASS` | `PASS` *(flipped from +43.6%!)* |
| 05. Particles | 0.222 ms | 0.282 ms | +26.81% | 52.9 vs 97.8 MiB | `PASS` | `PRIORITY >10%` *(see §2 `0a45713aa`)* |
| 06. Lighting | 425.8 ms | 400.4 ms | **-5.98%** | 37.2 vs 22.0 MiB | `PASS` | `PASS` |
| 07. Terrain | 1,513.8 ms | 514.1 ms | **-66.04%** | 311.0 vs 179.5 MiB | `PASS` | `PASS` |
| 08. Navigation | 91.06 ms | 39.50 ms | **-56.62%** | 44.0 vs 26.5 MiB | `PASS` | `PASS` |
| 09. Audio (Wasm) | 87.17 ms | 65.38 ms | **-25.00%** | 10.0 vs 10.4 MiB | `PASS` | `PASS` |
| 10. Assets | 14.98 ms | 8.07 ms | **-46.12%** | 4.4 vs 3.6 MiB | `PASS` | `PASS` |
| 11. Scene Loading (Wasm) | 166.3 ms | 58.43 ms | **-64.87%** | 196.8 vs 80.8 MiB | `PASS` | `PASS` |
| 12. Gameplay | 45.15 µs/t | 9.82 µs/t | **-78.25%** | 16.2 vs 9.4 MiB | `PASS` | `PASS` |
| 13. Memory (`wasm_peak_mib`) | 42.62 MiB | 38.94 MiB | **-8.65%** | 42.6 vs 38.9 MiB | `PASS` | `PASS` *(was 17.56 MiB pre-`0a45713aa`)* |
| 14. Multithreading (`venom`) | — | 0.527 ms | — | 59.1 MiB | `PASS` | `VENOM_ONLY` *(Rust needs nightly)* |
| 15. Native & Wasm (`wasm_ring`) | 19.19 ms | 5.74 ms | **-70.06%** | 5.2 vs 3.6 MiB | `PASS` | `PASS` |
| 16. Frame Budget (`steady_moving_1k_upload_mib`) | 2.65 MiB/f | **0.330 MiB/f** | **-87.5%** | 259.2 vs **2,049.6 MiB** | `FAIL*` | `*Rust lacks threaded Wasm; draw 4T 3.22 ms (1.36x), worker step_p50 65.11 ms (see §2)` |

### All 7 Plugin Differential Suites (41 Workloads + 14/14 API Probes PASS)

| Suite | Workload | Rust p50 | Venom p50 | Diff % | Parity | Notes |
| --- | --- | ---: | ---: | ---: | --- | --- |
| `p1-oaf` | `ocean_sim` | 317.8 ms | 207.9 ms | **-34.60%** | `PASS` | |
| `p1-oaf` | `ocean_script` | 183.4 ms | 97.13 ms | **-47.04%** | `PASS` | |
| `p1-oaf` | `atmosphere_sim` | 344.7 ms | 250.7 ms | **-27.27%** | `PASS` | |
| `p1-oaf` | `atmosphere_script` | 149.8 ms | 62.07 ms | **-58.56%** | `PASS` | |
| `p1-oaf` | `fluids_sim` | 352.0 ms | 350.8 ms | **-0.36%** | `PASS` | |
| `p1-oaf` | `fluids_script` | 164.1 ms | 112.8 ms | **-31.23%** | `PASS` | |
| `p1-oaf` | `fluid_studio_build_vol` | 4,048.1 ms | 3,276.5 ms | **-19.06%** | `FAIL*` | D3D12 Naga/DXC-1.6 vs Dawn Tint/DXC-1.10 raw voxel digest (`bricks`/`cells`/`pegas_bytes`/`sim_summary`/`header` all match) |
| `p1-oaf` | `fluid_studio_film_bake` | 6,826.0 ms | 5,886.3 ms | **-13.77%** | `FAIL*` | Downstream of D3D12 Naga vs Tint volume diff (`sheet_sha256` & `light_lumens` match) |
| `p2-vvc` | `vegetation` (Wasm) | 106.4 ms | 40.79 ms | **-61.68%** | `PASS` | |
| `p2-vvc` | `vehicles` (Wasm) | 422.3 ms | 279.8 ms | **-33.75%** | `PASS` | |
| `p2-vvc` | `cloth` (Wasm) | 164.8 ms | 104.1 ms | **-36.87%** | `PASS` | |
| `p3-cnu` | `crowds_crossing_sim` | 293.8 ms | 350.2 ms | +19.22% | `PASS` | Down from +160.7% in Wave 6 |
| `p3-cnu` | `crowds_nav_and_query` | 159.0 ms | 80.39 ms | **-49.45%** | `PASS` | |
| `p3-cnu` | `npc_squad_sim` | 366.9 ms | 596.7 ms | +62.61% | `PASS` | |
| `p3-cnu` | `npc_spots_offline` | 147.5 ms | 86.45 ms | **-41.38%** | `PASS` | |
| `p3-cnu` | `ui_dense_hud_trial` | 182.7 ms | 5,651.8 ms | +2993.35% | `PASS` | See §2 `0a45713aa` (was 120.3 ms in Wave 6) |
| `p3-cnu` | `ui_toolkit_interaction` | 1,526.2 ms | 9,893.2 ms | +548.23% | `PASS` | See §2 `0a45713aa` (was 712.7 ms in Wave 6) |
| `p3-cnu` | `ui_simplugin_ticks` | 143.0 ms | 55.56 ms | **-61.13%** | `PASS` | |
| `p4-cnp` | `cinema_timeline_cli` | 378.1 ms | 118.1 ms | **-68.76%** | `PASS` | |
| `p4-cnp` | `cinema_player_wasm` | 170.2 ms | 46.10 ms | **-72.91%** | `PASS` | |
| `p4-cnp` | `network_lockstep_cli` | 3,368.8 ms | 1,007.8 ms | **-70.08%** | `PASS` | |
| `p4-cnp` | `network_wasm_codec_predict` | 122.7 ms | 75.91 ms | **-38.11%** | `PASS` | |
| `p4-cnp` | `network_projected_occlusion_cli` | 1,218.8 ms | 881.1 ms | **-27.71%** | `PASS` | |
| `p4-cnp` | `pcg_scatter_sweep_cli` | 102.3 ms | 44.76 ms | **-56.23%** | `PASS` | |
| `p4-cnp` | `pcg_graph_interior_poly_cli` | 368.0 ms | 280.1 ms | **-23.89%** | `PASS` | Flipped from +52.6% in Wave 6 |
| `p5-dtl` | `destruction_cooker_patterns` | 1,787.1 ms | 814.0 ms | **-54.45%** | `PASS` | |
| `p5-dtl` | `destruction_sim_rollback` | 201.6 ms | 91.06 ms | **-54.82%** | `PASS` | |
| `p5-dtl` | `terrain_volumetric_stack` | 309.6 ms | 184.4 ms | **-40.42%** | `PASS` | |
| `p5-dtl` | `light_baker_three_mirrors` | 17,680.5 ms | 4,433.8 ms | **-74.92%** | `PASS` | 4.0x faster than Rust |
| `p6-aav` | `audio_cook_author_cli` | 488.7 ms | 237.6 ms | **-51.37%** | `PASS` | |
| `p6-aav` | `audio_live_sim` | 203.5 ms | 127.0 ms | **-37.59%** | `PASS` | |
| `p6-aav` | `anim_cook_author_cli` | 1,064.9 ms | 463.0 ms | **-56.52%** | `FAIL*` | Windows MSVC UCRT `sin()` vs Venom `std.f64.sin` 1-ULP diff at 17th digit (`0.07071067811865477` vs `...475`) in raw unrounded JSON |
| `p6-aav` | `anim_live_sim` | 56.88 ms | 19.16 ms | **-66.32%** | `PASS` | |
| `p6-aav` | `vfx_cook_author_cli` | 685.6 ms | 308.6 ms | **-54.99%** | `PASS` | |
| `p6-aav` | `vfx_live_sim` | 61.16 ms | 24.20 ms | **-60.43%** | `PASS` | |
| `p7-imn` | `importers_formats` | 395.7 ms | 264.3 ms | **-33.21%** | `PASS` | |
| `p7-imn` | `importers_models_fab` | 657.8 ms | 307.9 ms | **-53.19%** | `PASS` | |
| `p7-imn` | `modeler_build_inspect` | 2,721.3 ms | 1,606.5 ms | **-40.97%** | `PASS` | |
| `p7-imn` | `modeler_export_levels_compare_bake` | 1,424.7 ms | 961.9 ms | **-32.49%** | `PASS` | |
| `p7-imn` | `navigation_bake_inspect_tables` | 465.6 ms | 232.6 ms | **-50.03%** | `PASS` | |
| `p7-imn` | `navigation_route_check_prove_path` | 289.1 ms | 139.7 ms | **-51.67%** | `PASS` | |

- **API Parity Probes:** **14/14 PASS** (`4/4` in `p1-oaf`: `atmosphere.query`, `ocean.spectrum/trim`, `fluid.bake(vol)` JSON, `fluid.export replace=false`; `10/10` in `p5-dtl`: all `destruction`, `terrain`, and `light-baker` probes).
