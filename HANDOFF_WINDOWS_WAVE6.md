# Windows Wave 6 Handoff (`origin/windows-parity-wave6`)

- **Host:** Windows 11 x64 (`10.0.26300`), 32 CPUs, NVIDIA GeForce RTX 4090 Laptop GPU (`WGPU_BACKEND=dx12`), MSVC `14.44.35207`, LLVM `21.1.8`, Python `3.13.9`, Node `24.24.0`
- **Base:** `origin/venom` at `5a9d91742` (`venom-v11` / `e69a1963fe35`)
- **Rust Reference:** `origin/main` at `86c3e6da4` (includes pure-Rust QEM FMA commit `a0dd840c8` and `sequence` shot.actors `86c3e6da4`; built cleanly in an isolated worktree and removed after benchmarking)

## 1. Commits Pushed to `origin/windows-parity-wave6`

1. `eab75c19a` — `pe: JSON-escape preview root paths on Windows in errands and job_worker`
   - **Root cause:** `targets/pe/src/errands.blood:3266` and `targets/pe/src/job_worker.blood:{1073,1345}` rewrote `".engine/previews/` via `out.replace("\".engine/previews/", "\"${root}/.engine/previews/")`, injecting raw unescaped Windows backslashes (`C:\Users\...`) directly into JSON strings.
   - **Impact:** Caused `fluid.bake` film bakes to fail on Windows with `invalid_request: malformed JSON payload`, and caused detached `fluid.build` jobs to write unparseable `done.json` so `job.wait` stayed `"queued"` until timing out after 300s.
   - **Fix:** Added `resolve_preview_paths_json(move out: str, root: str) -> str` using `std.json.encode("${root}/.engine/previews/")` (preserving byte-exact output on macOS/Linux while validly escaping Windows paths) + permanent regression test `resolve_preview_paths_json escapes Windows backslash roots as valid JSON` (`1/1 PASS`).
   - *(Note for `W8-S1` owning `targets/pe/src/cli.blood`: line 3569 also interpolates `"dir":"${dir}"` unescaped in `cli.blood` — intentionally untouched per Wave 6 guardrails.)*
2. `13c7903d4` — `bench: use cross-platform default paths in cinema_network_pcg.py`
   - Replaced hardcoded `/Users/aster/Documents/PsychoEngine` and `/tmp/bench-plugins-p4` CLI defaults in `tests/bench/plugins/cinema_network_pcg.py` with `ROOT`, `DEFAULT_RUST_HOME`, `None`, and `Path(tempfile.gettempdir()) / "bench-plugins-p4"` so the suite runs out of the box on Windows.

Zero edits in forbidden `plugins/{destruction,terrain,light-baker,audio,character-animation,vfx,importers,modeler,navigation}`, `targets/pe/src/cli.blood`, `scripts/link_game.py`, or `scripts/venom.pin`.

---

## 2. `venom-v11` Windows x64 Bootstrap & Release Build Sizes

- **Bootstrap:** Cloned `JackShort/venom@e69a1963fe35878c44dcaf042d687427f060c183`, self-hosted on Windows x64 via `venom-v10` (`seed.json` = `v0.0.26`) + LLVM `21.1.8` in `674.56s` (~11m 15s).
- **Toolchain installed at `~/.blood/toolchains/venom-v11/`:**
  - `venom.exe`: `52,953,088 B` (`50.50 MiB`), `--version`: `blood 0.0.26 (#d2922337, store vintage #3f21228b)`
  - `std-store/`: `403` sealed stdlib sources (`sysroot.k2` `9,905 B`), `compiler` = `e69a1963fe35`
  - `sh scripts/get-venom.sh`: `ok: .../venom-v11 is there already`
- **`venom check --all-errors packages/ plugins/ ffi/ targets/`:** **PASS** (`ok: check`, 2m 08s)
- **Release Target Sizes (`venom-v11`, ThinLTO):**

| Artifact | Raw Size | Compressed / Notes |
| --- | ---: | --- |
| `target/release/engine.exe` | `77,824,000 B` (`74.22 MiB`) | `./pe doctor` `ready: true`, 22 plugins / 267 plugin commands |
| `target/native/psychoengine-player.exe` | `48,867,328 B` (`46.60 MiB`) | `x86_64-pc-windows-msvc`, VC++ CRT `14.44.35112` + DXC `1.10.2611.19` + `SDL3.dll` |
| `target/native/authoring/psychoengine-player.exe` | `50,871,296 B` (`48.51 MiB`) | Authoring GPU worker (`--fluid-worker`, `--preview-worker`) |
| `target/client/player_bg.wasm` | `26,455,264 B` (`25.23 MiB`) | `6,480,509 B` (`6.18 MiB`) Brotli-11, `imports=0`, `name_sections=0` (vs Rust `31.52 MiB`) |
| `target/client-threaded/player_bg.wasm` | `26,461,133 B` (`25.24 MiB`) | `6,482,867 B` (`6.18 MiB`) Brotli-11, `imports=1` (`env.memory`), `name_sections=0` |

---

## 3. Windows Wave 6 Feature Verification, Guards & Hot-Reload Timings

| Check | Result | Details |
| --- | --- | --- |
| `scripts/native.sh --self-test` (RTX 4090 D3D12) | **PASS** | `metal_validation_errors=0`, `selfTest: true` |
| `scripts/check-perf-guards.py --strict-plugins` | **5/5 PASS** | `errors=0`, `targets(warn=0, rfl=0/0, lcs>=104B=0/0)`, `box_value_copy_trap: 0`, `plugin_tick_copy_purity: 0/0`, `protected_rules=6` |
| `scripts/release_licenses.py --verify` | **PASS** | `blockers=0`, `verified: true` |
| `tests/e2e/windows_export.py --client target/client` | **PASS** | Exit 0 (55s), VC++ runtime + `SDL3.dll` staging verified |
| `node --test tests/e2e/gpu-submit-thread.test.mjs tests/unit/*.test.mjs` | **241/241 PASS** | 11.9s |
| `node --test tests/e2e/wasm-threaded-allocator.test.mjs tests/e2e/wasm-threaded-dispatch.test.mjs` | **8/8 PASS** | 6/6 `#11388` TLSF allocator + 2/2 dispatch (22.7s) |
| `venom test --release packages/pe-script packages/pe-menu` | **34/34 PASS** | Zero Windows DLL locking issues (content-addressed BLAKE3 `.dll` + `LoadLibraryW` + `--rt-prefix`) |
| `venom test --release targets/player-desktop -k live_program` | **4/4 PASS** | Uncached warm reload timings: **game `v1 -> v2`: `769 ms`**, **menu `v1 -> v2`: `658 ms`** |
| `venom test --release packages/render -k "upload "` | **8/8 PASS** | All 3 `upload_budget_tests` + 5 dirty upload tests |
| `venom test --release targets/player-desktop -k "native time queries"` | **1/1 PASS** | RTX 4090 D3D12 native GPU timestamp queries |
| `noFog` (`ffi/wgpu`, `packages/render`, `packages/world`) | **4/4 PASS** | `out of the fog`, `a mesh with a game`, `NO_FOG`, `noFog` |
| `targets/pe -k resolve_preview_paths_json` | **1/1 PASS** | Windows backslash + POSIX root preview JSON escaping |

### `frame_budget` Guard (`tests/bench/run.py --guards`)

- **Upload byte attribution (Venom, 24,265 entities / 1,000 moving units):**
  - Cold frame 0: `14.560 MiB`
  - Steady still (fixed camera): `1.057 MiB/f`
  - Steady static (camera pan): `1.198 MiB/f` (`6.6` writes/f, draw CPU p50 `3.98 ms`)
  - Steady moving (1,000 units): **`2.052 MiB/f`** (`16.1` writes/f, draw CPU p50 `5.30 ms`, vs Rust `2.57 MiB/f` reported)
- **Live `draw()` CPU prepare scaling (`1T -> 4T`):** `5.252 ms -> 4.516 ms` p50 (`1.16x`), `5.479 ms -> 4.445 ms` mean (`1.23x`, `183.4` helped chunks/frame)
- **Worker sim step latency (1,800 ticks):** Venom `step_p50 = 0.926 ms` (p95 `1.143 ms`, p99 `1.339 ms`, checkpoint max `1.477 ms`, spike ratio `1.45x`) vs Rust `1.833 ms` p50 (`-49.5%`); `worker_step_digest` and `worker_step_ledger_sha256` match Rust bit-exact.
- **Note on `PARITY_FAIL` status in dual-engine mode:** Stable Windows Rust lacks `target/client-threaded` (requires nightly `-Zbuild-std`), so Rust omits headless Node upload attribution and 1T/4T prepare digests (`rust=None` for `moving_city_digest` and `prepare_1t_4t_digest`).

---

## 4. RTX 4090 15-Subsystem ABBA Benchmark (`venom-v11` vs Rust `86c3e6da4`, `--repeats 2`)

**14/14 Dual-Engine Parity `PASS` (100% bit-exact parity on Windows x86_64 + RTX 4090 D3D12, including `04. Destruction`)**, with **13/14 beating Rust by `-11.20%` to `-77.39%`**.

| Subsystem | Rust p50 | Venom p50 | Diff % | Peak Mem (R vs V) | Parity | Status |
| --- | ---: | ---: | ---: | --- | --- | --- |
| 01. Rendering (`frame_or_capture_p50`) | 164.1 ms | 103.6 ms | **-36.84%** | 37.5 vs 26.9 MiB | `PASS` | `PASS` |
| 02. Physics (`falling_1000_p50_ms`) | 1.45 ms | 0.762 ms | **-47.53%** | 42.1 vs 21.3 MiB | `PASS` | `PASS` |
| 03. Animation (`pose_cli_p50_ms`) | 43.66 ms | 26.85 ms | **-38.50%** | 44.8 vs 28.7 MiB | `PASS` | `PASS` |
| 04. Destruction (`collapse_ms_per_tick`) | 1.12 ms/tick | 1.61 ms/tick | +43.55% | 210.3 vs 201.2 MiB | `PASS` | `PRIORITY >10%` *(owned by macOS `W7-D1..D3`)* |
| 05. Particles (`emitters_tick_p50_ms`) | 0.225 ms | 0.124 ms | **-44.74%** | 52.9 vs 29.6 MiB | `PASS` | `PASS` |
| 06. Lighting (`ddgi_capture_p50_ms`) | 419.0 ms | 372.1 ms | **-11.20%** | 37.0 vs 22.0 MiB | `PASS` | `PASS` |
| 07. Terrain (`terrain_build_ms`) | 1,611.7 ms | 463.3 ms | **-71.25%** | 310.7 vs 179.6 MiB | `PASS` | `PASS` |
| 08. Navigation (`navmesh_bake_ms`) | 87.56 ms | 34.79 ms | **-60.27%** | 43.8 vs 26.2 MiB | `PASS` | `PASS` |
| 09. Audio (`wasm_spatial_mix_p50_ms`) | 87.42 ms | 65.49 ms | **-25.09%** | 10.0 vs 10.2 MiB | `PASS` | `PASS` |
| 10. Assets (`wasm_encode_total_p50_ms`) | 14.95 ms | 8.10 ms | **-45.85%** | 4.4 vs 3.4 MiB | `PASS` | `PASS` |
| 11. Scene Loading (`wasm_scene_load_p50_ms`) | 166.1 ms | 54.50 ms | **-67.20%** | 196.8 vs 71.2 MiB | `PASS` | `PASS` |
| 12. Gameplay (`controls_us_per_tick_p50`) | 45.95 µs/tick | 10.39 µs/tick | **-77.39%** | 16.2 vs 10.0 MiB | `PASS` | `PASS` |
| 13. Memory (`wasm_peak_mib`) | 42.62 MiB | 17.56 MiB | **-58.80%** | 42.6 vs 17.6 MiB | `PASS` | `PASS` *(`#11388` TLSF: 19.50 -> 17.56 MiB)* |
| 14. Multithreading (`wasm_threaded_emitters_tick_p50_ms`) | — | 0.226 ms | — | 51.4 MiB (Venom) | `PASS` | `VENOM_ONLY` *(Rust needs nightly)* |
| 15. Native & Wasm (`wasm_ring_p50_ms`) | 18.69 ms | 5.72 ms | **-69.37%** | 5.2 vs 3.5 MiB | `PASS` | `PASS` |

---

## 5. Wave 7 4-Plugin Differential Suites (`--repeats 2`, RTX 4090)

### Suite 1: `ocean_atmosphere_fluids.py` (Post-`eab75c19a` Windows Fix)

| Plugin | Workload | Rust p50 | Venom p50 | Diff % | Peak RSS (R vs V) | Parity | Notes |
| --- | --- | ---: | ---: | ---: | --- | --- | --- |
| `ocean` | `ocean_sim` | 324.7 ms | 323.6 ms | **-0.35%** | 38.7 vs 18.6 MiB | `PASS` | |
| `ocean` | `ocean_script` | 184.3 ms | 130.5 ms | **-29.17%** | 37.6 vs 19.3 MiB | `PASS` | |
| `atmosphere` | `atmosphere_sim` | 354.5 ms | 240.5 ms | **-32.15%** | 36.0 vs 16.9 MiB | `PASS` | |
| `atmosphere` | `atmosphere_script` | 152.9 ms | 59.69 ms | **-60.97%** | 35.1 vs 17.7 MiB | `PASS` | |
| `fluids` | `fluids_sim` | 355.8 ms | 282.7 ms | **-20.56%** | 39.0 vs 21.3 MiB | `PASS` | |
| `fluids` | `fluids_script` | 168.0 ms | 102.0 ms | **-39.24%** | 37.2 vs 19.5 MiB | `PASS` | |
| `fluid-studio` | `fluid_studio_build_vol` | 4,014.9 ms | 3,132.7 ms | **-21.97%** | 93.7 vs 14.8 MiB | `FAIL*` | `bricks=1319`, `cells=675328`, `pegas_bytes=39741`, `sim_summary`, `pegas001_header` all match; GPU `took`: `216.7` vs `366.0 ms` (`-40.8%`). Raw `sim_volume_digest`/`pegas001_voxels` differ from D3D12 Naga/DXC-1.6 vs Dawn Tint/DXC-1.10 shader codegen. |
| `fluid-studio` | `fluid_studio_film_bake` | 6,821.6 ms | 5,826.0 ms | **-14.59%** | 93.4 vs 20.1 MiB | `FAIL*` | `sheet_sha256` & `light_lumens` match; warm CPU re-bake `986.8` vs `1,959.2 ms` (`-49.6%`). Downstream of D3D12 Naga vs Tint volume diff (`mat1_bytes`: `350860` vs `350835`). |

API Parity Probes: `ocean.spectrum & ocean.trim` **PASS**, `fluid.bake(vol)` valid JSON **PASS**, `fluid.export replace=false` **PASS**, `atmosphere.query` live run inspection `PARITY_FAIL` (known `plugins/atmosphere/src/author.blood` ignores `run`).

### Suite 2: `vegetation_vehicles_cloth.py`

| Plugin | Workload (Wasm) | Rust p50 | Venom p50 | Diff % | Peak RSS (R vs V) | Parity | Notes |
| --- | --- | ---: | ---: | ---: | --- | --- | --- |
| `vegetation` | Ecology, Stands, Canopies & Trampling | 106.6 ms | 41.50 ms | **-61.0%** | 40.7 vs 20.9 MiB | `FAIL` | Pre-existing `PEVG` snapshot config JSON format diff (`plugins/vegetation/src/sim.blood:2233`); live ecology outputs match 100% |
| `vehicles` | Multi-Surface Fleet, Drive, Ground & Parts | 425.6 ms | 281.7 ms | **-33.82%** | 39.0 vs 20.6 MiB | `PASS` | Bit-exact parity |
| `cloth` | Multi-Panel, Indexed Sheets, Garments & Colliders | 165.6 ms | 105.7 ms | **-36.16%** | 39.9 vs 19.8 MiB | `PASS` | Bit-exact parity |

### Suite 3: `crowds_npc_ui.py`

| Plugin | Workload | Rust p50 | Venom p50 | Diff % | Peak RSS (R vs V) | Parity |
| --- | --- | ---: | ---: | ---: | --- | --- |
| `crowds` | 300-Agent Crossing + Obstacles + 400 Streams (240t) | 291.1 ms | 759.0 ms | +160.73% | 49.2 vs 31.5 MiB | `PASS` |
| `crowds` | Cooker + Navmesh Coupling (60a/120t) + `crowds.query` | 163.5 ms | 166.5 ms | +1.86% | 41.3 vs 26.6 MiB | `PASS` |
| `npc` | 48-NPC Squad Perception + Policy + Facts/Claims + Spots (180t) | 368.0 ms | 637.0 ms | +73.08% | 67.6 vs 45.8 MiB | `PASS` |
| `npc` | Offline `npc.spots` Tactical Queries | 146.0 ms | 83.69 ms | **-42.67%** | 30.1 vs 18.8 MiB | `PASS` |
| `ui` | Dense 110-Node Reactive HUD+Menu (`ui.test`, 120 events) | 187.1 ms | 120.3 ms | **-35.71%** | 44.8 vs 22.3 MiB | `PASS` |
| `ui` | `toolkit.ui` Multi-Modal Interaction | 1,511.2 ms | 712.7 ms | **-52.84%** | 36.0 vs 17.9 MiB | `PASS` |
| `ui` | Active `UiPlugin` Runtime Tick Loop (120-node, 600t) | 139.7 ms | 53.49 ms | **-61.71%** | 34.6 vs 17.6 MiB | `PASS` |

### Suite 4: `cinema_network_pcg.py` (Post-`13c7903d4` Cross-Platform Fix)

| Plugin | Workload | Rust p50 | Venom p50 | Diff % | Peak RSS (R vs V) | Parity | Notes |
| --- | --- | ---: | ---: | ---: | --- | --- | --- |
| `cinema` | CLI Multi-Shot Timeline (360f) | 383.6 ms | 115.0 ms | **-70.02%** | 44.1 vs 52.9 MiB | `PASS` | |
| `cinema` | Wasm Game `SequencePlayer` (360f+seek) | 166.7 ms | 48.29 ms | **-71.0%** | 5.4 vs 3.4 MiB | `FAIL` | `s3_follow_actors_f32` mismatch (`rust=a63f8237...` vs `venom=4d520783...`; seek scrub `-87.8%`) |
| `network` | CLI Lockstep + Physics + Lag-Comp (240t) | 3,221.1 ms | 1,032.9 ms | **-67.93%** | 58.1 vs 21.7 MiB | `PASS` | |
| `network` | Wasm `NetPredict` + `NetFrames` + `0xB1 NetReplica` | 119.4 ms | 72.33 ms | **-39.45%** | 4.6 vs 3.2 MiB | `PASS` | |
| `network` | Projected Relevancy, Occlusion & Jitter Channel | 1,249.3 ms | 859.7 ms | **-31.18%** | 63.5 vs 18.6 MiB | `PASS` | |
| `pcg` | Terrain Scatter (6,000 slots) + Multi-LOD Sweep | 100.8 ms | 43.79 ms | **-56.56%** | 33.5 vs 17.7 MiB | `PASS` | |
| `pcg` | 6-Node Graph (1,000 inst) + Interior + Polygon | 369.9 ms | 564.5 ms | +52.58% | 116.9 vs 103.9 MiB | `PASS` | |
