# PsychoEngine Plugin Developer Guide

First-party plugins in this repository use the [MIT license](LICENSE) (Copyright (c) 2026 John Osman-Short) and ship compiled directly inside PsychoEngine's Venom workspace ([`workspace.blood`](workspace.blood)).

## Two-tier plugin architecture

PsychoEngine has two tiers of extensions, both 100% pure Venom (`caps: []`, zero `std.Unsafe`, zero FFI):

1. **Tier 1 — Compiled Venom Plugin Packages (`plugins/*`)**: High-performance simulation, rendering, and authoring subsystems written in pure Venom and paired with preserved `.wgsl` shaders (`plugins/*/`). Statically compiled into PsychoEngine assembly targets (`targets/pe`, `targets/player-desktop`, `targets/player-web`) with zero secondary VM overhead, zero ABI marshalling, compile-time `@deterministic` and `@gpu_layout` checking, and build-time selection for custom players.
2. **Tier 2 — Pure-Venom Kits (`packages/pe-kits/` & `kits/*`)**: Portable, pure-Venom gameplay libraries (`world.GameplayModule`, `caps: []`, `@deterministic`, `--fuel`-metered), component schemas, `.venom` script templates, prefabs, and scenes managed via `pe_kits.KitRegistry` and `kit.*` operations. Kits declare any Tier 1 compiled plugins they depend on via `"requiresPlugins": ["ocean", ...]` in `kit.json`; applying a kit validates that every listed plugin is registered and enabled in `game.pluginConfigs`.

---

## Deciding What Goes in Engine Core vs. a Plugin

PsychoEngine follows the **Unreal Engine 5/6 extension-seam model**: keep the engine core lean, fast for 1,000-unit baseline games, and free of optional feature bloat; put optional/specialized systems in **opt-in plugins (`plugins/*`)** behind narrow, generic engine-owned swap points. (See also [`AGENTS.md`](AGENTS.md) for contributor & zero-cost dormancy rules.)

### Decision matrix

| Question | Keep in **Core (`packages/*`)** | Put in a **Plugin (`plugins/*`)** |
| :--- | :--- | :--- |
| **Who needs it?** | Almost every shipping 3D game (default LBS skinning, base forward/depth/shadow/motion pass, built-in TSR, rigid-body physics, `Arcade` tick & `std.Cow` rollback). | Only some games, or only opted-in hero actors inside a game (DQ skinning, corrective shapes, ML Deformer, hair groom, cloth, ocean, fluids, destruction, VFX Niagara, crowds, vehicles, VOIP, cutscene video). |
| **Is it an alternative or upgrade?** | No — it is the default baseline. | Yes — it swaps out or layers onto a working baseline (custom deformers over LBS; DLSS/FSR/XeSS/MetalFX over TSR; VSM over CSM; FFT bloom over pyramid bloom; RVT, Burley SSS profiles, Eye, ReSTIR/MegaLights/NRC/HWRT). |
| **Is it authoring / offline only?** | Never — shipped players must carry `0 B` of offline cookers, bakers, importers, or diagnostic tools. | Yes — author-only plugins (`pe-terrain`, `pe-pcg`, `pe-importers`, `pe-cinema`, `pe-modeler`, `pe-fluid-studio`, `pe-light-baker`, offline path tracer) stay out of `player-desktop` and `player-web`. |
| **Does it add WGSL or native FFI weight?** | Minimal, shared across all games. | Large shaders, vendor SDKs, or OS frameworks (`MetalFX`, MediaFoundation/AVFoundation, OpenSSL/TLS, `ufbx`). |
| **Coupling vs. seam cost** | Tightly coupled to core bind groups, cluster residency, or physics contact/rollback loops — keep in core **only if strictly O(1) dormant** (`0` GPU leases, `0` heap allocs, `0` per-actor scans when off). | Cleanly expressible through one of the 5 engine-owned seams below. |

### Engine-owned swap & extension seams

When adding an optional capability, **do not** add new fields/passes directly to `PainterExtras`, `StageMotion`, `LivingModels`, or core `.wgsl` shaders. Hook into (or minimally extend) one generic engine seam:

1. **Mesh Deformation / Skinning Swap Point** *(UE `UMeshDeformer`)*: `LivingModels.vertex_jobs` + `VertexMotion` + `SKIN_REPLACED` bypass + shared HWRT BLAS view. Core owns zero-overhead default GPU LBS; plugins (`plugins/deformer`, `plugins/cloth`) compute deformed `(pos, normal, tangent)` **once per picture** only for opted-in figures, feeding main pass, depth, shadows, motion vectors, VisBuffer, and HWRT without double-skinning or allocating buffers for unopted crowd units.
2. **Render & Post-Process Extensions** *(UE `ISceneViewExtension`)*: `RenderPlugin<S, R>` stages (`PreCompute`..`Overlay`) plus narrow swap traits (`ShadowProvider`, `LightingExtension`, `SubsurfaceExtension`, `BloomExtension`).
3. **Temporal Upscaler Swap** *(UE `ITemporalUpscaler`)*: Built-in TSR stays in core; vendor upscalers plug in behind `UpscalerProvider`.
4. **Simulation & Cross-Domain Services**: `SimPlugin<S>` / `world.WorldPlugin` + `pe-plugin` service traits (`WaterField`, `AtmosphereField`, `LightFeed`, `NavProvider`, `PoseProvider`, `SkyProvider`).
5. **Authoring & Offline Tools**: `AuthorPlugin` + `CommandRegistry` + `SchemaRegistry` + typed `Grant` capabilities.

### Mandatory zero-cost dormancy rules (1,000-unit protection)

- **O(1) when dormant:** Disabled plugins and unused optional features must return in O(1) on load, tick, and draw — never scan all actors/instances/bodies, never re-parse `asset.settings` JSON inside entity loops, and never allocate diagnostic strings per frame for skipped stages.
- **Per-actor opt-in only:** Never flip a global scene mode or allocate per-actor GPU buffers for all 1,000 units when only a few hero characters opt into a feature.
- **Compile-time stripping (`// #if pe-*`):** Wrap optional host wiring in balanced `// #if pe-<name>` / `// #endif pe-<name>` blocks handled by `custom_player.blood` / `custom_runtime.blood` so games that do not link a plugin carry zero code, zero shaders, and zero per-picture work.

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
| Compiler attributes & derives | Venom compiler (pinned in [`scripts/venom.pin`](scripts/venom.pin)) | `@deterministic`, `--fp-strict`, `--fuel`, `@component`, `@state`, `@world_coord`, `@pod`, `@gpu_layout(std140 \| std430)`, `@derive(abi.C, abi.Wgsl)`, `@derive(std.SoA4)` + `std.sync.SimPool` |
| Rendering | `pe_plugin` (`render.blood`) + `pe_gpu_abi` | `RenderPlugin<S, R>`, `RenderStage` (`0..=9`), `FrameView`, `RenderPassCtx`, `RenderRegistry` over unified native `wgpu` / 36-opcode Wasm WebGPU command stream |
| Authoring | `pe_plugin` (`author.blood`) | `AuthorPlugin`, `CommandDef`, `CommandEffect`, `CommandRegistry`, `SchemaDef`, `SchemaRegistry`, `AuthorCtx`, `Grant` / `GrantSet` (`Read`, `Stage`, `Commit`, `Execute`, `Acquire`, `Native`) + static `GrantRead`..`GrantNative` services |

### Simulation (`SimPlugin<S>`, `PluginState`, `@deterministic`)

- **`SimPlugin<S>`**: Declares `id(p) -> PluginId`, hard `dependencies()` and soft `optional_dependencies()`, `init(p, seed, config_json) -> S`, fixed 60 Hz hooks (`pre_physics`, `animation`, `post_physics`), level transition `carry(...)`, and floating-origin `shift_frame(mut state, delta)`.
- **`@deterministic`, `--fp-strict`, and `SimPool`**: Every simulation tick path carries `@deterministic`. The Venom compiler statically rejects nondeterministic capabilities (`Clock`, `Rng`, `Fs`, `Net`, unordered maps) and compiles with `--fp-strict` (strict IEEE-754 left-associative order, `fp-contract=off` — zero FMA divergence across `macos-arm64`, `linux-x64/arm64`, `windows-x64`, and `wasm32`) over Blood's pure-Venom `std.math`. Multi-threaded 60 Hz inner loops use `std.sync.SimPool` (spin-then-park, one thread in the browser player without threads) and `@derive(std.SoA4)` tables with zero `unsafe`.
- **`PluginState` & `@state`**: Deterministic typed runtime state stored inside simulation state. Implements canonical `snapshot(s) -> Vec<u8>`, `restore(mut s, bytes)`, and `digest(s) -> str` (64-char hex BLAKE3) for checkpoints, saves, rollback, and cross-platform replay proofs. Annotate standard state structs with `@state` to synthesize canonical binary `snapshot`/`restore`/`digest`, or implement `PluginState` directly for compact hot-path buffers. `PluginStateStore` manages sorted active plugin snapshots with atomic `restore_atomic` and Base64 JSON encoding.
- **Component metadata (`@component`)**: Annotate per-entity component structs with `@component` to synthesize canonical JSON Schema, docstrings, bounds validation, and MCP/SDK schema descriptors directly from Venom types.

### All 5 cross-domain services (`pe_plugin/src/services.blood`)

Core systems (such as `world` rigid-body buoyancy) and sibling plugins query each other without package cycles via both typed traits and Venom effect services (`needs { WaterService }`, etc.):

1. **`WaterField` / `WaterService`** (`pe-ocean`): `sample(point, seconds) -> Option<WaterSurfaceSample>`, `is_clipped`, `waterfall`, `rest_height`, `bank`, `sand_fraction` (with `validate_water_point` / `validate_water_sample`).
2. **`AtmosphereField` / `AtmosphereService`** (`pe-atmosphere`): `sample(point, seconds) -> AtmosphereSample` (live wind vector, rain, snow, clouds, fog, wetness, snow cover, sun direction/strength, cloud/mist density).
3. **`LightFeed` / `LightService`** (`pe-atmosphere`, `pe-vfx`, `pe-fluids`): `collect_lights(mut out: Vec<PluginLight>)` gives the scene point lamps that come and go. Both players ask for them at each picture, from the state of the tick, so they are right after a rollback, a seek and in a paused picture. They stand behind the scene's own lamps in the same list. At most 128 of them light a picture: the highest `priority` first, then those that look largest from the camera, then the order in which they came. They cast no shadow. Bounced light and mirrored surroundings leave them out, also those that burn all the time: give a lamp that stays, such as a street lamp of a place, to the scene. A game without them pays one empty check per picture and has no code for them in its shaders. A player that links such a plugin says so when a scene opens (`web_plugin_lamps`, `desktop_plugin_lamps`): without that the first lamp makes the shaders anew in the middle of the game.
4. **`NavProvider` / `NavService`** (`pe-navigation`): `is_walkable(point) -> bool` and `floor(from, to) -> Option<f32>`.
5. **`PoseProvider` / `PoseService`** (`pe-animation`): `joint_world_matrix(entity, joint) -> Option<pe_math.Mat4>`.

### Floating-origin rebasing (`@world_coord` & `shift_frame`)

The origin of a [streamed world](docs/streaming.md#floating-frame) moves to the cell of its focus on `level.rebased`. The engine moves poses, bodies, and cameras automatically, and Venom provides compiler-checked rebasing for plugin state:

- Tag world-space coordinate fields with **`@world_coord`** (or store `pe_plugin.WorldPos`) so the compiler checks and synthesizes `shift_frame(mut state, delta)` coverage across every world-space position held by your plugin state, moving points by `delta` metres (`WorldPos.shift`, `shift_place`, `shift_world_positions`) at the end of the tick before rendering. Also move cached draw packets and prior-frame motion positions; leave out directions and entity-relative offsets.
- For immutable authored places (`pluginConfigs`, cooked plans, or spatial wave/noise functions), accumulate the total origin shift `origin: pe_math.Vec3` in `PluginState` (included in `snapshot()` so restored runs keep it; omit when zero so non-streaming worlds keep identical digests).
- Every `RenderPlugin` receives the cumulative shift in `FrameView.origin`, and WGSL shaders receive it in `f.origin` (`global.wgsl::Frame` offset `38800`). Use `FrameView.origin_delta(prev_origin)` to rebase persistent GPU positions between frames (accounting for multiple moves, seeks, or rollbacks; a move alone sets neither `reset` nor `camera_cut`).
- In WGSL shaders, subtract `f.origin` from world positions for spatial patterns, wrapping to the pattern period first (`origin_phase` for waves, `anchored_noise` for noise, `opening_place` for non-periodic patterns) so distant coordinates retain full float32 precision and non-moving worlds remain bit-identical.
- A world-space point handed in by a script arrives in the current tick's frame; if stored beside authored places, track its own zero-initialized origin sum.

### GPU ABI & WGSL lockstep (`@pod`, `@gpu_layout`, `@derive(abi.Wgsl)`)

The engine has **256 `.wgsl` shaders** (`55` core shaders in `packages/render/shaders/`, `3` in `packages/world/shaders/`, and `198` plugin shaders under `plugins/*/`). Venom locks host uniform/storage structs to WGSL at compile time with zero `std.Unsafe`:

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
- **`@gpu_layout(std140 | std430)`** + **`@derive(abi.C, abi.Wgsl)`** verifies exact alignment, stride, and field offsets against `@group(0)` (`packages/render/shaders/global.wgsl`, `Frame` = `38,848 B`) and plugin `.wgsl` buffers during `venom check`.
- **`RenderPlugin<S, R>`** declares its `RenderStage` hook points (`PreCompute`, `VertexDeform`, `MeshRefine`, `PreShadow`, `Opaque`, `SkyAndAtmosphere`, `Water`, `Translucent`, `PostLinear`, `Overlay`), uploads typed uniforms in `prepare(...)`, and records compute/render passes in `encode(...)` against `pe_gpu_abi.CommandEncoder` — executing identically on native `wgpu` (`player-desktop`) and the 36-opcode linear-memory WebGPU command stream (`player-web` + `web/player.mjs`).

### Authoring (`AuthorPlugin` & typed `Grant` capabilities)

- **`AuthorPlugin`** registers dynamic CLI/MCP commands (`CommandDef` into `CommandRegistry` with domain, `CommandEffect`, required `Grant`, signature, result shape, and MCP underscore-collision validation), registers JSON component schemas (`SchemaDef` into `SchemaRegistry`), and performs offline asset cooking.
- **Typed `Grant` enforcement**: Every mutating or live command declares an explicit `Grant` (`read`, `stage`, `commit`, `execute`, `acquire`, `native`), enforced both dynamically by `CommandRegistry.authorize` (`dispatch_author_command`) and statically through Venom effect services (`needs { GrantStage }`, `needs { GrantCommit }`, etc.). See [docs/plugins.md](docs/plugins.md) for authoring hooks.

### Zero-cost dormancy, project data, and topological ordering

- **Zero-cost dormancy**: Plugins not enabled in `game.pluginConfigs.<id>` are omitted by `RenderRegistry.active_ids` and never instantiate `PluginState` or GPU pipelines, incurring zero CPU memory, zero GPU buffers, and zero per-tick cost.
- **Project & entity data**: Project configuration lives under `game.pluginConfigs.<id>`; per-entity component payloads live under `entity.components.PluginData["<id>.<Comp>"]` and enter project validation and replay fingerprints.
- **Topological ordering**: `SimRegistry` sorts all registered plugins canonically by `dependencies()` and `optional_dependencies()`, atomically rejecting cycles on registration and verifying required-dependency closure via `validate_enabled`.

### Choosing plugins for a custom player (`pe build --custom`)

```sh
# A desktop player with the plugins that game.json names and one that comes with the game
./pe build --custom ./my-game --target desktop --add-plugin my-plugin=/abs/path/to/my-plugin --output ./dist/player --release --compile

# Choose the engine's plugins by hand (what they depend on comes along)
./pe build --custom --target desktop --plugins ocean,atmosphere --output ./dist/player --release
```

The output is a standalone workspace. `custom-build.json` records the links, presentation providers and simulation slots. Desktop players report their selection with `--about` and accept `--check PROJECT`. Use `--compile` for the executable or WebAssembly build. See `pe build --custom --help` for target options.

Keep new generators and simulations under `plugins/`. A basic crowd game should pay for the pose and draw operations it uses. Leave only shared primitives and small data contracts in core. Enclose optional fields, adapters and call sites in paired `// #if pe-<name>` and `// #endif pe-<name>` lines so the custom player can discard them before compilation. A runtime boolean alone leaves the code in the binary.

For example, `pe-sdf` selects a retained surface provider. It uses the ordinary skin palette and render passes and has no tick slot. Configure `pluginConfigs.sdf` and [budget the dynamic geometry](docs/materials.md#local-cut-surfaces) in the game. The two build options are independent.

The custom player resolves the `pe-mesh-patches` capability in [custom_runtime.blood](targets/pe/src/custom_runtime.blood). Core can retain opaque per-actor edits, bind palettes and replace geometry without importing a surface provider. Keep provider code behind its own package guard, such as `// #if pe-sdf`. Another generator can select the same capability without linking the field extractor.

```sh
./pe build --custom --target desktop --plugins sdf --output ./dist/surfaces --release
./pe build --custom --target web --plugins destruction --output ./dist/fracture --release
```

**A plugin of your own** is a package with two types: `SimState`, and `Sim<O>`, which implements `world.WorldPlugin<SimState, O>`. Its hooks get the project, the ground, the physics, the poses and the services of the other plugins ([`plugin_contract.blood`](packages/world/src/plugin_contract.blood)). [`tests/fixtures/stand-in-units`](tests/fixtures/stand-in-units) is a whole one. A game turns it on in `game.pluginConfigs` by its ID, and a player without that plugin refuses the game.

### Static registration across the 3 Venom assembly targets

- [The CLI](targets/pe/package.blood) owns the authoring catalog and selects simulation and presentation providers.
- [Desktop](targets/player-desktop/package.blood) and [web](targets/player-web/package.blood) players consume the runtime plugins. Stock players link a broad set for development. Use custom targets to exclude unselected packages from production.

### Registered Tier 1 Venom plugins

The following IDs come from the [CLI registry](targets/pe/src/plugin_catalog.blood). Count IDs when checking a selection. Some packages under `plugins/` support other features without a separate menu entry, including [voice chat](plugins/voip/) and [offline path tracing](plugins/path-tracer/).

#### Group A — Simulation, rendering & authoring plugins (13)

| Package | Venom Source | Plugin ID | Preserved WGSL | Cmds / Schemas | Services & Domain |
| --- | --- | --- | --- | ---: | --- |
| `pe-ocean` | `plugins/ocean` | `ocean` | `plugins/ocean/` (`15`) | `12 / 4` | **`WaterField`**: spectral waves, hydrodynamics, bounded hydrology, buoyancy, wakes, spray, WebGPU water |
| `pe-atmosphere` | `plugins/atmosphere` | `atmosphere` | `plugins/atmosphere/` (`20`) | `12 / 4` | **`AtmosphereField`**, **`LightFeed`**: physical sky, weather regions, volumetric clouds, wind, precipitation, lightning |
| `pe-vfx` | `plugins/vfx` | `vfx` | `plugins/vfx/` (`23`) | `24 / 3` | **`LightFeed`**: deterministic particles, VIR1/WGSL module compiler, flipbook baker, GPU particles |
| `pe-cloth` | `plugins/cloth` | `cloth` | `plugins/cloth/` (`8`) | `9 / 16` | XPBD textiles, garments, sails, hair-strand groom, deformation bindings, WebGPU cloth |
| `pe-fluids` | `plugins/fluids` | `fluids` | `plugins/fluids/` (`66`) | `10 / 5` | **`LightFeed`**: grid gas, shallow water, FLIP liquids, thermal light, 3D GPU fire/smoke/water/mud |
| `pe-vegetation` | `plugins/vegetation` | `vegetation` | `plugins/vegetation/` (`9`) | `11 / 3` | Plot ecology, species trait profiles, seasons, wind/trampling/bend response, GPU foliage |
| `pe-audio` | `plugins/audio` | `audio` | — | `8 / 5` | Adaptive score clock, room/portal/Doppler acoustics, DSP library, real-time & offline 48 kHz synthesis |
| `pe-animation` | `plugins/character-animation` | `character-animation` (`animation`) | — | `9 / 27` | **`PoseProvider`**: animation graphs, rig IK/FBIK, motion matching, attention, physical puppet, facial speech |
| `pe-vehicles` | `plugins/vehicles` | `vehicles` | — | `9 / 6` | Modular powertrains, suspension, tires, propulsion, aerofoils, hover, detachable modules |
| `pe-destruction` | `plugins/destruction` | `destruction` | `plugins/destruction/` (`5`) | `17 / 10` | Structural fracture graphs, support paths, rigid-body handoff, cosmetic debris |
| `pe-sdf` | [plugins/sdf](plugins/sdf) | `sdf` | — | `0 / 0` | Object-local distance fields, skinned surface extraction and segment queries |
| `pe-deformer` | [plugins/deformer](plugins/deformer) | `deformer` | — | `0 / 0` | [Dual-quaternion skinning](docs/models.md#dual-quaternion-skinning), soft body surfaces and ML deformation on selected figures |
| `pe-displacement` | [plugins/displacement](plugins/displacement) | `displacement` | `plugins/displacement/` (`4`) | `0 / 0` | [Displacement](docs/materials.md#displacement): finer triangles on the graphics card for surfaces that their height maps move |
| `pe-crowds` | `plugins/crowds` | `crowds` | `plugins/crowds/` (`4`) | `9 / 2` | Crowd steering, formations, flow fields, reservation queues, pedestrian districts, GPU crowds |

#### Group B — Optional runtime & networking plugins (4)

| Package | Venom Source | Plugin ID | Shipped in Stock Players? | Cmds / Schemas | Services & Domain |
| --- | --- | --- | --- | ---: | --- |
| `pe-navigation` | `plugins/navigation` | `navigation` | Yes (optional via `--plugins`) | `8 / 3` | **`NavProvider`**: 3D walk-mesh baking, dynamic blocker rebaking, traversal links, crowd avoidance |
| `pe-npc` | `plugins/npc` | `npc` | Yes (optional via `--plugins`) | `4 / 4` | Vision/hearing/proximity perception, typed fact memory, declarative policies, claimable spatial spots |
| `pe-ui` | `plugins/ui` | `ui` | Yes (optional via `--plugins`) | `7 / 1` | Portable JSX/CSS layout (`interface`), typography, world billboards, 3D diegetic panels (`packages/render/shaders/{ui,ui-surface}.wgsl`) |
| `pe-network` | `plugins/network` | `network` | Stock runtime (`pe-network` client/room protocol; host/relay in `pe`) | `27 / 2` | Lockstep & server-projected multiplayer rooms, spatial sharding, relays, and dedicated `pe host` servers |

#### Group C — Authoring-only plugins (9 — `0 B` in shipped web/desktop players)

| Package | Venom Source | Plugin ID | Preserved WGSL | Cmds / Schemas | Required Deps & Domain |
| --- | --- | --- | --- | ---: | --- |
| `pe-terrain` | `plugins/terrain` | `terrain` (`mesh-terrain`) | `plugins/terrain/` (`1`) | `5 / 5` | Partitioned 3D Mesh Terrain: landforms, hydraulic/thermal GPU erosion, 3D SDF caves/arches/overhangs, pads/roads/rivers/lakes, triplanar PBR, topo audits |
| `pe-pcg` | `plugins/pcg` | `pcg` | `plugins/pcg/` (`1`) | `21 / 6` | Curves, sweeps, 2D boolean polygons, 3D terrain-aware scatter/PCG graphs, walkable interiors, collision fitting |
| `pe-importers` | `plugins/importers` | `importers` | — | `28 / 3` | Interchange glTF/FBX/USD/OBJ/STL/PLY/KTX2/Draco importers, character assembly, Fab provenance |
| `pe-cinema` | `plugins/cinema` | `cinema` | — | `21 / 5` | Offline multi-shot timelines, lens/optics, focus solving, actor direction, OpenEXR/MP4/WebM/WAV delivery |
| `pe-modeler` | `plugins/modeler` | `modeler` | — | `11 / 0` | Requires `importers`, `pcg`: procedural 3D model construction, bevels, boolean parts, measurements, surface inspection |
| `pe-fluid-studio` | `plugins/fluid-studio` | `fluid-studio` | `plugins/fluid-studio/` (`32`) | `4 / 1` | Offline authoring solver & recipe bakery for smoke, fire, steam, and explosion simulations |
| `pe-light-baker` | `plugins/light-baker` | `light-baker` | — | `2 / 1` | Offline `PELIGHT1` path-traced bounce light baking, probe wall-distance marching, worst-tile inspection |
| `pe-physics-debugger` | `plugins/physics-debugger` | `physics-debugger` | — | `2 / 0` | Recordings of a physics run (`CVD1`): bodies with their `layer`, `mask`, `overlaps` and `group`, contacts, joints and queries, and the first difference between two runs |
| `pe-insights` | `plugins/insights` | `insights` | — | `2 / 0` | Frame profiler panel: percentiles, hitches, allocation hot spots, Chrome/Perfetto trace export |

The **26 registered plugins** provide **274 plugin commands** and **116 component schemas**. No commands or MCP tools share a name.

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
