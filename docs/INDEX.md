# PsychoEngine Documentation Index

Categorized guide to every document in `docs/`. For interactive CLI/MCP discovery run `pe guide`, `pe search "<query>"`, `pe describe <name>`, or `pe schema.describe <Component>`.

## Getting started, CLI, MCP & deployment

| Document | Summary |
| --- | --- |
| [install.md](install.md) | Install `pe`, pin or roll back versions, and configure offline or sandboxed environments. |
| [browser-runtime.md](browser-runtime.md) | On-demand and offline provisioning of Node, Playwright, and Chrome for explicit browser parity, live dev browser, and film checks (native headless previews need no browser download). |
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
| [port-status.md](port-status.md) | What works in the Venom version, system by system: what is there, what is missing, and the check that closes each row. |
| [scripts-in-the-world.md](scripts-in-the-world.md) | How the world calls the scripts of a game: what it gives them before a tick, and what it does with the changes that they hand back. |
| [gaps.md](gaps.md) | Open engine work: requests from games, known faults, unfinished follow-ups and unchecked platforms, with how to reproduce and verify each. |
| [engine-forks.md](engine-forks.md) | Snapshot an isolated project-specific engine checkout with `pe fork`. |
| [release-licenses.md](release-licenses.md) | Third-party software inventory and license retention rules for binary releases. |

## Authoring, scene graph, worlds & levels

| Document | Summary |
| --- | --- |
| [geometry.md](geometry.md) | Procedural curves, sweeps, polygons, indexed meshes, PCG graphs, walkable interiors, and collision fitting. |
| [scene-graph.md](scene-graph.md) | Reusable nested multi-entity prefabs with per-node overrides, 3-way propagation, and tree traversal. |
| [district.md](district.md) | Check a versioned recipe for a site and plan its streets, lots, walls, and gates with the `district.venom` library. |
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
| [sdk.md](sdk.md) | Fixed-step 60 Hz gameplay scripts in Venom: `step(state, frame)`, behaviors, custom components, events, pools, timers, and state migration. |
| [libraries.md](libraries.md) | Share Venom code between the scripts of a game (`route.at(i)` calls the script `route`, `play.sdk.libraries`, `sdk.invoke`), and the limits of scripts and state. |
| [kits.md](kits.md) | Install, bundle, generate from, and migrate versioned local Venom SDK kits (`kit.*`). |
| [progress.md](progress.md) | What a player keeps from one run and version to the next: unlocks, coins, records. |
| [saves.md](saves.md) | Versioned named save slots stored deterministically inside game state via the `saves` kit. |
| [inventory.md](inventory.md) | Item stacks, weight/capacity limits, equipment slots, and holder transfers via the `inventory` kit. |
| [quests.md](quests.md) | Ordered stages, counted objectives, prerequisites, timers, and status queries via the `quest` kit. |
| [dialogue.md](dialogue.md) | Branching conversations with condition checks and inventory/quest effects via the `dialogue` kit. |
| [npc.md](npc.md) | NPC vision/hearing/proximity perception, typed fact memory, declarative state/utility policies, and claimable spots. |
| [navigation.md](navigation.md) | Baked 3D navmeshes, agent profiles, dynamic blocker rebaking, jump/drop/climb & fly/swim links, crowd avoidance, and one search that many walkers share. |
| [scene-queries.md](scene-queries.md) | Synchronous in-tick `f.scene` queries for rays, overlaps, sweeps, terrain, water, atmosphere, routes, bone/hit-region reads, and scored spots. |
| [hit-regions.md](hit-regions.md) | Gameplay-accessible animated skeletal hit regions (`PhysicsConfig.hitRegions`, `filter.hitRegions`, `Hit.region`/`Hit.bone`) and direct bone queries. |
| [camera-collision.md](camera-collision.md) | Runtime presentation-only spring arm (`camera.arm`) with mesh collision avoidance and multi-subject framing. |
| [cutscenes.md](cutscenes.md) | Start, skip and stop camera sequences from a game's scripts (`game.play.sequences`, `f.play_sequence`, `on_sequence`). |
| [camera-arm.md](camera-arm.md) | Offline camera arm planning and obstruction analysis with `view.arm`. |
| [qualification.md](qualification.md) | Gameplay isolation, determinism, and replay qualification checks. |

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
| [modeler.md](modeler.md) | Make 3D models from recipes with `model.build` and `model.inspect`: named parts, joints, checks, previews, per-part history, and placement with working physics. `scene.lint` finds things that go into each other, float or flicker in a whole scene. |
| [scene-recipes.md](scene-recipes.md) | Describe the start scene of a project as a Venom program with `scene.build`. Changes by hand survive the next build. |
| [fluid-studio.md](fluid-studio.md) | Simulate smoke, fire, explosions and steam from recipes with `fluid.build` and `fluid.inspect`, and `fluid.bake` them into films that particles play in a game: sparse bricks, burning, forces, loops, pictures and measured errors. |
| [models.md](models.md) | Import, prepare, inspect, replace, and live-swap 3D glTF/FBX models, skeletons, LODs, and animation clips. |
| [import-formats.md](import-formats.md) | Supported model, texture, HDR sky, light profile, font, and PCM/streamed audio import formats. |
| [model-mesh.md](model-mesh.md) | Read cooked vertex, triangle, joint, morph, and bind-pose tables via `models.mesh`. |
| [model-lod-advice.md](model-lod-advice.md) | Measure and choose startup coarse LOD budgets with `models.prepare`. |
| [materials.md](materials.md) | Shared PBR material table, surface families (glass, skin, hair, foliage, coat, sheen), relief maps, and 60 Hz actor/per-slot `materials` overrides. |
| [Local cut surfaces](materials.md#local-cut-surfaces) | Use `pe-sdf` to carve and remesh skinned surfaces. Pair a cut with a [collider edit](physics.md#change-a-collider-while-retaining-its-joints) or [secondary ragdoll skin](physics.md#switch-an-animated-character-into-its-ragdoll). |
| [custom-materials.md](custom-materials.md) | First-class programmable Master Materials (`Material`) with WGSL `surface`/`mask` and WPO `vertex` displacement (`maxDisplacementMeters`), decoupled 32 B/sample thin G-buffer + unified lighting pass, BLAKE3-cached per-Master pipelines, zero-compile `MaterialInstance`s, `MaterialFunction`s, 9 presets, 60 Hz params, and `material.bake`. |
| [material-detail.md](material-detail.md) | Optional 1K and 2K material detail streaming (`settings.textureEdge`) for hero models and terrain. |
| [graphics-memory.md](graphics-memory.md) | Separate memory pools for textures, geometry and shadows, and how the quality tier is chosen. |
| [virtual-texturing.md](virtual-texturing.md) | On-demand GPU tile streaming for 4K material sources via virtual texturing. |
| [blender-lightmaps.md](blender-lightmaps.md) | Bake and import UV2 lightmaps from Blender through glTF (`asset.import` with `lightmap: true`). |
| [fab.md](fab.md) | Search, inspect, consent to, acquire, import, and audit free Fab catalog assets with provenance tracking. |
| [characters.md](characters.md) | Assemble modular characters from bodies, rigid socket props, and skinned outfits (`models.assemble`/`models.cast`). |
| [metahuman.md](metahuman.md) | Import Epic MetaHuman characters with `.dna` facial rigs, corrective expressions, and LOD sections. |
| [cloth.md](cloth.md) | Prepare and simulate cloth panels and fitted garments attached to scene anchors or character sockets. |
| [animation-graph.md](animation-graph.md) | Authored state machines with transitions, 1D/2D blend trees and clip events, inertialization, ragdoll blending, what scripts hear of clips, full-body IK, rig constraints and expressions. |
| [locomotion.md](locomotion.md) | Motion matching, trajectory search, contact-locked foot-planting IK, and movement policy comparison. |
| [animation-bindings.md](animation-bindings.md) | Pin a model's rig and clips for hit regions on bones, ragdolls and bone queries. |
| [visual-samples.md](visual-samples.md) | Shared GPU clip sampling for animating hundreds of ordinary `Visual` model instances. |

## Audio & spatial acoustics

| Document | Summary |
| --- | --- |
| [audio.md](audio.md) | Deterministic 48 kHz procedural sound graphs, cues, buses, voice limits, convolution/algorithmic reverb, and `audio.render`. |
| [spatial-audio.md](spatial-audio.md) | 3D positional audio (`graphMix.spatial`): binaural HRTF, distance curves, air absorption, Doppler, physics occlusion, diffraction, reverb zones, and portals. |
| [sound-graph-nodes.md](sound-graph-nodes.md) | Clocks, counters, chance, triggered envelopes, maths, mixers, stereo delays and granular nodes for sound graphs, and controls that follow another node. |
| [continuous-audio.md](continuous-audio.md) | Continuous streaming DSP graphs, real-time audio parameters for all sounds or one (`f.sound_parameter`, `f.tune_sound`), triggers, and `f.move_sound`/`f.stop_sound`. |
| [sample-reader.md](sample-reader.md) | Play imported PCM16 WAV and streamed ADPCM/FLAC assets inside procedural audio graphs via `sample` nodes. |
| [sound-cursors.md](sound-cursors.md) | Deterministic simulation-owned playback cursors (`f.sound_cursor`, `f.sound_control`) with seek, pause, and rate control. |
| [audio-loops.md](audio-loops.md) | Author seamless beat-length music and ambience loops with the Audio plugin package. |
| [live-audio.md](live-audio.md) | Inspect, tap, and audition audio on a running development game (`runtime.audio`, `runtime.audioCapture`, `runtime.audition`). |

## UI, 2D planar & multi-view / WebXR

| Document | Summary |
| --- | --- |
| [portable-ui.md](portable-ui.md) | Portable JSX + CSS UI (`ui/game.jsx`), accessibility, rich controls, drag-and-drop, world billboards, and diegetic 3D `surface={...}` panels. |
| [planar.md](planar.md) | Single-pass orthographic 2D sprite rendering and UI-only screens (`plane` UI configuration). |
| [multi-view.md](multi-view.md) | Multiple gamepads, haptics/rumble, split-screen multi-view cameras, and stereo WebXR with 3D hand/ray interaction. |
| [presentation.md](presentation.md) | Compatibility reference for legacy `game.play.ui` presets and older scripted presentation layouts. |

## Rendering, lighting & GPU architecture

| Document | Summary |
| --- | --- |
| [graphics.md](graphics.md) | Author custom WGSL compute and linear post-processing screen chains (up to 64 passes, `screen_passes` in the code of the scene); see `custom-materials.md` for programmable materials. |
| [forward-lighting.md](forward-lighting.md) | WebGPU forward shading architecture, WGSL specialization overrides, and lighting pipeline stages. |
| [first-person.md](first-person.md) | Dedicated first-person viewmodel pass (`Visual.viewmodel`, `viewmodelFov`, `viewmodelNearMeters`), anti-wall-clipping depth, world PBR lighting, and per-view visibility. |
| [environment.md](environment.md) | Procedural and HDRI sky lighting, ambient/glossy IBL, and box-projected local reflection probes. |
| [terrain.md](terrain.md) | Partitioned 3D Mesh Terrain (`pe-terrain`): landforms, GPU hydraulic/thermal erosion, 3D SDF caves/arches/overhangs, self-solving pads/switchback roads/rivers/lakes, triplanar PBR, 3D PCG coupling, and topographic inspection. |
| [baked-light.md](baked-light.md) | `scene.bake`: follow the bounce light and skylight of a level once with the path tracer and ship what arrives at its fixed parts. When a bake is old, and what it costs. |
| [bounce-light.md](bounce-light.md) | Probe grids for bounce light: how they follow the camera, rest and wake, keep light behind walls, and what they cost. |
| [lighting-depth.md](lighting-depth.md) | Horizon ambient occlusion, light clusters for levels with any number of lights, 4 sun shadow cascades, soft shadows, glass refraction, and projected PBR decals (`#decals`). |
| [local-shadows.md](local-shadows.md) | Local shadow map atlas, proxy shadows, soft local penumbras, and sphere/rectangle/tube area lights. |
| [particle-sheets.md](particle-sheets.md) | Particles that play a film from one surface (flipbook), lit by the scene and drawn from back to front. |
| [liquid-particles.md](liquid-particles.md) | Emitters whose particles form one wet surface: blood that gushes from a wound, water from a pipe. Settings, an arterial spurt, and how to aim and pulse it every tick. |
| [light-profiles.md](light-profiles.md) | Photometric IES (`.ies`) distributions and projected image gobos on spot lights. |
| [sun-detail.md](sun-detail.md) | High-resolution near sun detail shadow cascade and cache budgeting. |
| [mesh-tracing.md](mesh-tracing.md) | Baseline WebGPU compute triangle ray tracing for GI probes, glossy reflections, proxy shadows, and path-traced reference. |
| [path-tracer.md](path-tracer.md) | Slow path-traced stills and film frames of a scene or a running game (`pathTrace` on `render.capture`, `runtime.capture` and `film.*`), with a noise filter and a list of what each picture leaves out. |
| [grading.md](grading.md) | Scene-linear color grading (`film`/`neutral`/`linear`), auto-exposure, bloom, depth of field, motion blur, and `grade.inspect`. |
| [hdr-output.md](hdr-output.md) | Extended-range HDR WebGPU canvas presentation and headroom-aware grading predictions. |
| [binding-budget.md](binding-budget.md) | WebGPU resource binding slot layout and limits across shader stages. |
| [clustered-geometry.md](clustered-geometry.md) | Meshlet cluster hierarchies and streaming residency for dense static geometry (`clustered: true`). |
| [quality-notices.md](quality-notices.md) | What the engine says when memory, triangles, lamps or another limit makes the picture worse than asked, and where it says it. |
| [incremental-cooks.md](incremental-cooks.md) | What a preview or build keeps from the last one, so that only changed models are prepared again. |
| [packed-geometry.md](packed-geometry.md) | How the vertices and triangles of models are packed for the graphics card, what stays exact and what it saves. |
| [foliage.md](foliage.md) | Masked foliage prototypes, screen coverage accounting, and delayed detail page handling. |
| [g10-interrupt.md](g10-interrupt.md) | Mid-shot delayed geometry streaming verification in Four Banners. |

## Live inspection, diagnostics, QA & profiling

| Document | Summary |
| --- | --- |
| [hot-reload.md](hot-reload.md) | Edit a game and see the change in the running desktop player in under a second, on macOS and Linux. |
| [live.md](live.md) | Launch/attach live dev sessions (`runtime.open`, `pe play --edit`), live hot-swaps (`runtime.apply`), F1 GPU debugger, Sun cache, HDR sampling, and Studio Activity Feed. |
| [visual-diagnostics.md](visual-diagnostics.md) | Native headless (and browser parity) `view.diagnose`, lossless numeric `view.buffer` channels, overlays, `view.records`, and `view.compare`. |
| [debug-draw.md](debug-draw.md) | Presentation-only 3D world debug lines, boxes, spheres, points, and labels that a game script draws with `f.debug`. |
| [profiling.md](profiling.md) | WebGPU frame timing, startup/transfer metrics, sun cache budgeting, `profile.measure`, `profile.forward`, and `profile.triage`. |
| [instrumentation.md](instrumentation.md) | Native replay profiling (`run.profile`), custom `f.span_begin`/`f.gauge`/`f.counter` marks, spike isolation, and Perfetto traces. |
| [shared-state.md](shared-state.md) | How ticks, forks and snapshots share one game state until someone writes to it, and what that asks of a plug-in. |
| [parallel-simulation.md](parallel-simulation.md) | Multi-core counterfactual simulation sweeps (`run.sweep`) with deterministic probes across any number of variants. |
| [qa.md](qa.md) | Headless preflight audits with a played second (`qa.check`) and multi-seed autonomous playtesting with minimal reproducers (`qa.playtest`). |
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

## Multiplayer & local services

| Document | Summary |
| --- | --- |
| [network.md](network.md) | Authoritative fixed-step multiplayer (lockstep rollback and server-projected relevancy, up to 64 seats, lag compensation, browser/native rooms). |
| [network-rooms.md](network-rooms.md) | Large room scaling, standby host migration, the UDP port for the desktop player, join-code lobbies, and dedicated `pe host` servers. |
| [network-mesh.md](network-mesh.md) | Multi-server spatial authority sharding and seamless cross-node entity handoff for large multiplayer worlds. |
| [network-services.md](network-services.md) | Optional private local identities, lobbies, leaderboards, release channels, and conflict-checked saves (`network.services`). |

## Plugins & GPU extensions

| Document | Summary |
| --- | --- |
| [PLUGINS.md](../PLUGINS.md) | Two-tier plugin architecture: compiled Venom plugin packages (`plugins/*`), core sim/render/author traits, kits (`kits/*`), and zero-leak checks. |
| [plugins.md](plugins.md) | Hooks of `AuthorPlugin` for compiled plugins. |
