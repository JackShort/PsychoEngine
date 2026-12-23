# PsychoEngine Documentation Index

Categorized guide to every document in `docs/`. For interactive CLI/MCP discovery run `pe guide`, `pe search "<query>"`, `pe describe <name>`, or `pe schema.describe <Component>`.

## Getting started, CLI, MCP & deployment

| Document | Summary |
| --- | --- |
| [install.md](install.md) | Install `pe`, pin or roll back versions, and configure offline or sandboxed environments. |
| [browser-runtime.md](browser-runtime.md) | On-demand and offline provisioning of Node, Playwright, and Chrome for WebGPU previews and film. |
| [daemon.md](daemon.md) | Share one local `pe daemon` over a user-scoped socket or named pipe with grant and root limits. |
| [mcp-resources.md](mcp-resources.md) | Read guides, project summaries, scripts, artifacts, runs, and prompts via `pe mcp` resources. |
| [delivery.md](delivery.md) | Check the asset and texture budget, then package, verify, and serve self-contained static web exports (`index.html`, `manifest.json`, Brotli chunks). |
| [embed.md](embed.md) | Mount an exported web player inside a host web page via `embed.mjs` (architecture boundary, lifecycle, params, sequences). |
| [startup.md](startup.md) | Cold-browser startup bundle layout, streaming order, and measurement across Standard and Compact profiles. |
| [mobile.md](mobile.md) | Mobile WebGPU reach: block compression formats, Mobile quality tier, touch controls, and memory budgets. |
| [native-player.md](native-player.md) | Export and run a standalone desktop executable (Metal, Vulkan, or Direct3D 12) via `export.native`, for this machine or for Windows from a Mac. |
| [distribution.md](distribution.md) | Build, package, and verify local PsychoEngine release archives on macOS. |
| [cross-build.md](cross-build.md) | Cross-build native `pe` binaries per target architecture with `scripts/cross_build.py`. |
| [platform-checks.md](platform-checks.md) | Current Windows and Linux build status and platform verification checklists. |
| [gaps.md](gaps.md) | Open engine work: requests from games, known faults, unfinished follow-ups and unchecked platforms, with how to reproduce and verify each. |
| [engine-forks.md](engine-forks.md) | Snapshot an isolated project-specific engine checkout with `pe fork`. |
| [release-licenses.md](release-licenses.md) | Third-party software inventory and license retention rules for binary releases. |

## Authoring, scene graph, worlds & levels

| Document | Summary |
| --- | --- |
| [geometry.md](geometry.md) | Procedural curves, sweeps, polygons, indexed meshes, PCG graphs, walkable interiors, and collision fitting. |
| [scene-graph.md](scene-graph.md) | Reusable nested multi-entity prefabs with per-node overrides, 3-way propagation, and tree traversal. |
| [district.md](district.md) | Parametric streets, parcels, buildings, walls, and planting plans with the `district.psy` library. |
| [levels.md](levels.md) | Partition a scripted game into independent scenes with deterministic level transitions and carried state. |
| [cells.md](cells.md) | World cell grids with local coordinates, preloading, and scheduled simulation while unloaded. |
| [cell-collision.md](cell-collision.md) | Continuous physical crossings across world cell boundaries (`cells.collision`). |
| [streaming.md](streaming.md) | Multi-cell open-world streaming around focus actors sharing one physics, navigation, and render space. |
| [water.md](water.md) | Oceans, lakes, rivers, and waterfalls with shared waves, current, buoyancy/drag, and dry cutouts. |
| [atmosphere.md](atmosphere.md) | Physical sky, sun/moon lighting, volumetric clouds, aerial perspective, and atmosphere sampling API. |
| [dependencies.md](dependencies.md) | Inspect content digests, dependency graphs, invalidation impact, and build diffs (`dependencies.*`). |
| [base-game.md](base-game.md) | End-to-end reference of a complete game built solely with the base engine and zero plugins. |

## Gameplay SDK, kits, AI & navigation

| Document | Summary |
| --- | --- |
| [sdk.md](sdk.md) | Fixed-step 60 Hz Psychoscript gameplay SDK: behaviors, custom components, events, pools, timers, and state migration. |
| [libraries.md](libraries.md) | Register and invoke shared Psychoscript gameplay libraries (`play.sdk.libraries`, `useLibrary`, `sdk.invoke`). |
| [kits.md](kits.md) | Install, bundle, generate from, and migrate versioned local Psychoscript SDK kits (`kit.*`). |
| [saves.md](saves.md) | Versioned named save slots stored deterministically inside game state via the `saves` kit. |
| [inventory.md](inventory.md) | Item stacks, weight/capacity limits, equipment slots, and holder transfers via the `inventory` kit. |
| [quests.md](quests.md) | Ordered stages, counted objectives, prerequisites, timers, and status queries via the `quest` kit. |
| [dialogue.md](dialogue.md) | Branching conversations with condition checks and inventory/quest effects via the `dialogue` kit. |
| [npc.md](npc.md) | NPC vision/hearing/proximity perception, typed fact memory, declarative state/utility policies, and claimable spots. |
| [navigation.md](navigation.md) | Baked 3D navmeshes, agent profiles, dynamic blocker rebaking, jump/drop/climb & fly/swim links, and crowd avoidance. |
| [scene-queries.md](scene-queries.md) | Synchronous in-tick `c.scene` queries for rays, overlaps, sweeps, terrain, water, atmosphere, routes, bone/hit-region reads, and scored spots. |
| [hit-regions.md](hit-regions.md) | Gameplay-accessible animated skeletal hit regions (`PhysicsConfig.hitRegions`, `filter.hitRegions`, `Hit.region`/`Hit.bone`) and direct bone queries. |
| [camera-collision.md](camera-collision.md) | Runtime presentation-only spring arm (`camera.arm`) with mesh collision avoidance and multi-subject framing. |
| [camera-arm.md](camera-arm.md) | Offline camera arm planning and obstruction analysis with `view.arm`. |
| [controller-extensions.md](controller-extensions.md) | Drive kinematic controllers and read walk surfaces from `simulation-v2` Wasm guests. |
| [qualification.md](qualification.md) | Gameplay isolation, determinism, and replay qualification checks in Psychoscript. |

## Physics & collision

| Document | Summary |
| --- | --- |
| [physics.md](physics.md) | Deterministic 3D rigid bodies, joints, character `moveAndSlide` sweeps, sensors, impulses, and physics ragdolls. |
| [physics-planar.md](physics-planar.md) | Constrained 2D XY/XZ physics planes (`game.play.physics.plane`) for side-view and top-down games. |
| [collision-shapes.md](collision-shapes.md) | Exact cylinder and cone solids plus kinematic and large static triangle-mesh colliders. |
| [convex.md](convex.md) | Filled convex hull collision solids (`Body.shape.type = "convex"`) and `geometry.convex` validation. |
| [compound.md](compound.md) | Multi-part compound rigid bodies (`Body.shape.type = "compound"`) and `geometry.compound` validation. |
| [mass-properties.md](mass-properties.md) | Runtime mass, center of mass, and inertia updates independent of collision shapes. |
| [mass-frames.md](mass-frames.md) | Oriented principal inertia tensors for asymmetric rigid bodies. |
| [physics-navigation-verification.md](physics-navigation-verification.md) | Verification suites covering physics, navigation, perception, and procedural geometry. |

## Models, characters, animation & materials

| Document | Summary |
| --- | --- |
| [models.md](models.md) | Import, prepare, inspect, replace, and live-swap 3D glTF/FBX models, skeletons, LODs, and animation clips. |
| [import-formats.md](import-formats.md) | Supported model, texture, HDR sky, light profile, font, and PCM/streamed audio import formats. |
| [model-mesh.md](model-mesh.md) | Read cooked vertex, triangle, joint, morph, and bind-pose tables via `models.mesh`. |
| [model-lod-advice.md](model-lod-advice.md) | Measure and choose startup coarse LOD budgets with `models.prepare`. |
| [materials.md](materials.md) | Shared PBR material table, surface families (glass, skin, hair, foliage, coat, sheen), relief maps, and 60 Hz actor/per-slot `materials` overrides. |
| [custom-materials.md](custom-materials.md) | First-class programmable Master Materials (`Material`) with WGSL `surface`/`mask` and WPO `vertex` displacement (`maxDisplacementMeters`), decoupled 32 B/sample thin G-buffer + unified lighting pass, BLAKE3-cached per-Master pipelines, zero-compile `MaterialInstance`s, `MaterialFunction`s, 9 presets, 60 Hz params, and `material.bake`. |
| [material-detail.md](material-detail.md) | Optional 1K and 2K material detail streaming (`settings.textureEdge`) for hero models and terrain. |
| [graphics-memory.md](graphics-memory.md) | Separate memory pools for textures, geometry and shadows, and how the quality tier is chosen. |
| [virtual-texturing.md](virtual-texturing.md) | On-demand GPU tile streaming for 4K material sources via virtual texturing. |
| [blender-lightmaps.md](blender-lightmaps.md) | Bake and import UV2 lightmaps from Blender through glTF (`asset.import` with `lightmap: true`). |
| [fab.md](fab.md) | Search, inspect, consent to, acquire, import, and audit free Fab catalog assets with provenance tracking. |
| [characters.md](characters.md) | Assemble modular characters from bodies, rigid socket props, and skinned outfits (`models.assemble`/`models.cast`). |
| [metahuman.md](metahuman.md) | Import Epic MetaHuman characters with `.dna` facial rigs, corrective expressions, and LOD sections. |
| [cloth.md](cloth.md) | Prepare and simulate cloth panels and fitted garments attached to scene anchors or character sockets. |
| [deformation.md](deformation.md) | GPU ABI 1 vertex deformation streams on imported models with full shadows, depth, and motion vectors. |
| [animation-graph.md](animation-graph.md) | Authored state machines, 1D/2D blend trees, inertialization, clip events, FBIK, rig constraints, expressions, and ragdolls. |
| [locomotion.md](locomotion.md) | Motion matching, trajectory search, contact-locked foot-planting IK, and movement policy comparison. |
| [animation-bindings.md](animation-bindings.md) | Deterministic fixed-tick rig bone and socket reads (`psy_v2.bone`) for `simulation-v2` plugins. |
| [visual-samples.md](visual-samples.md) | Shared GPU clip sampling for animating hundreds of ordinary `Visual` model instances. |

## Audio & spatial acoustics

| Document | Summary |
| --- | --- |
| [audio.md](audio.md) | Deterministic 48 kHz procedural sound graphs, cues, buses, voice limits, convolution/algorithmic reverb, and `audio.render`. |
| [spatial-audio.md](spatial-audio.md) | 3D positional audio (`graphMix.spatial`): binaural HRTF, distance curves, air absorption, Doppler, physics occlusion, diffraction, reverb zones, and portals. |
| [continuous-audio.md](continuous-audio.md) | Continuous streaming DSP graphs, real-time audio parameters (`soundParameter`), and `moveSound`/`stopSound`. |
| [sample-reader.md](sample-reader.md) | Play imported PCM16 WAV and streamed ADPCM/FLAC assets inside procedural audio graphs via `sample` nodes. |
| [sound-cursors.md](sound-cursors.md) | Deterministic simulation-owned playback cursors (`soundCursor`, `soundControl`) with seek, pause, and rate control. |
| [audio-loops.md](audio-loops.md) | Author seamless beat-length music and ambience loops with the Audio plugin package. |
| [live-audio.md](live-audio.md) | Inspect, tap, and audition audio on a running development game (`runtime.audio`, `runtime.audioCapture`, `runtime.audition`). |

## UI, 2D planar & multi-view / WebXR

| Document | Summary |
| --- | --- |
| [portable-ui.md](portable-ui.md) | Portable Psychoscript JSX + CSS UI, accessibility, rich controls, drag-and-drop, world billboards, and diegetic 3D `surface={...}` panels. |
| [planar.md](planar.md) | Single-pass orthographic 2D sprite rendering and UI-only screens (`plane` UI configuration). |
| [multi-view.md](multi-view.md) | Multiple gamepads, haptics/rumble, split-screen multi-view cameras, and stereo WebXR with 3D hand/ray interaction. |
| [presentation.md](presentation.md) | Compatibility reference for legacy `game.play.ui` presets and older scripted presentation layouts. |

## Rendering, lighting & GPU architecture

| Document | Summary |
| --- | --- |
| [graphics.md](graphics.md) | Author custom WGSL compute and linear post-processing screen chains (up to 64 passes via `gpu.validate`/`gpu.install`); see `custom-materials.md` for programmable materials. |
| [forward-lighting.md](forward-lighting.md) | WebGPU forward shading architecture, WGSL specialization overrides, and lighting pipeline stages. |
| [first-person.md](first-person.md) | Dedicated first-person viewmodel pass (`Visual.viewmodel`, `viewmodelFov`, `viewmodelNearMeters`), anti-wall-clipping depth, world PBR lighting, and per-view visibility. |
| [environment.md](environment.md) | Procedural and HDRI sky lighting, ambient/glossy IBL, and box-projected local reflection probes. |
| [lighting-depth.md](lighting-depth.md) | Horizon ambient occlusion, 256-light clusters, 4 sun shadow cascades, soft shadows, glass refraction, and projected PBR decals (`#decals`). |
| [local-shadows.md](local-shadows.md) | Local shadow map atlas, proxy shadows, soft local penumbras, and sphere/rectangle/tube area lights. |
| [light-profiles.md](light-profiles.md) | Photometric IES (`.ies`) distributions and projected image gobos on spot lights. |
| [sun-detail.md](sun-detail.md) | High-resolution near sun detail shadow cascade and cache budgeting. |
| [mesh-tracing.md](mesh-tracing.md) | Baseline WebGPU compute triangle ray tracing for GI probes, glossy reflections, proxy shadows, and path-traced reference. |
| [grading.md](grading.md) | Scene-linear color grading (`film`/`neutral`/`linear`), auto-exposure, bloom, depth of field, motion blur, and `grade.inspect`. |
| [hdr-output.md](hdr-output.md) | Extended-range HDR WebGPU canvas presentation and headroom-aware grading predictions. |
| [binding-budget.md](binding-budget.md) | WebGPU resource binding slot layout and limits across shader stages. |
| [clustered-geometry.md](clustered-geometry.md) | Meshlet cluster hierarchies and streaming residency for dense static geometry (`clustered: true`). |
| [foliage.md](foliage.md) | Masked foliage prototypes, screen coverage accounting, and delayed detail page handling. |
| [near-support.md](near-support.md) | Extra near-support geometry (`models.refinement`) to preserve close-up outlines while detail streams. |
| [g10-interrupt.md](g10-interrupt.md) | Mid-shot delayed geometry streaming verification in Four Banners. |

## Live inspection, diagnostics, QA & profiling

| Document | Summary |
| --- | --- |
| [live.md](live.md) | Launch/attach live dev sessions (`runtime.open`, `pe play --edit`), live hot-swaps (`runtime.apply`), F1 GPU debugger, Sun cache, HDR sampling, and Studio Activity Feed. |
| [visual-diagnostics.md](visual-diagnostics.md) | Offline paired `view.diagnose`, lossless numeric `view.buffer` channels, overlays, `view.records`, and `view.compare`. |
| [debug-draw.md](debug-draw.md) | Presentation-only 3D world debug lines, boxes, spheres, points, and labels returned from gameplay `step`. |
| [profiling.md](profiling.md) | WebGPU frame timing, startup/transfer metrics, sun cache budgeting, `profile.measure`, `profile.forward`, and `profile.triage`. |
| [instrumentation.md](instrumentation.md) | Native replay profiling (`run.profile`), custom `c.span`/`c.gauge`/`c.counter` marks, spike isolation, and Perfetto traces. |
| [parallel-simulation.md](parallel-simulation.md) | Multi-core counterfactual simulation sweeps (`run.sweep`) with deterministic probes across any number of variants. |
| [qa.md](qa.md) | Headless static preflight audits (`qa.check`) and multi-seed autonomous playtesting with minimal reproducers (`qa.playtest`). |
| [gameplay-recording.md](gameplay-recording.md) | Record live desktop gameplay captures with audio for presentation review. |
| [presentation-review.md](presentation-review.md) | Collect and organize existing captures and measurements offline with Python. |
| [motion-sweep.md](motion-sweep.md) | Measure geometry residency, skinned palettes, contact motion, and temporal stability across a motion sweep. |

## Offline film & virtual production

| Document | Summary |
| --- | --- |
| [cinema.md](cinema.md) | Offline 24 FPS multi-shot virtual production (`film.direct`, `sequence.*`, OpenEXR + WAV masters, cryptographic replay verification). |
| [cinema-actors.md](cinema-actors.md) | Direct actor poses, IK, socket attachments, and camera clearance in film sequences without altering physics. |
| [cinema-clipping.md](cinema-clipping.md) | Keyframe per-shot `nearMeters` and `farMeters` camera clipping planes. |
| [cinema-focus.md](cinema-focus.md) | Multi-subject depth-of-field focus solving in output pixels (`focusTolerancePx`). |
| [cinema-levels.md](cinema-levels.md) | Film recorded takes that cross, revisit, or restart scripted level transitions. |
| [cinema-lighting.md](cinema-lighting.md) | Add temporary per-shot key, rim, and fill lights on cuts and dissolves. |
| [cinema-motion.md](cinema-motion.md) | Horizon stabilization (`stabilization.mode: "transport"`) and banking (`tracks.roll`) for overhead cameras. |
| [cinema-plugin-history.md](cinema-plugin-history.md) | Replay fixed-tick plugin GPU state history before offline film exposures (`pluginHistory: "ticks"`). |

## Multiplayer & local services

| Document | Summary |
| --- | --- |
| [network.md](network.md) | Authoritative fixed-step multiplayer (lockstep rollback and server-projected relevancy, up to 64 seats, lag compensation, browser/native rooms). |
| [network-rooms.md](network-rooms.md) | Large room scaling, standby host migration, WebTransport UDP datagrams, join-code lobbies, and dedicated `pe host` servers. |
| [network-mesh.md](network-mesh.md) | Multi-server spatial authority sharding and seamless cross-node entity handoff for large multiplayer worlds. |
| [network-services.md](network-services.md) | Optional private local identities, lobbies, leaderboards, release channels, and conflict-checked saves (`network.services`). |

## Plugins, GPU extensions & native extensions

| Document | Summary |
| --- | --- |
| [plugin-packages.md](plugin-packages.md) | Discover, inspect, test, install, update, and roll back versioned Wasm plugin packages (`plugin.package.*`, `registry.*`). |
| [plugins.md](plugins.md) | Portable WebAssembly plugin installation, permissions, and execution overview. |
| [plugin-sdk.md](plugin-sdk.md) | Develop and test new plugins independently against a pinned PsychoEngine release SDK. |
| [simulation-extensions.md](simulation-extensions.md) | `simulation-v2` core Wasm ABI: typed entity components, physics/terrain/atmosphere reads, and deterministic hooks. |
| [extension-gpu.md](extension-gpu.md) | GPU ABI 1 compute and render passes, declared storage buffers/textures, and permission grants. |
| [gpu-order.md](gpu-order.md) | Declare deterministic cross-plugin pass execution order across independent GPU extensions. |
| [gpu-signals.md](gpu-signals.md) | Read opaque scene shading normals, object tags, and material IDs from GPU extensions (`gpu.scene` grant). |
| [providers.md](providers.md) | Replace built-in engine algorithm slots (water, atmosphere, etc.) with `simulation-v2` provider plugins. |
| [plugin-budgets.md](plugin-budgets.md) | Cap per-plugin `systemFuel` and `methodFuel` budgets at the project level (`plugin.budget`). |
| [plugin-lights.md](plugin-lights.md) | Emit dynamic point lights directly from `simulation-v2` guests into the engine lighting clusters. |
| [plugin-reload.md](plugin-reload.md) | Recook and hot-swap compiled plugin inputs on a live game (`plugin.preflight`, `plugin.swap`). |
| [authoring-tools.md](authoring-tools.md) | Pure Wasm package authoring cookers (`plugin.tools`, `plugin.cook`, `plugin.apply`, `plugin.bake`). |
| [native-extensions.md](native-extensions.md) | Operator-approved native CPU authoring extensions (`native.*`), baking, and Wasm fallback verification. |
