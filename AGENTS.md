# PsychoEngine Contributor & Agent Guide

This guide defines the architectural rules, **core-vs-plugin decision framework**, and **zero-cost dormancy** requirements for anyone (human or AI agent) modifying the PsychoEngine codebase.

> **Branch policy:** `origin/main` is the active **Venom** engine (all new features, performance work, and plugins land here). `origin/rust` is the archived Rust engine (**bug fixes only** — never add new features to `origin/rust`).

---

## 1. Core Engine vs. Plugin Decision Framework

**Default rule:** If a feature is optional, domain-specific, or only used by some games (or only some hero actors inside a game), it **belongs in a plugin (`plugins/*`) behind a small, generic engine-owned swap/extension point — NOT in always-on core code (`packages/*`).**

Before adding code to `packages/render`, `packages/pe-stage`, `packages/world`, `packages/engine`, `packages/sound`, or `targets/player-*`, run this decision checklist:

### Put it in **Core (`packages/*`)** ONLY when ALL of these hold:
1. **Universal baseline:** Almost every shipping 3D game needs it (default LBS skeletal skinning, core forward/depth/shadow/motion-vector pass, built-in TSR, rigid-body physics, `Arcade` deterministic tick & `std.Cow` rollback state, asset/pack loading, core `pe-gpu-abi`).
2. **Tightly coupled foundational loop:** Separating it across a package boundary would require duplicating core bind groups, frame invariants, or rollback snapshots with unacceptable runtime/maintenance cost (e.g., core Nanite cluster residency/Hi-Z in `SceneModels`, HDR10 swapchain output in `Finish`, rigid-body/softbody contact coupling in `Physics.step_locked`).
3. **Strictly O(1) dormant:** When unused by a scene or actor, it costs **0 GPU allocations, 0 heap allocations, and O(1) CPU** (one empty/null check — never an actor/instance/entity scan).

### Put it in a **Plugin (`plugins/*`)** whenever ANY of these hold:
1. **Opt-in per game or per hero actor:** Only some games or hero figures enable it (DQ skinning, pose-driven corrective shapes, ML Deformer, cloth, hair groom, ocean, fluids, destruction, crowds, vehicles, VFX Niagara, navigation, NPC AI, multiplayer networking, spatial VOIP, cutscene video).
2. **Alternative algorithm or vendor backend:** It replaces or extends a core baseline that already works without it (e.g., DQ/corrective deformers replacing default LBS; DLSS/FSR/XeSS/MetalFX replacing built-in TSR; VSM replacing CSM; FFT convolution bloom replacing pyramid bloom; RVT, Burley SSS profiles, cinematic eye, ReSTIR/MegaLights/NRC/HWRT).
3. **Authoring, offline cooking, or diagnostics only:** Shipped `player-desktop` and `player-web` builds must carry **0 bytes** of authoring/baking/importer/diagnostic code (`pe-terrain`, `pe-pcg`, `pe-importers`, `pe-cinema`, `pe-modeler`, `pe-fluid-studio`, `pe-light-baker`, offline path tracing, `pe.ffi.codecs`).
4. **Heavy WGSL shaders or native FFI dependencies:** Anything that bloats `player-web.wasm.br`, core WGSL compile time (`main.wgsl`, `screen.wgsl`, `vis_raster.wgsl`), or native framework/SDK linking (`MetalFX`, MediaFoundation/AVFoundation, OpenSSL/TLS, `ufbx`, `meshoptimizer`).

### Use the 5 Engine-Owned Extension Seams (Match Unreal Engine 5/6)

Never hardcode a new optional subsystem into `Painter`, `PainterExtras`, `StageMotion`, `LivingModels`, or core `.wgsl` files. Expose or reuse one narrow, domain-agnostic engine seam instead:

| Need | Engine-Owned Seam (Stays Generic in Core) | Plugin Responsibility (`plugins/*`) |
| :--- | :--- | :--- |
| **Custom mesh skinning / deformation** *(UE `UMeshDeformer`)* | `LivingModels.vertex_jobs` + `VertexMotion` + `SKIN_REPLACED` bypass bit + shared HWRT BLAS deformed-vertex view | Compute-deform opted-in figures **once per picture** into per-figure banks read by main, depth, shadows, motion vectors, VisBuffer, and HWRT (`plugins/deformer`, `plugins/cloth`). Never run additive double-skinning over LBS! |
| **Optional render / lighting / post passes** *(UE `ISceneViewExtension`)* | `pe_plugin.RenderPlugin` stages (`PreCompute`, `VertexDeform`, `MeshRefine`, `PreShadow`, `Opaque`, `SkyAndAtmosphere`, `Water`, `Translucent`, `PostLinear`, `Overlay`) + narrow swap traits (`ShadowProvider`, `BloomExtension`, `SubsurfaceExtension`, `LightingExtension`) | Own all feature-specific pipelines, GPU buffers, and `.wgsl` shaders inside `plugins/<name>/`; allocate nothing until enabled. |
| **Vendor temporal upscalers** *(UE `ITemporalUpscaler`)* | Built-in TSR in core + `UpscalerProvider` swap trait on `Painter` | Vendor SDK/FFI plumbing (DLSS, FSR, XeSS, MetalFX) in `plugins/upscalers`. |
| **60 Hz simulation & cross-domain queries** | `SimPlugin<S>`, `PluginState`, `world.WorldPlugin`, and `pe-plugin` service traits (`WaterField`, `AtmosphereField`, `LightFeed`, `NavProvider`, `PoseProvider`, `SkyProvider`) | Deterministic `@deterministic` `caps: []` simulation, rollback snapshots, and `shift_frame` rebasing. |
| **Authoring commands, cooking & schemas** | `AuthorPlugin`, `CommandRegistry`, `SchemaRegistry`, `Grant` capabilities | CLI/MCP tools, importers, offline cookers/bakers — stripped completely from shipped players. |

See [PLUGINS.md](PLUGINS.md) for package manifests, `// #if pe-*` compile-time pruning, and zero-leak checklists.

---

## 2. Hard Architectural Invariants

1. **Core never imports plugins:** `packages/*` must **never** declare a dependency on `plugins/*` (and core `render` must not pull in authoring/UI frameworks). Cross-domain communication goes strictly through `pe-plugin` traits/services.
2. **Zero `unsafe` and zero FFI in plugins:** Every `plugins/*` package sets `caps: []`, contains zero `std.Unsafe`, and never enables `allow_ffi: true`. Native interop lives strictly under `ffi/*` (and never enters `targets/player-web`).
3. **Zero author leakage into shipped players:** `targets/player-desktop`, `targets/player-web`, and `custom_player.blood` (`PLAYER_NEEDS` / `WEB_PLAYER_NEEDS`) must never unconditionally link author plugins, `test-plugin`, `pe.ffi.codecs`, or optional network/TLS stacks (`pe.ffi.net-tls` only when `pe-network` is linked).
4. **Compile-time pruning (`// #if pe-*`):** Any host glue wiring a plugin into `targets/player-desktop` or `targets/player-web` must be wrapped in balanced `// #if pe-<name>` / `// #endif pe-<name>` blocks handled by `targets/pe/src/custom_player.blood` and `custom_runtime.blood` so unlinked games carry **0 bytes** of the plugin.
5. **Copy-on-Write shared state (`docs/shared-state.md`):** Never hand-roll swap/undo/take-out-before-clone workarounds. Use `std.Cow<T>`, `pe_codec.Pages<T>`, and `Vec<std.Cow<T>>`; read via `.view()` / `.at(i)` and call `.edit()` **only** when state actually mutates.

---

## 3. Zero-Cost Dormancy & 1,000-Unit Crowd Rules

Many games run **1,000+ skinned units** on default LBS with optional features turned off. Every engine and plugin change must uphold these rules — violating any of them is a **P0 regression**:

1. **No O(N) or O(N²) dormant loops (per-frame OR per-tick):**
   - If a feature has no active items (e.g., 0 DQ palettes, 0 hair grooms, 0 ML deformers, 0 wheels, 0 motion-matching actors), return in **O(1)** at the top of the function.
   - Never eagerly populate per-actor registration arrays (`m.dq_actors`, `VertexMotion` streams, per-actor GPU buffers) for all skinned actors at scene load; allocate and register **only for figures that explicitly opt in**.
2. **No per-entity JSON parsing on load:**
   - Never call `std.json.Value.parse(asset.settings)` inside an entity/actor/instance loop. Pre-index `project.assets` once in `O(M_assets)` before walking entities.
3. **No global scene-mode switches that penalize unopted units:**
   - Enabling an optional feature on 1 hero character must **never** convert bone palettes, allocate vertex buffers, or switch shader branches for the other 999 crowd units.
4. **No per-frame value copies of large rows or dormant diagnostic allocations:**
   - Never copy 192 B `ObjectRow` structs (`let row = lists.instances[i]`) or clone `t.reads` / `world.Terrain` on every rendered frame; use `view` references and dirty/revision flags.
   - Never allocate `str.clone()` or `Vec` records per frame to log that dormant render stages were skipped (gate diagnostic recording off by default).
5. **No silent double-work across passes:**
   - Custom skinning/deformation must run **once per picture** and feed main view, depth prepass, shadows, motion vectors, VisBuffer, and HWRT from the same result — never skin a figure twice (no additive post-LBS skinning, no duplicate HWRT skinning compute pass for an already-deformed figure).

---

## 4. Verification & Hygiene Checklist

Before committing or claiming any engine/plugin change is done:

- **Perf & static guards:** Run `python3 scripts/check-perf-guards.py --strict-plugins` (must pass all 13 guards with `rfl=0/0`, `tvc=0/0`, and **every non-test `.blood` file `<= 800` LOC**, also those that a script writes).
- **Swallowed errors:** Guard 1 counts, per package, the errors in shipping code that nobody hears of (`catch { _ => fallback }`, `let _ = try ...`), and fails when a package gets more than its cap in `SWALLOWED_ERRORS_BY_PKG`. Pass the error on with `?`, report it, or name the failures that you expect. When you remove some, lower the cap; do not raise it to get a change through.
- **Compiler & lint:** Run `./scripts/check.sh --changed` (runs `venom check --all-errors`, `venom lint` and all 13 static guards on the packages with modified files, and `venom test --all-reaching` only on affected targets) or `./scripts/with-env venom check <modified packages>` and `./scripts/with-env venom lint <modified files>` (0 warnings apart from the swallowed errors that were there before, 0 `temp_view_clone`, 0 new `large_copy_struct`).
- **Game players:** A new worktree has no built players, and tests that need one fail there (`missing_player`, `missing player.js`, or only `1 != 0`). `./scripts/check.sh --changed` builds missing or outdated players when it picks a test listed in `scripts/player_tests.txt`. If you run `venom test` yourself, first run `./scripts/native.sh` (desktop) and `./scripts/wasm.sh web` (browser). Give it `--timeout=300`, as `check.sh` does: the compiler's own limit of 30 seconds is too short for tests that start a player or open a project, above all on a busy machine. Add a new test that needs or starts a player to that list: after a change in the sources of the desktop player, `--changed` also runs the tests listed for it, which it can't find by following calls.
- **Generated sources:** Whenever `.wgsl` files or player assets change, run `python3 scripts/shader_texts.py --write` and verify `shader_texts.py --check`, `play_texts.py --check`, and `release_licenses.py --verify`.
- **Real execution proofs:** Run `--release` tests covering your change (never debug-only); GPU/shader changes must pass real hardware Metal/Vulkan/D3D12 tests with validation enabled (`0` validation errors, `0` leaked GPU leases); rendering/stage performance changes must be measured in a **real browser** (not just headless unit tests), including a dormant LBS crowd check.
- **Repo hygiene:** Never commit binary artifacts (`.a`, `.lib`, `.o`, `.wasm`) or unrelated untracked files, and never force-push shared branches.
