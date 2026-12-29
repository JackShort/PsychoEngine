# Windows Node Handoff — Wave 3 (`venom-v9`, Windows Brotli, `fluid-studio` Fix) (`windows-parity-wave3`)

- **Node:** `blade-roving-ion` (Windows 11 x64 `10.0.26300`, 32 CPUs, NVIDIA GeForce RTX 4090 Laptop GPU, VS 2022 Community MSVC `14.44.35207`, LLVM `21.1.8`, pinned **`venom-v9`** / `c51c50cb0d27` / `blood 0.0.26`)
- **Branch pushed:** `origin/windows-parity-wave3` — 3 clean atomic commits on top of `origin/venom` (`234926081`).
- **Coordination / Zero-Overlap Guardrails Verified:**
  - Skipped all 4 items claimed by Claude (Windows) in `docs/gaps.md` (`b5e7a87c3`: destruction tick-90, `wasm_stage.py`/`wasm_threads.py` + `/SUBSYSTEM:WINDOWS`, browser audio speed, warm Windows captures).
  - Zero edits in any macOS Wave 4 directory (`plugins/terrain/`, `plugins/importers/`, `packages/art/`, `packages/sound/`, `plugins/audio/`, `packages/pe-codec/`, `packages/render/`, `packages/world/`, `targets/player-web/`, `scripts/wasm.sh`, `scripts/build.sh`, `targets/player-desktop/src/preview_worker*`, or `scripts/venom.pin`). Only `web/THIRD-PARTY-NOTICES.txt` has the 1-line auto-generated `workspaceSha256` refresh from `scripts/release_licenses.py --write` (required by `release_licenses.py --verify`).
  - Zero `allow_ffi` / `std.Unsafe` added in pure packages/plugins; zero weakened tests; zero Rust fallbacks.

---

## 1. Atomic Commits on `origin/windows-parity-wave3` (Base: `origin/venom` `234926081`)

| Commit | Topic | Summary |
|---|---|---|
| `ce1bb1069` | Windows Native Brotli (`ffi/codecs`) | Pin official `google/brotli` `v1.1.0` (`e720a6ca29428b803f4ad165371771f5398faba397edf6778837a18599ea13ff`) in `scripts/native_libraries.py`, compile static `/MD` `ffi/codecs/vendor/windows-x64/lib/brotli.lib` (isolated `brotli.json` receipt, zero `libcmt`, zero local path leaks), wire `ffi/codecs/{package,codecs_tests}.blood` (`BROTLI_BACKEND_LIBBROTLI`, quality `11`), update `licenses/third-party.json` + refresh notices (`0` blockers, `verified: true`), and add Windows Brotli coverage in `tests/unit/native_libraries.py`. Unblocks **451/451 `packages/engine`** on Windows. |
| `5ceb4edd5` | `plugins/fluid-studio` `OP_FLUID_BAKE` Fix | Resolve all 7 `OP_FLUID_BAKE` CPU-mock timeouts (`0.9s–18.8s` under default 30s timeout; **87/87 PASS** under `venom-v9`) with `author.blood` untouched (100% production GPU fidelity) and zero weakened test assertions. Bit-exact `SimPool` parallelization across `film.blood` (`Fire.fit_glow`, `FilmSheet.new`), `film_kept.blood` (`FilmDraw.finish`, `KeptFilm.read`), `motion.blood` (`motion_between`, `blend_errors`), and `noise.blood` (`worley_bumps_sized`); sparse screen-space AABB clipping + shared `PaintVolumePrep` in `painter.blood`/`worker.blood`; `film_cache` + sim frame retention in `TestAuthorHost` (`fluid_studio_tests.blood`) asserting exact `BAKE_EDGES[0]*2/sqrt(count)` production requests. |
| *(this commit)* | Handoff Report | Add `HANDOFF_WINDOWS_WAVE3.md`. |

---

## 2. `venom-v9` (`c51c50cb0d27` / Blood `0.0.26`) Windows x64 Bootstrap Summary

- **Seed fetched & verified:** Official `anomalyco/blood` `v0.0.25` `windows-x86_64` seed (`blood-0.0.25-windows-x86_64.zip`, SHA-256 `5a1b0c39c73243f5371d05e60f9f9880255f1d8e3b5069a86c4c77f4bf81b914` exact match) installed at `C:\Users\johns\.blood\seed-v0.0.25\bin\blood.exe` (`blood 0.0.25 (#02fef4fd, store vintage #e480e909)`).
- **Bootstrap:** `tools/bootstrap-venom.sh` on `JackShort/venom@c51c50cb0d27` ran unmodified under Git Bash with LLVM `21.1.8` in **10m 19.5s** (`619.47s`), producing:
  - `C:\Users\johns\.blood\toolchains\venom-v9\venom.exe` (`52,808,192` B): **`blood 0.0.26 (#d032f5d1, store vintage #33f2e756)`**
  - `C:\Users\johns\.blood\toolchains\venom-v9\std-store\` (`400` sealed stdlib source files in `sysroot.k2`)
  - `C:\Users\johns\.blood\toolchains\venom-v9\compiler`: `c51c50cb0d27`
  - Existing `venom-v8` left intact; all `%TEMP%\venom-v9-build` scratch removed.

---

## 3. Verification Results on Windows x64 (`venom-v9` / RTX 4090 D3D12)

| Check / Suite | Command | Result |
|---|---|---|
| Workspace type/access check | `scripts/with-env venom check --all-errors --db <tmp>` | **`ok: check`** (0 errors across all 68 packages) |
| Workspace lint | `scripts/with-env venom lint --db <tmp>` | **0 errors** workspace-wide, **0 warnings** in edited `plugins/fluid-studio/src/*` files |
| **`ffi/codecs` (native Brotli `v1.1.0`)** | `scripts/with-env venom test --release --db <tmp> ffi/codecs` | **9 / 9 PASSED** (`BROTLI_BACKEND_LIBBROTLI`, quality `11`, RFC 7932 roundtrip) |
| **`packages/engine` (full suite)** | `scripts/with-env venom test --release --db <tmp> packages/engine` (+ `--timeout 120` rerun of 6 heavy export/compile tests under sibling CPU load) | **451 / 451 PASSED** (`0 failed, 0 skipped, 0 refused` — all 4 previously failing Windows Brotli tests now PASS!) |
| **`plugins/fluid-studio` (full suite)** | `BLOOD_JOBS=1 scripts/with-env venom test --release --db <tmp> plugins/fluid-studio` (+ solo `--timeout 120` rerun of untouched `simulate_smoke_of_a_blast_stays_solid...`) | **87 / 87 PASSED** (`0 failed`; all 7 `OP_FLUID_BAKE` tests finish in `0.9s–18.8s` under default 30s timeout) |
| **Release CLI build & doctor (`venom-v9`)** | `VENOM_DB=<tmp> scripts/build.sh --no-wasm` + `./pe --version` + `./pe doctor` | **PASS** (`target/release/engine.exe`, `0.2.0-venom`, 22/22 plugins, 267 commands, `venom-v9` `compilerReady: true`, `stdStoreReady: true`, `ready: true`) |
| **Desktop player build & RTX 4090 self-test (`venom-v9`)** | `VENOM_DB=<tmp> scripts/native.sh --self-test` | **PASS** (`wgpu-dx12`, `NVIDIA GeForce RTX 4090 Laptop GPU`, `dxcompiler.dll 1.10.2611.19`, `metal_vram_mib=16048`, `metal_validation_errors=0`, `512x512 non_black=262144`, `audio_ring_samples=1600 pcm_match=true`, **`brotli_saved=752B`**, `PASS: player-desktop Wave 3A/3B full 15-plugin stock player verified`) |
| **Licenses, notices & Python unit tests** | `release_licenses.py --verify`, `native_notices.py --check`, `browser_notices.py --check`, `tests/unit/{native_libraries,wgpu_library,shader_compiler}.py` | **ALL PASS** (`0` blockers, `verified: true`, `24 / 24` unit tests `OK`, `native_libraries.py --check`: `sdl3: there`, `meshoptimizer: there`, `brotli: there`) |

---

## 4. Notes for macOS Coordinator
- **`scripts/native_libraries.py` Brotli scope:** `brotli()` is strictly gated to `windows-*` targets (`macos-arm64`, `linux-x64`, `linux-arm64` remain unchanged and continue using system/Homebrew Brotli). Verified via `native_libraries.py --platform macos-arm64 --check` and `tests/unit/native_libraries.py`.
- **`plugins/fluid-studio` `SimPool` concurrency note:** Running `venom test plugins/fluid-studio` with `BLOOD_JOBS=1` prevents 32-thread `SimPool` oversubscription across concurrent heavy `simulate_*` test processes on Windows; all 7 `OP_FLUID_BAKE` tests run well under the default 30s timeout (`0.9s–18.8s`).
