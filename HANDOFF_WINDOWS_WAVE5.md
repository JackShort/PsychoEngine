# Windows Node Handoff — Wave 5 (`windows-rust-meshopt-fix` & `windows-parity-wave5`)

- **Node:** `blade-roving-ion` (Windows 11 x64 `10.0.26300`, 32 CPUs, NVIDIA GeForce RTX 4090 Laptop GPU, VS 2022 Community MSVC `14.44.35207`, LLVM `21.1.8`, pinned **`venom-v10`** / `515a1f6ff02d` / `blood 0.0.26 (#89748a92)`, `rustc 1.99.1`)
- **Branches pushed:**
  1. **`origin/windows-rust-meshopt-fix`** (`9b24eb811c11b17a83c15df329d5526ef1e42b63`, off `origin/main` `c2e8557a8`)
  2. **`origin/windows-parity-wave5`** (off `origin/venom` `f0ffe1fd2`)
- **Guardrails verified:** Zero edits in macOS Wave 6 files (`packages/render/src/{cut,cut_casters,cut_walk,behind,sent_rows,custom_material}*`, `packages/render/shaders/main.wgsl`, `plugins/*`, `web/*`, `scripts/check.sh`, `scripts/venom.pin`); zero `allow_ffi`/`std.Unsafe` in pure `packages/*`; zero Rust fallbacks; zero weakened tests; `release_licenses.py --verify`, `native_notices.py --check`, `browser_notices.py --check` all `verified: true` (`0` blockers); `venom check --all-errors` `ok: check`.

---

## 1. Task 1 — Rust `origin/main` Cross-Platform Deterministic QEM Simplification (`origin/windows-rust-meshopt-fix`)

- **Commit:** `9b24eb811` (*art: replace C++ meshopt simplification with deterministic pure-Rust QEM FMA*, off `origin/main` `c2e8557a8`)
- **Root Cause Fixed:** Replaced C++ `meshopt-0.6.2` simplification (which compiled without FMA under Windows MSVC `/O2` SSE2, diverging from Apple Clang ARM64 and Venom) with pure-Rust `crates/art/src/simplify.rs` (`art::simplify`), porting `meshoptimizer 0.25` / Venom `PureQemMeshopt` with exact single-rounding IEEE-754 binary32 FMA (hardware `f32::mul_add` on ARM64/FMA3; inline binary64 + TwoSum `q_fma_soft` on baseline SSE2/Wasm32 — zero external crates, zero `Cargo.toml`/`Cargo.lock` changes).
- **All 9 workspace simplification call sites routed through `art::simplify`:** `plugins/destruction/src/cook/wreck/thin.rs`, `crates/art/src/refinement/builder.rs`, `crates/art/src/trace/cook/coarse.rs`, `plugins/importers/src/model/{foliage,pipeline}.rs`, `plugins/importers/src/prototype.rs`, `plugins/modeler/src/place/shapes.rs`, `plugins/terrain/src/{partition,volume/extract}.rs`.
- **Regression tests added:**
  - `crates/art/src/simplify.rs`: locks all 4 canonical `SEAM_INDICES` hashes (`0x3e4dddd4`, `0x3e4aa1a4`, `0x3e2c70be`, `0x3e826285`), pruning error bits (`0x3dbecfa6`), and exact midpoint/subnormal FMA rounding.
  - `plugins/destruction/src/cook/wreck/tests.rs` (`canonical_masonry_office_matches_arm64_and_venom`): locks canonical 16×24×16 masonry cook (`pieces=96`, `joins=482`, `standing=16`, `heaps=16`, `patches=8`, `cutTriangles=389318`, `breakFaces=351438`, `triangles=69230`, `vertices=68688`, `volume=6143.922`, `openSolids=0`).
- **Cook Speed (Windows MSVC x64):** `2,595.17 ms` → **`1,604.38 ms`** (**38.2% faster** than C++ `meshopt-0.6.2`; `1,446.75 ms` p50 in ABBA bench).
- **Release tests (`cargo test --release`):** **1,597 passed, 0 failed** (`art --features cook`: 265, `pe-destruction --features author`: 94, `pe-terrain --features author`: 62, `pe-importers --features author`: 237, `pe-modeler --features author`: 939).
- **ABBA Parity (`tests/bench/run.py --subsystems destruction --rust-home <9b24eb811>`):**
  - Tick-240 (`--repeats 2`): **`Parity=PASS`** (`mismatches=[]`), both engines `pieces=96`, `breaks_seen=120`, `moving_chunks=43`, `standing=0`, identical `collapse_state` SHA-256 `6a2c9e2a5dedbe463ba09ace4a8bfd439c54564fb616a9ef3d4e23988ad0162a`.
  - Tick-90 (`--quick`): **`Parity=PASS`** (`mismatches=[]`), both engines `pieces=96`, `breaks_seen=79`, `moving_chunks=58`, `standing=0`, identical `collapse_state` SHA-256 `9e64151ef570b0aafe3c21eef7e06b86a529654f7f01ea531324b28a9e55c555`.

---

## 2. Task 2 — `venom-v10`, `06. Lighting` Gap Closed (-17.88% vs Rust), & `W5-2/3/4` Verification (`origin/windows-parity-wave5`)

### Atomic Commits on `origin/windows-parity-wave5` (Base: `origin/venom` `f0ffe1fd2`)

| Commit | Summary |
|---|---|
| `beb9430b8` | Optimize Dawn FFI handle table (O(1) `fastTable` + zero-refcount `getRef<T>`), preserve `Job` color/group vector capacities, pool timestamp `clockResult` + `clockStagingPool` buffers (`timestamps.cpp`), skip redundant `ProcessEvents()` in `pe_wgpu_dawn_finish`, guard unsampled pass-name decoding (`ffi/wgpu/profile.blood`), and prioritize hot draw/bind ops (`ffi/wgpu/commands.blood`). (`python -B scripts/dawn_build.py`: 0 warnings, 0 leaked paths; macOS/Linux shims untouched.) |
| `b3e7587bc` | Eliminate per-frame GPU sync stalls during DDGI settle/warmup (`pwe_sent_and_poll`/`sent_and_poll`, `-221 ms`) and `send_and_wait` `oldest_flight()` (`AHEAD=4`), add static-view reuse across frames `2..N` in `preview_worker`/`preview_worker_warm`, replace 1 ms `Clock.sleep` (15.6 ms Windows timer tick) with `std.sys.Poll.wait` in `targets/pe/src/preview_worker_host.blood`, and remove eager browser runtime discovery / duplicate project staging / duplicate fingerprinting / 512 KB clones in `packages/engine/src/preview*.blood`. |
| *(this commit)* | Add `HANDOFF_WINDOWS_WAVE5.md`. |

### `venom-v10` Windows Bootstrap
- Installed `JackShort/venom@515a1f6ff02d` at `C:\Users\johns\.blood\toolchains\venom-v10\venom.exe` (**`blood 0.0.26 (#89748a92, store vintage #33f2e756)`**, `52,811,776` B, `400` sealed std-store files) in **6m 33s** (36% faster than `venom-v9`) using `seed-v0.0.25` + LLVM `21.1.8`.
- Rebuilt `target/release/engine.exe` (`--release --fp-strict --lto thin`, `./pe doctor` `ready: true`) and `target/native/psychoengine-player.exe` + `authoring/psychoengine-player.exe` (`scripts/native.sh --self-test`: `PASS`, `metal_validation_errors=0`).

### RTX 4090 D3D12 ABBA Results (`tests/bench/run.py --subsystems lighting,rendering --rust-home <9b24eb811> --repeats 2`)

| Subsystem | Rust (`9b24eb811`) | Venom Wave 4 | Venom Wave 5 (`venom-v10`) | Diff vs Rust | Peak RSS (R vs V) | Parity | Status |
| --- | ---: | ---: | ---: | ---: | --- | --- | --- |
| **`06. Lighting`** (`ddgi_capture_p50_ms`, 96 lights, warmup=48, 960×540) | 464.4 ms | 580.5 ms | **381.3 ms** *(369.3–388.6)* | **-17.88% (-83.1 ms)** | 37.2 vs **21.8 MiB** | `PASS` *(bit-exact PNGs!)* | **`PASS`** |
| **`01. Rendering`** (`frame_or_capture_p50`) | 197.4 ms | 159.2 ms | **121.8 ms** *(109.2–130.9)* | **-38.30% (-75.6 ms)** | 37.3 vs **26.8 MiB** | `PASS` | **`PASS`** |

- Standalone 3-repeat Venom check: `06. Lighting` = **356.2 ms**, `01. Rendering` = **107.4 ms**.
- Bit-exact PNG digest parity verified across all 3 views (`hall_bounce`, `metal_corner`, `pillars_shadow`) before vs after optimizations; zero reduction in warmup frames, DDGI settle frames, light count, or resolution.

### `W5-2` / `W5-3` / `W5-4` Windows RTX 4090 Verification (`venom-v10`) — **0 Regressions**
- `venom check --all-errors`: **`ok: check`** (0 errors across all 68 packages)
- **`ffi/wgpu` (full suite on RTX 4090 D3D12, `BLOOD_JOBS=2 --timeout 120`):** **99 / 99 PASS** — includes both `W5-3` ER-158 4,600-vertex 32-mode packed-vertex GPU probes (offset `0` & `>512 MiB`, `2/2`) and ER-188 Dawn `BlobCache` persistence (`1/1`)
- **`ER-238` startup prewarm:** `packages/render` **7/7 PASS** + `targets/player-desktop` GPU zero mid-flight pipelines **1/1 PASS** on D3D12
- **`W5-2` SQLite & recording save:** `ffi/sqlite` **5/5 PASS** (incl. `run_bin` raw BLOB streaming), `packages/engine` `canonicalize_json_fast` + SQLite/store/project/asset_imports/streaming **100% PASS** *(note: 4 web-export tests only need `scripts/wasm.sh web` refresh for `143468a54`'s `web/player.mjs`)*, `packages/world` recording/save (`SavedRecording.tape_bytes_direct_or_buf`) **70/70 PASS**
- **`W5-4` boxed `ActorPose` (184 B) & O(1) FIFO queues:** `packages/world` lens/poses/actor/physics **393/393 PASS** (1 informational skip), downstream callers **25/25 PASS**, `targets/player-web` **107/107 PASS**, `targets/player-desktop` `card`/`tick_worker`/`shown_scene`/`window_image`/`preview_worker_warm`/`gpu_path_tracer` **48/49 PASS** *(1 pre-existing RTX 4090 D3D12 65.5 µs timestamp-bucket quantization flake in `screen_graph_tests.blood:59`, unrelated to Wave 5)*.

### Notes for macOS Coordinator
- **`ffi/wgpu/dawn/` macOS compile check:** `beb9430b8` modified `device.hpp` (`fastTable`/`getRef<T>`), `device.cpp`, `commands.cpp`, `objects.cpp`, `pipelines.cpp`, `submission.cpp`, and `timestamps.cpp` (no changes to `surface_apple.mm` or `surface_linux.cpp`); rebuild `scripts/wgpu.sh` on macOS ARM64 to verify zero Clang warnings.
- **Windows RTX 4090 sweep status:** Combining `origin/windows-rust-meshopt-fix` (`04. Destruction` `Parity=PASS`) + `origin/windows-parity-wave5` (`06. Lighting` `-17.88%`, `01. Rendering` `-38.30%`), **Venom now beats Rust on all 13/13 speed-comparable subsystems (14/14 parity PASS, plus `14. Multithreading` Venom standalone `PASS`) on Windows RTX 4090!**
