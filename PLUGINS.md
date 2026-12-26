# PsychoEngine Plugin Developer Guide

First-party plugins in this repository use the [MIT license](LICENSE) (Copyright (c) 2026 John Osman-Short) and ship compiled directly inside PsychoEngine's Cargo workspace.

## Two-tier plugin architecture

PsychoEngine has two tiers of extensions:

1. **Tier 1 — Compiled Rust Plugin Crates (`plugins/*`)**: High-performance simulation, rendering, and authoring subsystems written in pure Rust and WGSL, statically linked into the engine targets (`crates/pe`, `crates/desktop`, and `crates/player`) with zero secondary VM overhead, zero ABI marshalling, and zero runtime cost when a project does not enable the plugin.
2. **Tier 2 — Kits (`kits/*`)**: Portable, text-native Psychoscript gameplay libraries, prefabs, scenes, and assets distributed with a `kit.json` manifest. Kits declare any compiled plugins they depend on via `"requiresPlugins": ["ocean", ...]` in `kit.json`; applying a kit validates that every listed plugin is registered and enabled in `game.pluginConfigs`.

---

## Tier 1: Compiled Rust Plugin Crates

### Crate layout and Cargo features

Each Tier 1 plugin is a single Cargo workspace crate under `plugins/<name>/` with strictly layered optional features so simulation logic never leaks GPU or authoring dependencies:

```toml
[package]
name = "pe-<name>"
version.workspace = true
edition.workspace = true
license.workspace = true

[features]
default = []                                       # Headless sim-only (`world`, `pe-macros`)
render = ["dep:render", "dep:wgpu"]                # WebGPU compute/render passes and WGSL shaders
author = ["dep:engine", "dep:anyhow", "dep:sha2"]  # CLI/MCP authoring commands, schemas & cookers
```

- **`default = []` (simulation only)**: Depends on `world` (and `pe-macros`, `glam`, `serde`, `serde_json`, `blake3`, `bytemuck`, `libm`). Compiles for native and `wasm32-unknown-unknown` headless targets with zero `wgpu` or `engine` dependencies.
- **`render` feature**: Adds `render::plugin::{RenderPlugin, RenderPluginInstance}` with WGSL shaders linked against PsychoEngine's core `@group(0)` bindings via `render::plugin::link_shader`.
- **`author` feature**: Adds `engine::plugin::AuthorPlugin` with dynamic CLI/MCP commands, JSON component schemas, project validation, `scene.patch` ops, and offline asset cooking.

### Core traits and derive macros

| Layer | Crate / Module | Key Traits & Types |
| --- | --- | --- |
| Simulation | `world::plugin` | `SimPlugin`, `PluginState`, `ServiceLookup`, `InitCtx`, `TickCtx`, `QueryCtx`, `PluginScriptSchema` |
| Cross-domain services | `world::plugin::services`, `world::terrain_surface` | `WaterField`, `AtmosphereField`, `PoseProvider`, `LightFeed`, `NavProvider`, `TerrainSurfaceHost` |
| Derive macros | `pe_macros` (`pe-macros`) | `#[derive(PluginComponent)]` (generates component metadata and JSON Schema from struct fields, doc comments, and `#[pe(...)]` bounds); `#[derive(PluginState)]` (generates deterministic `PluginState` snapshot/restore) |
| Rendering (`render` feature) | `render::plugin` | `RenderPlugin`, `RenderPluginInstance`, `RenderStage`, `RenderPassCtx`, `GpuCtx`, `FrameView` |
| Authoring (`author` feature) | `engine::plugin` | `AuthorPlugin`, `CommandDef` (author commands registered in `CommandRegistry`), `AuthorCtx`, `SchemaDef`, `SchemaRegistry` |

#### Simulation (`world::plugin`)

- **`SimPlugin`**: Declares a stable `id(&self) -> PluginId`, optional hard `dependencies()` and soft ordering `optional_dependencies()`, `is_active(&self, project: &Project) -> bool`, `validate_project(&self, project)`, `init(&self, ctx: &InitCtx)`, fixed 60 Hz hooks (`pre_physics`, `animation`, `post_physics`), level transition `carry(...)`, cross-domain service accessors (`water_field`, `atmosphere_field`, `pose_provider`, `light_feed`, `nav_provider`), nodes for sound graphs (`dsp_library`, see [continuous audio](docs/continuous-audio.md#use-the-nodes-of-a-plugin)), and Psychoscript `script_schema` / `script_query` / `script_command`.
- **`PluginState`**: Deterministic, `Send + Sync` runtime state stored per plugin inside `world::State`. Implements canonical `snapshot(&self) -> Vec<u8>` and `restore(&mut self, bytes: &[u8]) -> Result<()>` for checkpoints, saves, rollback, and BLAKE3 replay digests. Use `#[derive(PluginState)]` for standard serializable state structs, or implement binary `snapshot`/`restore` directly for compact hot-path buffers.
- **Places in a streamed world**: The origin of a [streamed world](docs/streaming.md#floating-frame) moves to the cell of its focus. The engine moves poses, bodies and cameras. It can't know which numbers in your state are places, so implement `shift_frame(&self, state, delta)` if your state keeps any in world coordinates, and add `delta` to each. Without it they lie elsewhere in the world after a `level.rebased` event. The call comes last in the tick and before the frame is drawn. Therefore also move the packets that the tick prepared for drawing, and earlier positions that you draw motion from. Leave out directions and points relative to an entity. `world::plugin::shift_place` moves one point. An error stops the run at that tick, as in the fixed-tick hooks.
  - Some places can't be moved, for example those in `pluginConfigs`, in a cooked plan or in a function of the position such as a wave. Keep the sum of all `delta` in the state and add it where you read such a place, or subtract it from the point you ask about. Put the sum into the snapshot, or a restored run lacks it. If you write it only when it isn't zero, worlds that never move keep their digests.
  - A render plugin gets the sum of all moves in every frame as `FrameView::origin`, and its shaders as `f.origin`. If it keeps places in the world from frame to frame, let it remember the `origin` it made them with and move them by the difference. A frame can come after several moves, or after a seek or a rollback, which take moves back. What it draws from the packets of the state is in place already. A move alone sets neither `reset` nor `camera_cut`.
  - Include a shader with `world::wgsl!("shader.wgsl")` instead of `include_str!`. A release build then leaves its comments out, so players don't download them. Line numbers stay the same.
  - A pattern that a shader makes from a place, such as noise or a gust, slides when the origin moves. Take `f.origin` off the place. Far from the start the sum is large and would cost the pattern its fine steps, so wrap it to the period of the pattern first: `origin_phase` does that for waves and `anchored_noise` for noise. Take the phase off last, just before the sine. `opening_place` turns a place into one without the move, for a pattern without a known period. A world that never moves then keeps every bit of its pictures.
  - A place that a script hands over is in the frame of that tick. If you store it next to authored places, it needs a sum of its own that starts at zero.
- **`ServiceLookup`**: Shared trait implemented by `TickCtx` and `QueryCtx` allowing core systems (such as physics buoyancy) and sibling plugins to query `water()`, `atmosphere()`, `pose()`, `nav()`, `collect_lights(...)`, or typed sibling `state::<T>(id)` without crate cycles.
- **Component metadata (`#[derive(PluginComponent)]`)**: Annotate typed per-entity component structs with `#[derive(PluginComponent)]` (from `pe-macros`) to emit `COMPONENT_NAME`, `COMPONENT_SUMMARY`, and `component_schema() -> serde_json::Value` directly from Rust types, doc comments, `#[serde(...)]`, and `#[pe(min = ..., max = ...)]` attributes.

#### Rendering (`render::plugin`)

- **`RenderPlugin` / `RenderPluginInstance`**: Declares which `RenderStage` hook points (`PreCompute`, `VertexDeform`, `PreShadow`, `Opaque`, `SkyAndAtmosphere`, `Water`, `Translucent`, `PostLinear`, `Overlay`) the plugin participates in. Each frame, active instances upload uniforms/buffers from typed simulation state in `prepare(&mut self, gpu: &GpuCtx, sim: Option<&dyn PluginState>, frame: &FrameView)` and record compute/render passes into the shared `wgpu::CommandEncoder` in `encode(&mut self, stage, encoder, ctx: &RenderPassCtx)` using direct zero-copy borrows of core HDR color, depth, motion, shadow, and light cluster resources.
  - Two optional methods save the card time. `draws_overlay` says whether the plugin draws anything in `Overlay` this frame. If no plugin does, the last pass lays the particles over the picture itself instead of a pass of its own. `stops_particles` says whether particles bounce off what the plugin draws in `Opaque`. If one does, they move only after that stage, and what comes next waits for them.

#### Authoring (`engine::plugin`)

- **`AuthorPlugin`**: Registers dynamic CLI/MCP commands (`CommandDef` via `CommandRegistry::register`, with explicit domain, capability grant, effect, signature, result shape, and handler taking `&AuthorCtx`), registers `SchemaDef` component schemas into `SchemaRegistry`, adds project-level validation rules, handles plugin-owned `scene.patch` operations via `patch_op`, and performs offline cooking in `cook(&self, root, project)`. `patch_op` gets no project folder. A plugin that needs one notes the work down there and does it in `finish_edit(&self, root, project)`, which runs after every edit, before the project is checked and stored. It can also add guides, search words, background jobs, merges and kits. [docs/plugins.md](docs/plugins.md) explains every hook.

### Zero-cost dormancy, project data, and dependency ordering

- **Zero-cost dormancy**: Both `SimPlugin::is_active(&Project)` and `RenderPlugin::is_active(&Project)` default to `project.game.plugin_configs.contains_key(self.id())`. When a plugin is not enabled in a project, neither its `PluginState` nor its `RenderPluginInstance` is instantiated, allocating zero CPU memory, zero GPU buffers/pipelines, and zero per-tick work.
- **Project configuration & entity data**:
  - Project-level configuration lives under `game.pluginConfigs.<id>` (`project.game.plugin_configs`).
  - Per-entity plugin component data lives under `entity.components.PluginData["<id>.<Comp>"]` (`entity.components.plugin_data`) and participates directly in project validation and simulation fingerprinting.
- **Topological ordering**: `PluginRegistry` topologically sorts all registered `SimPlugin`s using `dependencies()` (required to be enabled in `game.pluginConfigs`) and `optional_dependencies()` (ordered after the target if registered, without requiring it to be enabled). Cycles are rejected at registration time.

### Players with only the plugins a game uses

`pe build --custom PROJECT --target web|desktop --output DIR` writes a small crate that links only some plugins, and `--compile` builds it. Without a choice of yours it links each plugin whose `SimPlugin::is_used(&Project)` says yes. That is every plugin that `is_active` for the project, and also one that supplies something the engine's own fields ask for: the clouds of the sky (`atmosphere`), an `Emitter`, rain and snow, or a script that mentions `weather` or an emitter (`vfx`), cloth and hair of models (`cloth`), `play.navigation`, characters in `play.npc`, a DSP node of the plugin in `play.audio` (`audio`), and the game's interface (`ui`). A level with its own `environment` or `terrain` is asked about too. Such a plugin comes along even if `pluginConfigs` turns its own simulation off, as the ordinary players do. The crates `network`, `cinema`, `pcg`, `importers`, and `terrain` serve only the authoring tool. No player needs them (0 bytes in shipped web/desktop players), and `--target pe` links them when `pluginConfigs` or `--plugins` names them. Pass `--plugins a,b`, `--all-plugins` or `--no-plugins` to choose yourself. Implement `is_used` if your crate registers a host that such fields rely on.

`--target desktop` makes the whole desktop player: `crates/desktop` is a library whose `launch(register_plugins)` runs it, and both the stock `psychoengine-player` and a custom build call it with their own plugins. The result opens a game window, exports with `export.native` and serves previews (`--preview-worker`) exactly like the stock one. `--plugins` and `--about` make it list what it links. Give the project's own crates with `--add-plugin crate=path`, and build all three targets with the same list: `pe` checks and cooks the project, `web` and `desktop` play it.

`--target pe` makes the whole command line in the same way: `crates/pe` is a library whose `launch(register_plugins, package)` runs it, for the engine's own `pe` and for a custom build. Every command works, so the result can import, cook, play and export the project. Leave out `network` and there is no `pe relay`, `host`, `mesh` or `proxy`; leave out `importers` and there is no `fab.accept`. `--plugins`, `--version` and a call without a command list what it links.

A `--release` build holds no path of the computer it was made on. Rust writes source paths into panic messages, so the builder names the engine `/psychoengine`, a plugin `/plugins/NAME`, the generated crate `/game` and the Cargo, toolchain, target and home folders `/cargo`, `/rustup`, `/build` and `/user`. Flags that are already in the environment stay.

### Static registration in engine targets

Each plugin crate exposes `register_sim()`, `#[cfg(feature = "render")] register_render()`, `#[cfg(feature = "author")] register_author()`, and a convenience `register_all()` helper. Engine binaries register all compiled workspace plugins once at startup via their `register_plugins()` entry point:

- **`crates/pe`** (`crates/pe/src/lib.rs`): Enables `author` features (100% `wgpu`-free CLI, daemon, MCP, simulation, and offline cooking; headless GPU previews and `pe-terrain` WGSL compute erosion run on the warm `psychoengine-player --preview-worker` binary).
- **`crates/desktop`** (`crates/desktop/src/bin/psychoengine-player.rs`, a thin program around the library in `src/lib.rs`): Enables `render` feature (standalone native Metal/Vulkan/D3D12 desktop player and warm headless preview/compute worker).
- **`crates/player`** (`crates/player/src/lib.rs`): Enables `render` feature (exported `wasm32-unknown-unknown` WebGPU browser player).

### Shipped compiled plugin crates

#### Group A — Simulation, rendering & authoring plugins

| Crate | Path | Plugin ID | Domain |
| --- | --- | --- | --- |
| `pe-ocean` | `plugins/ocean` | `ocean` | Spectral waves, hydrodynamics, bounded hydrology, buoyancy, wakes, spray, and WebGPU water |
| `pe-atmosphere` | `plugins/atmosphere` | `atmosphere` | Local weather regions, clouds, wind fields, precipitation, lightning, and surface deposits |
| `pe-vfx` | `plugins/vfx` | `vfx` | Deterministic particle simulation, module compiler, flipbook baker, GPU particles, and dynamic lights |
| `pe-cloth` | `plugins/cloth` | `cloth` | XPBD textiles, garments, sails, deformation bindings, and WebGPU cloth rendering |
| `pe-fluids` | `plugins/fluids` | `fluids` | Grid gas, shallow water, FLIP liquids, thermal light, and detailed 3D GPU fire/smoke/water/mud |
| `pe-vegetation` | `plugins/vegetation` | `vegetation` | Plot ecology, species profiles, growth, seasons, wind/trampling response, and GPU foliage |
| `pe-audio` | `plugins/audio` | `audio` | Adaptive score clock, room/portal/Doppler acoustics, DSP library, and offline synthesis/analysis |
| `pe-animation` | `plugins/character-animation` | `character-animation` | Pose control, rig IK, motion matching, attention scheduling, physical puppet, and facial speech |
| `pe-vehicles` | `plugins/vehicles` | `vehicles` | Modular powertrains, suspension, tires, propulsion, aerofoils, hover, and detachable modules |
| `pe-destruction` | `plugins/destruction` | `destruction` | Structural fracture graphs, support paths, rigid-body handoff, and cosmetic debris |
| `pe-crowds` | `plugins/crowds` | `crowds` | Crowd steering, formations, flow fields, queues, pedestrian districts, and GPU crowd rendering |

#### Group B — Core runtime & authoring-only plugins

| Crate | Path | Plugin ID | Shipped in players? | Domain |
| --- | --- | --- | --- | --- |
| `pe-navigation` | `plugins/navigation` | `navigation` | Optional (`is_used`) | 3D walk-mesh baking, dynamic blocker rebaking, traversal links, and crowd avoidance |
| `pe-npc` | `plugins/npc` | `npc` | Optional (`is_used`) | Vision/hearing perception, fact memory, declarative policies, and scored claimable spots |
| `pe-ui` | `plugins/ui` | `ui` | Optional (`is_used`) | Portable Psychoscript JSX/CSS layout, typography, world billboards, and 3D diegetic panels |
| `pe-terrain` | `plugins/terrain` | `terrain` | Author-only (0 B) | Partitioned 3D Mesh Terrain: landforms, GPU erosion, 3D SDF caves/arches/overhangs, pads/roads/rivers/lakes, triplanar PBR, and topographic inspection |
| `pe-pcg` | `plugins/pcg` | `pcg` | Author-only (0 B) | Curves, sweeps, polygons, 3D terrain-aware scatter/PCG graphs, 2D→3D walkable interiors, and collision fitting |
| `pe-importers` | `plugins/importers` | `importers` | Author-only (0 B) | Interchange model/texture/FBX/glTF/USD/KTX2/Draco importers, character assembly, and Fab provenance |
| `pe-cinema` | `plugins/cinema` | `cinema` | Author-only (0 B) | Offline multi-shot timelines, focus solving, actor direction, and OpenEXR/MP4/WebM/WAV film delivery |
| `pe-network` | `plugins/network` | `network` | Author-only (0 B) | Lockstep & server-projected multiplayer rooms, spatial sharding, relays, and dedicated `pe host` servers |

---

## Tier 2: Kits (`kits/*`)

Kits are portable, text-native gameplay packages (Psychoscript modules, component schemas, prefabs, scenes, and assets) managed via `kit.*` operations (see [docs/kits.md](docs/kits.md)). Shipped kits live in `kits/` (`actions`, `cadence`, `dialogue`, `inventory`, `quest`, `saves`).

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

Run these checks for every new or modified Tier 1 plugin crate `pe-<name>` to ensure clean feature isolation, `wasm32` browser compatibility, and full sim/render/author test coverage:

```sh
# 1. Headless sim-only build (must compile with zero wgpu/render/engine leakage)
cargo check -p pe-<name> --no-default-features

# 2. Browser WebGPU build (must compile cleanly for wasm32-unknown-unknown)
cargo check -p pe-<name> --features render --target wasm32-unknown-unknown

# 3. Full unit & integration test suite across sim, render, and author features
cargo test -p pe-<name> --all-features
```
