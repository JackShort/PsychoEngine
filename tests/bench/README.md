# PsychoEngine 15-Subsystem Performance Parity Benchmark Suite

A permanent, reproducible cross-engine benchmark suite comparing **Rust (`origin/main`)** against **Venom (`origin/venom`)** across **native CLI**, **desktop player**, and **WebAssembly** execution under the Performance Parity Charter.

---

## Quick Start

```sh
# 1. List all 15 charter subsystems, primary metrics, and reused drivers
python3 -B tests/bench/run.py --list

# 2. Dry-run prerequisite & schedule validation (zero engine compilation or execution)
python3 -B tests/bench/run.py --dry-run --rust-home /tmp/pe-rust-main

# 3. Fast Venom-only smoke run against existing release CLI + Wasm artifacts
python3 -B tests/bench/run.py --subsystems audio,assets,physics --only venom --quick --out target/bench-smoke

# 4. Full cross-engine ABBA parity run (Rust origin/main vs Venom origin/venom)
python3 -B tests/bench/run.py \
  --subsystems all \
  --rust-home /tmp/pe-rust-main \
  --rust-engine /tmp/pe-rust-main/target/release/engine \
  --venom-engine target/release/engine \
  --repeats 2 \
  --out target/bench-report

# 5. Include full 24,265-entity Chromium WebGPU city rendering pass
python3 -B tests/bench/run.py --subsystems rendering --browser --rust-home /tmp/pe-rust-main --out target/bench-render

# 6. Run any individual subsystem suite standalone
python3 -B tests/bench/suites/audio.py --only venom --quick --out target/bench-audio

# 7. Run opt-in Frame-Budget & GPU Upload Attribution guardrails (24,265-entity / 1,000-moving-unit city)
python3 -B tests/bench/run.py --guards --only venom --quick --out target/bench-frame-budget
python3 -B tests/bench/run.py --subsystems frame_budget --only venom --quick --out target/bench-frame-budget

# 8. Time the memory allocator of the threaded browser player against an earlier revision
./scripts/with-env node tests/bench/wasm-allocator.mjs --against HEAD~1
```

> **Note on Node.js & Playwright:** `tests/bench/common.py` automatically discovers Node.js, Playwright (`NODE_LIB`), and Chromium (`CHROMIUM`) using the same paths as `scripts/with-env`, so commands work both directly and via `./scripts/with-env python3 -B tests/bench/run.py ...`.

---

## Methodology & Statistical Noise Rules

1. **Identical Inputs & Release Configurations Only**
   - Both Rust (`origin/main`) and Venom (`origin/venom`) receive byte-identical JSON worlds, procedural meshes/textures, audio fixtures (`tests/fixtures/spatial-audio.json`), navigation obstacle layouts, and terrain specs.
   - Where scripted gameplay is exercised (`destruction`, `gameplay`, `native_vs_wasm`), semantically identical scripts in each engine's native language (`.psy` for Rust, `.venom` for Venom) are validated against identical state transitions and deterministic output digests.
   - All artifact SHA-256 digests, git commits/branches, host OS/CPU count, and binary sizes are embedded in `report.json` and `report.md`.

2. **Alternating ABBA Execution Order**
   - Every dual-engine subsystem runs in **ABBA blocks** (`V, R, R, V` for even blocks; `R, V, V, R` for odd blocks) so thermal throttling, OS page-cache warming, and session drift cancel symmetrically across Rust and Venom.
   - `--repeats N` executes `N` complete ABBA blocks (`2 * N` fresh isolated samples per engine; default `N = 2` in normal mode → 4 samples/engine, `N = 1` in `--quick` mode → 2 samples/engine).
   - Each sample executes in a fresh subprocess with exact child peak RSS captured via `os.wait4` (`ru_maxrss`), Wasm linear memory watermarks (`initial`, `opened`, `warmed`, `peak`, `final`), and observable bytes copied/transferred across process or Wasm boundaries.

3. **Strict Deterministic Parity Gate**
   - Before any timing comparison is accepted, `verify_digests()` enforces:
     1. **Within-engine determinism:** Every repeated sample of the same engine must produce identical digests (`game.digest()`, `sha256(ledger)`, audio PCM/FNV-1a hashes, texture block SHA-256, quantized terrain/navmesh/pose digests, pixel hashes).
     2. **Cross-engine parity:** Rust digests must equal Venom digests across every shared verification key.
   - Any mismatch immediately flags **`PARITY_FAIL`** and rejects the timing comparison.

4. **Statistical Reporting & Regression Thresholds**
   - For every metric, the harness records `n`, `min`, `p25`, `p50` (median), `mean`, `p95`, `p99`, `max`, `iqr`, `mad`, `spread`, `spread_pct`, and `cv_pct`.
   - Signed percentage delta is computed as `(venom_p50 - rust_p50) / rust_p50 * 100%` (positive = Venom slower/larger for lower-is-better metrics).
   - Charter regression flags:

| Flag | Condition | Action |
| --- | --- | --- |
| `PASS` | Parity OK and Venom ≤ Rust + 5.0% | Within parity budget |
| `INVESTIGATE >5%` | Parity OK and +5.0% < Δ ≤ +10.0% | Profile & attribute root cause |
| `PRIORITY >10%` | Parity OK and Δ > +10.0% | High-priority optimization blocker |
| `PARITY_FAIL` | Output digest or determinism mismatch | Fix correctness before optimizing |
| `VENOM_ONLY` / `RUST_ONLY` | Single-engine smoke/baseline run | Informational baseline only |
| `UNAVAILABLE` | Missing build artifact (e.g. unbuilt Rust target) | Build missing prerequisite |

5. **Output Artifacts**
   - `<out>/report.json`: Complete machine-readable dataset (provenance, host specs, raw per-sample timings, distributions, memory watermarks, bytes copied, digests, regression flags).
   - `<out>/report.md`: Executive parity table (`| Subsystem | Rust | Venom | Difference | Root cause | Status |`), distribution/memory/bytes-copied table, and provenance summary.

---

## 15-Subsystem Coverage Map

| # | Key | Subsystem | Primary Metric | Execution Surfaces | Reused Proven Drivers & Fixtures |
| --: | --- | --- | --- | --- | --- |
| 01 | `rendering` | Rendering | `frame_or_capture_p50` (`ms`) | WebGPU Browser (`--browser`) + Native Headless `render.capture` + Desktop | `tests/e2e/city_parity.py`, `tests/e2e/city-parity.mjs`, `tests/e2e/scene_speed.py` |
| 02 | `physics` | Physics | `falling_1000_p50_ms` (`ms`) | Wasm (1,000-body stationary/sparse/falling + 180-body contacts) + Native `physics.query` | `tests/e2e/city-worker.mjs`, `suites/js/physics_wasm.mjs` |
| 03 | `animation` | Animation | `pose_cli_p50_ms` (`ms`) | Native CLI (`models.prepare`, `models.match`, `models.pose` IK/look/layers/foot-plant) | `tests/plugins/model_locomotion.py`, `tests/plugins/visual_diagnostics.py` |
| 04 | `destruction` | Destruction | `collapse_ms_per_tick` (`ms/tick`) | Native CLI (`destruction.breakable` masonry cook + deterministic collapse `run.step`) | `tests/plugins/destruction_pause.py`, `plugins/destruction/examples/breakable.game.psy` |
| 05 | `particles` | Particle & volumetric effects | `emitters_tick_p50_ms` (`ms`) | Wasm (256–512 world-space emitters) + Native CLI (`particles.inspect` + `PEGAS001` gas) | `tests/e2e/threaded-player.mjs`, `tests/e2e/gas_volume.py`, `tests/plugins/particles.mjs` |
| 06 | `lighting` | Lighting | `ddgi_capture_p50_ms` (`ms`) | Native Headless WebGPU (32–96 local lights + sun cascades + DDGI bounce) + Browser GI trial | `tests/e2e/baked_light.py`, `tests/e2e/light-profile.mjs`, `scripts/lighting_trial.py` |
| 07 | `terrain` | Terrain & geometry | `terrain_build_ms` (`ms`) | Native CLI (`terrain.plan`, `terrain.build`, `terrain.sample3d` + clustered GLB import) | `tests/e2e/dense_geometry.py`, `tests/e2e/cluster-measure.mjs` |
| 08 | `navigation` | Navigation | `navmesh_bake_ms` (`ms`) | Native CLI (`navigation.configure`, `navigation.route` batch, `navigation.prove`) | `tests/e2e/stream_navigation.py`, `tests/plugins/navigation_sdk.mjs` |
| 09 | `audio` | Audio | `wasm_spatial_mix_p50_ms` (`ms`) | Wasm (`SoundBank` HRTF/FLAC/convolution/`streamBuses`) + Native (`audio.inspect`/`audio.render`) | `tests/e2e/spatial-audio-wasm.mjs`, `tests/fixtures/spatial-audio.json`, `tests/plugins/audio.py` |
| 10 | `assets` | Asset processing | `wasm_encode_total_p50_ms` (`ms`) | Wasm (`encode_blocks` BC7/ETC2/ASTC) + Native CLI (surface PNG + GLB import + Brotli pack) | `tests/e2e/virtual_texturing.py`, `tests/e2e/large_scene.py`, `suites/js/assets_wasm.mjs` |
| 11 | `streaming` | Scene loading & streaming | `wasm_scene_load_p50_ms` (`ms`) | Wasm (cold 6K–24K city load) + Native CLI (4,096-cell `level.inspect` + incremental build reuse) | `tests/e2e/large_scene.py`, `tests/e2e/levels_stream.py`, `suites/js/streaming_wasm.mjs` |
| 12 | `gameplay` | Gameplay execution | `controls_us_per_tick_p50` (`us/tick`) | Wasm (controls/saves/seeks/branching/64-slot params/lookahead) + Native (`bell-yard` routes) | `tests/e2e/bell_parity.py`, `tests/e2e/city-inputs.mjs`, `tests/e2e/city-params.mjs`, `tests/e2e/city-worker.mjs` |
| 13 | `memory` | Memory management | `wasm_peak_mib` (`MiB`) | Wasm (3,106-tick snapshot retention/eviction + 8 seeks + leak churn) + Native RSS + GPU pools | `tests/e2e/city-parity.mjs`, `tests/e2e/texture_pool.py`, `tests/e2e/geometry_pool.py` |
| 14 | `multithreading` | Multithreading | `wasm_threaded_emitters_tick_p50_ms` (`ms`) | Wasm Atomics (`PendingTick` + draw helper `worker_threads`) + Native 1T vs NT scaling | `tests/e2e/threaded-player.mjs`, `tests/e2e/threaded-worker.mjs`, `suites/js/threading_wasm.mjs` |
| 15 | `native_vs_wasm` | Native & WebAssembly execution | `wasm_ring_p50_ms` (`ms`) | 4-way matrix (Rust/Venom × Native/Wasm `bell-yard` parity, cold start, Wasm binary size) | `tests/e2e/bell_parity.py`, `tests/e2e/bell-parity.mjs`, `tests/fixtures/bell-yard` |

---

## Opt-In Frame-Budget & Guardrail Suites (`--guards` / `--subsystems frame_budget`)

`--subsystems all` remains backward-compatible with the 15 charter subsystems above. Opt-in real-game guard suites catch GPU upload regressions, draw-prepare multi-core underutilization, and worker checkpoint tail-latency spikes:

| # | Key | Guard Suite | Primary Metric | Measured Signals | Reused Drivers & Fixtures |
| --: | --- | --- | --- | --- | --- |
| 16 | `frame_budget` | Frame Budget & Upload Guards | `steady_moving_1k_upload_mib` (`MiB/f`) | Per-buffer `writeBuffer` byte attribution (`cold_frame0`, steady still/static-pan/1k-moving, sorted `top_upload_buffers`), `1T` vs `4T` live `draw()` CPU prepare (`prepare_1t_p50_ms`, `prepare_4t_p50_ms`, `multicore_speedup_x`, `helper_active_ratio`), and worker step `p50`/`p95`/`p99` + `checkpoint_spike_ratio` across 120-tick retention boundaries | `tests/e2e/linked_turn.py`, `tests/e2e/skinned_bend.py`, `tests/e2e/city-worker.mjs`, `suites/js/frame-budget-probe.mjs` |

Each `frame_budget` sample writes a detailed per-buffer attribution breakdown to `<out>/frame_budget/guard-<engine>-<sample>.{json,md}` alongside the unified `report.{json,md}`.

---

## Directory Layout

```text
tests/bench/
├── README.md
├── common.py                 # ABBA scheduler, stats, os.wait4 RSS, parity gate, JSON/Markdown reporters
├── run.py                    # Unified CLI runner
└── suites/
    ├── __init__.py           # 15-subsystem charter registry
    ├── rendering.py          # 01
    ├── physics.py            # 02
    ├── animation.py          # 03
    ├── destruction.py        # 04
    ├── particles.py          # 05
    ├── lighting.py           # 06
    ├── terrain.py            # 07
    ├── navigation.py         # 08
    ├── audio.py              # 09
    ├── assets.py             # 10
    ├── streaming.py          # 11
    ├── gameplay.py           # 12
    ├── memory.py             # 13
    ├── multithreading.py     # 14
    ├── native_vs_wasm.py     # 15
    ├── frame_budget.py       # 16 (opt-in --guards)
    └── js/                   # Reusable Node/Wasm drivers (single-engine & cross-engine)
        ├── assets_wasm.mjs
        ├── audio_wasm.mjs
        ├── frame-budget-probe.mjs
        ├── gameplay_wasm.mjs
        ├── memory_wasm.mjs
        ├── particles_wasm.mjs
        ├── physics_wasm.mjs
        ├── streaming_wasm.mjs
        └── threading_wasm.mjs
```
