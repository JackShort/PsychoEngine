# Gaps

Open work on the engine: requests from the games, follow-ups from finished work, and things nobody has checked yet. It replaces the games' engine request log and the work queue as of 22 December 2026.

- **Taking an item.** Write who has it in its first line. Delete it when the change is on `main`.
- **Adding an item.** Say what happens, how to see it, where it is in the code, and how to check a fix.
- **Numbers.** `ER-` numbers come from the request log and are never reused. The next free one is ER-108. ER-96 and ER-98 are being handled elsewhere. ER-95 has no entry in the request log. Every other number that isn't listed here is finished.
- **Paths.** `forest/…` is in the game project (Stillwater and Dreadnaught), not in this repository. Its `work/` folder holds generated evidence that may exist on one machine only, so each item says how to see the problem again.
- **Size.** Small is about one file, medium is one subsystem with tests, large needs a design first.

Nothing here stops a game from running today. Items marked *optional* have a workaround or an accepted limit.

## Suggested order

1. [Moving shadows and trails](#shadow-specks-and-trails-behind-moving-things).
2. The [smaller character items](#smaller-character-items).
3. The rest in any order. ER-51 and ER-58 only matter for a map with far more distinct content than today's.

## Rendering

### Shadow specks and trails behind moving things

*Owner: Claude (gaps-work), in progress.* *Medium. Remainders of the temporal filter, `fn temporal` in `crates/render/src/shaders/screen.wgsl`.*

- **Specks of thin, sharp shadows.** The filter now tells the rim of a shadow that has left from a detail that one jitter phase missed: history falls back on both sides of a detail, but on one side of a rim. Specks beside soft shadows are gone. Beside limbs of 3 to 4 pixels with a sharp rim, 14 to 22 pixels a frame remain at full scale, about 50 at 66% and 30 at 50%, because a limb that thin has the shape of a detail. A stricter rule makes still lines flicker. A longer memory of whether a pixel was replaced would settle it, but the depth has only one spare bit.
- **Lagging soft shadow.** When the pack in Dreadnaught lands, its soft shadow trails on the ground beside it: about 324 pixels a frame in clusters, with 153 false hits in the measure. Measured before the change above, so look again first.
- **Buckle and strap.** On the desktop at low frame rates they leave a faint second copy while the pack swings open, at full and automatic scale. A thin moving straw in the test leaves at most 3 of 255, at 50% as well, where a fast one also loses a third of its strength.
- **Outlines on near-black ground, at native scale.** Since 3803f6ed, 58 to 130 pixels of 23,040 stay behind a passing object there, where none did before. Below native scale there are none. The filter now learns there which details last, so a grille no longer needs a rule for dark ground. Try the same at native scale, and compare the grilles in Meridian, which only the Mac has. *Small.*
- **Finest bars when upscaling.** Metal bars half a pixel wide still flash at 88% and 50% of native scale: 3,612 and 4,756 of 23,040 pixels in the drawn scene, before 5,620 and 8,471. At 66% it is 323. Shade that slowly leaves shiny bars also stays a little longer there than it did. *Medium, optional.*
- **ER-89, dark bar.** After a dark bar moves in front of wood in grazing light, up to 2.8 of 255 per 8×8 tile remains for a few frames, and nothing with anti-aliasing off. A drawn scene of the same kind keeps 1.2 of 255 at 66% and 0.7 at full scale after 2 frames, and a third of that after 31. Uncovered ground starts from a single sample that then counts for 95% of every later frame, so its grain takes long to settle. Averaging the first frames, as after a cut, needs a count per pixel. Rendered films show clearer trails than the live player. Find out why.
- **Check.** Compare with a fresh frame after a camera cut at the same pose, 2, 9 and 31 ticks after the movement, at 66% and full scale. Keep the edge of the moving object steady. `crates/render/src/temporal_tests.rs` has still lines, a ball, a walking figure's shadow and a thin straw.

### ER-71 · Cost of distant sun shadows

*Medium. Investigation only.* In the forest, most views submit about 44 million shadow triangles, down from 79 million before the last pass over the content, and all five cascades are redrawn every frame. Outdoors, median frames take 28 to 40 ms at 960×540, and the slowest 5% take 36 to 71 ms.

- First record why a cascade is redrawn: sun motion, wind, changing detail or moving actors. `view.diagnose` now ranks the shadow casters of each cascade and says why each one counts as moving (ER-97).
- Then compare with the same sun path and camera: simpler distant casters, wind that fades out in distant shadows, and the scene as it is.
- Look at canopy gaps, slow pans, walking back, the near shadow under a moving branch, and cache reuse. Don't turn distant shade off for the whole map.

### ER-65 · Foam on shallow, calm water

*Small, optional.* A few centimetres of nearly still water turn white. The shoreline term `shore_foam` in `crates/render/src/shaders/water.wgsl` adds foam by depth (1 to 24 cm) without any motion.

- Measure foam against reflection first, then add a foam gain per water body or a calm preset.
- **See it.** A lake over an uneven bed, 0.03 m deep, flow `[0.012, -0.004]` m/s, no rain, no wake, seen from above in daylight.
- **Check.** Calm, wind and wake side by side. Defaults of sea, river and waterfall and all water queries stay unchanged.

### Bounce light on thin walls and at the edge of its range

**Nearly done on the Windows PC, please leave it there.** *Owner: Claude (Windows).* A branch from 22 December, not on `origin` yet, rewrites how the probes update: `lighting.rs`, `probes.wgsl`, `light.wgsl`, the probe part of `main.wgsl` and its calls in `render.rs`. All grids follow the camera in height, a third one covers 400 m, and probes at rest stop tracing. Mottled walls and rooms beyond the fine grid are fixed there, and closed rooms no longer get light from the sky. Still open are the darker middle, seen as an edge across a distant meadow, and a limit on rays per frame. If you have started, write here what you changed, so that it can be taken over.

*Owner: Claude (Mac), in progress.* *Medium. Older than landscapes, which only make it easier to see.*

- **Mottled walls.** A wall thinner than the 1.22 m between light probes shows soft dark spots, and sometimes small dark specks with hard edges. Seen on the room under the larger hole of `tests/fixtures/highland.psy`, and on the same room standing on plain flat ground. Leaving out the probes that stand below the ground makes no difference.
- **Rooms beyond the fine probes.** Walls and floors more than about a metre below or above the fine grid read the coarse probes, 4.9 m apart. Those that stand almost in a wall leave a large dark spot, and some a patch with jagged edges. Near a hole in a landscape the fine grid reaches at least 3 m below the camera's target, so deeper shafts still show it.
- **Darker middle.** Ground lit by probes is slightly darker than ground lit by sky light alone. From far away this shows as a faint dark spot around the camera's target.
- **Where.** `relocate` in `crates/render/src/shaders/probes.wgsl`, `grid_gather` in `light.wgsl`, and `outside` in `main.wgsl`.
- **Check.** Capture highland from `eye:[31,2,27], target:[23,-8,15]` and from `eye:[500,160,200], target:[900,220,-300]`.

### Smaller rendering items

- **Live cloth is expensive on the graphics card.** *Owner: Claude (Mac), in progress.* Eight capes of 392 triangles take about 7 ms at 60 frames per second and 14 ms at 30 on an M2 Max, nearly all of it gaps between small dispatches: 80 of the 83 in a substep solve one small batch of constraints each (`cloth_passes` in `plugins/cloth/src/xpbd/mod.rs`). *Medium.*
- **Mirrors after everything stops** *Owner: Claude (Mac), in progress.* still change on the next frame (35 to 131 of 10,000 pixels, against 0 to 2 for other in-game cameras). Test whether the mirror camera's own smoothing causes it. Cameras that redraw on demand, and the scope on the desktop, weren't measured. *Small.*
- **Particles in scenes with a custom graphics program** still leave trails, because the particle layer covers only the standard path. No game uses one. *Medium.*
- **Ray queries of the probes on Metal** reserve about 0.5 GB to save 0.01 to 0.3 ms a frame. The forward pass already walks the scene instead (see [mesh tracing](mesh-tracing.md)). Measure whether the probes should too. *Small.*
- **ER-42, the browser's resolution floor.** Automatic resolution stops at 66% in the browser (58% in Compact and Mobile) and at 50% on the desktop, with the same upscaler. The old reason for 66%, more flicker in motion, is gone: in a panned forest at 2560×1440, 10 to 14% of the edge pixels flicker at 66% and 11 to 14% at 50%. What 50% costs is sharpness: 18% of the edges are clearly off from the full-size picture, against 7 to 9%. It takes 15.2 ms instead of 18.4 ms on an M2 Max. Whether the browser should go to 50% too is best decided on a slow graphics card. The constructor in `web/resolution.mjs` takes a `floor`, but `web/platform.mjs` passes none. *Small, optional.*

## Streaming and materials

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

- **Distant models are boxes.** Past the live radius, models in cells still draw as boxes. Placing them for drawing only would fix forests. Until then a game can raise `load`. *Medium.*
- **The distant ground goes missing for a high camera.** *Owner: Claude (Mac), in progress.* Both players and both preview workers ask for the cells around the height of the eye (`cell_wants_at` in `crates/render/src/far_field.rs`). In a world one layer high with 32 m cells, a camera at 20 m already asks for pages of a layer that doesn't exist. *Small.*
- **Lamps and flashlights don't light streamed ground.** *Owner: Claude (Mac), in progress.* The sun and its shadows do. See `far_field.wgsl`. *Medium.*
- **Bounced light** sees a cell's models as boxes and shared models as triangles, so the tint near them differs a little. *Medium, low priority.*
- **Shared scenery jumps** by whole cells when the frame origin moves. Still scenery of a streamed world belongs in cells, so refuse it at export, or move it along. *Small to medium.*
- **`desktop_stream.py`** *Owner: Claude (gaps-work), in progress.* failed once under heavy load, because nothing was installed yet at tick 300. It should wait for installs and not for a tick. *Small.*
- **`native_pages.py`** *Owner: Claude (gaps-work), in progress.* fails on an M2 Max, also when nothing else runs. 300 ticks after the start the desktop player still misses about 250 pages of the first wall, with 5.4 of 12 MiB loaded. After 900 ticks nothing is missing. The test should wait for the pages and not for a tick. *Small.*
- **Coarse surfaces after a jump of the camera.** After a cold restore or a cut to a new place, streamed surfaces are coarse until their tiles arrive. On an M2 Max that takes 8 frames at 60 Hz on the desktop (237 tiles at 1280×720) and 0.15 to 0.18 s in the browser (128 tiles). To hide the rest, hold play for a few frames after a restore, with simulation, sound and progress still and with a deadline, so that a missing tile never blocks the load. *Optional.*
- **Custom materials in cells.** *Owner: Claude (gaps-work), in progress.* `Visual.materials` and material instances should work on models in cells, but only a unit test covers it. Look at one in both players, with a live parameter change. *Check only.*

## Captures and films

### Captures of streamed worlds miss parts of the ground

*Owner: Claude (Mac), in progress.* *Small to medium.*

- With `backend: "browser"`, `render.capture` draws no streamed ground, grass or distant boxes, because the worker never asks for cell packages. The models in cells are there.
- The first native capture of a streamed view can miss distant ground, because the worker stops waiting after 16 frames (`preview_worker/session.rs`). The second one is complete.
- **Check.** The same view from both workers, cold and warm, against the desktop player.

### Checks left from native captures

- **The two workers without the interface.** Compare the first frame after a cut, and more worlds with virtual textures. Dreadnaught matched at two ticks, with a small texture pool and with a warm worker. The workers wait for texture tiles in different loops, so look there first. *Check only.*
- **The interface in captures and films** hasn't run on Windows, nor on the injury route of Stillwater. *Check only.*
- **A closed preview can leave its worker running on a Mac.** *Owner: Claude (Mac), in progress.* The engine sends `close` with `detach` and hangs up. If the client has left before the worker looks, macOS refuses to set the read timeout (`EINVAL`). `read_request_line` in `preview_worker/ipc.rs` then gives up without reading the request, and the worker stays until it has been idle for 180 s. What the client wrote can still be read, so that error shouldn't end the connection. Until then `a_detached_close_is_heard_after_its_client_has_left` and `clients_that_leave_at_once_do_not_block_the_next_one` fail on a Mac, every time. *Small.*
- **A browser capture across a level change** stops with "Level changed. Use view.diagnose for a level transition" (`drawView` in `tools/preview.mjs`). The native worker renders the same range. *Owner: Claude (Mac), in progress.* *Small.*
- **Tension of ambient beds.** *Owner: Claude (Mac), in progress.* In the running game a bed swells over about a second when `ui.tension` changes. Films and clips jump to the new level within a tick. They should swell like the game, and start at the level of their first tick. *Small.*
- **A clip depends on what its worker showed before.** *Owner: Claude (Mac), in progress.* Drawn again in the same native worker, a clip finds texture tiles still loaded, so the first frame after a cut is sharper, by up to 4.5 of 255 on average. *Small.*

### Smaller film items

- **Noise between runs.** *Owner: Claude (Mac), in progress.* The forest film differs by 1 or 2 brightness steps on up to about 115 pixels in some frames, with no tiles loaded. In a small scene, raw frames (EXR) differ now and then in 1 to 10 color values by the smallest steps, near edges against the horizon, also when nothing in it is simulated. Start with the lighting probes. *Small.*
- **Plugin history together with virtual textures** in one film hasn't been tested. *Small.*
- **Very fine cutouts.** A pixel seen only through a very fine hole can show a coarser texture tile. In the forest this changed at most 15 pixels a frame by at most 2 steps. *Small, low priority.*
- **Speed at master quality.** Settling tiles added about 9% in a slow shot and 27% in a very fast one. That was before the last speed-up, so time it again on a quiet machine. *Small.*
- **ER-73, long recordings.** A film of a 28,813-tick recording verifies every tick first, which took 2,364 s in the native planner. The deadline no longer cuts it off. A checkpoint tied to the build, seed and input so far would make late shots quick. It won't bring back particle history or exposure by itself. *Large, optional.*

## Characters, navigation and physics

### Smaller character items

- **Low ceilings that a route still misses.** *Owner: Claude (gaps-work), in progress.* A step that only fits in one direction is left out where two tiles of a streamed world meet, because joining tiles opens a border both ways (`crates/world/src/navigation/walk/tiles.rs`). A moving low ceiling over a step can still stop a follower, because `live.rs` there checks moving bodies along a slanted line. Read in the code. *Small, low priority.*
- **Trapped followers wake each other.** *Owner: Claude (gaps-work), in progress.* In `travel()` in `navigation/walk/drive.rs`, a blocked follower stops counting as an obstacle while it plans again, so its neighbours see a change and plan too. In one tick each trapped follower plans twice. When a search takes several ticks (`expansionsPerTick` 64), each plans 180 times in 900 ticks. Two better rules were measured and left out, because dense flocks at a door got stuck more often. *Small, low priority, because `navigate.budget` limits the cost.*
  - **Keep a follower that the world stopped as an obstacle until it has a new route.** Trapped followers plan twice at any budget. With 24 followers going one way through a door that shuts and opens again, 174 of 192 arrive (today 190) after 1174 ticks on average (today 928).
  - **Search again only when something that the failed search met has gone or moved.** Another follower that stops can only close a way. Trapped followers plan once. At the door, 12 or 24 followers going one way search 10,500 to 19,900 cells each today and 1,500 to 1,800 with this rule, and arrive about as often and as fast. With 24 going both ways, 16 of 64 layouts end in a jam (today 9), 1,345 of 1,536 followers arrive (today 1,448), and the mean arrival is tick 1,118 (today 900). For these 64 layouts "today" is the new code with its rule switched off. It isn't quite the old code: over 8 layouts their arrivals differed by 25 of 192, so the scene is noisy.
  - **Next.** The needless searches seem to break up jams, perhaps because a follower stopped by both a wall and its neighbours counts as stopped by the wall (`blockers.first()` in `update_route()`). This isn't confirmed. Tell those cases apart first, then try the second rule again.
  - **Measure.** `measure_flocks_beside_stopped_followers` in `navigation/walk/tests/travel.rs` prints these scenes. Eight layouts are too few to judge a door scene, so use 64.
- **A slow simulation run.** One 600-tick run of the forest took 8 to 9 minutes, against about 30 seconds the same morning. The machine was busy and the project had grown. Profile it on a quiet one. *Investigation.*
- **Fast turns.** At 180° a second the largest ankle step on a re-plant was about 70 mm. Measured again on the figure of `tests/plugins/model_locomotion.py`: 65 mm with `maxPin: 0.22` alone, 29 mm with `maxSlide: 0.022` as well, which is about what the foot in the air does, and 30 to 40 mm at release with the defaults. On this figure the step comes from the wide limit and not from the foot's own sweep. Check it on the game's character, then suggest `maxSlide` in the guide. *Small, optional.*
- **Other ways to replace a model drop its rig pin.** *Owner: Claude (gaps-work), in progress.* `asset.import` takes `rebind: true` and says when it drops a pin. `models.prepare`, `models.assemble`, `models.replace` and `fab.import` onto a pinned asset have neither. Read from the code, not tried. *Small, optional.*

### Fluids, crowds and water

*Owner: Claude (Mac), in progress.* *Small each.*

- **A fluid region under higher ground stops the engine.** With `terrain:true` and terrain above the top of the region, `cap = size - bed` in `plugins/fluids/src/transport.rs` turns negative and a later `clamp` panics.
- **`fluids.Domain` counts its height from zero**, where other entities count from the ground under them.
- **Crowds on a large walk grid.** Above 10,000 free points the heights are dropped (`crates/world/src/navigation/walk/overlay.rs`, `plugins/navigation/src/sim.rs`), so walkers can't tell stacked floors apart. Read in the code.
- **Plain water beside a hole in a landscape.** `immersion` in `crates/world/src/physics/surface.rs` asks for the ground at the point itself, so a floating body in a room beside the hole probably gets no lift. Read in the code.

### Plugins and holes in a landscape

*Owner: Claude (Mac), in progress.* *Small. Read in the code, not yet seen in a game.* These still take the height of the ground that is missing in a hole of [terrain.landscape](terrain.md). `Terrain::ground` gives no height there.

- **Cloth.** `GroundSample::sample` in `plugins/cloth/src/contact.rs` holds a panel up over the hole.
- **Particles.** `terrain` in `plugins/vfx/src/sim.rs` lets them land on it.
- **Fluids.** `terrain_height` in `plugins/fluids/src/solve.rs`, and the bed in `sim.rs` and `detail.rs` there.
- **Crowds.** `is_safe` in `plugins/crowds/src/steer.rs` asks for walkable ground at that height, which can stop a walker in a room below.
- **The wave ocean.** `plugins/ocean/src/shelf.rs` and the bed in `render.rs` treat a hole as land. Drawing and simulation agree, so change both together. Lakes, rivers and the plain sea are right.
- **Rooms wider than their hole.** Film cameras (`plugins/cinema/src/clearance.rs`) and boats (`crates/world/src/physics/fluid.rs`) ask only whether they are below the hole itself. Beside it, but still in the room, a camera is lifted out and a boat finds no water. Bodies handle this in `under` in `crates/world/src/physics/surface.rs`.
- **Sound.** `crates/world/src/audio/acoustics/probe.rs` lifts a sound or listener just below the rim of a hole up to the missing ground.
- **Scattered objects.** Scattering and generated content place things at the height of the missing ground.

## Sound

- **Safari.** It isn't known whether sound starts when a menu turns it on. If not, open the output on the first click. *Small.*
- **Films and `audio.render`** differ in single samples once a sound moves, because a film starts 432 samples in and its smoothing grid sits elsewhere. *Small, optional.*
- **Frame shifts of a streamed world.** Sounds that already play keep their old coordinates, by reading `crates/world/src/audio/continuous.rs`. Zones tied to an entity move along. Fixed zones don't, which the guide says. *Small to medium, not yet heard in a game.*
- **Occlusion after a load to a later tick.** *Owner: Claude (Mac), in progress.* The probe keeps following continuous sounds of the timeline the game has left, because `SoundProbe::measure` starts over only when the tick goes back. That costs rays, not correctness. Read in the code. *Small, low priority.*

## Startup and long frames

- **An early pause on the desktop.** In 5 of 6 launches of Dreadnaught, one frame in the first 45 waited 0.46 to 1.56 s for a display image. The first frame finishes late on the GPU, and the wait grows with memory pressure (rank correlation 0.95 over 12 launches). Up to 23 frames queue behind it. Measure memory per launch and try a smaller first frame. Repeat 12 launches with free memory to confirm it. *Medium.*
- **A stalled game clock.** The native player's clock stood still once for about 0.47 s early in a run. Not traced. *Small.*
- **ER-46, first launch of a new build.** A cold launch is down from 44 s to roughly 11 to 14 s on an M3 Max, behind a loading screen that keeps moving. Still to measure in the game: an ordinary launch from the Finder, a repeat with fresh data, and the worst pause in the first movement. *Check only.*
- **ER-71, frame time in the starting cabin.** Duplicate simulation work is gone, and a frame then took 56 to 61 ms. Script and physics aren't the cause, and the GPU share hasn't been isolated. Use `metrics.frameTime` with nothing else running. *Investigation.*
- **Cook folders of older engines** in the system's temp folder have no lock, so they go only when their process has ended and they are over a day old. Nothing to do unless `ls -d $TMPDIR/cook-*` still lists old ones a day after an export with a current engine. *Check only.*

## Live changes

- **No command schedules a hot patch.** *Owner: Claude (gaps-work), in progress.* [Network rooms](network-rooms.md) describe `network.hotpatch`, and `Room::apply` in `plugins/network/src/room.rs` handles it with its rollback, but `author.rs` there registers no such command. Only tests reach it. *Small.*
- **Counts of a removed trigger.** *Owner: Claude (gaps-work), in progress.* When a live edit removes a trigger and undo brings it back, its count starts at zero again (`carried` in `crates/world/src/params.rs`). A removed parameter does get its value back. Read in the code. *Small, optional.*

## Documentation

- **Links to files that are gone.** *Owner: Claude (gaps-work), in progress.* 21 links in `README.md` and `docs/` point nowhere: the Four Banners example, which left with the old battle mode, `CATALOG.md`, the guides of the old plugin packages, and sources that moved into plugin crates. *Small.*

## Tests

- **Scripts for the old plugin runtime.** 164 test and example scripts, almost all in `plugins/*/tests`, still call commands that left with it, such as `plugin.package.install`, `plugin.run` and `plugin.inspect`. They stop with an unknown command, among them `tests/plugins/film_deformation.py` and `tests/plugins/gpu-deformation.py`. `scripts/run-tests.py` runs few of them, so nobody notices. Decide for each whether the compiled plugin still needs the check: port those, delete the rest. *Medium.* `tests/plugins/particles.mjs` waits for an emitter named `cascade` that no script makes any more.
- **`run-tests.py --filter cinema`** also starts `tests/runtime/cinema-encode.mjs`, a helper that waits for input. It runs into the time limit and ends the whole run. *Owner: Claude (Mac), in progress.* *Small.*

## Not checked yet

**Windows.** The change of graphics backend is tested without a window by `crates/render/src/opening_tests.rs`: a failure at the device, the compile and the level's contents, a missing `dxcompiler.dll`, a device lost while shaders compile, and a change to another graphics card and quality tier. `desktop_backends.py` plays the changes in both orders, and `desktop_windows.py` watches a cold compile. What still needs a look at a real window (see also [platform checks](platform-checks.md)):

1. The picture's size after one backend gives way to another and the quality tier changes with it.
2. A double-click start with no backend left: whether the message box appears. It does for a game without its content, and a scripted start stops within 30 s with every reason.
3. The words in the window title while the device opens or the shaders compile for longer than 60 s.

**Browsers.** Loading in a hidden tab was checked in Chromium only, not in Safari or Firefox.

**Particle counts in the games.** Emitters that fire in bursts take a `burst` value since ER-38. Suggested for Dreadnaught: report 6, muzzleGlow 6, plume0 3, plume1 3, plume2 2. The game sets these, not the engine.

**Controllers.** Recording between the players was checked with scripted controllers, not real ones.

**Navigation.** The time and size of a walk mesh over a whole landscape of 4 km. So far routes were checked close to the holes of `tests/fixtures/highland.psy`.
