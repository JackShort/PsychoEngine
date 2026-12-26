# PsychoEngine Plugin Developer Guide (Venom v4)

First-party plugins in this repository use the [MIT license](LICENSE) (Copyright (c) 2026 John Osman-Short) and ship compiled directly inside PsychoEngine's **51-package Venom workspace** ([`workspace.blood`](workspace.blood)).

## Two-tier plugin architecture

PsychoEngine has two tiers of extensions, both 100% pure Venom (`caps: []`, zero `std.Unsafe`, zero FFI):

1. **Tier 1 — Compiled Venom Plugin Packages (`plugins/*`)**: High-performance simulation, rendering, and authoring subsystems written in pure Venom and paired with preserved `.wgsl` shaders (`plugins/*/`). Statically compiled into PsychoEngine assembly targets (`targets/pe`, `targets/player-desktop`, `targets/player-web`) with zero secondary VM overhead, zero ABI marshalling, compile-time `@deterministic` and `@gpu_layout` checking, and zero runtime cost when a project does not enable the plugin.
2. **Tier 2 — Pure-Venom Kits (`packages/pe-kits/` & `kits/*`)**: Portable, pure-Venom gameplay libraries (`world.GameplayModule`, `caps: []`, `@deterministic`, `--fuel`-metered), component schemas, `.venom` script templates, prefabs, and scenes managed via `pe_kits.KitRegistry` and `kit.*` operations. Kits declare any Tier 1 compiled plugins they depend on via `"requiresPlugins": ["ocean", ...]` in `kit.json`; applying a kit validates that every listed plugin is registered and enabled in `game.pluginConfigs`.

---

## Tier 1: Compiled Venom Plugin Packages

### Package manifest and hard invariants

Each Tier 1 plugin is a standalone pure-Venom package under `plugins/<name>/package.blood` declaring `caps: []` and zero FFI:

```blood
Package {
    name: "pe-<name>"
    caps: []
    deps: [
        Dep { name: "pe-math", caps: [] }
        Dep { name: "pe-codec", caps: [] }
        Dep { name: "pe-gpu-abi", caps: [] }
        Dep { name: "pe-plugin", caps: [] }
        Dep { name: "gpu", caps: [] }   // GPU-bearing render plugins only
        Dep { name: "abi", caps: [] }
    ]
    test_deps: [
        Dep { name: "verify", caps: [] }
    ]
}
```

Hard architectural invariants enforced across the workspace:

1. **Core never imports plugins:** `packages/*` never depend on `plugins/*`. Cross-plugin communication enters strictly through `pe-plugin` service traits/effects.
2. **Zero `unsafe` and zero FFI in plugins:** Every Tier 1 plugin sets `caps: []`, contains zero `std.Unsafe`, and never sets `allow_ffi: true`. Native OS/GPU/codec/TLS interop is isolated strictly inside `ffi/*` (and never enters `targets/player-web`).
3. **Zero author leakage into shipped players:** `targets/player-web` and `targets/player-desktop` never link `packages/engine`, `packages/pe-script`, or author-only plugins (`pe-terrain`, `pe-pcg`, `pe-importers`, `pe-cinema`, `pe-modeler`, `pe-fluid-studio`, `pe-light-baker`).

### Core contracts (`packages/pe-plugin/`)

| Layer | Module | Key Traits, Services & Compiler Attributes |
| --- | --- | --- |
| Simulation | `pe_plugin` (`sim.blood`, `state.blood`, `ids.blood`) | `SimPlugin<S>`, `PluginState`, `PluginStateStore`, `SimRegistry`, `SimTickCtx`, `SimPhase` (`PrePhysics`, `Animation`, `PostPhysics`), `CarryInfo`, `PluginId`, `WorldPos`, `shift_place` |
| Cross-domain services (5) | `pe_plugin` (`services.blood`) | Typed traits + zero-coupling effect services: `WaterField` / `WaterService`, `AtmosphereField` / `AtmosphereService`, `LightFeed` / `LightService`, `NavProvider` / `NavService`, `PoseProvider` / `PoseService` |
| Compiler attributes & derives | Venom v4 (`compiler/pe_ext/`) | `@deterministic`, `--fp-strict`, `--fuel`, `@component`, `@state`, `@world_coord`, `@pod`, `@gpu_layout(std140 \| std430)`, `@derive(abi.C, abi.Wgsl)`, `@derive(std.SoA4)` + `std.sync.SimPool` |
| Rendering | `pe_plugin` (`render.blood`) + `pe_gpu_abi` | `RenderPlugin<S, R>`, `RenderStage` (`0..=8`), `FrameView`, `RenderPassCtx`, `RenderRegistry` over unified native `wgpu-native` / 36-opcode Wasm WebGPU command stream |
| Authoring | `pe_plugin` (`author.blood`) | `AuthorPlugin`, `CommandDef`, `CommandEffect`, `CommandRegistry`, `SchemaDef`, `SchemaRegistry`, `AuthorCtx`, `Grant` / `GrantSet` (`Read`, `Stage`, `Commit`, `Execute`, `Acquire`, `Native`) + static `GrantRead`..`GrantNative` services |

### Simulation (`SimPlugin<S>`, `PluginState`, `@deterministic`)

- **`SimPlugin<S>`**: Declares `id(p) -> PluginId`, hard `dependencies()` and soft `optional_dependencies()`, `init(p, seed, config_json) -> S`, fixed 60 Hz hooks (`pre_physics`, `animation`, `post_physics`), level transition `carry(...)`, and floating-origin `shift_frame(mut state, delta)`.
- **`@deterministic`, `--fp-strict`, and `SimPool`**: Every simulation tick path carries `@deterministic`. The Venom v4 compiler statically rejects nondeterministic capabilities (`Clock`, `Rng`, `Fs`, `Net`, unordered maps) and compiles with `--fp-strict` (strict IEEE-754 left-associative order, `fp-contract=off` — zero FMA divergence across `macos-arm64`, `linux-x64/arm64`, `windows-x64`, and `wasm32`) over Blood's pure-Venom `std.math`. Multi-threaded 60 Hz inner loops use `std.sync.SimPool` (spin-then-park with serial `wasm32` fallback) and `@derive(std.SoA4)` tables with zero `unsafe`.
- **`PluginState` & `@state`**: Deterministic typed runtime state stored inside simulation state. Implements canonical `snapshot(s) -> Vec<u8>`, `restore(mut s, bytes)`, and `digest(s) -> str` (64-char hex BLAKE3) for checkpoints, saves, rollback, and cross-platform replay proofs. Annotate standard state structs with `@state` to synthesize canonical binary `snapshot`/`restore`/`digest`, or implement `PluginState` directly for compact hot-path buffers. `PluginStateStore` manages sorted active plugin snapshots with atomic `restore_atomic` and Base64 JSON encoding.
- **Component metadata (`@component`)**: Annotate per-entity component structs with `@component` to synthesize canonical JSON Schema, docstrings, bounds validation, and MCP/SDK schema descriptors directly from Venom types (retiring the legacy `crates/pe-macros` proc-macro crate).

### All 5 cross-domain services (`pe_plugin/src/services.blood`)

Core systems (such as `world` rigid-body buoyancy) and sibling plugins query each other without package cycles via both typed traits and Venom effect services (`needs { WaterService }`, etc.):

1. **`WaterField` / `WaterService`** (`pe-ocean`): `sample(point, seconds) -> Option<WaterSurfaceSample>`, `is_clipped`, `waterfall`, `rest_height`, `bank`, `sand_fraction` (with `validate_water_point` / `validate_water_sample`).
2. **`AtmosphereField` / `AtmosphereService`** (`pe-atmosphere`): `sample(point, seconds) -> AtmosphereSample` (live wind vector, rain, snow, clouds, fog, wetness, snow cover, sun direction/strength, cloud/mist density).
3. **`LightFeed` / `LightService`** (`pe-atmosphere`, `pe-vfx`, `pe-fluids`): `collect_lights(mut out: Vec<PluginLight>)` contributing dynamic plugin lights into clustered lighting.
4. **`NavProvider` / `NavService`** (`pe-navigation`): `is_walkable(point) -> bool` and `floor(from, to) -> Option<f32>`.
5. **`PoseProvider` / `PoseService`** (`pe-animation`): `joint_world_matrix(entity, joint) -> Option<pe_math.Mat4>`.

### Floating-origin rebasing (`@world_coord` & `shift_frame`)

The origin of a [streamed world](docs/streaming.md#floating-frame) moves to the cell of its focus on `level.rebased`. The engine moves poses, bodies, and cameras automatically, and Venom provides compiler-checked rebasing for plugin state:

- Tag world-space coordinate fields with **`@world_coord`** (or store `pe_plugin.WorldPos`) so the compiler checks and synthesizes `shift_frame(mut state, delta)` coverage across every world-space position held by your plugin state, moving points by `delta` metres (`WorldPos.shift`, `shift_place`, `shift_world_positions`) at the end of the tick before rendering. Also move cached draw packets and prior-frame motion positions; leave out directions and entity-relative offsets.
- For immutable authored places (`pluginConfigs`, cooked plans, or spatial wave/noise functions), accumulate the total origin shift `origin: pe_math.Vec3` in `PluginState` (included in `snapshot()` so restored runs keep it; omit when zero so non-streaming worlds keep identical digests).
- Every `RenderPlugin` receives the cumulative shift in `FrameView.origin`, and WGSL shaders receive it in `f.origin` (`global.wgsl::Frame` offset `38720`). Use `FrameView.origin_delta(prev_origin)` to rebase persistent GPU positions between frames (accounting for multiple moves, seeks, or rollbacks; a move alone sets neither `reset` nor `camera_cut`).
- In WGSL shaders, subtract `f.origin` from world positions for spatial patterns, wrapping to the pattern period first (`origin_phase` for waves, `anchored_noise` for noise, `opening_place` for non-periodic patterns) so distant coordinates retain full float32 precision and non-moving worlds remain bit-identical.
- A world-space point handed in by a script arrives in the current tick's frame; if stored beside authored places, track its own zero-initialized origin sum.

### GPU ABI & WGSL lockstep (`@pod`, `@gpu_layout`, `@derive(abi.Wgsl)`)

All **234 `.wgsl` shaders** remain preserved in place (`58` core shaders in `packages/render/shaders/`, `packages/world/shaders/stdlib.wgsl`, and `175` plugin shaders under `plugins/*/`). Instead of Rust `#[repr(C)]`, `bytemuck::Pod`, and per-plugin `naga` test dependencies, Venom locks host uniform/storage structs to WGSL at compile time with zero `std.Unsafe`:

```blood
@repr(C, nopad)
@align(16)
@pod
@gpu_layout(std140)
@derive(abi.C, abi.Wgsl)
pub struct WaveParamsGpu {
    pub origin_time: simd<f32, 4>
    pub wind_swell: simd<f32, 4>
}
```

- **`@pod`** guarantees safe zero-copy byte serialization (`std.pod.*`) with no padding holes or `unsafe` casts.
- **`@gpu_layout(std140 | std430)`** + **`@derive(abi.C, abi.Wgsl)`** verifies exact alignment, stride, and field offsets against `@group(0)` (`packages/render/shaders/global.wgsl`, `Frame` = `38,752 B`) and plugin `.wgsl` buffers during `venom check`.
- **`RenderPlugin<S, R>`** declares its `RenderStage` hook points (`PreCompute`, `VertexDeform`, `PreShadow`, `Opaque`, `SkyAndAtmosphere`, `Water`, `Translucent`, `PostLinear`, `Overlay`), uploads typed uniforms in `prepare(...)`, and records compute/render passes in `encode(...)` against `pe_gpu_abi.CommandEncoder` — executing identically on native `wgpu-native` (`player-desktop`) and the 36-opcode linear-memory WebGPU command stream (`player-web` + `web/player.mjs`).

### Authoring (`AuthorPlugin` & typed `Grant` capabilities)

- **`AuthorPlugin`** registers dynamic CLI/MCP commands (`CommandDef` into `CommandRegistry` with domain, `CommandEffect`, required `Grant`, signature, result shape, and MCP underscore-collision validation), registers JSON component schemas (`SchemaDef` into `SchemaRegistry`), handles `scene.patch` operations, and performs offline asset cooking.
- **Typed `Grant` enforcement**: Every mutating or live command declares an explicit `Grant` (`read`, `stage`, `commit`, `execute`, `acquire`, `native`), enforced both dynamically by `CommandRegistry.authorize` (`dispatch_author_command`) and statically through Venom effect services (`needs { GrantStage }`, `needs { GrantCommit }`, etc.). See [docs/plugins.md](docs/plugins.md) for authoring hooks.

### Zero-cost dormancy, project data, and topological ordering

- **Zero-cost dormancy**: Plugins not enabled in `game.pluginConfigs.<id>` are omitted by `RenderRegistry.active_ids` and never instantiate `PluginState` or GPU pipelines, incurring zero CPU memory, zero GPU buffers, and zero per-tick cost.
- **Project & entity data**: Project configuration lives under `game.pluginConfigs.<id>`; per-entity component payloads live under `entity.components.PluginData["<id>.<Comp>"]` and enter project validation and replay fingerprints.
- **Topological ordering**: `SimRegistry` sorts all registered plugins canonically by `dependencies()` and `optional_dependencies()`, atomically rejecting cycles on registration and verifying required-dependency closure via `validate_enabled`.

### Native `--plugins=...` pruning (`pe build --custom`)

[`targets/pe/src/custom_build.blood`](targets/pe/src/custom_build.blood) (391 LOC) retires the legacy 2,735-LOC Rust `custom_build.rs` Cargo wrapper generator with native Venom plugin pruning:

```sh
# Auto-detect enabled plugins from game.json and emit/compile a pruned web player
./pe build --custom ./my-game --target web --output ./dist/custom-web --compile --release

# Explicitly select plugins (transitive required_deps resolved automatically, e.g. modeler -> importers,pcg)
./pe build --custom --target desktop --plugins ocean,atmosphere,ui --output ./dist/custom-desktop --compile --release

# Link a third-party Venom plugin package alongside stock plugins
./pe build --custom ./my-game --target pe --add-plugin my-plugin=/abs/path/to/my-plugin --output ./dist/custom-pe --compile --release

# Minimal core target with zero first-party plugins (or all target-supported plugins)
./pe build --custom --target web --no-plugins --output ./dist/core-web --compile --release
./pe build --custom --target web --all-plugins --output ./dist/full-web --compile --release
```

`plan_custom_build` computes the bitmask `PluginFilter` + transitive `required_deps` closure, strips author-only plugins from `web` and `desktop` targets, emits a minimal `package.blood`, target entry (`src/lib.blood` or `src/main.blood`), and `custom-build.json` receipt, and invokes `venom build <pkg> --release --fp-strict` (plus `--target wasm32 --opt z` for `web`) with `--remap-path-prefix` path sanitization (`targets/pe/src/fork.blood`) so release binaries contain zero host machine paths.

### Static registration across the 3 Venom assembly targets

- **`targets/pe/` (`pe`, `10.27 MiB`):** Links `engine`, `world`, `art`, `interface`, `pe-script`, `pe.ffi.{codecs,net-tls}`, and **all 22/22 compiled Tier 1 plugins** (`266` plugin commands + `65` core = `331` total commands, `120` schemas, `274` direct MCP tools, `0` GPU dependencies).
- **`targets/player-desktop/` (`psychoengine-player`, `6.86 MiB`):** Links `art`, `world`, `interface`, full `render`, **15 runtime/visual/network plugins**, and isolated native FFI (`pe.ffi.{sdl3,wgpu,crash,codecs,net-tls}` + `objc`) — zero author-only plugins, zero `engine`, zero `pe-script`.
- **`targets/player-web/` (`player-web.wasm.br`, `1.28 MiB`):** Freestanding `wasm32-unknown-unknown` `cdylib` linking `art`, `world`, `interface`, full `render`, and **15 runtime/visual/network plugins** — `caps: []`, **`0` FFI**, **`0` Rust staticlibs**, **`0` host imports**, zero author-only plugins.

### All 22 compiled Tier 1 Venom plugins (`plugins/*`)

#### Group A — Simulation, rendering & authoring plugins (11)

| Package | Venom Source | Plugin ID | Preserved WGSL | Cmds / Schemas | Services & Domain |
| --- | --- | --- | --- | ---: | --- |
| `pe-ocean` | `plugins/ocean` | `ocean` | `plugins/ocean/` (`15`) | `12 / 4` | **`WaterField`**: spectral waves, hydrodynamics, bounded hydrology, buoyancy, wakes, spray, WebGPU water |
| `pe-atmosphere` | `plugins/atmosphere` | `atmosphere` | `plugins/atmosphere/` (`19`) | `12 / 4` | **`AtmosphereField`**, **`LightFeed`**: physical sky, weather regions, volumetric clouds, wind, precipitation, lightning |
| `pe-vfx` | `plugins/vfx` | `vfx` | `plugins/vfx/` (`22`) | `24 / 3` | **`LightFeed`**: deterministic particles, VIR1/WGSL module compiler, flipbook baker, GPU particles |
| `pe-cloth` | `plugins/cloth` | `cloth` | `plugins/cloth/` (`8`) | `9 / 16` | XPBD textiles, garments, sails, hair-strand groom, deformation bindings, WebGPU cloth |
| `pe-fluids` | `plugins/fluids` | `fluids` | `plugins/fluids/` (`66`) | `10 / 5` | **`LightFeed`**: grid gas, shallow water, FLIP liquids, thermal light, 3D GPU fire/smoke/water/mud |
| `pe-vegetation` | `plugins/vegetation` | `vegetation` | `plugins/vegetation/` (`5`) | `11 / 3` | Plot ecology, species trait profiles, seasons, wind/trampling/bend response, GPU foliage |
| `pe-audio` | `plugins/audio` | `audio` | — | `8 / 5` | Adaptive score clock, room/portal/Doppler acoustics, DSP library, real-time & offline 48 kHz synthesis |
| `pe-animation` | `plugins/character-animation` | `character-animation` (`animation`) | — | `9 / 25` | **`PoseProvider`**: animation graphs, rig IK/FBIK, motion matching, attention, physical puppet, facial speech |
| `pe-vehicles` | `plugins/vehicles` | `vehicles` | — | `9 / 6` | Modular powertrains, suspension, tires, propulsion, aerofoils, hover, detachable modules |
| `pe-destruction` | `plugins/destruction` | `destruction` | `plugins/destruction/` (`4`) | `17 / 10` | Structural fracture graphs, support paths, rigid-body handoff, cosmetic debris |
| `pe-crowds` | `plugins/crowds` | `crowds` | `plugins/crowds/` (`4`) | `9 / 2` | Crowd steering, formations, flow fields, reservation queues, pedestrian districts, GPU crowds |

#### Group B — Optional runtime & networking plugins (4)

| Package | Venom Source | Plugin ID | Shipped in Stock Players? | Cmds / Schemas | Services & Domain |
| --- | --- | --- | --- | ---: | --- |
| `pe-navigation` | `plugins/navigation` | `navigation` | Yes (optional via `--plugins`) | `8 / 3` | **`NavProvider`**: 3D walk-mesh baking, dynamic blocker rebaking, traversal links, crowd avoidance |
| `pe-npc` | `plugins/npc` | `npc` | Yes (optional via `--plugins`) | `4 / 4` | Vision/hearing/proximity perception, typed fact memory, declarative policies, claimable spatial spots |
| `pe-ui` | `plugins/ui` | `ui` | Yes (optional via `--plugins`) | `7 / 1` | Portable JSX/CSS layout (`interface`), typography, world billboards, 3D diegetic panels (`packages/render/shaders/{ui,ui-surface}.wgsl`) |
| `pe-network` | `plugins/network` | `network` | Stock runtime (`pe-network` client/room protocol; host/relay in `pe`) | `27 / 2` | Lockstep & server-projected multiplayer rooms, spatial sharding, relays, and dedicated `pe host` servers |

#### Group C — Authoring-only plugins (7 — `0 B` in shipped web/desktop players)

| Package | Venom Source | Plugin ID | Preserved WGSL | Cmds / Schemas | Required Deps & Domain |
| --- | --- | --- | --- | ---: | --- |
| `pe-terrain` | `plugins/terrain` | `terrain` (`mesh-terrain`) | `plugins/terrain/` (`1`) | `5 / 5` | Partitioned 3D Mesh Terrain: landforms, hydraulic/thermal GPU erosion, 3D SDF caves/arches/overhangs, pads/roads/rivers/lakes, triplanar PBR, topo audits |
| `pe-pcg` | `plugins/pcg` | `pcg` | — | `21 / 6` | Curves, sweeps, 2D boolean polygons, 3D terrain-aware scatter/PCG graphs, walkable interiors, collision fitting |
| `pe-importers` | `plugins/importers` | `importers` | — | `28 / 3` | Interchange glTF/FBX/USD/OBJ/STL/PLY/KTX2/Draco importers, character assembly, Fab provenance |
| `pe-cinema` | `plugins/cinema` | `cinema` | — | `21 / 5` | Offline multi-shot timelines, lens/optics, focus solving, actor direction, OpenEXR/MP4/WebM/WAV delivery |
| `pe-modeler` | `plugins/modeler` | `modeler` | — | `9 / 6` | Requires `importers`, `pcg`: procedural 3D model construction, bevels, boolean parts, measurements, surface inspection |
| `pe-fluid-studio` | `plugins/fluid-studio` | `fluid-studio` | `plugins/fluid-studio/` (`31`) | `4 / 1` | Offline authoring solver & recipe bakery for smoke, fire, steam, and explosion simulations |
| `pe-light-baker` | `plugins/light-baker` | `light-baker` | — | `2 / 1` | Offline `PELIGHT1` path-traced bounce light baking, probe wall-distance marching, worst-tile inspection |

*(Total: **22 / 22 compiled Tier 1 plugins**, **266 plugin commands**, **120 component schemas**, `0` command or MCP tool collisions.)*

---

## Tier 2: Pure-Venom Kits (`packages/pe-kits/` & `kits/*`)

Tier 2 kits are portable, pure-Venom gameplay libraries (`caps: []`, `@deterministic`, `--fuel`-metered, `0` FFI) compiled in [`packages/pe-kits/`](packages/pe-kits/package.blood) alongside their JSON manifests and assets under `kits/` (see [docs/kits.md](docs/kits.md)):

- **All 6 shipped kits:** `actions`, `cadence` (v1 + v2 + `rhythm` `BeatGrid`), `dialogue`, `inventory`, `quest`, and `saves` (`1.1.0`), plus `pe_kits.KitRegistry`, multi-kit `CompositeKitModule` (`world.GameplayModule`), and boilerplate-free `.venom` script templates for `pe run *.venom`.
- **Verified Native == Wasm32 parity:** `9/9` 256-bit BLAKE3 bit-exact channels across native ARM64 and freestanding `0`-import `wasm32` (`233.10 KiB` `.wasm.br` together with `world`, `0 B` steady-state linear memory growth).

A kit that depends on one or more Tier 1 compiled plugins declares them in its `kit.json` manifest:

```json
{
  "id": "harbour-kit",
  "version": "1.0.0",
  "requiresPlugins": ["ocean", "atmosphere"]
}
```

When a project installs or applies the kit, PsychoEngine verifies that every ID in `requiresPlugins` is valid, registered, and enabled in `game.pluginConfigs`.

---

## Zero-leak verification checklist

Run these checks from the repository root for every new or modified Tier 1 Venom plugin package `plugins/<name>` to verify `caps: []` purity, `@deterministic` compliance, `@gpu_layout` / WGSL lockstep, browser `wasm32` compatibility, and full test/PBT coverage:

```sh
# 1. Strict typecheck, caps: [] purity, @deterministic & @gpu_layout lockstep
venom check --all-errors plugins/<name>

# 2. Soundness and style lint (must report 0 lint findings)
venom lint plugins/<name>

# 3. Full dev + release unit, deterministic replay, and pkg/verify PBT suites
venom test --release plugins/<name>

# 4. Browser wasm32 zero-FFI / zero-author-leakage check
venom check --all-errors --target wasm32-unknown-unknown targets/player-web

# 5. Cross-plugin determinism gauntlet, 8 exhaustive BFS models & 32 PBTs
venom test --release packages/pe-verify
```
