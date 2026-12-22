# Parity with other engines

What PsychoEngine can and cannot do next to Unreal Engine 5.9, Talos Engine 0.9, Unity 6, Godot 4.8 and Bevy 0.20, how fast it is on a Windows PC, and which work closes the largest gaps. Unreal weighs most. The measurements of 2026-12-22 used builds of commit `07964af`. The code references were checked at `f2c5ac9`, which adds desktop frame records and changes nothing in the findings. Statements about PsychoEngine come from the code or from a measurement on this page. Statements about other engines come from their makers' public pages and were not tested here.

**Ahead.** Exact replays, forks and parameter sweeps, live changes by agents, one build for browser and desktop, and offline film.

**Close.** Temporal upscaling, sky and fog, animation graphs, vehicles, NPC logic, asset import.

**Furthest behind.** Terrain, the look of streamed worlds, the speed of simulation plugins, programmable particles, and what a shipped desktop game needs around the picture: a first start in seconds, networking, crash reports.

**Fast wins.** Three findings promise the most for the least work:

1. The desktop player uses the browser's 384 MiB graphics budget on every computer. Above 1080p this turned off the cache for sun shadows in three of the measured scenes. With a 2,048 MiB budget and nothing else changed, a dense scene at 1440p took 8.5 to 8.8 ms instead of 14.6 to 15.2 ms.
2. The first desktop start spent 37 to 63 s compiling shaders, and does so again for each new combination of features.
3. A quarter to a half of the GPU time in most scenes has no name on desktop, so nobody can see what to improve.

## Measurements

Windows 11, Core i9-13950HX, 32 GB, RTX 4090 Laptop GPU with 16 GB, driver 621.47, display 2560×1600 at 60 Hz. Desktop player on Vulkan, internal scale 1, Standard tier, fullscreen without exclusive mode. The display is 16:10, so "1080p" draws 1728×1080 and "1440p" draws 2304×1440.

Other sessions compiled and used the graphics card at the same time. GPU timestamps were read in two rounds. The clock was sampled during every reading.

### Why a simple scene took 4.5 ms

The graphics card was almost idle and had lowered its clock. An empty scene of one slab and one box at the same 1056×594 took 4.1 to 5.4 ms while the core ran at 340 to 375 MHz and memory at 405 MHz. When the core rose to 650 MHz it took 2.6 ms. Under load they run at about 2,300 and 9,001 MHz. At 1080p the same scene took 4.9 ms at 668 MHz and 1.7 ms at 1,485 MHz.

Time multiplied by clock stays roughly constant. The small frame needs about 1.6 million core cycles, so a busy card would need about 0.7 ms. That last figure is calculated, not measured.

So a GPU time from a light scene that waits for the display says little by itself. The tables give the time and the work in million cycles (time × core clock). Compare the cycles. Memory has its own clock, so this is an estimate: most repeats agree within 20%, the empty scene differs by 40%.

### Desktop player

Range over two rounds, each the median of five readings. "Unnamed" is the part of the total that no reported pass accounts for.

| Scene | Output | GPU ms | Million cycles | Forward ms | Sun shadows ms | Upscaling ms | Unnamed | CPU ms | Memory MiB |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Empty | 1080p | 3.4–4.4 | 2.8–3.9 | 1.1–1.2 | 0.00 | 0.71–0.81 | 29–35% | 0.1–0.2 | 219 |
| Empty | 1440p | 4.3–6.0 | 6.5–6.6 | 1.1–1.7 | 0.00 | 0.68–1.16 | 34–46% | 0.1–0.2 | 303 |
| Particles | 1080p | 5.1 | 5.4–5.5 | 2.1 | 0.00 | 0.55–0.56 | 29% | 0.1 | 249 |
| Particles | 1440p | 6.3–6.5 | 9.4–10.6 | 2.5–2.6 | 0.00 | 0.65–0.71 | 30–33% | 0.1–0.2 | 350 |
| Climate | 1080p | 2.5–4.3 | 5.3–5.4 | 0.6–1.2 | 0.00 | 0.28–0.49 | 45–51% | 0.2–0.3 | 249 |
| Climate | 1440p | 6.1–8.3 | 8.3–17.6 | 1.5–2.1 | 0.00 | 0.55–0.80 | 49–61% | 0.3 | 350 |
| Water | 1080p | 3.1–5.2 | 5.4–6.5 | 0.9–1.5 | 0.01–0.02 | 0.33–0.57 | 29–30% | 0.3 | 329 |
| Water | 1440p | 6.1–6.4 | 10.2–11.5 | 1.7–1.9 | 0.01 | 0.58–0.66 | 27–36% | 0.2–0.3 | 383 |
| Canopy | 1080p | 3.0–3.9 | 6.0–7.7 | 1.0–1.4 | 0.07–0.09 | 0.30–0.35 | 32–36% | 0.3–0.5 | 347 |
| Canopy | 1440p | 4.0–4.2 | 8.7–8.9 | 1.4–1.5 | 0.08 | 0.49 | 31–34% | 0.3–0.4 | 368 |
| Courtyard | 1080p | 3.9–4.1 | 6.5–7.5 | 1.7–1.8 | 0.08–0.09 | 0.32–0.33 | 29–31% | 0.4–0.5 | 373 |
| Courtyard | 1440p | 6.1–6.8 | 13.2–14.0 | 2.5–3.4 | 0.14–0.17 | 0.48–0.55 | 27–36% | 0.4–0.6 | 427 |
| Showcase | 1080p | 4.9–5.9 | 11.2–11.4 | 1.8–2.2 | 0.01 | 0.27–0.32 | 46% | 0.5–0.7 | 276 |
| Showcase | 1440p | 8.7–10.9 | 20.2 | 3.1–3.9 | 0.00 | 0.49–0.59 | 49–50% | 0.5–0.7 | 392 |
| Dense, clustered | 1080p | 6.1–6.3 | 8.9–9.9 | 2.2–2.3 | 0.26–0.27 | 0.40–0.42 | 31–32% | 0.4–0.6 | 369 |
| Dense, clustered | 1440p | 6.3–6.4 | 13.5–13.8 | 2.6 | 0.18 | 0.50–0.51 | 30% | 0.6 | 526 |
| Dense, conventional | 1080p | 6.6 | 15.6 | 4.9 | 0.07 | 0.27 | 14% | 0.5 | 349 |
| Dense, conventional | 1440p | 14.9–15.1 | 29.9–30.6 | 6.5 | 3.44–3.47 | 0.53–0.54 | 24–26% | 0.6 | 371 |

CPU time is the player's scene update and command encoding, and never limited these scenes. The 95th percentile of the frame interval was 16.7 to 17.5 ms except in three runs: courtyard 18.6 ms, canopy 34.1 ms and climate 54.0 ms. Other sessions were compiling then. The climate run also needed twice the cycles of its repeat, so do not rely on its 1440p row.

The most expensive parts and their reasons:

* **Forward.** The largest named pass in every scene. One shader computes light, shadows, bounce light and reflections. The [browser section](#browser) splits it.
* **Unnamed.** Larger than the forward pass in the climate scene, which draws clouds, and in the showcase. Chrome names one part of the showcase: its transparent surfaces took 2.95 ms.
* **Sun shadows above 1080p.** With a still camera, `inspect` reports `compose` (cached) at 1080p and `full` (redrawn) at 1440p in the courtyard, the canopy and the dense conventional scene. The last one submits 55.7 million shadow triangles a frame. The renderer's buffers grow with the resolution, and [shadow_cache.rs:62](../crates/player/src/shadow_cache.rs:62) gives the cache only what is left of the budget.

The control for the last point is the same scene at 1440p, built with `game.budgets.rendering.gpuBudgetMiB` set to 2048 and measured in turn with the original:

| Budget | GPU ms, two runs | Cascades | Near and far shadows ms | Memory MiB |
| --- | --- | --- | --- | --- |
| 384 MiB (default) | 14.6, 15.2 | `full` | 3.8, 3.5 | 371 |
| 2,048 MiB | 8.8, 8.5 | `compose` | 0.07, 0.07 | 451 |

Dense geometry is 64 copies of a 327,680-triangle model, 21 million triangles in total. Clusters cut the drawn triangles from 12.8 million to 0.42–0.49 million, and the work at 1440p from 30 to 14 million cycles. Part of that is the lost shadow cache. At 1080p, where the conventional scene keeps its cache, the work falls from 15.6 to 9–10 million cycles. Clusters are off unless the author asks.

### Starting

| Start | Time to first frame | Of that, shader compilation |
| --- | --- | --- |
| Desktop, first start, empty scene | 39 to 52 s | 37 to 46 s |
| Desktop, first start with other features (showcase, climate) | 41 to 66 s | 38 to 63 s |
| Desktop, later starts | 1.4 to 5 s, up to 11 s under load | 0.3 to 1 s |
| Chrome with a new profile | 143 to 353 s | not measured separately |

A first desktop start used 185 to 214 s of processor time and about 2 GB of memory. 13 to 16 threads were busy at the start of compiling, and only two during the last 12 to 16 seconds. A few very large pipelines therefore set the length. Other sessions were compiling too. An earlier measurement on the idle PC gave about 20 s ([platform-checks.md](platform-checks.md)). In later starts, opening the graphics device takes 1.5 to 2.8 s. Another session works on Chrome's first load.

### Browser

Chromium 151 at 1920×1080. The script draws ten frames per display refresh so that the card stays busy. The clock was 1,620 to 2,010 MHz. Chrome has no hardware ray queries, so it traces rays in ordinary shader code. The shares below may differ on desktop, where they could not be measured.

| Scene | GPU ms | Forward ms | GPU ms without mesh tracing | Forward ms without mesh tracing | Memory MiB |
| --- | --- | --- | --- | --- | --- |
| Empty | 1.70 | 0.66 | | | 213 |
| `lantern-road` example | 3.74 | 1.97 | 3.60 | 1.84 | 281 |
| Canopy | 3.87 | 1.97 | 3.21 | 1.31 | 343 |
| Courtyard | 5.51 | 3.28 | 3.80 | 1.70 | 370 |
| Showcase | 8.98 | 4.13 | 5.83 | 2.56 | 275 |

Mesh tracing covers traced reflections and traced bounce light. It takes a third to a half of the forward pass in the three test scenes and little in the example game. Switching off soft shadows saved 0.4 ms in the courtyard. Repeats of the showcase differ by about 1 ms, so smaller effects there are not reliable.

### Physics

`physics_bench` with 4,096 boxes, median tick: 41 ms on one thread, 29 ms on eight, 69 ms on 16. With 1,024 boxes: 9.6, 6.9 and 18 ms. The digests were equal for all thread counts. **These times are too high to compare**, because other sessions kept the processor at 50 to 100% load. [physics.md](physics.md) states 6.5 ms and 4.6 ms for 4,096 boxes on an M3 Max with one and eight threads. This audit neither confirms nor refutes that. Repeat it on an idle PC before starting package 14.

### Repeat the measurements

```sh
./scripts/with-env sh scripts/native.sh
./scripts/with-env sh scripts/build.sh
./scripts/with-env python3 -B tests/e2e/scene_speed.py scenes --out target/scene-speed
./scripts/with-env python3 -B tests/e2e/scene_speed.py desktop target/scene-speed/courtyard --modes 1080p,1440p
./scripts/with-env python3 -B tests/e2e/scene_speed.py cold target/scene-speed/empty
./scripts/with-env node tests/e2e/scene-speed.mjs target/scene-speed/courtyard --off ambientOcclusion,softShadows,meshTracing
```

`scenes` prints the folder of each exported scene. The dense scene comes from `python3 -B tests/e2e/dense_geometry.py --out target/dense-check`. Its `state.json` (clustered) and `state-conventional.json` name the folders to play. Add `--lens '{"eye":[0,2,8],"target":[0,2,-40],"fov":45}'`. For the small window use `--modes native --window windowed --size 845x475`. The physics lines come from `cargo run --release -p world --example physics_bench boxes 4096 240` with `PHYSICS_THREADS` set.

Not measured:

* Five of the six games in `examples/`. They cannot be built from a fresh checkout, because `.gitignore` excludes the files in `assets/data/` that they need. The sixth, `lantern-road`, ran in Chrome. On desktop its own interface shell leaves GPU times out of `inspect`.
* Moving cameras, network play and simulation plugins.
* AMD and Intel cards.

### What others publish

These numbers come from other hardware and scenes, so they show a scale and no ranking.

| Engine | Figure |
| --- | --- |
| Unreal | Lumen has a budget of 4 ms at 60 frames a second and 8 ms at 30 on consoles, at 1080p internal ([guide](https://dev.epicgames.com/documentation/en-us/unreal-engine/lumen-performance-guide-for-unreal-engine)). TSR takes about 1.5 ms on current consoles ([page](https://dev.epicgames.com/documentation/en-us/unreal-engine/temporal-super-resolution-in-unreal-engine)). |
| Bevy | 130,000 dragons, 115 billion triangles, in about 3.5 ms on an RTX 4070 ([0.17 notes](https://bevy.org/news/bevy-0-17/)). |
| Talos | A forest in 4.3 ms on an RTX 5080 at 1080p ([features](https://talosengine.ai/features/)). |

## Rendering

| System | PsychoEngine today | Strongest counterpart | Gap |
| --- | --- | --- | --- |
| Virtual geometry | Clusters are opt-in per imported model and cut on the GPU at 1.25 px. Limits are 1,048,576 placed nodes and 16,384 groups ([refinement.rs:25](../crates/art/src/refinement.rs:25)). Small clusters take a compute rasteriser ([visbuffer.rs:24](../crates/player/src/visbuffer.rs:24)). Skinned models work. Morphing, deformed and translucent models fall back to whole-model levels. | Unreal's [Nanite](https://dev.epicgames.com/documentation/en-us/unreal-engine/nanite-virtualized-geometry-in-unreal-engine): 16 million instances, masked and tessellated surfaces, skeletal meshes. Bevy's [meshlets](https://bevy.org/news/bevy-0-17/) also cull on the GPU. | **Large.** One indirect draw and one vertex buffer bind per placement ([refinement.rs:601](../crates/player/src/refinement.rs:601)), issued in the prepass and again in the forward pass. No cone culling, no tessellation, cutouts never take the compute path. Authors of dense scenes notice. |
| Culling and instancing | Prepass depth pyramid of the current frame hides clusters. Instanced scenery is transformed and tested on the CPU every frame, at most 50,000 placements in 512 groups ([instances.rs:41](../crates/player/src/instances.rs:41)). | Unreal keeps instances in a GPU scene. Unity's [GPU Resident Drawer](https://docs.unity.com/en-us/engine/6000.0/manual/analysis/graphics-performance-profiling/in-urp/reduce-draw-calls-urp/reduce-rendering-work-on-cpu/gpu-resident-drawer) adds GPU occlusion culling. Bevy does [two-pass occlusion](https://docs.rs/bevy/latest/bevy/render/occlusion_culling/struct.OcclusionCulling.html) on `wgpu`. | **Large.** The first cut only knows the frustum and rasterises everything in it ([render.rs:2028](../crates/player/src/render.rs:2028)). Forests and cities hit the placement cap. |
| Level of detail | Importer makes one coarse level, 1/12 of the source and 64 to 2,400 triangles. Clusters replace this where enabled. No impostors. | Godot builds [automatic levels](https://docs.godotengine.org/en/stable/tutorials/3d/mesh_lod.html) with a 1 px threshold. Unreal bakes HLODs and impostors. | **Medium.** One visible jump per conventional model, and no cheap far trees. |
| Materials | Eight surface families. A fixed stack of base, sheen and coat, with one extra layer and six mask modes (commit `23ba144`). Relief mapping up to 63.75 mm. Custom WGSL materials: the renderer binds four, on four entities each ([graphics.rs:46](../crates/player/src/graphics.rs:46)), although the schema accepts 64 ([graphics.rs:12](../crates/world/src/graphics.rs:12)). | Unreal's [Substrate](https://dev.epicgames.com/documentation/en-us/unreal-engine/overview-of-substrate-materials-in-unreal-engine) combines slabs freely and is the default since 5.7. All engines here have an author-facing shader or node material. | **Large for authors.** `23ba144` is a fixed three-layer stack, not a slab tree, and does not cover glass or terrain. Four custom materials is a hard wall. No displacement. |
| Virtual texturing | Streaming tiles up to 4K sources, 64 MiB cache on Standard, 2 MiB uploaded a frame. Off on Compact and Mobile. | Unreal has [streaming](https://dev.epicgames.com/documentation/en-us/unreal-engine/streaming-virtual-texturing-in-unreal-engine) and [runtime](https://dev.epicgames.com/documentation/en-us/unreal-engine/runtime-virtual-texturing-in-unreal-engine) virtual textures. | **Medium.** No 8K sources and no runtime cache for blended terrain and decals. |
| Direct light | Forward+ with 256 lights, 32 per cell ([clusters.rs:15](../crates/player/src/lighting/clusters.rs:15)). More than 256 is an error. Rectangle and tube area lights. Two random samples per pixel for proxy-shadowed lights, without reuse over time or neighbours. | Unreal's [MegaLights](https://dev.epicgames.com/documentation/en-us/unreal-engine/megalights-in-unreal-engine) traces a fixed number of rays per pixel, so cost stays about constant with light count. Bevy's Solari uses ReSTIR. | **Medium.** Night cities and stages with hundreds of shadowed lights are out of reach. |
| Sun shadows | Cascades for 18–56 m, 148 m, 384 m and 1,024 m plus an 8 m detail map, 2,048² each on Standard, soft edges by search and filter. | [Virtual Shadow Maps](https://dev.epicgames.com/documentation/en-us/unreal-engine/virtual-shadow-maps-in-unreal-engine): 16,384² virtual pages, cached by default. | **Medium.** The cache only helps a still camera: depth follows the camera position ([cascades.rs:289](../crates/player/src/cascades.rs:289)), so any movement redraws everything. |
| Local shadows | Atlas up to 4,096² (8,192² on High), tiles of 64 to 1,024, 512 views, a few static faces redrawn a frame ([shadows.rs:18](../crates/player/src/shadows.rs:18)). | Same as above. | **Small.** |
| Diffuse GI | Two probe grids, 6,656 probes, 12 rays each. The coarse grid is about 118 m wide but only about 11 m high, and starts at a fixed height ([lighting.rs:499](../crates/player/src/lighting.rs:499)). Rays reach 22 m. Screen-space bounce on top. | [Lumen](https://dev.epicgames.com/documentation/en-us/unreal-engine/lumen-technical-details-in-unreal-engine) covers 200 to 800 m and traces 10 km further with hardware rays. | **Large.** Tall buildings, caves and hills leave the probe volume and lose bounce light. The update never stops when nothing changes ([lighting.rs:618](../crates/player/src/lighting.rs:618)). |
| Reflections | One traced ray per pixel inside the forward shader up to roughness 0.42 and 48 m, plus screen-space tracing, plus 64 box probes. Skinned models and foliage are boxes in the traced scene. | Lumen reflections trace below roughness 0.4 and denoise. AMD's [SSSR](https://gpuopen.com/fidelityfx-sssr/) shows the usual denoised screen-space pass. | **Large.** No denoiser of its own and no half resolution. Rough metal and the glass sphere showed visible noise in the test captures. |
| Sky, fog, clouds | Table sky, 120×68×48 froxel fog on Standard, up to eight local fog volumes, optional half-resolution volumetric clouds with 56 steps. | Unreal's [Sky Atmosphere](https://dev.epicgames.com/documentation/en-us/unreal-engine/sky-atmosphere-component-in-unreal-engine) with a 3D aerial perspective table, [clouds](https://dev.epicgames.com/documentation/en-us/unreal-engine/volumetric-cloud-component-in-unreal-engine) at a quarter resolution. | **Small.** Aerial perspective is one value per pixel instead of a volume. |
| Temporal upscaling | Commit `f009313` is a real temporal upscaler, on by default, with dynamic resolution. | Unreal's [TSR](https://dev.epicgames.com/documentation/en-us/unreal-engine/temporal-super-resolution-in-unreal-engine), DLSS, FSR and XeSS plugins with frame generation. | **Medium.** No vendor upscaler or generated frames on desktop. Ghosting behind moving objects is in progress in another session. |
| Post-processing | Film curve, auto exposure, five-level bloom, depth of field, motion blur, ambient occlusion, HDR output. | Unreal adds [local exposure](https://dev.epicgames.com/documentation/en-us/unreal-engine/auto-exposure-in-unreal-engine), colour lookup tables, lens flares, FFT bloom. | **Small.** |
| Particles | Two systems. Core emitters run on the GPU with fixed modules, 128 emitters and 32,768 particles in the web profile (commit `be90e69`). `plugins/vfx` is programmable but runs on the CPU, 2,048 particles in 16 emitters ([plan.rs:40](../plugins/vfx/plan.rs:40)). | [Niagara](https://dev.epicgames.com/documentation/en-us/unreal-engine/key-concepts-in-niagara-effects-for-unreal-engine): programmable on the GPU, with meshes, lights, ribbons and simulation stages. | **Large.** `be90e69` is not programmable. Simulated particles are not sorted, cannot be meshes and give no light. |
| Water | Up to four sine waves per body in the engine. `plugins/ocean` adds three 128² spectra and a shallow-water coast. `plugins/fluids` has two small volumes. | Unreal's [water](https://dev.epicgames.com/documentation/en-us/unreal-engine/water-meshing-system-and-surface-rendering-in-unreal-engine) with 16 Gerstner waves and quadtree tiles. | **Small.** Waves only move vertically, so crests stay round. |
| Terrain | Heightfield up to 513². The drawn ground is 128×128 m at full detail and 256×256 m of backdrop, in fixed tiles without levels ([landscape.rs:292](../crates/art/src/landscape.rs:292)). Five fixed layer roles. | Unreal's [Landscape](https://dev.epicgames.com/documentation/en-us/unreal-engine/landscape-technical-guide-in-unreal-engine) recommends up to 8,129² vertices, with painted layers, holes and grass. | **Very large.** The weakest rendering system. No levels of detail, painted layers or holes, and little view distance. |
| Foliage | Grass is baked on the CPU on the inner 96×96 m, at most eight blades a square metre. Eight bend volumes. | [Nanite Foliage](https://dev.epicgames.com/documentation/en-us/unreal-engine/nanite-foliage?application_version=5.7) (experimental), landscape grass, PCG on the GPU. | **Large.** |
| Streamed cells | Up to 121 live cells with their own simpler shader, no sun cascades and no full materials ([far_field.wgsl:301](../crates/player/src/shaders/far_field.wgsl:301)). | [World Partition](https://dev.epicgames.com/documentation/en-us/unreal-engine/world-partition-in-unreal-engine) draws streamed cells with the normal renderer. | **Very large** for open worlds: the world looks different once it streams. |
| Hair | Strands grown on hair cards, up to 200,000, drawn as ribbons. 64 simulated guides ([gpu_sim.rs:25](../crates/player/src/gpu_sim.rs:25)). | Unreal's [Groom](https://dev.epicgames.com/documentation/en-us/unreal-engine/groom-scalability-and-performance-with-unreal-engine) with coverage samples and voxel shadows. | **Medium.** No self-shadowing between strands. Alembic curves are read for tests only, although [cloth.md](cloth.md) says guides come from them. |
| Cloth on characters | Live on the GPU since `e126a9d`, only when the detail mesh has at most 65,536 vertices ([gpu_sim.rs:29](../crates/player/src/gpu_sim.rs:29)). Larger meshes stay stiff without a message. Eight colliders, one bone per piece. | Unreal's Chaos Cloth, plus [machine-learned cloth](https://dev.epicgames.com/documentation/en-us/unreal-engine/machine-learning-cloth-simulation-overview). | **Medium.** No collision with the scene or itself. `liveCloth` is not in the schema. |
| Display output | HDR output and tone mapping for it, windowed, borderless and exclusive modes, frame pacing. | Unreal's [HDR output](https://dev.epicgames.com/documentation/en-us/unreal-engine/high-dynamic-range-display-output-in-unreal-engine). | **Small.** HDR was not tested here. |

## Simulation and gameplay

| System | PsychoEngine today | Strongest counterpart | Gap |
| --- | --- | --- | --- |
| Animation graphs | Up to 64 states, 1D and 2D blend trees, inertialised transitions, additive and masked layers, two-bone, look-at, foot and full-body IK. | Unreal's [Animation Blueprints](https://dev.epicgames.com/documentation/en-us/unreal-engine/animation-blueprints-in-unreal-engine) and [Control Rig](https://dev.epicgames.com/documentation/en-us/unreal-engine/control-rig-in-unreal-engine). | **Small.** Retargeting works at import only. |
| Motion matching | Tests every sample, at most 8,192. | Unreal's [motion matching](https://dev.epicgames.com/documentation/en-us/unreal-engine/motion-matching-in-unreal-engine) searches a tree. | **Medium.** Big motion sets do not fit. |
| Animation cost | Raw 32-bit float keys. Four bone influences on the GPU, although eight are imported. Every character updates every tick. | [Animation compression](https://dev.epicgames.com/documentation/en-us/unreal-engine/animation-compression-library-in-unreal-engine) and an [animation budget](https://dev.epicgames.com/documentation/en-us/unreal-engine/animation-budget-allocator-in-unreal-engine). | **Large** for downloads and crowds. |
| Rigid bodies | Own solver at 60 Hz with two substeps, 16,384 contacts and 4,096 joints ([physics.rs:46](../crates/world/src/physics.rs:46)). Exact replays. Broad phase and each island run on one thread, without SIMD. | Unreal's Chaos, Jolt in [Godot](https://docs.godotengine.org/en/stable/tutorials/physics/using_jolt_physics.html). | **Large** for speed. No six-axis joint and no breakable joints. |
| Destruction | `plugins/destruction`: eight sites of 32 pre-cut parts ([tool.rs:24](../plugins/destruction/cook/tool.rs:24)). | [Geometry Collections](https://dev.epicgames.com/documentation/en-us/unreal-engine/geometry-collections-user-guide) with clusters of thousands of pieces. | **Large.** A wall can fall, a building cannot. |
| Vehicles | `plugins/vehicles`: 16 vehicles of 12 wheels ([lib.rs:26](../plugins/vehicles/src/lib.rs:26)), combined-slip tyres, gears, thrusters, wings, rudders. | [Chaos Vehicles](https://dev.epicgames.com/documentation/en-us/unreal-engine/how-to-set-up-vehicles-in-unreal-engine). | **Small.** The count is the limit. |
| Cloth panels | `plugins/cloth`: 96 vertices a panel ([indexed.rs:5](../plugins/cloth/src/indexed.rs:5)). | Chaos Cloth. | **Large.** Flags work, garments do not. |
| Crowds | `plugins/crowds`: 256 steered agents ([lib.rs:19](../plugins/crowds/src/lib.rs:19)), 5,000 logical ones, 10,000 in an audience. | [Mass](https://dev.epicgames.com/documentation/en-us/unreal-engine/overview-of-mass-entity-in-unreal-engine). | **Large.** Its own [test notes](../plugins/crowds/tests/README.md) record 9.9 ms of simulation, over target. |
| Character animation | `plugins/character-animation`: grounded performances for 16 full performers ([lib.rs:28](../plugins/character-animation/src/lib.rs:28)), plus lighter followers. Its [README](../plugins/character-animation/README.md) says that no measured run met its release budgets. | Unreal's motion matching and Control Rig, both linked above. | **Medium.** Fine for a scene with a few actors. |
| Weather | `plugins/atmosphere`: local storms, snow and wetness in eight regions. | Unreal has no built-in weather simulation. Authors build it from Niagara and materials. | **None.** |
| Simulation plugins | Run in the `wasmi` interpreter everywhere, single-threaded ([Cargo.toml:27](../crates/world/Cargo.toml:27)). | Unreal, Unity and Bevy plugins are native code. | **Very large.** It is the reason for most plugin limits above. |
| Navigation | Baked spans, links, swimming and flying, incremental rebuilds. 768 A* expansions a tick for everyone ([walk.rs:76](../crates/world/src/navigation/walk.rs:76)). | [Runtime navigation](https://dev.epicgames.com/documentation/en-us/unreal-engine/overview-of-how-to-modify-the-navigation-mesh-in-unreal-engine) and [avoidance](https://dev.epicgames.com/documentation/en-us/unreal-engine/using-avoidance-with-the-navigation-system-in-unreal-engine). | **Medium.** Each mover checks every other mover ([avoid.rs:281](../crates/world/src/navigation/walk/avoid.rs:281)). |
| NPC logic | State machine with utility scores, memory, perception, scored spots, 512 claimable places ([claims.rs:8](../crates/world/src/npc/claims.rs:8)). | [StateTree](https://dev.epicgames.com/documentation/en-us/unreal-engine/overview-of-state-tree-in-unreal-engine), [EQS](https://dev.epicgames.com/documentation/en-us/unreal-engine/environment-query-system-overview-in-unreal-engine), [Smart Objects](https://dev.epicgames.com/documentation/en-us/unreal-engine/smart-objects-in-unreal-engine). | **Small.** Perception tests every agent against every target. |
| Scripting | Psychoscript in a bytecode VM, serial, no compilation to machine code. Each call builds a JSON frame ([dispatch.rs](../crates/world/src/sdk/dispatch.rs:105)). | Unreal C++, Unity's Burst, Godot's typed GDScript. | **Large** for games with many active objects. |
| Replays and determinism | Fixed 60 Hz, seek, fork and byte-exact replays. Parameter sweeps. | Unreal's [replay system](https://dev.epicgames.com/documentation/en-us/unreal-engine/using-the-replay-system-in-unreal-engine) records network state. Talos also [advertises determinism](https://talosengine.ai/determinism/). | **Ahead**, except for one fault: serial and parallel solving use different up directions for a tilted body ([constraints.rs:672](../crates/world/src/physics/constraints.rs:672) and [:929](../crates/world/src/physics/constraints.rs:929)). Found by reading, not reproduced. |
| Networking | Rollback and projected replication, 254 seats ([config.rs:8](../crates/engine/src/network/config.rs:8)), dedicated hosts, relays, host migration. | [Iris](https://dev.epicgames.com/documentation/en-us/unreal-engine/introduction-to-iris-in-unreal-engine), Unity's [Netcode](https://docs.unity3d.com/Packages/com.unity.netcode@6.5/manual/intro-to-prediction.html). | **Large on desktop:** the desktop player has no networking. No lag-compensated hit tests, no voice. |
| Gameplay kits | `actions`, `inventory`, `quest`, `dialogue` and `saves` are 200 to 425 lines each. `battle.companies` (army fights), `cadence` (periodic signals) and `watch` (a timed pledge) are small samples. `plugins/capacitor`, `phase` and `rhythm` are teaching samples. | Unreal's [Gameplay Ability System](https://dev.epicgames.com/documentation/en-us/unreal-engine/gameplay-ability-system-for-unreal-engine). | **Medium.** `actions` has no attribute aggregation or network prediction. Saves stop at 16 slots of 24 KiB. |

## Platform, tools and content

| System | PsychoEngine today | Strongest counterpart | Gap |
| --- | --- | --- | --- |
| Audio | Node graph of 11 types, 64 voices by default, HRTF, convolution reverb, occlusion, portals. Five fixed buses. | [MetaSounds](https://dev.epicgames.com/documentation/en-us/unreal-engine/metasounds-the-next-generation-sound-sources-in-unreal-engine) and [submixes](https://dev.epicgames.com/documentation/en-us/unreal-engine/overview-of-submixes-in-unreal-engine). | **Medium.** No own buses or insert effects. The desktop mixer locks a mutex in the audio callback. |
| Audio authoring | `plugins/audio`: edits, analyses and repairs clips during authoring. Not a runtime system. | Unreal's audio editor. | **Small.** |
| Procedural plants | `plugins/vegetation`: grows plants and communities, baked into ordinary models. | Unreal's [PCG](https://dev.epicgames.com/documentation/en-us/unreal-engine/procedural-content-generation-framework-in-unreal-engine). | **Medium.** No interactive graph, and drawing limits apply (see Foliage). |
| Interface | JSX and a CSS subset, bidirectional text, 32 world panels. One 2048² atlas for all text and pictures, packed tighter since `5832f2f` ([draw.rs:10](../crates/interface/src/draw.rs:10)). | [UMG and CommonUI](https://dev.epicgames.com/documentation/en-us/unreal-engine/overview-of-advanced-multiplatform-user-interfaces-with-common-ui-for-unreal-engine). | **Medium.** Chinese and Japanese text fills the atlas. No shadows, blur or video. No screen reader on desktop. |
| World size | 2²⁰ cells, 121 live, 32-bit floats near a moving origin. | [World Partition](https://dev.epicgames.com/documentation/en-us/unreal-engine/world-partition-in-unreal-engine) and [large world coordinates](https://dev.epicgames.com/documentation/en-us/unreal-engine/large-world-coordinates-in-unreal-engine-5). | **Large.** Distant cells are at most six boxes. |
| Asset import | glTF, FBX, OBJ, USD, ZIP, Draco, KTX2, MetaHuman. | [Interchange](https://dev.epicgames.com/documentation/en-us/unreal-engine/interchange-framework-in-unreal-engine). | **Small.** No video. MetaHuman faces have no runtime rig. |
| Live editing | 337 commands over CLI and MCP. Live swaps with rollback in the browser. | Unreal's editor and its [MCP server](https://dev.epicgames.com/documentation/en-us/unreal-engine/unreal-mcp-in-unreal-editor), Talos's [150 tools](https://docs.talosengine.ai/latest/). | **Ahead for agents, behind for people.** The overlay moves objects but cannot rotate, scale or place them. The desktop player only reloads from a script. |
| Profiling | Detailed traces and triage in the browser. | [Unreal Insights](https://dev.epicgames.com/documentation/en-us/unreal-engine/unreal-insights-in-unreal-engine), Talos's always-on [profiler](https://docs.talosengine.ai/latest/guides/profiler.html). | **Large on desktop.** Ten pass times and, since `df282e7`, a record of long frames, but no trace. A quarter to a half of the GPU time in most scenes has no name, see [Measurements](#measurements). |
| Cinematics | Offline film at 4K with EXR. In-game sequences start only from the host web page. | [Sequencer](https://dev.epicgames.com/documentation/en-us/unreal-engine/unreal-engine-sequencer-movie-tool-overview). | **Medium.** A desktop game cannot start a cutscene. |
| Export | Web on desktop and mobile browsers, WebXR. Desktop only for the system it runs on. | Unreal, Unity and Godot ship to phones and, except Godot itself, to consoles. | **Large.** No installer, signing, crash reports or patches. |

## Work packages

Ordered by what a player or author would notice against the effort. Each fits one session. "Shares files with" names the packages that should not run at the same time. Measure with the commands in [Measurements](#measurements) and state the GPU clock.

In progress elsewhere and not listed: ghosting in the temporal filter, Direct3D 12 in desktop exports, and the remaining Windows gaps including Chrome's first load.

### 1. Pick the desktop quality tier from the graphics card

* **Problem.** The desktop player never names a tier, so every computer gets Standard, a browser profile with a 384 MiB budget ([tier.rs:177](../crates/player/src/tier.rs:177)). High and Ultra exist and nothing selects them unless the project does. Above 1080p the frame's own buffers use up the budget. Automatic resolution uses the same limit ([pacing.rs:51](../crates/desktop/src/pacing.rs:51)). The cache for static sun shadows then gets no memory ([shadow_cache.rs:62](../crates/player/src/shadow_cache.rs:62)), and every cascade is redrawn each frame although the camera and the scene stand still.
* **Files.** `crates/desktop/src/runtime.rs`, `platform.rs`, `video.rs`, `crates/player/src/tier.rs`, `shadow_cache.rs`, the budget line at `render.rs:1536`.
* **Done.** The desktop player chooses from the adapter type and its memory, a setting overrides it, and `inspect` reports it. The dense conventional scene reports `compose` instead of `full` for its cascades at 1440p. Browser defaults stay the same. Until then, a project can set `game.budgets.rendering.gpuBudgetMiB` itself.
* **Measure.** `scene_speed.py desktop` on the dense conventional scene at 1440p. Today about 14.9 ms, and 8.6 ms with a 2,048 MiB budget.
* **Reference.** Unreal's [scalability settings](https://dev.epicgames.com/documentation/en-us/unreal-engine/scalability-reference-for-unreal-engine).
* **Shares files with** 2 (`platform.rs`), 3 (`runtime.rs`), 4 (`shadow_cache.rs`), 11.

### 2. Name all GPU time, on desktop too

* **Problem.** A quarter to a half of the GPU time in most scenes belongs to no named pass on desktop. `inspect` already lists long frames with their CPU parts and the time outside passes (`df282e7`), but not what that time is. Screen-space bounce light, fog integration, refraction copies, depth of field, motion blur and exposure have no timer at all (`dispatch(…,None)` from [render.rs:2152](../crates/player/src/render.rs:2152)). Timers for clouds, ambient occlusion, distant shadows and transparency exist but `inspect` leaves them out ([platform.rs:1316](../crates/desktop/src/platform.rs:1316)).
* **Files.** `crates/player/src/timing.rs`, `render.rs`, `crates/desktop/src/platform.rs`, `docs/profiling.md`.
* **Done.** Named passes cover at least 95% of the frame in all test scenes. `inspect` returns them also in games with their own interface shell, and a script step writes a trace that `profile.triage` reads. The report includes the GPU clock state or warns that an idle GPU lowers it.
* **Measure.** Total minus the sum of the passes.
* **Reference.** [Unreal Insights](https://dev.epicgames.com/documentation/en-us/unreal-engine/unreal-insights-in-unreal-engine), Talos's [profiler](https://docs.talosengine.ai/latest/guides/profiler.html).
* **Shares files with** 1 (`platform.rs`), 3, 8, 10. Run it early, because the others need its numbers.

### 3. Start in seconds with an empty shader cache

* **Problem.** The first start took 39 to 66 s on this busy PC, 37 to 63 s of it compiling, and used 185 to 214 s of processor time. It happens again for each new combination of features, not only once per install. A few pipelines dominate: only two threads are busy during the last 12 to 16 seconds.
* **Files.** `crates/player/src/pipeline_batch.rs`, `forward_features.rs`, the pipeline setup in `render.rs`, `shaders/main.wgsl`, `crates/desktop/src/runtime.rs`.
* **Done.** The menu answers within 10 s of a cold start, and full lighting arrives while it is open. No single pipeline takes more than 5 s to compile. The picture is unchanged once ready.
* **How.** Split the forward shader by feature so that a pipeline only holds what its material and scene use. Move traced reflections out of it (package 8 does this). Draw with a simple variant until the full one is ready.
* **Measure.** `scene_speed.py cold`, which starts a renamed copy, because the driver caches by program name.
* **Reference.** Unreal's [PSO precaching](https://dev.epicgames.com/documentation/en-us/unreal-engine/pso-precaching-for-unreal-engine). A `wgpu` [PipelineCache](https://docs.rs/wgpu/latest/wgpu/struct.PipelineCache.html) does not help a first start.
* **Shares files with** 1, 2, 8 and the session on Chrome's first load. The same split helps Chrome.

### 4. Keep sun shadows while the camera moves

* **Problem.** Each cascade's light view snaps to texels sideways but not in depth ([cascades.rs:289](../crates/player/src/cascades.rs:289)). Any camera movement changes the key and redraws every static caster in every due cascade.
* **Files.** `crates/player/src/cascades.rs`, `distant_shadow.rs`, `shadow_cache.rs`, `sun_pair.rs`, the cascade planning in `visual.rs`.
* **Done.** While walking, a cascade copies its old depth by whole texels and draws only the uncovered strips. Shadow edges do not shimmer. Shadow triangles per frame fall by at least 80% in the dense conventional scene with a moving camera.
* **Measure.** `shadowTriangles` in `inspect` (55.7 million a frame today when nothing is cached) and shadow pass times.
* **Reference.** [Virtual Shadow Maps](https://dev.epicgames.com/documentation/en-us/unreal-engine/virtual-shadow-maps-in-unreal-engine) cache pages the same way. Do full virtual pages only after this.
* **Shares files with** 1 (`shadow_cache.rs`).

### 5. Terrain with levels of detail

* **Problem.** The ground is a fixed set of tiles: 128 m at full detail, 256 m of coarse backdrop, five fixed layers, no painted weights and no holes ([landscape.rs:292](../crates/art/src/landscape.rs:292)).
* **Files.** `crates/art/src/landscape.rs`, `cover.rs`, `crates/world/src/terrain.rs`, `ground.rs`, a new terrain module and shader in `crates/player/src`, `docs/environment.md`.
* **Done.** A heightfield of at least 4 km across is drawn from a quadtree with smooth transitions and no cracks, at a roughly constant triangle count. Painted layer weights and holes work for drawing, collision and navigation. Old projects look the same.
* **Measure.** GPU time and triangles on the canopy scene, then on a 4 km test scene at 1440p.
* **Reference.** [CDLOD](https://github.com/fstrugar/CDLOD), [geometry clipmaps](https://developer.nvidia.com/gpugems/gpugems2/part-i-geometric-complexity/chapter-2-terrain-rendering-using-gpu-based-geometry), Unreal's [Landscape](https://dev.epicgames.com/documentation/en-us/unreal-engine/landscape-technical-guide-in-unreal-engine).
* **Shares files with** 6, 16.

### 6. Full lighting and materials in streamed cells

* **Problem.** Streamed cells use their own shader without sun cascades and full materials ([far_field.wgsl:301](../crates/player/src/shaders/far_field.wgsl:301)). Distant cells are at most six boxes.
* **Files.** `crates/player/src/far_field.rs`, `stream_cells.rs`, `shaders/far_field.wgsl`, `crates/art` for baked distant meshes.
* **Done.** The same object looks the same in the start scene and in a streamed cell. Cells beyond the live ring show a simplified mesh instead of boxes. No frame above 20 ms while walking across cells.
* **Measure.** Matched screenshots of one object in both paths, and frame intervals on a walk.
* **Reference.** [World Partition](https://dev.epicgames.com/documentation/en-us/unreal-engine/world-partition-in-unreal-engine) and its HLOD layers.
* **Shares files with** 5.

### 7. Run simulation plugins at native speed

* **Problem.** Guests run in an interpreter on desktop and in the browser ([Cargo.toml:27](../crates/world/Cargo.toml:27)). This sets the limits of vehicles, cloth, destruction, crowds, effects and fluids.
* **Files.** `crates/world/src/plugins.rs`, `crates/world/src/plugins/`, `crates/world/Cargo.toml`, `docs/plugin-budgets.md`.
* **Done.** The browser runs guests in its own WebAssembly engine, and desktop compiles them ahead of time. Results are bit-identical to the interpreter on every plugin's tests. The crowds and destruction tests spend at least five times less time in guests.
* **How.** Fuel has to be counted by instrumenting the module, so that all three engines stop at the same instruction. Desktop needs a new dependency, for example Wasmtime. Settle that before starting.
* **Measure.** Each plugin's own test suite, timed with both engines.
* **Reference.** Wasmtime's [deterministic execution](https://docs.wasmtime.dev/examples-deterministic-wasm-execution.html).
* **Shares files with** none of the first ten.

### 8. Reflections in their own half-resolution pass

* **Problem.** The forward shader traces one reflection ray per pixel at full resolution, without denoising, and pays for a screen-space march as well. In Chrome, mesh tracing takes 1.6 of 3.3 ms of the forward pass in the courtyard and 1.6 of 4.1 ms in the showcase. That includes traced bounce light. Measure the desktop share first, with package 2.
* **Files.** `crates/player/src/shaders/main.wgsl`, `trace.wgsl`, `trace_native.wgsl`, a new pass in `screen.wgsl` and `render.rs`.
* **Done.** Screen-space and traced reflections run in a compute pass at half resolution, with spatial and temporal filtering. A traced ray starts only where the screen has no answer. Rough metal shows no visible noise at 1440p. Forward time in the showcase scene falls by 30%.
* **Measure.** Showcase and courtyard at 1440p with `meshTracing` on and off.
* **Reference.** AMD's [stochastic screen-space reflections](https://gpuopen.com/fidelityfx-sssr/), Lumen's [reflections](https://dev.epicgames.com/documentation/en-us/unreal-engine/lumen-technical-details-in-unreal-engine).
* **Shares files with** 2, 3, 9, and the ghosting session (`screen.wgsl`).

### 9. Bounce light that follows the player up and rests when nothing changes

* **Problem.** The coarse probe grid is 118 m wide but 11 m high and stays at one height ([lighting.rs:499](../crates/player/src/lighting.rs:499)). It traces about 27,500 rays a frame for ever and rewrites its whole buffers ([lighting.rs:618](../crates/player/src/lighting.rs:618)).
* **Files.** `crates/player/src/lighting.rs`, `shaders/probes.wgsl`, `relocate.wgsl`.
* **Done.** Both grids follow the camera in all three axes. A third, wider grid covers at least 400 m. Updates fall below a tenth once light and objects are still, and recover within half a second after a change.
* **Measure.** `giUpdate`, `raysScheduled`, and a picture from the 10th floor of a test tower.
* **Reference.** [DDGI](https://morgan3d.github.io/articles/2019-04-01-ddgi/overview.html).
* **Shares files with** 8 (`main.wgsl` reads the probes), 19.

### 10. Draw instances and clusters from the GPU

* **Problem.** Instances are transformed and tested on the CPU each frame, up to 50,000 ([instances.rs:85](../crates/player/src/instances.rs:85)). Each clustered placement needs its own draw and vertex buffer bind, twice ([refinement.rs:601](../crates/player/src/refinement.rs:601)). The compute raster path clears and unpacks its buffer even with nothing in the queue ([visbuffer.rs:204](../crates/player/src/visbuffer.rs:204)).
* **Files.** `crates/player/src/instances.rs`, `refinement.rs`, `visbuffer.rs`, `shaders/visibility.wgsl`, `refinement.wgsl`.
* **Done.** 500,000 instances in view distance with CPU time below 0.5 ms. One buffer and one multi-draw per material for clusters where the device allows it. Occlusion in two passes, from last frame's depth first.
* **Measure.** The dense clustered scene (6.3 ms today) and a new forest scene.
* **Reference.** Bevy's [two-pass occlusion culling](https://docs.rs/bevy/latest/bevy/render/occlusion_culling/struct.OcclusionCulling.html) on `wgpu`, Unity's [GPU Resident Drawer](https://docs.unity.com/en-us/engine/6000.0/manual/analysis/graphics-performance-profiling/in-urp/reduce-draw-calls-urp/reduce-rendering-work-on-cpu/gpu-resident-drawer).
* **Shares files with** 2, 16.

### The next packages

| # | Package | Main files | Done when | Reference | Shares files with |
| --- | --- | --- | --- | --- | --- |
| 11 | Networking in the desktop player | `crates/desktop/src/runtime.rs`, a new network module, `crates/engine/src/network/` | A desktop and a browser player finish one rollback match with equal digests | [Iris](https://dev.epicgames.com/documentation/en-us/unreal-engine/introduction-to-iris-in-unreal-engine) | 1, 3 |
| 12 | Programmable GPU particles with sorting, meshes and lights | `crates/player/src/emission.rs`, `shaders/emission.wgsl`, `particles.wgsl` | A custom module moves 200,000 sorted particles below 1 ms at full clock | [Niagara](https://dev.epicgames.com/documentation/en-us/unreal-engine/key-concepts-in-niagara-effects-for-unreal-engine) | 2 |
| 13 | Script calls without JSON | `crates/world/src/sdk/dispatch.rs`, `rules.rs` | 1,000 behaviours a tick cost a third of today, digests unchanged | [Entities](https://docs.unity3d.com/Packages/com.unity.entities@7.1/manual/concepts-archetypes.html) | none |
| 14 | Faster physics, and one up direction for tilted bodies | `crates/world/src/physics/constraints.rs`, `solver.rs`, `broad.rs` | Same digest with 1 and 8 threads for tilted bodies, 4,096 boxes twice as fast | [Jolt](https://jrouwe.github.io/JoltPhysics/) | none |
| 15 | Custom materials without the limit of four | `crates/player/src/graphics.rs`, `lighting.rs`, `shaders/main.wgsl`, `crates/world/src/graphics.rs` | 64 materials on any number of entities | [Substrate](https://dev.epicgames.com/documentation/en-us/unreal-engine/overview-of-substrate-materials-in-unreal-engine) | 3, 8, 9 |
| 16 | Trees as impostors, grass around the camera | `crates/art/src/cover.rs`, `crates/player/src/instances.rs`, `bends.rs` | Grass everywhere within 80 m, trees to the horizon, no visible switch | [Nanite Foliage](https://dev.epicgames.com/documentation/en-us/unreal-engine/nanite-foliage?application_version=5.7) | 5, 10 |
| 17 | Compressed animation and an update budget | `crates/art`, `crates/world/src/visual`, `crates/player/src/skin.rs` | Clips four times smaller below 0.1 mm error, 200 characters at a fixed cost | [Animation compression](https://dev.epicgames.com/documentation/en-us/unreal-engine/animation-compression-library-in-unreal-engine) | none |
| 18 | Neighbour grid for avoidance and perception | `crates/world/src/navigation/walk/avoid.rs`, `npc/perception.rs` | 1,000 walkers grow linearly, results unchanged | [Crowd avoidance](https://dev.epicgames.com/documentation/en-us/unreal-engine/using-avoidance-with-the-navigation-system-in-unreal-engine) | none |
| 19 | Hundreds of shadowed lights | `crates/player/src/lighting/clusters.rs`, `lighting.rs`, `shaders/main.wgsl` | 1,000 lights at a constant cost, no error above 256 | [ReSTIR](https://research.nvidia.com/publication/2020-07_spatiotemporal-reservoir-resampling-real-time-ray-tracing-dynamic-direct) | 3, 8, 9, 15 |
| 20 | Start a cutscene from the game | `crates/world/src/sequence.rs`, `crates/desktop/src/runtime.rs`, `web/` | A script command plays, skips and ends a sequence in both players | [Sequencer](https://dev.epicgames.com/documentation/en-us/unreal-engine/unreal-engine-sequencer-movie-tool-overview) | 11 |
| 21 | Desktop release basics | `crates/engine/src` export, `crates/desktop/src/main.rs` | Crash report file, installer or signed archive, icon and version | [Cooking and chunks](https://dev.epicgames.com/documentation/en-us/unreal-engine/cooking-content-and-creating-chunks-in-unreal-engine) | none |
| 22 | Editing by hand | `tools/live/studio.mjs`, `edit.mjs` | Rotate, scale, place from a list, undo | [Unreal MCP](https://dev.epicgames.com/documentation/en-us/unreal-engine/unreal-mcp-in-unreal-editor) and editor | none |
| 23 | Destruction of whole buildings | `plugins/destruction` | 1,000 parts with clusters that break in stages | [Geometry Collections](https://dev.epicgames.com/documentation/en-us/unreal-engine/geometry-collections-user-guide) | after 7 |
| 24 | Cloth that touches the world, hair that shadows itself | `crates/player/src/gpu_sim.rs`, `shaders/sim_xpbd.wgsl`, `skin.wgsl` | A cape rests on a chair, thick hair gets darker inside, large meshes warn instead of staying stiff | [Groom](https://dev.epicgames.com/documentation/en-us/unreal-engine/groom-scalability-and-performance-with-unreal-engine) | none |
| 25 | Audio buses, insert effects, no lock in the callback | `crates/desktop/src/audio/`, `web/` audio | Authors add buses, the callback never waits | [Submixes](https://dev.epicgames.com/documentation/en-us/unreal-engine/overview-of-submixes-in-unreal-engine) | none |
| 26 | Interface text at scale, screen readers | `crates/interface/src/draw.rs`, `crates/desktop` | Several atlas pages, 5,000 Chinese characters, menus read aloud on Windows | [AccessKit](https://accesskit.dev/) | none |
| 27 | Free slab materials and displacement | `crates/world/src/shading.rs`, `shaders/main.wgsl` | Any two materials blend, including glass and terrain | Substrate | 3, 8, 15 |
| 28 | DLSS, FSR or XeSS on desktop | `crates/player/src/replacement.rs`, `crates/desktop` | One vendor upscaler as an option. Needs a licence decision and a download | [TSR](https://dev.epicgames.com/documentation/en-us/unreal-engine/temporal-super-resolution-in-unreal-engine) | ghosting session |

### What can run at the same time

* **First wave:** 1, 2, 5 and 7. They touch different files, except that 1 and 2 both change `platform.rs` and `render.rs` in different places.
* **Second wave:** 3, 4, 6 and 13. Run 11 after 3, because both change `runtime.rs`.
* **Third wave:** 8, then 9, because both change the forward shader. 10, 14 and 18 fit beside them.

## Corrections for other documents

Found on the way, by reading. None is fixed here.

* [cloth.md](cloth.md) says that hair guides come from Alembic curves. [metahuman.md](metahuman.md) says correctly that those are not drawn. `settings.liveCloth` works but is missing from the schema.
* [clustered-geometry.md](clustered-geometry.md) names a pass `vis_prepare_indirect` that no code has.
* [extension-gpu.md](extension-gpu.md) states memory limits of 96 and 192 MiB. The code allows 16 GiB ([extension_gpu.rs:36](../crates/world/src/extension_gpu.rs:36)).
* [navigation.md](navigation.md) gives 4,096 as the upper end of `expansionsPerTick`. The code only checks the lower end ([walk.rs:312](../crates/world/src/navigation/walk.rs:312)).
* [parallel-simulation.md](parallel-simulation.md) allows 256 variants and 16 workers. The code allows practically any number of variants and 1,024 workers ([sweep.rs:21](../crates/engine/src/runner/sweep.rs:21)).
* [import-formats.md](import-formats.md) and [models.md](models.md) state 3 million triangles. The code allows 100 million ([pipeline.rs:111](../crates/engine/src/model/pipeline.rs:111)).
