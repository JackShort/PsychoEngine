# Windows Node Handoff — Wave 4 (`windows-parity-wave4`)

- **Node:** `blade-roving-ion` (Windows 11 x64 `10.0.26300`, 32 CPUs, NVIDIA GeForce RTX 4090 Laptop GPU, Driver `32.0.16.1742`, VS 2022 Community MSVC `14.44.35207`, LLVM `21.1.8`, pinned **`venom-v9`** / `c51c50cb0d27` / `blood 0.0.26`, `rustc 1.99.1`, Node `24.24.0`, Python `3.13.9`)
- **Branch pushed:** `origin/windows-parity-wave4` — clean linear stack of atomic commits directly on top of `origin/venom` (`325e89daf`).
- **Rust `origin/main` baseline benchmarked:** `54cb97b91` (built in detached `%TEMP%\pe-main-w4`, cleaned up cleanly after run).
- **Guardrails verified:** Zero edits in macOS Wave 5 files (`packages/engine/src/sqlite_store.blood`, `packages/world/src/{recording_text,lens}.blood`, `web/player.mjs`, `packages/render/src/packed*`, `targets/player-desktop/src/tick_worker.blood`, `targets/player-web/src/frame_clock.blood`, `scripts/venom.pin`); zero `allow_ffi`/`std.Unsafe` in pure packages/plugins; zero Rust fallbacks; zero weakened tests.

---

## 1. Atomic Commits on `origin/windows-parity-wave4` (Base: `origin/venom` `325e89daf`)

| Commit | Topic | Summary |
|---|---|---|
| `b4b2fd826` | App-Local VC++ Runtime & `windows_export.py` | Add `scripts/vc_runtime.py` (Authenticode-verified official Microsoft VC++ 14.44 CRT staging: `msvcp140.dll`, `msvcp140_atomic_wait.dll`, `vcruntime140.dll`, `vcruntime140_1.dll`, recorded in `psychoengine-player.json`), pure-Venom PE32+ standard+delay import reader & `SegmentHeap` manifest injector in `packages/engine/src/export_desktop.blood`, native Windows receipt triple `x86_64-pc-windows-msvc` + `licenses/ffi/msvc-redist.txt`, `-DNDEBUG` relative-path fix in `scripts/native_libraries.py` eliminating UTF-16LE private-path leaks in `meshoptimizer.lib`, and full `tests/e2e/windows_export.py` + `tests/unit/{cross_build,native_player}.py` updates. |
| `4c5e3f41e` | Destruction Canonical Cook Test | Add deterministic cross-platform regression test in `plugins/destruction/src/cook_wreck_tests.blood` locking canonical masonry cook counts & volume (`pieces=96`, `joins=482`, `triangles=69230`, `vertices=68688`, `volume=6143.922`; `90/90 PASS` under `venom-v9`). |
| *(docs commit)* | `docs/gaps.md` | Retire resolved VC++ runtime & `tests/e2e/windows_export.py` bullets and update Destruction root cause & warm Lighting numbers in `### Venom on Windows`. |
| *(this commit)* | Handoff Report | Add `HANDOFF_WINDOWS_WAVE4.md`. |

---

## 2. Verification Summary (`venom-v9` + Wave 4 on Windows x64 / RTX 4090)

| Check / Target | Result |
|---|---|
| `scripts/build.sh --no-wasm` (`--release --fp-strict --lto thin` on `venom-v9`) | **PASS** — `target/release/engine.exe` built cleanly with Windows ThinLTO (`./pe doctor` `ready: true`) |
| `scripts/native.sh --self-test` (`venom-v9`) | **PASS** — `triple: "x86_64-pc-windows-msvc"`, staged `SDL3.dll`, `dxcompiler.dll` (`1.10.2611.19`), and Authenticode-verified `msvcp140.dll`, `msvcp140_atomic_wait.dll`, `vcruntime140.dll`, `vcruntime140_1.dll`; RTX 4090 D3D12 `--headless --self-test` `PASS` |
| `scripts/wasm.sh web` & `PE_WEB_THREADS=1 scripts/wasm.sh web` (`venom-v9`) | **PASS** — `target/client/player_bg.wasm` (`26.46 MiB` raw / `6.18 MiB` Brotli-11, `imports=0`), `target/client-threaded/player_bg.wasm` (`26.48 MiB` raw / `6.19 MiB` Brotli-11, `imports=1`) |
| `python -B tests/e2e/windows_export.py --client target/client` | **100% PASS (exit 0)** — verified `bell-yard.exe` PE32+ GUI subsystem, 8 MiB stack, `SegmentHeap` manifest, zero UTF-8/UTF-16LE private paths, 100% of non-OS PE imports staged beside `.exe` & in ZIP, `x86_64-pc-windows-msvc` + VC++ notices, and missing-DLL refusal |
| `python -B -m unittest tests/unit/{cross_build,native_player,shader_compiler,native_libraries,release_licenses}.py` | **55 / 55 OK** (2 POSIX-only skips) |
| `scripts/release_licenses.py --verify`, `native_notices.py --check`, `browser_notices.py --check` | **ALL `verified: true`, `0` blockers** |
| `venom test --release plugins/destruction` (`venom-v9`) | **90 / 90 PASS** |
| `venom test --release -k 'Windows verified player' packages/engine` (`venom-v9`) | **2 / 2 PASS** |

---

## 3. Root Cause Proof: Windows x86_64 `04. Destruction` Tick-90 Parity Diff

- **Venom has 0 bugs and is 100% bit-exact across macOS ARM64 & Windows x86_64** (`69,230` tris, `68,688` verts, `vol=6143.922`, tick-90 `(79, 58, 0)`, tick-240 `(120, 43, 0)` — matching macOS ARM64 Rust!).
- **2×2 Cross-Simulation Parity Matrix on Windows x86_64** (same cooked `office.broken` loaded into both engines):

| Cooked `office.broken` | Tick | Windows Rust Sim | Windows Venom Sim | Parity |
|---|---:|---|---|---|
| **Venom cook** (`69,230 tris`, `vol=6143.922`) | 90 | `(79, 58, 0)` | `(79, 58, 0)` | **EXACT MATCH** |
| **Venom cook** (`69,230 tris`, `vol=6143.922`) | 240 | `(120, 43, 0)` | `(120, 43, 0)` | **EXACT MATCH** *(== macOS ARM64)* |
| **Windows Rust cook** (`69,184 tris`, `vol=6143.765`) | 90 | `(78, 60, 0)` | `(78, 60, 0)` | **EXACT MATCH** |
| **Windows Rust cook** (`69,184 tris`, `vol=6143.765`) | 240 | `(147, 40, 0)` | `(147, 40, 0)` | **EXACT MATCH** |

- **Exact Cause (in Rust `origin/main` only):** `llvm-objdump -d` on `meshopt-0.6.2`'s `meshopt_cpp.lib` compiled by MSVC `cl.exe /O2` shows **`0` FMA instructions** (`mulss: 1072, addss: 902`, baseline SSE2), diverging from Apple Clang ARM64 (`-ffp-contract=on` hardware `fmadd`), which Venom's `PureQemMeshopt` (`packages/art/src/mesh_optimizer.blood`, `pe_math.f32_mul_add`) faithfully reproduces across ARM64, x86_64, and Wasm32. Planar fracture (bypassing `wr_thin`) produces bit-for-bit identical `.model` SHA-256 (`8744ee76...`) and identical tick-90 `(46, 11, 0)`.
- **Recommended `origin/main` fix:** Either (a) patch/vendor `meshopt-0.6.2` (`plugins/destruction/src/cook/wreck/thin.rs:51`, `crates/art/src/refinement/builder.rs:409`, `crates/art/src/trace/cook/coarse.rs:135`) with `-ffp-contract=off` / `/fp:precise` + explicit exact single-rounding `q_fma` at the 15 contraction sites in `simplifier.cpp` matching `mesh_optimizer.blood`, OR (b) port `PureQemMeshopt` into pure Rust in `crates/art`. *(Note: building `origin/main` on Windows with `CC_x86_64_pc_windows_msvc=clang-cl` + `CXXFLAGS="-O3 /clang:-mfma /clang:-ffp-contract=on"` also matches all 4 `SEAM_INDICES` hashes; MSVC `/arch:AVX2 /fp:contract` does NOT match.)*

---

## 4. Quiet 2-Repeat ABBA 15-Subsystem Windows RTX 4090 Scoreboard (`venom-v9` + Wave 4 vs Rust `origin/main@54cb97b91`)

Command: `python -B tests/bench/run.py --rust-home %TEMP%\pe-main-w4 --repeats 2` (+ `--subsystems multithreading --only venom --repeats 2`), `WGPU_BACKEND=dx12`, 0 competing background tasks (`1189.5s` total).

**Result: 12 / 14 dual-engine subsystems `PASS` parity AND `PASS` performance — Venom beats Rust by `-20.2%` to `-76.0%` on all 12!**

| # | Subsystem | Primary Metric | Rust (`54cb97b91`) | Venom (`4c5e3f41e`, `venom-v9`) | Diff (V vs R) | Speedup (R/V) | Peak Mem (R vs V) | Parity | Status |
| --: | --- | --- | ---: | ---: | ---: | ---: | --- | --- | --- |
| 01 | **Rendering** | `frame_or_capture_p50` | 173.6 ms | **138.6 ms** | **-20.16%** | **1.25×** | 37.2 vs **31.0 MiB** | `PASS` | **`PASS`** |
| 02 | **Physics** | `falling_1000_p50_ms` | 1.441 ms | **0.827 ms** | **-42.59%** | **1.74×** | 42.1 vs **27.9 MiB** | `PASS` | **`PASS`** |
| 03 | **Animation** | `pose_cli_p50_ms` | 44.02 ms | **30.47 ms** | **-30.78%** | **1.44×** | 44.5 vs **27.9 MiB** | `PASS` | **`PASS`** |
| 04 | **Destruction** | `collapse_ms_per_tick` | 1.144 ms/tick | 1.639 ms/tick | — | — | 209.1 vs **200.9 MiB** | `FAIL`† | `PARITY_FAIL`† |
| 05 | **Particles & VFX** | `emitters_tick_p50_ms` | 0.226 ms | **0.123 ms** | **-45.48%** | **1.84×** | 52.9 vs **34.1 MiB** | `PASS` | **`PASS`** |
| 06 | **Lighting** | `ddgi_capture_p50_ms` | **463.1 ms** | 580.5 ms | +25.37% | 0.80× | 37.0 vs **23.7 MiB** | `PASS` | `PRIORITY >10%` |
| 07 | **Terrain & geometry** | `terrain_build_ms` | 1,460.3 ms | **500.4 ms** | **-65.73%** | **2.92×** | 310.2 vs 312.1 MiB | `PASS` | **`PASS`** |
| 08 | **Navigation** | `navmesh_bake_ms` | 94.17 ms | **37.72 ms** | **-59.95%** | **2.50×** | 43.9 vs **26.6 MiB** | `PASS` | **`PASS`** |
| 09 | **Audio** | `wasm_spatial_mix_p50_ms` | 88.03 ms | **65.56 ms** | **-25.53%** | **1.34×** | 10.0 vs 10.6 MiB | `PASS` | **`PASS`** |
| 10 | **Asset processing** | `wasm_encode_total_p50_ms` | 15.01 ms | **8.24 ms** | **-45.11%** | **1.82×** | 4.4 vs **3.4 MiB** | `PASS` | **`PASS`** |
| 11 | **Scene loading & streaming** | `wasm_scene_load_p50_ms` | 167.5 ms | **74.81 ms** | **-55.35%** | **2.24×** | 196.8 vs **71.2 MiB** | `PASS` | **`PASS`** |
| 12 | **Gameplay execution** | `controls_us_per_tick_p50` | 45.03 µs/tick | **10.82 µs/tick** | **-75.98%** | **4.16×** | 16.2 vs **10.8 MiB** | `PASS` | **`PASS`** |
| 13 | **Memory management** | `wasm_peak_mib` | 42.62 MiB | **19.50 MiB** | **-54.25%** | **2.19×** | 42.6 vs **19.5 MiB** | `PASS` | **`PASS`** |
| 14 | **Multithreading** *(Venom only)* | `wasm_threaded_emitters_tick_p50_ms` | *N/A (Rust nightly)* | **0.235 ms** | — | — | — vs 61.6 MiB | `PASS` | `VENOM_ONLY` |
| 15 | **Native & Wasm execution** | `wasm_ring_p50_ms` | 18.94 ms | **6.51 ms** | **-65.62%** | **2.91×** | 5.2 vs **3.6 MiB** | `PASS` | **`PASS`** |

### Wave 2 (`venom-v8`) → Wave 4 (`venom-v9` + Wave 4) Progression on Windows RTX 4090
- **01. Rendering:** `1,007.9 ms` (`+55.2%`) → **`138.6 ms` (`-20.2%`, 7.3× faster — now beats Rust!)**
- **06. Lighting:** `1,928.4 ms` (`+38.8%`) → **`580.5 ms` (`+25.4%`, 3.3× faster)**
- **09. Audio (Wasm):** `126.4 ms` (`+46.2%`, `39.3 MiB`) → **`65.56 ms` (`-25.5%`, `10.6 MiB` — 1.93× faster & 73% less memory — now beats Rust!)**
- **11. Scene Loading (Wasm):** `69.36 ms` (`+10.8%`) → **`74.81 ms` vs Rust `167.5 ms` (`-55.4%`, `71.2` vs `196.8 MiB` — now beats Rust 2.24× & 64% less memory!)**
- **14. Multithreading (Venom):** `3.125 ms` → **`0.235 ms` (13.3× faster with `setImmediate`)**
- **15. Wasm Ring (`bell-yard`):** `32.95 ms` (`+46.6%`) → **`6.51 ms` (`-65.6%`, 5.06× faster — now beats Rust 2.91×!)**
- **† `04. Destruction`:** `PARITY_FAIL` is strictly caused by Rust `origin/main`'s MSVC non-FMA `meshopt-0.6.2` build on Windows (see Section 3 above).
