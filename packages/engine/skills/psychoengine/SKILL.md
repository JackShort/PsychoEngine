---
name: psychoengine
description: Build, inspect and render PsychoEngine WebGPU games using the pe CLI or MCP and pure-Venom scripts (pe run *.venom). Use for scene edits, gameplay, assets, procedural generation, live simulation, camera previews, capture comparisons, video and background jobs.
---

# PsychoEngine

Run `pe doctor` to locate the player, verify the pinned Venom toolchain, and check the installation. In a built source checkout use `./pe` (built via `./scripts/build.sh`). Run `pe guide start`, `pe guide scripts`, `pe search "water"`, `pe describe scene.build` or `pe schema.describe Camera` to discover the installed version. `--text` prints a guide as plain text instead of JSON. Prefer the public operations. The engine handles packaging, native/browser WebGPU rendering, and GPU readback.

## Start or reconnect

For a new project use an absolute path in an empty directory and unique request keys. Reuse a key only for the identical retry. Use the returned session ID for every project call. Session branches are private by default.

```sh
pe project.create --path "$PWD/tide" --template blank --key tide-new
pe session.open --project "$PWD/tide" --key tide-open
# Set SID to the returned session ID.
pe --session "$SID" session.attach
pe --session "$SID" scene.query --limit 8
```

For existing work use `pe session.list` and attach. Connect the `psychoengine` MCP server with `pe mcp --session ID` and the generic `call` tool with name, session and args. Load only required domains with `toolset.list` and `toolset.load`. Direct tool names replace dots with underscores.

## Decide what to load

Use `pe guide start` and `pe guide scripts` for pure-Venom scripting (`pe run *.venom` + `--fuel`), `pe guide gameplay` to add mechanics, `pe guide terrain` for Partitioned 3D Mesh Terrain (GPU erosion, caves/arches/overhangs, pads, switchback roads, rivers, 3D PCG coupling & topo maps), `pe guide materials` for custom programmable materials, WPO vertex displacement and texture baking, `pe guide ui` for JSX and portable styles, `pe guide audio` for procedural and spatial audio, `pe guide animation` for graphs/IK/FBIK/ragdolls, `pe guide navigation` for navmesh/crowds, `pe guide npc` for perception/policies, `pe guide model` to make your own 3D models, `pe guide diagnostics` for live F1 and offline GPU inspection, or `pe guide plugins` to inspect the compiled Venom plugins (`plugins/*`) and pure-Venom kits (`packages/pe-kits/`, `kits/*`). Before acquiring Fab assets, inspect the listing, present its terms and obtain the user’s agreement for the project. Preserve license records through export.

**Architecture rule:** Keep authoritative gameplay (physics, AI, navigation, audio cues, inventory, UI state) inside confined pure-Venom `@deterministic` modules (`caps: []`, `--fuel`-metered) installed with `script.set` / compiled via `pe-script`, not external browser JS over `embed.mjs`.

### Built-in capabilities (use before rolling custom code)

| Capability | Built-in engine surface & docs |
| --- | --- |
| Partitioned 3D Mesh Terrain (`pe-terrain`) | `sculpted(…)` in the scene code: ordered steps that compile into watertight spatial `VMD1` mesh chunks, deduplicated 4-layer world-space triplanar PBR `MaterialInstance`s, and `Shape::Mesh` colliders (0 bytes in shipped `player.wasm`): 10 landforms, warm Metal/Vulkan/D3D12 GPU hydraulic + thermal erosion & physical masks (`flow`, `wear`, `sediment`, `talus`, `wetness`, `skyOcclusion`), 3D SDF `cave`/`arch`/`overhang`/`boolean`/`noise3d` (QEF Dual Contouring/Surface Nets), self-solving `pad`/auto-switchback `road`/monotonic `river`/`lake`, 3D `pe-pcg` scatter/graph coupling (`surfaceMode`, erosion masks, `avoidRoads`), and annotated 2×2 topographic PNG audits (`terrain.plan`, `terrain.inspect`, `terrain.sample3d`, `pe guide terrain`, `pe guide "scene ground"`, `docs/terrain.md`, `plugins/terrain/README.md`) |
| Projected PBR decals | Static `Decal` components plus 60 Hz runtime `decals:{spawn,set,remove,clear}` (TTL/fade, actor attachment, 2,048 from script or as many as `game.budgets.world.decals` says, and 4,096 drawn in all — `schema.describe Decal`, `docs/lighting-depth.md#decals`) |
| Foliage bend volumes | `BendVolume` components plus 60 Hz `bends:{set,remove,clear}` press leaves with wind bend weights under an object and ease them back up (4,096 per level and 64 drawn, actor attachment, visual only — `schema.describe BendVolume`, `docs/materials.md#bend-volumes`) |
| Spatial audio & acoustics | `play.audio.graphMix.spatial`: binaural HRTF, Doppler, air absorption, physics collider occlusion, diffraction, reverb zones & multi-hop portals (`sound`, `sound_room` and `mixer` in the scene code, `audio.render`, `pe guide audio`, `pe guide "scene sounds"`, `docs/spatial-audio.md`) |
| Animation graphs, IK & ragdolls | State machines with 1D/2D blend trees, transitions and events, clips with crossfades or inertialization, layers, clip markers and root motion for scripts, look targets, two-bone and full-body IK, rig constraints, facial expressions, locomotion foot-planting & ragdolls that blend with the animation, with springs, weights by region and hit triggers (`animation` in the scene code, `geometry.ragdoll`, `pe guide animation`, `docs/animation-graph.md`, `docs/locomotion.md`) |
| Navmesh, dynamic obstacles & crowd steering | Agent-profile 3D navmeshes, runtime blocker rebaking, jump/drop/climb & fly/swim links, and cooperative crowd avoidance (`navigation` and `walker` in the scene code, `navigation.route`, `navigation.prove`, `pe guide navigation`, `docs/navigation.md`) |
| NPC perception, memory & utility AI | Vision/hearing/proximity sensors, typed fact memory, declarative state/utility policies (`behavior` in the scene code) & scored spatial spots (`npc.spots`, `Policy`/`Spot` components — `pe guide npc`, `docs/npc.md`) |
| Capsule controllers, rich hit queries & animated hit regions | `moveAndSlide` character sweeps plus synchronous ray, overlap, sweep, bone & hit-region queries returning physical `surface`, `triangle`, `part`, `section`, `uv`, `region` & `bone` (`PhysicsConfig.hitRegions`, `filter.hitRegions`, `f.scene`, `docs/hit-regions.md`, `docs/scene-queries.md`) |
| Custom programmable materials, WPO & texture baking | First-class Master `Material`s (WGSL `surface`/`mask`/`vertex` WPO + `maxDisplacementMeters` + `oe_*` stdlib; opaque/masked Masters compile lean lighting-free thin G-buffer shaders resolved by one shared lighting pass, BLAKE3-cached per-Master with no 64-master cap & selective hot-reload), zero-compile `MaterialInstance`s & preview `candidate` sweeps (`materialParams`/`materialInstances` incl. `maxDisplacementMeters`), reusable `MaterialFunction`s, 9 ready materials (three of them move), and offscreen texture baking (`material`, `material_instance` and `material_function` in the scene code, `material.bake`, `material.presets`, `pe guide materials`, `pe guide "scene materials"`, `docs/custom-materials.md`) |
| Dynamic per-instance & per-slot material overrides | 60 Hz actor-wide and per-material-slot (`materials[slot]`) overrides for `tint`, `emission`, `emissionColor`, `opacity`, `roughness`, `metallic`, `wetness`, `wetnessDirect`, `layerBlend`, `layerBlendOffset`, `uvOffset`, `uvScale`, `renderTarget` & custom `params` (plus global `materialParams` — `docs/materials.md`, `docs/custom-materials.md`, `docs/sdk.md`) |
| First-person viewmodels & camera render-to-texture | Dedicated post-compose viewmodel pass (`Visual.viewmodel`, `viewmodelFov`, `viewmodelNearMeters`, `docs/first-person.md`) and `RenderTarget` cameras (`Visual.renderTarget`, `materials[slot].renderTarget`, `renderTargets` step updates) for 3D optical scopes, monitors & mirrors |
| Diegetic 3D world-space UI panels | Interactive perspective-projected 3D panels (`surface={...}` with GPU depth test & physics-occluded picking) and world billboards (`world={[x,y,z]}`) in portable JSX/CSS (`ui.set`, `pe guide ui`, `docs/portable-ui.md#perspective-controls`) |
| 20-mode live F1 GPU debugger & offline diagnostics | `pe play --edit` / `runtime.open({editable:true})` + `F1` 60 fps 20-mode buffer inspector, 1-pixel GPU picker, entity isolation, X-ray overlays & Sun cache, plus native headless `view.diagnose`/`view.buffer` (`backend:"auto"`), `terrain.inspect` topo maps & `scene.audit` (`pe guide diagnostics`, [diagnostics](references/diagnostics.md), `docs/live.md`, `docs/visual-diagnostics.md`) |
| Warm native headless previews & live hot reload | `render.capture`, `render.sweep`, and `view.diagnose` default to `backend:"auto"` on the warm native Metal/Vulkan/D3D12 `psychoengine-player` worker (tiered GPU hot-reload + lightweight revision staging, zero Chromium/Wasm build tax); `pe play --edit` + atomic `runtime.preflight`/`runtime.apply` multi-resource live swaps with rollback (`pe guide preview`, `docs/live.md`) |
| Pure-Venom scripting (`pe-script` + `--fuel`) | Boilerplate-free `.venom` scripts (`pub fn run(...)` / `pub fn step(...)`) compiled into BLAKE3-cached `cdylib`s with `world.ScriptAbiTag` / `--state-type` layout guards, `caps: []` + `@deterministic` confinement, deterministic `--fuel` step budgets, and atomic `checkpoint()` rollback (`pe run <script.venom>`, `script.run`, `script.submit`, `pe guide scripts`) |
| Inventory, quests, dialogue, actions, cadence & saves kits | Deterministic built-in pure-Venom Tier 2 kits (`packages/pe-kits/`, `kits/*`) for item stacks/equipment, staged quests, branching dialogue, combo actions, BPM cadence & versioned save slots (`docs/inventory.md`, `docs/quests.md`, `docs/dialogue.md`, `docs/saves.md`) |

### Quick task-to-tool map

| Goal | Existing operations / guides |
| --- | --- |
| Run a pure-Venom script | `pe run <script.venom> --state JSON --input JSON` (BLAKE3-cached `cdylib` + `--fuel` + `checkpoint()` rollback), `script.run`, `script.submit` (`pe guide scripts`) |
| Undo or roll back | `tx.stage`/`tx.commit`, `revision.revert`, `models.swap` rollback receipts, `run.snapshot`/`run.seek`, automatic `checkpoint()` rollback on failed `.venom` scripts |
| Live edit / hot reload | `runtime.preflight`/`runtime.apply` (unified multi-resource swap with reverse rollback), `models.swap`, `ui.reload`, `run.reload`, `run.intervene` (see `guide models`, `docs/live.md`) |
| Runtime controls | `game.play` `params`/`controls`/`uiEvents`, `soundParameter` |
| Sound that plays itself | `sound` in the scene code with clock, counter, `adsr`, `math` and granular nodes, `f.tune_sound` for a value that one sound hears (`docs/sound-graph-nodes.md`, `docs/continuous-audio.md`) |
| Sequences & offline film | `cutscene` and `film` in the scene code, `sequence.sample`, `film.preview`/`plan`/`render`/`diff`/`direct` (`guide cinema`, `guide directing`) |
| Visual & look-dev diagnostics | `view.diagnose` (native headless default), `view.buffer`, `view.compare` (incl. external `reference` PNG), `view.sheet`, `terrain.inspect` (`topo:true`), `scene.audit`, `grade.inspect`, `sky.inspect`, `runtime.capture` `hdrPoints` (see `guide diagnostics` / [diagnostics](references/diagnostics.md)) |
| Path-traced pictures | `pathTrace` on `render.capture`, `runtime.capture` and `film.*` for slow, exact light, with `denoise` and a list of what was left out. Needs `./scripts/native.sh` once (`docs/path-tracer.md`, [preview](references/preview.md)) |
| Baked bounce light for a finished level | `scene.bake` once the level stands, `scene.bakes` for what made a bake old (`pe guide "baked light"`, `docs/baked-light.md`). Needs `./scripts/native.sh` once |
| 3D terrain, erosion, caves, roads & rivers | `sculpted` in the scene code, `terrain.plan`, `terrain.inspect` (`topo:true`, sightlines, profiles, audits), `terrain.sample3d`, plus `geometry.scatter` and `scattered` in the scene code with 3D `surfaceMode` & erosion mask filters (`pe guide terrain`, `docs/terrain.md`, `plugins/terrain/README.md`) |
| Video & audio clip capture | `render.capture` (`frames` or `duration`, `fps`, `audio: true`, `format: "mp4" \| "webm"`, optional `pass`), `runtime.capture` / `render.capture({source:"live"})` live video+audio clips, `film.direct` (see [preview](references/preview.md)) |
| Write a scene, a level, or any setting of the game | Code in `recipes/<scene>.scene.venom`, which `scene.build` or saving the file builds. It is the only way: things, weather, ground, sounds, effects, materials, cutscenes, NPCs, plugins. Later changes by hand stay (`pe guide "scene recipe"`, `docs/scene-recipes.md`) |
| Make a 3D model yourself | `model.build` from a recipe, `model.inspect` to measure, compare and look (`pe guide model`, `docs/modeler.md`) |
| Simulate smoke, fire or an explosion | `fluid.build` from a recipe, `fluid.inspect` for views, moments and numbers (`pe guide fluid`, `docs/fluid-studio.md`). Use `fluid.bake` for a film or `volumeEdge` for a 3D `Gas` clip. The `fluids` plugin simulates live flow. |
| Custom materials, WPO, instances & baking | `material`, `material_instance`, `material_function` in the scene code, `material.presets`, `material.validate`, `material.bake`, `material.inspect` (`pe guide materials`, `pe guide "scene materials"`, `docs/custom-materials.md`) |
| Blender / glTF / FBX models | `asset.import`, `models.prepare`, `models.replace`, `models.swap` (`guide models`). `lightmap: true` imports UV2 lightmaps (`docs/blender-lightmaps.md`, with `tools/blender/bake_lightmap_glb.py` as an optional helper). Bake the light of a level with `scene.bake` |
| First-party compiled Venom plugins | Tier 1 pure-Venom plugin packages under `plugins/*` (zero runtime cost when disabled; stripped targets via `pe build --custom --plugins=...`): the scene code sets up `atmosphere`, `audio`, `cloth`, `crowds`, `destruction`, `fluids`, `vegetation`, `vehicles`, `vfx`, `ocean` and `character-animation` with words of their own, and `<plugin>.describe` tells what each takes; `terrain.*` for `pe-terrain`; `navigation.*`, `npc.*`, `geometry.*` (`pe-pcg`), `ui.*`, `models.*`/`fab.*` (`pe-importers`), `model.*` (`pe-modeler`), `fluid.*` (`pe-fluid-studio`), `scene.bake` (`pe-light-baker`), `sequence.*`/`film.*` (`pe-cinema`), `network.*`. See `pe guide plugins`, `PLUGINS.md`, and `plugins/*/README.md` |
| Source checkout freshness | Check `checkout.binaryStale`, `checkout.playerStale` and `checkout.nativePlayerStale` in `./pe doctor`; rebuild with `./scripts/build.sh`, `./scripts/wasm.sh web` or `./scripts/native.sh`. A player from other sources than the engine is refused with `outdated_player` |

## Make 3D models

For a prop, vehicle, building, machine or piece of furniture that is not in the project, write a recipe instead of stacking primitive entities. Read `pe guide model`, then `pe guide "model api"` once. `model.build` returns pictures, measured problems and what changed. Work in this order: real dimensions, big shapes, outline against a reference, secondary shapes, bevels, small detail, materials. Look at every picture and name what is wrong before the next change. If two rounds of fixes do not help a part, build that part a different way. `restore` brings one part back from an earlier revision. `place("door_1", built("door"), …)` in the code of the scene puts the model there with colliders and working joints.

```sh
pe --session "$SID" model.build --base "$REV" --id crate --path recipes/crate.venom --key crate-1
pe --session "$SID" model.inspect --id crate --part lid --what surfaces
```

## Run Venom scripts & iterate visually

Write a confined pure-Venom `.venom` script (`caps: []`, `@deterministic`) exposing `pub fn run(state: str, input: str) -> Result<str, str>` (or `pub fn step(...)` for fixed-step gameplay modules) and execute it with `./pe run light.venom` (BLAKE3-cached `cdylib` hot-loading + `--fuel` step metering + atomic `checkpoint()` rollback):

```blood
@deterministic
pub fn run(state: str, input: str) -> Result<str, str> {
    let _ = state
    .Ok("{\"sunStrength\":4.7,\"input\":${input}}")
}
```

```sh
./pe run light.venom --state '{}' --input '{"pass":"lighting"}'
./pe --session "$SID" render.capture --camera camera --tick 160 --resolution '[960,540]' --key before-1
# Change sun_strength in recipes/main.scene.venom, then build it
./pe --session "$SID" scene.build --base "$REV" --key light-1
./pe --session "$SID" render.capture --camera camera --tick 160 --resolution '[960,540]' --key after-1
./pe --session "$SID" view.compare --left "$BEFORE_ID" --right "$AFTER_ID"
```

Inspect the returned preview images or clips. Check the tick, lens and changes before keeping an edit. CLI results list PNG paths in `previews`, plus `videoPath` (`.webm` / `.mp4`) and `audioPath` (`.wav`) when capturing multi-frame clips with `audio: true`. MCP includes JPEG thumbnails plus `resource_link` entries for video and audio files (on MCP 2025-06-18+). For multimodal video/audio models, capture short `mp4`/`webm` clips with `audio: true` to review motion, animation, VFX, camera timing and audio sync natively; use single frames with `passes` and `view.buffer` when you need exact pixel-level float measurements. Use [preview and job details](references/preview.md) for named cameras, contact sheets, clips, live clips, large generators, checkpoints and retries. The same reference is available through `pe guide preview`.

## Direct a film

Use `film.direct` and `sequence.*` over CLI/MCP for offline stills, previews, and verified movies (`pe --session "$SID" film.direct --action still --camera camera --tick 160 --quality review --key still-1`). Use [cinematic direction](references/directing.md) or `pe guide directing` for cuts, cost estimates, promotion and job recovery.

## Extend and verify

- Use `scene.query` (e.g. `call({name:"scene.query", session:SID, args:{limit:8}})`) for reads. Write the scene in `recipes/main.scene.venom` and build it with `scene.build`, with `dryRun` first if you are not sure. `scene.plan` shows what an edit of the rest would change. Each committed edit advances the revision. On a conflict reattach, inspect the head and reapply intentionally with a new key.
- Read `pe guide scripts`, `pe guide gameplay`, and `sdk.types`. Gameplay is a separate fixed-step pure-Venom module (`@deterministic`, `caps: []`, `--fuel`-metered) with one unified pipeline from single `.venom` files (`scripts/game.venom`) to multi-file `scripts/` trees (sibling `.venom`/`.blood` helpers with zero API changes) to convention multi-package `package.blood` layouts and compiled `venom:<pkg>` menus — zero manifest and zero env var required. Choose JSON state (`step` with `@derive(std.Json)` `State` for in-place hot-reload) or recorded/private state (`enter_recorded` + optional zero-copy `level()` for atomic input-tape replay) independently of source layout. Iterate live via `pe play <project> --edit` or `psychoengine-player <project>` (with `PE_DEV_GAME` / `--dev-game` as optional explicit overrides; `run.*`, stills and films find the same packages, with `PE_DEV_GAME` set for the engine process), then ship statically linked desktop and Wasm32 players from the exact same project directory (or optional `link.json`) via `PE_LINK_GAME`. Use the simulation tick and seeded input; the authoring host is unavailable inside gameplay.
- Use `guide terrain`, `guide geometry`, `guide water`, `guide lighting` and `guide models` when building a scene. For local models inspect `asset.import`. Cluster hierarchies are off unless a model's settings ask with `clustered:true`. Ask for models of about 65,536 source triangles or more in levels that place a few hundred thousand of them near the camera, and leave small or distant props, light scenes and download-limited games conventional. `renderer.report().geometry.visuals.clusterAdvice` says per model whether clusters would likely pay; the numbers come from one Mac. Check provenance and permissions before acquiring assets. Use `guide fab` for Fab.
- Check a run with `play.inspect`, `physics.query`, `view.diagnose`, or `pe verify --echo`. Use `runtime.attach` with read access to inspect an existing instance. Use a recording to reproduce time-dependent problems. Use `guide cinema` for timelines and final delivery.
- Keep the chosen revision and evidence IDs. Review `branch.merge` and `workspace.sync` before updating shared files. `workspace.compact` shrinks the journal of a large project that an older engine saved, and older engines can't open it afterwards. Use `render.close` to release a warm preview. Close only your own session after jobs finish.

For an independent usability assessment, follow the [Tidewatch exercise](references/acceptance.md).
