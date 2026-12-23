# Gaps

Open work on the engine: requests from the games, follow-ups from finished work, and things nobody has checked yet. It replaces the games' engine request log and the work queue as of 22 December 2026.

- **Taking an item.** Write who has it in its first line. Delete it when the change is on `main`.
- **Adding an item.** Say what happens, how to see it, where it is in the code, and how to check a fix.
- **Numbers.** `ER-` numbers come from the request log and are never reused. The next free one is ER-108. ER-96 and ER-98 are being handled elsewhere. ER-95 has no entry in the request log. Every other number that isn't listed here is finished.
- **Paths.** `forest/…` is in the game project (Stillwater and Dreadnaught), not in this repository. Its `work/` folder holds generated evidence that may exist on one machine only, so each item says how to see the problem again.
- **Size.** Small is about one file, medium is one subsystem with tests, large needs a design first.

Nothing here stops a game from running today. Items marked *optional* have a workaround or an accepted limit.

## Suggested order

1. [Interface in native captures](#interface-in-native-captures), because the native worker is the default now.
2. [ER-42 resolution floors](#er-42--resolution-floors-of-the-two-players), which decides the picture most desktop players see.
3. [Moving shadows and trails](#shadow-specks-and-trails-behind-moving-things).
4. [ER-74 clothing after a restore](#er-74--clothing-is-coarse-for-a-moment-after-a-cold-restore), then [ER-88 tree crowns](#er-88--simplified-trees-lose-their-crown).
5. [Films start cloth, hair and ribbons from rest](#films-start-cloth-hair-and-ribbons-from-rest).
6. Characters: ER-92, then the smaller ones.
7. The rest in any order. ER-51 and ER-58 only matter for a map with far more distinct content than today's.

## Rendering

### ER-107 · Web player stops at startup with bounded water

*Owner: Codex (Meridian). Blocks the web export from starting.* PsychoEngine 0.2.2 at `2fb0f375` accepts and builds Meridian with a river in `game.pluginConfigs.ocean`. Both `water.sample` and live `water.query` return the pool. Chromium then rejects `pe-ocean.bounded_water` at tick zero with “missing return at end of function” before the menu appears.

- **Reproduce.** Enable bounded water in a project, for instance the river in `invasion/rts/capital.mjs`. Export for web and open with Chromium WebGPU. In Meridian run `../engine/scripts/with-env node web-check.mjs <label> wide` from `invasion/rts/`. Confirmed on Apple M3 Max, build `85f1165dc668044470cf`.
- **Where.** The last branch of `fs_main` in `plugins/ocean/shaders/bounded_water.wgsl` ends with `discard` without returning a color. The linked WebGPU shader fails at line 2322. The Naga-only test did not catch the Chromium failure.
- **Fix to verify.** Give every discarded path a return value, preserve the previous image outside water, validate the linked shaders and load the actual web player through the menu into battle. Check the native renderer too. Keep the pool in the project.

### ER-106 · The grille on a stationary tank flickers in Meridian

*Owner: Codex (Meridian). Investigating.* In PsychoEngine 0.2.2 at `2fb0f375`, a frozen WebGPU view of Floodplain Capital changes along the rear grille of the tank behind the infantry. The game still runs. This fails the still-camera check for the preview upgrade.

- **Reproduce.** From the game's `invasion/` directory, build `node tools/build.mjs meridian --candidate`, then run `./engine/scripts/with-env node tools/meridian-edges.mjs still --candidate --settled --check` with and without `--large`. Standard quality, Apple M3 Max, 40 warm-up frames followed by eight stationary frames. Count interior pixels whose brightness spans at least 32 levels, and at least 96 for severe flashes.
- **Measured.** At 1440×810, infantry went from 3 flashes and none severe on `bd124dd868923b94b9bb` to 52 and 8 severe on `1cc82a670ce37c775204`. All eight severe pixels are within x=88–107, y=154–155. At 2048×1152, the new export has 111 flashes and none severe. Both city views pass.
- **Where to check.** Start with history rejection in `fn temporal` in `crates/render/src/shaders/screen.wgsl` at depth and colour edges. The comparison establishes a regression between exports. It does not yet identify a shader or asset cause. The previous preview is available for comparison.
- **Verify.** Keep detail and contrast, at most 100 flashes and none severe in every stationary view. Run the moving camera checks and `crates/render/src/temporal_tests.rs` to guard against trails.

### ER-42 · Resolution floors of the two players

*Owner: Claude. Finished, being tested before the push.* *Medium.* Automatic resolution stops at 66% in the browser (58% in Compact and Mobile) and at 50% on the desktop. Both start at 88% and share the same 12 ms GPU budget. The difference has no recorded reason: both players got the same temporal upscaler in the same commit, and only the desktop floor was lowered.

- **Where.** `web/resolution.mjs` (`defaultFloor`), `crates/desktop/src/pacing.rs`.
- **Known, from an M3 Max.** Going from 66% to 50% saves a further 13 to 18% of GPU time. At 3 px a frame, 38% of edge pixels flicker at 66% and 54% at 50%. These numbers are older than the quality tier, the memory pools and the outline fix, so measure both sides again.
- **Also open.** The desktop has no step after its floor, while the browser turns off mesh tracing, sun detail, soft shadows and then ambient occlusion. `web/platform.mjs` passes no options, so the documented 50% floor for the browser can't be chosen.
- **Suggestion so far.** Raise the desktop to the browser's floors and give it the same steps. It stayed at 50% until it could be compared again after the shimmer work, which is on `main` now.
- **Check.** The same route at both floors, with output size and memory budget fixed: GPU memory, fine detail in dark foliage, frame time percentiles, and that the scale recovers after the load ends. A slow desktop GPU would settle it.

### Shadow specks and trails behind moving things

*Medium. Only the specks are taken, the other three are free. Four related remainders of the temporal filter, `fn temporal` in `crates/render/src/shaders/screen.wgsl`.*

- **Specks.** *Owner: Claude. Finished, being tested before the push.* A character's moving shadow leaves bright specks and thin streaks on a still, light floor. Seen in `render.capture` clips at 30 fps with a walking character. Not yet checked in the live player. The probable cause is history kept where only the shadow changed.
- **Lagging soft shadow.** When the pack in Dreadnaught lands, its soft shadow trails on the ground beside it: about 324 pixels a frame in clusters, with 153 false hits in the measure.
- **Buckle and strap.** On the desktop at low frame rates they leave a faint second copy while the pack swings open, at full and automatic scale.
- **ER-89, dark bar.** After a dark bar moves in front of wood in grazing light, up to 2.8 of 255 per 8×8 tile remains for a few frames, and nothing with anti-aliasing off. Rendered films show clearer trails than the live player. Find out why.
- **Check.** Compare with a fresh frame after a camera cut at the same pose, 2, 9 and 31 ticks after the movement, at 50% and full scale. Keep the edge of the moving object steady. `crates/render/src/temporal_tests.rs` still lacks a thin moving straw.

### ER-71 · Cost of distant sun shadows

*Medium. Investigation only.* In the forest, most views submit about 44 million shadow triangles, down from 79 million before the last pass over the content, and all five cascades are redrawn every frame. Outdoors, median frames take 28 to 40 ms at 960×540, and the slowest 5% take 36 to 71 ms.

- First record why a cascade is redrawn: sun motion, wind, changing detail or moving actors. `view.diagnose` now ranks the shadow casters of each cascade and says why each one counts as moving (ER-97).
- Then compare with the same sun path and camera: simpler distant casters, wind that fades out in distant shadows, and the scene as it is.
- Look at canopy gaps, slow pans, walking back, the near shadow under a moving branch, and cache reuse. Don't turn distant shade off for the whole map.

### ER-88 · Simplified trees lose their crown

*Owner: Claude (Mac), in progress.* *Medium, optional.* Conventional imports (`clustered: false`, `mergeStatic: true`) reduce all materials by one ratio. The top of a distant conifer then disappears and needles hang apart from their twigs.

- **See it.** Import a spruce of 11,846 triangles with coarse targets of 5,400 and 2,220 and `threshold: 8192`, and look at it from three sides against a clear sky. The game's `tree-spruce.glb` shows it well.
- **Options.** A mode that keeps the covered area when leaf cards are removed, a separate authored coarse mesh, or a budget per material. For masked needles, covered alpha matters more than triangle area.
- **Check.** Alpha coverage of the top quarter, the largest gap, the shadow's outline, and the transition in both directions with the same wind phase. Also frame time and overdraw. Bark, collision and pivots stay as they are.

### ER-65 · Foam on shallow, calm water

*Small, optional.* A few centimetres of nearly still water turn white. The shoreline term `shore_foam` in `crates/render/src/shaders/water.wgsl` adds foam by depth (1 to 24 cm) without any motion.

- Measure foam against reflection first, then add a foam gain per water body or a calm preset.
- **See it.** A lake over an uneven bed, 0.03 m deep, flow `[0.012, -0.004]` m/s, no rain, no wake, seen from above in daylight.
- **Check.** Calm, wind and wake side by side. Defaults of sea, river and waterfall and all water queries stay unchanged.

### Bounce light on thin walls and at the edge of its range

*Medium. Older than landscapes, which only make it easier to see.*

- **Mottled walls.** A wall thinner than the 1.22 m between light probes shows soft dark spots, and sometimes small dark specks with hard edges. Seen on the room under the larger hole of `tests/fixtures/highland.psy`, and on the same room standing on plain flat ground. Leaving out the probes that stand below the ground makes no difference.
- **Rooms beyond the fine probes.** Walls and floors more than about a metre below or above the fine grid read the coarse probes, 4.9 m apart. Those that stand almost in a wall leave a large dark spot, and some a patch with jagged edges. Near a hole in a landscape the fine grid reaches at least 3 m below the camera's target, so deeper shafts still show it.
- **Darker middle.** Ground lit by probes is slightly darker than ground lit by sky light alone. From far away this shows as a faint dark spot around the camera's target.
- **Where.** `relocate` in `crates/render/src/shaders/probes.wgsl`, `grid_gather` in `light.wgsl`, and `outside` in `main.wgsl`.
- **Check.** Capture highland from `eye:[31,2,27], target:[23,-8,15]` and from `eye:[500,160,200], target:[900,220,-300]`.

### Smaller rendering items

- **Ribbon and spark length** differs between runs of one build and between the players. It looks tied to the frame rate. Find where the segment length comes from and make it follow time. *Small.*
- **Mirrors after everything stops** still change on the next frame (35 to 131 of 10,000 pixels, against 0 to 2 for other in-game cameras). Test whether the mirror camera's own smoothing causes it. Cameras that redraw on demand, and the scope on the desktop, weren't measured. *Small.*
- **Particles in scenes with a custom graphics program** still leave trails, because the particle layer covers only the standard path. No game uses one. *Medium.*
- **Ray queries of the probes on Metal** reserve about 0.5 GB to save 0.01 to 0.3 ms a frame. The forward pass already walks the scene instead (see [mesh tracing](mesh-tracing.md)). Measure whether the probes should too. *Small.*

## Streaming and materials

### ER-74 · Clothing is coarse for a moment after a cold restore

*Owner: Claude, in progress.* *Medium, optional.* A loaded recording can start far from the opening scene. Visible clothing then shows coarse tiles for 10 to 14 frames, and hasn't fully recovered when a short search ends. The compact tier has no fine tiles at all, so waiting never helps there.

- First confirm with frame-aligned GPU data which stage is late.
- Then consider a bounded preparation of the restored camera while the loading screen shows, with simulation, sound and progress held still. A missing tile must never block the load.
- **Check.** Cold and warm, full and half resolution, both players: first frame, settled detail, disk work, time to control, memory, seek digest and number of sound cues.

### ER-51 · More than 248 distinct materials in one export

*Large, optional.* A model's material slot is one byte, so an export holds 248 distinct texture layers, whether or not they are visible. Four forest regions use 187. Memory budgets, eviction and fallback are already on `main` (see [graphics memory](graphics-memory.md)).

**A start exists** as commit `ecbe9a64` on the branch `claude/er51-material-residency` on `origin`. It was never compiled or run. It holds the layer pool with 6 tests (nothing uses it yet), 12-bit material IDs per instance, linked IDs in `relief.rs`, and the shader side in `main.wgsl`, `material_virtual.wgsl`, `virtual_gather.wgsl` and `material_detail.wgsl`. Its paths are from before the renderer moved to `crates/render`.

**Design**

- A material's slot is its ID in the level and never changes. The array layer with its pixels is a separate number in its table entry, so moving a material is one table write.
- A level with up to 248 layers works exactly as today. One with more is "paged", chosen by a constant when the shaders are linked, so ordinary levels pay nothing.
- The first layers form an atlas with a 32-texel tile for every material, always resident. A material without a layer draws its tile: right colour and cutout, less detail, never another material's texture.
- The other layers go to what covers most of the screen. A layer passes on from the material longest out of view, after 30 frames. One on screen loses its layer only to one covering 4 times as much, and not in its first 120 frames.
- Texels and table are written between frames, and the table names a layer only when all of it is written.

**Left to do, in order**

1. Rebase, and give the new `materials/pool.rs` another name. `main` has its own file there, which ranks who keeps 1K and 2K maps by screen coverage. Take the ranking from it, so there aren't two.
2. Declare the module and make it compile.
3. Use the pool in `Materials`: atlas upload with the coarse packet, layer writes, table writes, and demand from the visible pieces.
4. Add the paged variant in `materials/link.rs`, and size every table by mode and not by the new maximum of 2048, the decals' link words included.
5. Let both players ask for the wanted layers, then add a budget like `virtualCacheMiB`, diagnostics and docs.

**Traps**

- 255 means "no slot" in `surfaces.rs` and `assets.rs`, so IDs above 254 break it.
- Paged levels leave 20 bits for entity tags. Placements in streamed cells take tags too and must be counted.
- An override or a material by slot can name a material that no visible piece uses. It must count as demand.
- `main.wgsl` is read by several programs, so both variants need the shader tests.

**Check.** Two regions of 150 different materials each, fewer than 200 visible at once: walk, sprint, teleport and turn between them in both players under two memory budgets, with a second view, rain and decals. No wrong or missing texture, a flat layer count, an unchanged replay digest, and a level of 248 or fewer that looks and costs the same as before. Then a view that needs all 300.

### ER-58 · Geometry of streamed cells still loads with the map

*Large, optional.* Models that only cells place now draw with their own materials, and any number of placements share one copy. That copy is still in the first download and stays resident, so many different models on one map count in full. The game's 7.5 million vertices only drop with this step. Its trees haven't been moved into cells and measured yet, which is worth doing first.

What a solution needs, read from the code and not tried:

1. **Cook.** A page per model that only cells place, with the bounds and ranges that the player computes at load today. Live replacement must leave those pages out of its signature.
2. **Pool.** Detail pages load per model but are never evicted. The pool in `residency.rs` evicts and moves pages, so prototypes need that one or a second one, and piece offsets must be read each frame.
3. **Readiness.** Keep the stand-in box until the page is in. The handover starts when the cell is live and the page is installed, whichever is later. Only drawing may wait, never the simulation.
4. **Requests.** Want the models of live cells plus a margin, and hold a model for a while before it leaves.
5. **Budget.** `game.budgets.geometry` would then mean the pool and not the sum of all models.

### Smaller streaming items

- **ER-102, material guide example.** *Owner: Claude. Finished, being tested before the push.* *Small.* On `e8d4fe68` the opening example in [custom materials](custom-materials.md) supplies `value`. The CLI rejects it in `material.validate`, then `scene.patch` reports a missing material. Use the keys in `crates/engine/src/registry.rs` and `materials.rs` — `function` for the function, `material` for validation and creation, `instance` for the child. The Dreadnaught impact test validated and bound a master and four instances with those keys. Check by running the full bronze example in a blank project through inspection and capture.
- **Distant models are boxes.** Past the live radius, models in cells still draw as boxes. Placing them for drawing only would fix forests. Until then a game can raise `load`. *Medium.*
- **Lamps and flashlights don't light streamed ground.** The sun and its shadows do. See `far_field.wgsl`. *Medium.*
- **Bounced light** sees a cell's models as boxes and shared models as triangles, so the tint near them differs a little. *Medium, low priority.*
- **Shared scenery jumps** by whole cells when the frame origin moves. Still scenery of a streamed world belongs in cells, so refuse it at export, or move it along. *Small to medium.*
- **`desktop_stream.py`** failed once under heavy load, because nothing was installed yet at tick 300. It should wait for installs and not for a tick. *Small.*
- **Custom materials in cells.** `Visual.materials` and material instances should work on models in cells, but only a unit test covers it. Look at one in both players, with a live parameter change. *Check only.*

## Captures and films

### Interface in native captures

*Owner: Claude. Finished, being tested before the push.* *Medium.* `render.capture` uses the native preview worker by default, but only the browser worker draws the player's interface. A capture with `interface` therefore runs in the browser and says so in `backendFallback`. With `backend: "native"` it is refused.

**Wanted.** `"composite"`, `"layer"` and the object form for stills and clips, equal to the browser worker at the same tick.

**The behaviour to match.** `installInterface` in `tests/runtime/harness.mjs` builds the interface's input (phase, settings, cameras, viewport, captions) and steps it from tick 0. `openInterface` and `drawView` in `tools/preview.mjs` use it.

**A way to build it**

1. In `crates/render/src/ui.rs`, `interface_close`, `set_interface_apart`, `interface_layer` and `interface_pixels` are compiled for the browser only. Make them available natively, with a blocking `interface_pixels` like the other `_now` functions in `native.rs`.
2. Port `interfaceHost` to Rust as a new module in `crates/desktop/src/preview_worker/`.
3. In `session.rs`, let `handle_request` read `req["interface"]`, which the engine already sends. Load `interface.pui` after `pose`, replay from tick 0, and check that the digest hasn't changed.
4. For a layer, write `interface-{view}.rgba` into the work folder: RGBA bytes with the colour multiplied by alpha. `preview.rs` already turns that into the PNG.
5. Remove `interface_backend` and its test lines in `crates/engine/src/preview.rs`, and its sentence in [portable UI](portable-ui.md).

**Traps**

- `advance_to` moves up to four ticks at once, and `draw_view` calls it for later clip frames. The interface needs `interface_frame` and `interface_layer(game, 1, false)` on every tick, or transitions and captions come out wrong.
- A loaded interface stays in a warm renderer and would show in the next plain capture. Close it at the start of every request.
- For a layer, set `apart` right after loading, or the plain picture contains the interface.
- Captions follow the `listen` rules in `harness.mjs`, including `minTicks`. A cue lasts `captionMs × 0.06` ticks. The desktop player uses real time there, so its timer can't be reused.
- The browser reads `presentation` from the build's `manifest.json`. `preview/stage.rs` never mentions it, so check that quickly staged builds carry it.
- `interface_pixels` takes only 8-bit formats, and a headless HDR output is 16-bit float.
- After a level change the browser worker refuses a capture, while the native one follows with `sync_active_level`.

**Check.** A small world with borders that show a hit's direction, a caption, a fade, a gauge inside the scene and a label tied to a place. Compare both workers at ticks before, during and after each of them, then with larger text, contrast, half scale, a clip, and a plain capture right after one with the interface. The plain picture must not change, and the layer laid over it must equal the composite. In the browser worker the largest difference was one brightness step. Don't use Dreadnaught during play for this: it draws nothing over the picture there, only in its menus (`phase: "paused"`).

**Also open**

- Compare the two workers without the interface: the first frame after a cut, and more worlds with virtual textures. Dreadnaught matched at two ticks, with a small texture pool and with a warm worker. The workers wait for texture tiles in different loops, so look there first.
- A label tied to a place in the world showed in neither the player nor the capture of the test world. It may have been a mistake in that world.
- Captures and films with the interface haven't run on Windows, nor on the injury route of Stillwater.

### ER-103 · Preserve camera clip distances in offline previews

*Owner: Claude. Finished, being tested before the push.* *Optional. Reproduced in Meridian on `433d2efc`, code checked on `3739de85`.* The district overview shows sky in a native `render.sweep` while five closer views render. Set a named camera's eye to [503.4235, 536.9042, 410.451], target [154, 20, −79], vertical FOV 32°, `nearMeters: 0.07`, `farMeters: 1940`. Put a solid building at the target, 793 m away. Sweep the named view at tick 96, 1280 × 720, 10 warmup frames. Inspect the tile lens. Both clip distances are missing.

- **Confirmed.** `resolve_lens` in `crates/desktop/src/preview_worker/session.rs` and `drawView` in `tools/preview.mjs` rebuild the lens with eye, target, field of view and roll. The renderer falls back to 490 m for the far plane (`crates/world/src/schema.rs`). `PreviewCamera` in `crates/engine/src/preview.d.ts` omits the pair too. Browser observation is by source inspection.
- **Today.** Use the exported player to review the wide shot and closer cameras for the sweep. No engine change in this report.
- **Check.** Compare live play, native and browser stills, clips and sweeps for named, inline and game cameras. Near and far test props should enter and leave the picture at the same settings. Omitted values should retain today's defaults. Epic's [editor camera preview](https://dev.epicgames.com/documentation/en-us/unreal-engine/API/Runtime/Engine/UCameraComponent/GetEditorPreviewInfo) uses [shared view data](https://dev.epicgames.com/documentation/en-us/unreal-engine/API/Runtime/Engine/FMinimalViewInfo) including the perspective near distance and orthographic near and far distances. The useful precedent is sharing the camera data across paths.

### Captures of streamed worlds miss parts of the ground

*Small to medium.*

- With `backend: "browser"`, `render.capture` draws no streamed ground, grass or distant boxes, because the worker never asks for cell packages. A capture with the interface always takes that path today. The models in cells are there.
- The first native capture of a streamed view can miss distant ground, because the worker stops waiting after 16 frames (`preview_worker/session.rs`). The second one is complete.
- **Check.** The same view from both workers, cold and warm, against the desktop player.

### Sending film pixels is slow

*Owner: Claude (Mac), in progress.* *Small to medium. Worth doing before other film work.* A 24-frame preview film at 960×540 takes 32 to 39 s, or 44 to 112 s with the interface. Over 90% of the time in the page goes into sending pixels to the film worker: 8.3 MB a frame and pass, 0.7 to 1.4 s each. Replaying the game and drawing the interface take about 0.02 s.

- **Request filter.** `page.route('**/*')` in `tests/runtime/cinema-worker.mjs` sends every request through the browser automation. Without it, as a test only, sending took 0.4 to 0.5 s and the film 23 to 28 s. The filter keeps the page off the network, so a replacement must be shown to stop outside requests just as well.
- **Size.** The interface has 8 bits per channel but is sent as 32-bit floats, four times what it needs.

### Films start cloth, hair and ribbons from rest

*Owner: Claude (Mac), in progress.* *Medium.* Each film exposure starts the presentation simulation afresh. Cloth and hair hang stiff, and ribbons and `subEmitter` droplets show only what happens within the exposure. Ordinary particles are right, because each one is flown to its age.

- Run the presentation simulation up to the exposure first, as plugin history already does. Ribbons could be filled in the particles' catch-up, which is a small shader change.
- **Where.** `tests/runtime/cinema-runtime.mjs` and `crates/render/src/gpu_sim.rs`.
- **Check.** A frame rendered alone, after a resume and in the whole film must stay identical.

### Smaller film items

- **Noise between runs.** The forest film differs by 1 or 2 brightness steps on up to about 115 pixels in some frames, with no tiles loaded. Start with the lighting probes. *Small.*
- **Plugin history together with virtual textures** in one film hasn't been tested. *Small.*
- **Very fine cutouts.** A pixel seen only through a very fine hole can show a coarser texture tile. In the forest this changed at most 15 pixels a frame by at most 2 steps. *Small, low priority.*
- **Speed at master quality.** Settling tiles added about 9% in a slow shot and 27% in a very fast one. That was before the last speed-up, so time it again on a quiet machine, after the item above on sending pixels. *Small.*
- **ER-73, long recordings.** A film of a 28,813-tick recording verifies every tick first, which took 2,364 s in the native planner. The deadline no longer cuts it off. A checkpoint tied to the build, seed and input so far would make late shots quick. It won't bring back particle history or exposure by itself. *Large, optional.*

## Characters, navigation and physics

### ER-92 · Reimport a character that has hit regions

*Owner: Claude. Finished, being tested before the push.* *Medium, optional.* Importing a changed clip for a character whose actor has `hitRegions` fails with "needs a pose binding". The workaround is to detach the regions, bind and restore them.

- **Cause.** `finish()` in `crates/engine/src/assets.rs` replaces the asset's settings, including the rig pin, and then validates. `plugin.animation.bind` never gets its turn.
- **Plan.** An explicit `rebind: true` for `asset.import` that makes the new pin before `validate(p)`. `Db::edit` already works on a copy and publishes one revision, so a failure or a dry run leaves the old one alone.
- **Trap.** `bind()` reads the model from the blob store, but `finish()` writes it there only after validation, and never on a dry run. `bind()` must take the bytes from memory.
- **Check.** The changed clip moves both the drawn head and its hit volume, through a level change, replay, export and undo. A removed or renamed bone is refused by name. A native preview shows the new clip, since `preview/stage.rs` keeps results by hash.
- **Look into.** An import may silently drop a pin that nothing needs at the moment. It isn't known whether anything checks sockets by name.

### Smaller character items

- *Owner: Claude (Mac), in progress.* **A follower stops at a step behind a lower ceiling**, such as a door lintel with a step up right behind it. The bake checks a slanted way between two cells (`connect` in `navigation/walk/graph.rs`), but the controller has to rise in front of the step (`stair` in `physics/controller.rs`). [Navigation](navigation.md) describes the limit. Let the bake check the same way the controller takes. *Small.*
- **Trapped followers wake each other.** *Owner: Claude, in progress.* In `moves()` in `navigation/walk/drive.rs`, a blocked follower stops counting as an obstacle while it plans again, so its neighbours see a change and plan too: 5 searches in 900 ticks for two of them, where 2 would do. Keep a follower that the world stopped as an obstacle until it has a new route. Don't do this for every planning follower, or a flock routes around itself on its first tick. Measure flocks first, and keep today's rule if they get slower or stuck. *Small, low priority, because `navigate.budget` limits the cost.*
- **A slow simulation run.** One 600-tick run of the forest took 8 to 9 minutes, against about 30 seconds the same morning. The machine was busy and the project had grown. Profile it on a quiet one. *Investigation.*
- **Fast turns.** At 180° a second the largest ankle step on a re-plant is still about 70 mm, because the foot itself sweeps. *Small, optional.*

### Rooms under a landscape for films and boats

*Owner: Claude (Windows). Finished before the Mac's claim on 2026-12-22, being tested before the push.* *Small. Read in the code, not yet seen in a game.* Bodies, rays, routes and drawing know the holes of [terrain.landscape](terrain.md). These places still compare with the height of the missing ground:

- **Film cameras.** `terrain` and `crosses` in `crates/engine/src/cinema/clearance.rs` count a camera in a room under a hole as buried, and a shot with `clearance` lifts it out (`crates/engine/src/cinema/clock.rs`).
- **Boats.** `waterline` in `crates/world/src/physics/fluid.rs` finds no water where the ground is higher, so nothing floats in a pool under a hole. The `water` query in `crates/world/src/plugin.rs` compares the same way.

Ask `Terrain::hole` first, as `crates/interface/src/pick.rs` does. Check with a shot and a floating box in the hall of `tests/fixtures/highland.psy`.

## Sound

### ER-105 · Offline mix budget across a long battle

*Owner: Claude (Mac), in progress.* *Optional. Reproduced in Meridian on `3739de85`.* A 1,687-tick battle fits the documented 30-second limit, yet one `audio.render` rejects it with `mix exceeds 120 million voice units`. Five shorter checks on the same run passed without clipping or dropping voices. This finding concerns offline review.

- **Reproduce.** Use a spatial sample graph playing a 98,880-frame clip at 48 kHz. In a 1,104,000-frame mix, schedule 60 events at `sample: i * 16000` for i from 0 to 59, each at [2, 1, −20] with pitch 1.01 and gain 0.075. The request fails. Schedule the first 30 in the same mix and it succeeds with seven concurrent voices at peak.
- **Cause.** `crates/world/src/audio/mix/schedule.rs` sums work over the entire request. Each of these frames costs 23 units for positioning, interpolation and spatial processing. The limit is independent of concurrency.
- **Today.** Meridian uses six-second windows with three seconds of pre-roll in `rts/audio-check.mjs`. This checks levels but cannot guarantee identical samples for a split voice or a long reverb tail. No engine change.
- **Check.** Consider a bounded block renderer retaining the listener clock, voice cursors and filter state between blocks. Compare PCM and drop decisions against a short accepted take, then render the 60 events twice, checking for identical samples and no boundary discontinuity. Epic's [deterministic audio mode](https://dev.epicgames.com/documentation/unreal-engine/API/Runtime/AudioMixer/EAudioDeviceRenderMode) renders a fixed amount per game tick, a useful comparison for replay.

- **ER-69, room reverb in streamed interiors.** *Owner: Claude (Mac), in progress.* `graphMix.zones` describes up to 16 fixed zones. Tie a zone to a room entity while its cell is resident, with a short fade when it leaves. Check a clap inside, outside and in the doorway, after travel both ways and after a floating-origin shift. *Medium, optional.*
- **Safari.** It isn't known whether sound starts when a menu turns it on. If not, open the output on the first click. *Small.*
- **Undo of a removed parameter.** *Owner: Claude, in progress.* When an edit only removes a graph parameter, keep its value so that undo brings it back. *Small.*
- **Redo of a live edit.** *Owner: Claude, in progress.* The desktop player can undo one but has no command to apply it again. *Small, low priority.*
- **Films and `audio.render`** differ in single samples once a sound moves, because a film starts 432 samples in and its smoothing grid sits elsewhere. *Small, optional.*
- **Cue aliases.** *Owner: Claude (Mac), in progress.* `{'graph': 'growl', 'pitch': 0.94}` were compared only in the offline mixer. Check them live and after a restore. *Small.*

## Input and interface

- **Two touchscreens on the desktop.** *Owner: Claude, in progress.* A touch is identified by its finger only, so equal finger numbers on two screens collide. Add the device. *Small.*
- *Owner: Claude. Finished, being tested before the push.* **ER-87, a UI source over 48 KiB** is refused with the file's name and the limit only (`crates/interface/src/jsx.rs`). Add its size in UTF-8 bytes, and suggest `ui.initial` for fixed data. Check multibyte text on both sides of the limit, and that line numbers stay right. *Small, optional.*
- **ER-39, a full interface atlas.** *Owner: Claude. Finished, being tested before the push.* `qa.check` warns that text would be lost. Add the size of the glyph that didn't fit and the largest free space, per screen. The atlas has grown since, so check whether a real screen still needs more pages. *Small, optional.*
- **Hot patches in rooms of SDK games.** *Owner: Claude. Finished, being tested before the push.* `crates/engine/src/network/hotpatch.rs` seems to compile a replacement script without the game's libraries and behaviors. Reproduce it first. *Small.*

## Startup and long frames

- **An early pause on the desktop.** In 5 of 6 launches of Dreadnaught, one frame in the first 45 waited 0.46 to 1.56 s for a display image. The first frame finishes late on the GPU, and the wait grows with memory pressure (rank correlation 0.95 over 12 launches). Up to 23 frames queue behind it. Measure memory per launch and try a smaller first frame. Repeat 12 launches with free memory to confirm it. *Medium.*
- **A stalled game clock.** The native player's clock stood still once for about 0.47 s early in a run. Not traced. *Small.*
- **Stack while a browser game starts.** *Owner: Claude. Finished, being tested before the push.* Handing the new renderer to the page takes about 870 KB of the 1 MiB of stack a browser build has: three copies of the renderer at 88 KB each, and about 600 KB that `Renderer::connect` itself uses. In December 2026 it overflowed, and every 3D web game stopped while loading with "memory access out of bounds". A size limit next to `Renderer` in `crates/render/src/render.rs` now guards the copies, but nothing guards `connect`. Build the renderer on the heap from the start and hand over only a pointer, then find what else `connect` keeps on the stack. Unit tests can't see this, so check by starting an exported game in a browser. *Medium, worth doing.*
- **ER-46, first launch of a new build.** A cold launch is down from 44 s to roughly 11 to 14 s on an M3 Max, behind a loading screen that keeps moving. Still to measure in the game: an ordinary launch from the Finder, a repeat with fresh data, and the worst pause in the first movement. *Check only.*
- **ER-71, frame time in the starting cabin.** Duplicate simulation work is gone, and a frame then took 56 to 61 ms. Script and physics aren't the cause, and the GPU share hasn't been isolated. Use `metrics.frameTime` with nothing else running. *Investigation.*
- *Owner: Claude. Finished, being tested before the push.* **Request threads of a debug daemon** get a 2 MiB stack when it is started outside cargo, which is too small for `run.sweep`. Give them an explicit size. *Small, low priority.*
- **Embedded games may give up during a long shader compile.** *Owner: Claude. Finished, being tested before the push.* `web/embed.mjs` ends a start after 60 s by default, the same moment as the "still compiling" message in `web/runtime.mjs` (`slowConnect`). Found by reading, not reproduced. See it by embedding a game whose third `createRenderPipelineAsync` never resolves, with `timeout` unset. A compile of 70 s should still reach `player.ready`, and a start that hangs without a message should still fail. *Small, worth doing.*
- *Owner: Claude. Finished, being tested before the push.* **Two graphics crashes while the adapter is requested** can show "Graphics unavailable" where "Graphics stopped" is right (2 of 4 such runs). Only the advice in the text is wrong. See `recover()` in `web/runtime.mjs`. *Small, low priority.*
- **Cook folders of older engines** in the system's temp folder have no lock, so they go only when their process has ended and they are over a day old. Nothing to do unless `ls -d $TMPDIR/cook-*` still lists old ones a day after an export with a current engine. *Check only.*

## Not checked yet

**Windows.** The change of graphics backend is tested without a window by `crates/render/src/opening_tests.rs`: a failure at the device, the compile and the level's contents, a missing `dxcompiler.dll`, a device lost while shaders compile, and a change to another graphics card and quality tier. `desktop_backends.py` plays the changes in both orders, and `desktop_windows.py` watches a cold compile. What still needs a look at a real window (see also [platform checks](platform-checks.md)):

1. The picture's size after one backend gives way to another and the quality tier changes with it.
2. A double-click start with no backend left: whether the message box appears. It does for a game without its content, and a scripted start stops within 30 s with every reason.
3. The words in the window title while the device opens or the shaders compile for longer than 60 s.

A change of quality tier or display output opens the device and compiles the shaders on the window's own thread. The window is silent until that is done.

**Browsers.** Loading in a hidden tab was checked in Chromium only, not in Safari or Firefox.

**Particle counts in the games.** Emitters that fire in bursts take a `burst` value since ER-38. Suggested for Dreadnaught: report 6, muzzleGlow 6, plume0 3, plume1 3, plume2 2. The game sets these, not the engine.

**Controllers.** Recording between the players was checked with scripted controllers, not real ones.

**Navigation.** The time and size of a walk mesh over a whole landscape of 4 km. So far routes were checked close to the holes of `tests/fixtures/highland.psy`.
