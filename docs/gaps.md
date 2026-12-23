# Gaps

Open work on the engine: requests from the games, follow-ups from finished work, and things nobody has checked yet. It replaces the games' engine request log and the work queue as of 22 December 2026.

- **Taking an item.** Write who has it in its first line. Delete it when the change is on `main`.
- **Adding an item.** Say what happens, how to see it, where it is in the code, and how to check a fix.
- **Numbers.** `ER-` numbers come from the request log and are never reused. The next free one is ER-108. ER-96 and ER-98 are being handled elsewhere. ER-95 has no entry in the request log. Every other number that isn't listed here is finished.
- **Paths.** `forest/…` is in the game project (Stillwater and Dreadnaught), not in this repository. Its `work/` folder holds generated evidence that may exist on one machine only, so each item says how to see the problem again.
- **Size.** Small is about one file, medium is one subsystem with tests, large needs a design first.

Nothing here stops a game from running today. Items marked *optional* have a workaround or an accepted limit.

## Suggested order

1. The [smaller character items](#smaller-character-items).
2. The rest in any order. ER-51 and ER-58 only matter for a map with far more distinct content than today's.
3. [Shadow specks and trails](#shadow-specks-and-trails-behind-moving-things) once somebody can compare them in Dreadnaught or Meridian. The drawn scenes show little more.

## Rendering

### Shadow specks and trails behind moving things

*Medium. Remainders of the temporal filter, `fn temporal` in `crates/render/src/shaders/screen.wgsl`. Most of what is left needs a look in a game.*

- **Specks of thin, sharp shadows.** Mostly gone, because a colour that has just changed no longer counts as a detail to keep. Beside limbs of 3 to 4 pixels with a sharp rim, 8 pixels a frame remain at full scale on bright ground, none at 66% and 4 at 50%. *Optional.*
- **Lagging soft shadow.** When the pack in Dreadnaught landed, its soft shadow trailed on the ground beside it: about 324 pixels a frame in clusters, with 153 false hits in the measure. In a drawn scene of the same kind, 9 frames after the shadow has stopped, 22 pixels still show where it was at full scale, 109 at 66% and 118 at 50%. It was 258, 390 and 434. While it moves, two thirds to three quarters of the trail remain. Forgetting faster makes still wood and faint lines shimmer. Measure again in the game.
- **Buckle and strap.** On the desktop at low frame rates they leave a faint second copy while the pack swings open, at full and automatic scale. No drawn scene shows this: a thin moving straw leaves at most 3 of 255, at 50% as well, where a fast one also loses a third of its strength. It needs a look in Dreadnaught.
- **Grilles at native scale.** The filter now learns at every scale which details last, and a rule for dark ground is gone. The drawn grilles flash less than before. Compare the real ones in Meridian, which only the Mac has. *Small.*
- **Finest shiny bars.** Metal bars half a pixel wide still flash a little: about 1,400 of 23,040 pixels in the drawn scene at full scale, 45 at 88%, 300 at 66% and 600 at 50%. Bars 0.8 pixels wide do so on about 900 at full scale. *Medium, optional.*
- **ER-89, dark bar.** Uncovered ground now averages its first samples, and the same after a change of light. A drawn bar in front of wood leaves about half as much as before: 1.2 of 255 per 8×8 tile after 9 frames at full scale, 1.7 at 66% and 1.8 at 50%. Look at the original pose again, where up to 2.8 remained for a few frames.
- **Check.** Compare with a fresh frame after a camera cut at the same pose, 2, 9 and 31 ticks after the movement, at 66% and full scale. Keep the edge of the moving object steady. `crates/render/src/temporal_tests.rs` has still lines, a ball, a walking figure's shadow and a thin straw.

### Bounce light on thin walls and at the edge of its range

**Nearly done on the Windows PC, please leave it there.** *Owner: Claude (Windows).* A branch from 22 December, not on `origin` yet, rewrites how the probes update: `lighting.rs`, `probes.wgsl`, `light.wgsl`, the probe part of `main.wgsl` and its calls in `render.rs`. All grids follow the camera in height, a third one covers 400 m, and probes at rest stop tracing. Mottled walls and rooms beyond the fine grid are fixed there, and closed rooms no longer get light from the sky. Still open are the darker middle, seen as an edge across a distant meadow, and a limit on rays per frame. If you have started, write here what you changed, so that it can be taken over. For the merge: the Mac adds one field, `origin: Vec4`, at the end of `struct Frame` in `lighting.rs` and in the shaders, and nothing else in these files.

*Medium. Older than landscapes, which only make it easier to see.*

- **Mottled walls.** A wall thinner than the 1.22 m between light probes shows soft dark spots, and sometimes small dark specks with hard edges. Seen on the room under the larger hole of `tests/fixtures/highland.psy`, and on the same room standing on plain flat ground. Leaving out the probes that stand below the ground makes no difference.
- **Rooms beyond the fine probes.** Walls and floors more than about a metre below or above the fine grid read the coarse probes, 4.9 m apart. Those that stand almost in a wall leave a large dark spot, and some a patch with jagged edges. Near a hole in a landscape the fine grid reaches at least 3 m below the camera's target, so deeper shafts still show it.
- **Large hollow models turn black in shade.** *Found by Claude (Mac) on 23 December in Meridian, version 0.2.2, `22013100` and again `136e2fe8`. Not being worked on here.* A walking machine 31 m long, whose closed hull is about 5 m wide and full of parts, stands in the shade of buildings. Its hull has no indirect light at all, while its head, tail and legs look normal. With `gi:false` on its `Visual` the hull is lit like the rest, so its own mesh in the probe trace causes it. The likely reason is that the hull reads probes caught inside it, but nobody has looked at the probes themselves. It depends on where the model stands: 1.2 m to the side the rear half is right and the front half stays black. A longer warm-up (90 instead of 10), another camera aim and leaving out the nearest lamp change nothing. Plain hollow boxes and the same model behind a wall in an empty project do not show it, so there is no fixture yet. *Workaround:* `gi:false` on such models, which also takes away the light and shade they give to their surroundings. In Unreal the same switch is `Affect Dynamic Indirect Lighting`. *See it:* in Meridian's Capital scene, put `darous-skyguard` at x 22, z 24.3, turned by 0.35, with its feet on the ground, and capture it from the player's camera with and without `gi:false`. A fix should give the hull about the same light in both.
- **Darker middle.** Ground lit by probes is slightly darker than ground lit by sky light alone. From far away this shows as a faint dark spot around the camera's target.
- **Where.** `relocate` in `crates/render/src/shaders/probes.wgsl`, `grid_gather` in `light.wgsl`, and `outside` in `main.wgsl`.
- **Check.** Capture highland from `eye:[31,2,27], target:[23,-8,15]` and from `eye:[500,160,200], target:[900,220,-300]`.

### Smaller rendering items

- **More lamp faces with shadows than a frame may draw.** The starting cabin of Dreadnaught wants 11, and Standard draws at most 4 a frame. Plants that reach into them outdate them in every frame, so 7 always fall back to the coarser shadow. Keeping their older depth would look better (`Plan` in `crates/render/src/shadows.rs`). The game can help by splitting plant beds of 15 m radius that reach through the cabin. *Medium.*
- **Near and far sun shadows** are still drawn whole in every frame, about 8 to 9 ms in Dreadnaught, because its clock moves the sun in every tick. The distant ones keep their view until the sun has turned by a texel (`Held` in `crates/render/src/cascades.rs`). Up to 74 m a held sun could show as a step, so compare slow pans first. A game can move its sun every 10 ticks or so instead. *Medium.*
- **Mirrors and other smoothed in-game cameras never become fully still.** Their own jitter repeats every 8 draws, and the history blend doesn't average whole cycles (`fn temporal` in `screen.wgsl`). Without that jitter it gets worse, because the main camera's jitter then disturbs the picture more: 135 instead of 40 of 10,000 pixels. *Small, low value.*
- **Fill light past the probe grid is too bright** unless a game sets `environment.atmosphere.drawnLight`. With a computed sky and clouds it is 3 to 6 times the light of the drawn sky at a cover of 0.45, also in haze. Things then get darker as the grid comes to cover them, and models near the border look nearly black beside bright ones. The setting is off because games were lit by hand against the old light: the cabin in Dreadnaught loses a quarter of its brightness. Try it in each game, adjust the exposure, and then turn it on for new projects. *Small, a decision about looks.*
- **Clouds appear later than the documents say.** A cover of 0.45, the default, draws none in a test sky, and 0.75 hides 6% of it, while the comment in `clouds.wgsl` promises broken cumulus at 0.5. `multiScatter` hardly changes the drawn clouds, and cirrus adds no light that can be measured. *Small, a decision about looks.*
- **Bounce light settles after everything stops.** With global light on, 700 to 1,700 of 10,000 pixels still change by more than 2 levels in some frames, 10 to 14 ticks after the last movement, also without a mirror. With `gi: 3` and no jitter it is 0 to 6. Look again once the rewritten probes are on `main` (see "Bounce light on thin walls"). *Small.*
- **Particles in scenes with a custom graphics program** still leave trails, because the particle layer covers only the standard path. No game uses one. *Medium.*
- **Ray queries of the probes on Metal** reserve about 0.5 GB to save 0.01 to 0.3 ms a frame. The forward pass already walks the scene instead (see [mesh tracing](mesh-tracing.md)). Measure whether the probes should too. *Small.*
- **Graphics driver errors on the Windows PC, cause unknown.** On 2026-12-23, with four 1440p renderers beside the render tests, the driver logged 143 errors (event 153) in one second and one reset, and three minutes later the computer crashed. The stop code was 0x10E with 0x2E: a call that unmaps graphics memory failed inside the driver. The same event and engine timeouts are in this PC's log from December 2025, before this project began.
  - Our part: a check of the hardware ray path found one fault, now fixed, that this load did not trigger. wgpu 31.0.1 keeps ray models alive only through the last build of their scene (`validate_acceleration_structure_actions` in `wgpu-core/src/command/ray_tracing.rs`), so a live swap freed models that a frame could still trace. `Scene::replaced` in `ray_query.rs` holds them. Closing a device waits for its work, on both backends.
  - Ruled out for that load: hardware rays in the renderers are not needed (errors came with `PSYCHOENGINE_RAY_QUERY=off` too), and the errors came before the tests were cut off, not at that moment. Validation of a small scene is clean on Vulkan and Direct3D 12.
  - *Next: run heavy graphics work one at a time. Another driver version is the untested step.*
- **Meshes and flipbooks of the effects plugin don't show.** *Owner: Claude (gaps-work), in progress.* An effect may carry `graphics.geometry` and `graphics.sheet`, and `vfx.configure` takes `flipbook`, but `plugins/vfx/src/render.rs` never uploads them. Particles with a mesh get the built-in octahedron, and flipbook sprites their plain shape. Check with an effect whose sprite uses `appearance: "flipbook"`. *Medium.*
- **Counters that the effects plugin plans for.** *Owner: Claude (gaps-work), in progress.* `vfx.visibility`, `vfx.explain` with an `observation` and the `gpuRanges` in the report of `vfx.sheet` expect the per-draw counters of the old plugin graphics, which left with that runtime. Feed them from the plugin's own counter buffer or drop them. *Small to medium.*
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

- **What distant models leave out.** They cast no shadow on the ground and don't sway in the wind. Models that move, have a skeleton or blend shapes, and `Prop` components still draw as boxes past the live cells. Split screen, headsets, a world with very many different looks and other graphics cards than Apple's weren't looked at. *Medium, low priority.*
- **Lamps beyond the live cells** give no light. *Owner: Claude (Mac), in progress.* Only the emission of stand-ins shows where they are. They could follow the distant models, which draw since 23 December (`far_stands.rs`). *Medium.*
- **A full list of lamps.** *Owner: Claude (Mac), in progress.* When a cell brings many lamps close and the 256 places are taken, distant lamps can dim quickly (`sample` in `crates/render/src/lamps/cells.rs`). *Small.*
- **The border of the coarse probe grid jumps.** When the frame of a streamed world moves, the border can land elsewhere, because 64 m is not a multiple of the grid's 19.6 m steps (read in the code, `lighting.rs`). A model near the border then changes its fill light, by a factor of 2.3 for a cabin in a test forest. The rewritten probes may change this. *Small, low priority.*
- **A mirror that is drawn on demand** (`RenderTarget` with `every: 0`) in a streamed world keeps its first picture, taken before the cells have loaded, until a script refreshes it. *Owner: Claude (Mac), in progress.* *Small.*
- **Bounced light** sees a cell's models as boxes and shared models as triangles, so the tint near them differs a little. *Medium, low priority.*
- **Drawing of plugins doesn't hear of a moving frame.** *Owner: Claude (Mac), in progress.* The simulation of every plugin now moves its places along (`shift_frame`). What a plugin keeps on the graphics card between frames, such as particles of a simulated `Emitter` in world space and the spray and foam of the ocean, can still jump at a `level.rebased` event. `stage.water_y` stays behind too in worlds whose layers shift in height. *Small to medium.*
- **The ocean isn't drawn in streamed worlds.** *Owner: Claude (Mac), in progress.* Boats float, but there is no water to see: `shell()` in `crates/world/src/levels/stream/region.rs` takes `ocean` out of the settings that the renderer gets, since the plugin was compiled in on 22 December. *Medium.*
- **Wakes and coasts far from the focus.** Wakes of hulls and the simulated coast only exist within 64 m of the frame's origin, so a boat far from the focus of a streamed world leaves no wake. *Medium.*
- **Coarse surfaces after a jump of the camera.** After a cold restore or a cut to a new place, streamed surfaces are coarse until their tiles arrive. On an M2 Max that takes 8 frames at 60 Hz on the desktop (237 tiles at 1280×720) and 0.15 to 0.18 s in the browser (128 tiles). To hide the rest, hold play for a few frames after a restore, with simulation, sound and progress still and with a deadline, so that a missing tile never blocks the load. *Optional.*

## Captures and films

### Checks left from native captures

- **The interface in captures and films** hasn't run on Windows, nor on the injury route of Stillwater. *Check only.*

### Smaller film items

- **Noise between runs** is a limit of the graphics card, not a fault to fix. At the edges of triangles, screen derivatives (`dpdx`, `dpdy`) of identical draws can differ by the smallest step, also on a plain WebGPU page without the engine. Here they enter through `spec_var` in `shade_surface` (`main.wgsl`): 6 of 6,620 identical draws differed, in 1 to 4 color values, and none of 27,885 with that term at zero. The lighting probes are identical. An analytic derivative would avoid it but change every film. Measured in Chrome on an Apple GPU. That the forest film's 1 or 2 brightness steps on up to 115 pixels have the same cause is a guess. *Optional.*
- **Lamp shadows in films** have the limit of live play: where a plant sways, an exposure draws shadow maps for only 4 lamp faces, and the others get the coarser shadow. A film has time to draw all of them, but that changes the pictures of existing films. *Small, a decision about looks.*
- **Short films of Dreadnaught** took 240 s or more for 1 to 6 frames on a busy machine, with older builds too, while a film of its first 240 ticks with 12 frames takes about 100 s on the same machine. Nobody knows why yet. *Investigation.*
- **Fire, splashes and foam of plugins in films.** *Owner: Claude (gaps-work), in progress.* The detailed fluids and the sea keep part of their picture on the graphics card and step it from frame to frame (`should_step_sim` in `plugins/fluids/src/render.rs`, `delta_ticks` in `plugins/ocean/src/render.rs`). A film doesn't step them on the way to an exposure, because `film_simulates` in `crates/render/src/cinema.rs` asks only about cloth, hair, ribbons and droplets. So flames, splashes and foam aren't developed, and a frame may depend on the one drawn before it (read in the code, not tried). Check with the campfire recipe and a rough sea: one frame alone, the same frame within the whole film, and the player at that tick. *Medium.*
- **Very fine cutouts.** A pixel seen only through a very fine hole can show a coarser texture tile. In the forest this changed at most 15 pixels a frame by at most 2 steps. *Small, low priority.*
- **Speed at master quality.** Settling tiles added about 9% in a slow shot and 27% in a very fast one. That was before the last speed-up, so time it again on a quiet machine. *Small.*
- **ER-73, long recordings.** *Owner: Claude (gaps-work), in progress.* The native planner now keeps [checkpoints](cinema.md#worker-operation-and-tests). For a late shot in a synthetic take of 24,000 ticks, replay and sound took 41 s of processor time. Now they take 19 s the first time and 1 s after that, also for a changed sequence. What is left is the browser. It still replays every tick in WebAssembly before the first exposure, and again after every 2 GiB of readback. That was 24 s of a 26 s job with four small frames on a busy machine. The replay also brings back `gpuSim` particles, so a shorter one has to keep their births as well. The 28,813-tick recording that took 2,364 s in the planner has not been timed again. *Medium, optional.*

## Characters, navigation and physics

### Smaller character items

- **Trapped followers wake each other.** In `travel()` in `plugins/navigation/src/walk/drive.rs`, a blocked follower stops counting as an obstacle while it plans again, so its neighbours see a change and plan too. In one tick each trapped follower plans twice. When a search takes several ticks (`expansionsPerTick` 64), each plans 180 times in 900 ticks. Other rules were measured and left out, because none is clearly better on jams, arrivals and mean arrival time together. *Small, low priority, because `navigate.budget` limits the cost.*
  - **Keep a follower that the world stopped as an obstacle until it has a new route.** Trapped followers plan twice at any budget. With 24 followers going one way through a door that shuts and opens again, 174 of 192 arrive (today 190) after 1174 ticks on average (today 928).
  - **Search again only when something that the failed search met has gone or moved.** Another follower that stops can only close a way. Trapped followers plan once. At the door, 12 or 24 followers going one way search 10,500 to 19,900 cells each today and 1,500 to 1,800 with this rule, and arrive about as often and as fast. With 24 going both ways it saves as much, but fewer arrive, and later (rule A in the table).
  - **The same, but count a stopped follower as movable only if other followers alone stopped it** (rule B). Today the first body that its search met decides.
  - **24 followers both ways, 256 layouts.** The differences are per layout against today, with their standard error.

    | Rule | Layouts that jam | Arrive, of 6,144 | Difference | Mean arrival tick | Difference | Cells per follower |
    | --- | --- | --- | --- | --- | --- | --- |
    | Today | 50 | 5,745 | | 933 | | 10,210 |
    | A | 50 | 5,513 | −0.91 ± 0.44 | 1,068 | +136 ± 52 | 1,521 |
    | B | 41 | 5,632 | −0.44 ± 0.42 | 1,009 | +76 ± 49 | 1,521 |
    | Today's searches, stopped followers counted as in B | 40 | 5,833 | +0.34 ± 0.36 | 884 | −48 ± 42 | 10,234 |

  - **What this shows.** Followers stopped by both a wall and neighbours were suspected of counting as stopped by the wall. Mostly they don't: the first body met is a neighbour in about 86% of their ticks. Nearly all of these stops happen while the door is shut. Which layouts jam is close to chance: B clears 44 of today's 50 jams and causes 35 others. So 64 layouts can't tell these rules apart, and the last row is within the noise too.
  - **Next.** B costs a seventh of the cells and jams no more often, so it is worth another look if the cost ever matters. First find out what jams a layout. With B, followers that never arrive are blocked in at most 1% of the ticks after the door opens, so missing routes aren't what holds them up.
  - **Measure.** `measure_flocks_beside_stopped_followers` in `plugins/navigation/src/walk/tests/travel.rs` prints these scenes. Use at least 256 layouts for a door scene, compare layout by layout, and run them in threads.
- **A slow simulation run.** One 600-tick run of the forest took 8 to 9 minutes, against about 30 seconds the same morning. Every `run.step` used to replay the run from tick zero. At 50 ms a tick, 600 ticks in one call take 30 s and in calls of 20 ticks about 8 minutes, so this may explain it. Since 23 December a call goes on from the last tick. Time the same run again in the game, in one call and in many. *Check only.*
- **Fast turns.** At 180° a second the largest ankle step on a re-plant was about 70 mm. Measured again on the figure of `tests/plugins/model_locomotion.py`: 65 mm with `maxPin: 0.22` alone, 29 mm with `maxSlide: 0.022` as well, which is about what the foot in the air does, and 30 to 40 mm at release with the defaults. On this figure the step comes from the wide limit and not from the foot's own sweep. Check it on the game's character, then suggest `maxSlide` in the guide. *Small, optional.*

## Sound

- **DSP nodes of the audio plugin in `play.audio`.** *Owner: Claude (gaps-work), in progress.* A graph with a `type: "plugin"` node is refused, because `linked_config` in `crates/world/src/audio/library.rs` links against an empty list of libraries. `audio.arrange` links its own and works. *Small.*

## Startup and long frames

- **A slow first frame on the desktop.** The first frame of Dreadnaught takes 0.10 to 0.18 s on the graphics card, against 0.03 s later, and the third frame waits for it. Distant sun shadows are about 20 ms of the difference. The wait was once 0.46 to 1.56 s when memory was short. That didn't come back in 22 launches with 8 GB or more free. The game clock that once stood still for about 0.47 s early in a run was most likely the same wait: `Runtime::frame` in `crates/desktop/src/runtime.rs` counts at most 0.24 s of a frame, so a wait of 0.71 s holds the clock for 0.47 s. *Check only.*
- **ER-46, first launch of a new build.** A cold launch is down from 44 s to roughly 11 to 14 s on an M3 Max, behind a loading screen that keeps moving. Still to measure in the game: an ordinary launch from the Finder, a repeat with fresh data, and the worst pause in the first movement. *Check only.*
- **ER-71, frame time in the starting cabin.** *Owner: Claude (Mac), in progress.* The graphics card now takes 23 ms a frame there instead of 32, and 19 instead of 26 outside, at 1280×720 and half resolution on a busy M3 Max. What is left is mostly the processor: about 16 ms for the update and 13 ms for encoding. *Investigation.*
- **Cook folders of older engines** in the system's temp folder have no lock, so they go only when their process has ended and they are over a day old. Nothing to do unless `ls -d $TMPDIR/cook-*` still lists old ones a day after an export with a current engine. *Check only.*

## Documentation

- **Guides of the old plugin runtime.** *Owner: Claude (gaps-work), in progress.* Plugins are compiled in, but several guides still describe packages that a user installs, with grants, fuel, Wasm hooks and commands such as `plugin.install` and `plugin.inspect`. Almost whole: `plugins.md`, `providers.md`, `controller-extensions.md`, `authoring-tools.md`, `animation-bindings.md`, `gpu-order.md`, `gpu-signals.md` and `deformation.md`. In parts: `mass-frames.md`, `mass-properties.md`, `compound.md`, `convex.md`, `atmosphere.md` and `continuous-audio.md`. Some name test scripts that are gone too. Keep what the engine still does and drop the rest. Take a file out of `DOCUMENTS` in `scripts/release/product.py` when it goes. *Medium.*

## Not checked yet

**Windows.** The change of graphics backend is tested without a window by `crates/render/src/opening_tests.rs`: a failure at the device, the compile and the level's contents, a missing `dxcompiler.dll`, a device lost while shaders compile, and a change to another graphics card and quality tier. `desktop_backends.py` plays the changes in both orders, and `desktop_windows.py` watches a cold compile. What still needs a look at a real window (see also [platform checks](platform-checks.md)):

1. The picture's size after one backend gives way to another and the quality tier changes with it.
2. A double-click start with no backend left: whether the message box appears. It does for a game without its content, and a scripted start stops within 30 s with every reason.
3. The words in the window title while the device opens or the shaders compile for longer than 60 s.

**Browsers.** Loading in a hidden tab was checked in Chromium and in WebKit, the engine of Safari, but not in Firefox.

**Particle counts in the games.** Emitters that fire in bursts take a `burst` value since ER-38. Suggested for Dreadnaught: report 6, muzzleGlow 6, plume0 3, plume1 3, plume2 2. The game sets these, not the engine.

**Controllers.** Recording between the players was checked with scripted controllers, not real ones.
