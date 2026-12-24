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

### Glossy reflections

*What is left of the [pass for glossy surfaces](mesh-tracing.md#a-pass-for-glossy-surfaces), `glossy.rs`.*

- **Two looks.** The pass runs only where rays walk in software. A card with ray queries keeps a ray per pixel, because a frame takes as long either way, so rough metal there still reflects sharply and with grain. In the showcase with a metal floor of roughness 0.2 the browser shows a soft reflection and such a card one like a mirror's. To give both the same look, let `glossy::pays` return true and trace with ray queries in `glossy_trace`, which reads a software walk now. *Medium, optional.*
- **Glass.** *Owner: Claude (Windows), in progress: rays only where they count (done, being tested) and one face for thin flat panes. Please leave `trace.wgsl` and the lighting of glass in `main.wgsl` until then.* Glass still traces a ray per pixel in the transparent pass, which takes 3.5 to 4 ms of the showcase at 1440p with the software walk. *Large.* A pane that fills a 1080p picture at a slant took 36 ms in the transparent pass on an M2 Max shared with other programs, against 11.5 ms for all opaque surfaces of the same frame (`refraction.timing` and `decals.timing` in the report). Both faces of a thin pane are lit in full. The far one may do with less.

### Shadow specks and trails behind moving things

*Medium. Remainders of the temporal filter, `fn temporal` in `crates/render/src/shaders/screen.wgsl`. Most of what is left needs a look in a game.*

- **Specks of thin, sharp shadows.** Mostly gone, because a colour that has just changed no longer counts as a detail to keep. Beside limbs of 3 to 4 pixels with a sharp rim, 8 pixels a frame remain at full scale on bright ground, none at 66% and 4 at 50%. *Optional.*
- **Lagging soft shadow.** When the pack in Dreadnaught landed, its soft shadow trailed on the ground beside it: about 324 pixels a frame in clusters, with 153 false hits in the measure. In a drawn scene of the same kind, 9 frames after the shadow has stopped, 22 pixels still show where it was at full scale, 109 at 66% and 118 at 50%. It was 258, 390 and 434. While it moves, two thirds to three quarters of the trail remain. Forgetting faster makes still wood and faint lines shimmer. Measure again in the game.
- **Buckle and strap.** On the desktop at low frame rates they leave a faint second copy while the pack swings open, at full and automatic scale. No drawn scene shows this: a thin moving straw leaves at most 3 of 255, at 50% as well, where a fast one also loses a third of its strength. It needs a look in Dreadnaught.
- **Grilles at native scale.** The filter now learns at every scale which details last, and a rule for dark ground is gone. The drawn grilles flash less than before. Compare the real ones in Meridian, which only the Mac has. *Small.*
- **Finest shiny bars.** Metal bars half a pixel wide still flash a little: about 1,400 of 23,040 pixels in the drawn scene at full scale, 45 at 88%, 300 at 66% and 600 at 50%. Bars 0.8 pixels wide do so on about 900 at full scale. *Medium, optional.*
- **ER-89, dark bar.** Uncovered ground now averages its first samples, and the same after a change of light. A drawn bar in front of wood leaves about half as much as before: 1.2 of 255 per 8×8 tile after 9 frames at full scale, 1.7 at 66% and 1.8 at 50%. Look at the original pose again, where up to 2.8 remained for a few frames.
- **Check.** Compare with a fresh frame after a camera cut at the same pose, 2, 9 and 31 ticks after the movement, at 66% and full scale. Keep the edge of the moving object steady. `crates/render/src/temporal_tests.rs` has still lines, a ball, a walking figure's shadow and a thin straw.

### Bounce light around holes, cloth and fast clouds

*Small to medium. Remainders of the rewritten probes, see [bounce light](bounce-light.md#limits) for the measurements.*

- **A cloth tints everything within metres of it.** *Owner: Claude (gaps-work), in progress.* A box beside a red cloth is dark on the side towards the cloth, and the ground around it is too red and nearly black in the middle. The path tracer shows even, bluish light there. Since the rewrite the front of the box gets 1.4 times the red light it should (it was 3 times), but its side still gets a tenth to a sixth of the light it should. The box that stands in for a model in bounce light is the one used for culling, which `visual.rs` widens by the distance a cloth may travel (`piece_travel`). For a cloth 2 m wide that fills the whole neighbourhood, and the probes in it count as buried. Hand over the box without that margin, and look at wind, displacement and vertex programs in the same place, which widen it too. **Check:** a cloth 2 m wide with the material `[.7,.1,.1]` and `shading.family: "fabric"` at the origin, a 1 m box at `[-3,1,1]`, flat ground, from `eye:[0,2,6], target:[0,2,0]`, against `referenceFrame`. *Medium.*
  - *Measured on Windows, 23 December, nothing changed in the code:* the same box also makes walls and floor in the shade nearly black, around cloth and around hair. For a flag of 2 by 2 m beside two walls, the box reaches 5.7 m past it on every side. Bounce light on the walls (green channel) is 0.011 and 0.010 where the path tracer has 0.091 and 0.079. A trial that hands over the box without the margin gives 0.101 and 0.089. The floor and the ground then stay 20 to 23 percent too bright, against 8 to 16 percent in the same scene without the flag. Wind, displacement and vertex programs weren't tried. A test could check that the box is no larger than the cloth at rest, and that the light on a wall beside a flag stays within 25 percent of the scene without it.
- **A cloth is black for its first 1.5 s.** *Owner: Claude (gaps-work), in progress.* The same cloth, seen from its shaded side, is nearly black until it has swung out, and then turns red within about a second. While it hangs still, the path tracer gives that side bounce light of 0.07 to 0.14, and the engine 0.01 to 0.02, most likely because of the box in the item above. So fix that first. The change to red also happens with `gi: 3`, so it comes from another light. If the cloth still jumps after the fix, look at the light that a thin fabric lets through and at the cloth's own shadow. *Medium.*
- **Moving clouds keep every probe awake.** *Owner: Claude (gaps-work), in progress.* With wind and cloud shadows, the shadows travel 8 m in less than a second, and each time the whole field wakes (`drift` in `lighting.rs`). It then traces 27,492 rays in every frame, as many as before the rewrite, instead of about 1,900. With the clouds held still it rests after 5 to 10 seconds. Clouds could wake only the ground their shadows cross. *Medium.*
- **Pale rim of a hole.** *Owner: Claude (gaps-work), in progress.* Within about a metre of the hole's edge the ground is up to 31 percent too bright in the sun and 62 percent in the rim's shade, probably from fine probes over the lit room. **Check:** highland from `eye:[24,6,23.5], target:[24,-3,14.5]`. *Small.*
- **Dark lines in the corners of rooms.** *Owner: Claude (gaps-work), in progress.* A line a few centimetres wide stays darker than in the path tracer where walls meet each other or the floor. **Check:** highland from `eye:[26.8,-9.4,18.8], target:[21,-9.8,13]`. *Small.*
- **A streamed world that moves its origin starts the probes again.** *Owner: Claude (Mac), in progress.* The move is 64 m, which is no multiple of any grid's step. Every probe has light again after 17 frames. Nobody has looked yet whether that shows while walking. Moving the records along would avoid it (`start_over` in `lighting.rs`). *Small.*
- **Light swings for ten seconds after a cut.** *Owner: Claude (gaps-work), in progress.* Nothing moves, but on a wall that only gets bounce light it wanders between 0.85 and 1.35 times its mean on Compact until the probes rest, and between 0.88 and 1.25 on Standard. Before the rewrite it stayed within 8 percent, but never came to rest. At rest it now stays within 1.2 percent. A probe holds only its last dozen samples for 16 to 32 updates (`hold` in `lighting/field.rs`), and one of 9 or 12 rays rarely meets the small lit box. An idea, not tried: each new sample keeps a quarter of the weight all that time (`share` there), and letting the weight shrink instead should calm the swing without more rays. Closed rooms may then settle too dark, which `hold` is there to prevent. **Check:** `tests/fixtures/lighting-depth.psy` from `eye:[0,2.4,5.5], target:[0,.5,-.5], fov:45`, the mean over 42 to 58 percent of the width and 10 to 22 percent of the height, every ten frames after `clearGi`. *Medium.*
- **A dark patch around the window of the starting cabin in Dreadnaught.** The cabin is darker since closed rooms keep the light of the sky out, which looks right. The wall beside the window frame is darker still than the wall around it. Compare it with `referenceFrame`. *Check only.*
- **A lorry on Compact flickers.** *Owner: Claude (gaps-work), in progress.* With a large box passing at 14 m/s, the worst 1 percent of pixels flicker about three times as much as before the rewrite, measured at 320×180. On Standard the picture is calmer than before. *Small.*

### Smaller rendering items

- **More lamp faces with shadows than a frame may draw.** *Owner: Claude (gaps-work), in progress.* The starting cabin of Dreadnaught wants 11, and Standard draws at most 4 a frame. Plants that reach into them outdate them in every frame, so 7 always fall back to the coarser shadow. Keeping their older depth would look better (`Plan` in `crates/render/src/shadows.rs`). The game can help by splitting plant beds of 15 m radius that reach through the cabin. *Medium.*
- **Near and far sun shadows** *(owner: Claude (gaps-work), in progress)* are still drawn whole in every frame, about 8 to 9 ms in Dreadnaught, because its clock moves the sun in every tick. The distant ones keep their view until the sun has turned by a texel (`Held` in `crates/render/src/cascades.rs`). Up to 74 m a held sun could show as a step, so compare slow pans first. A game can move its sun every 10 ticks or so instead. *Medium.*
- **Mirrors and other smoothed in-game cameras never become fully still.** Their own jitter repeats every 8 draws, and the history blend doesn't average whole cycles (`fn temporal` in `screen.wgsl`). Without that jitter it gets worse, because the main camera's jitter then disturbs the picture more: 135 instead of 40 of 10,000 pixels. *Small, low value.*
- **Fill light past the probe grid is too bright** unless a game sets `environment.atmosphere.drawnLight`. With a computed sky and clouds it is 3 to 6 times the light of the drawn sky at a cover of 0.45, also in haze. Since the rewritten probes, surfaces past the grid read its edge instead, so this is left to haze and to places where the edge has no usable probe. The setting is off because games were lit by hand against the old light: the cabin in Dreadnaught loses a quarter of its brightness. Try it in each game, adjust the exposure, and then turn it on for new projects. *Small, a decision about looks.*
- **Clouds appear later than the documents say.** A cover of 0.45, the default, draws none in a test sky, and 0.75 hides 6% of it, while the comment in `clouds.wgsl` promises broken cumulus at 0.5. `multiScatter` hardly changes the drawn clouds, and cirrus adds no light that can be measured. *Small, a decision about looks.*
- **Particles in scenes with a custom graphics program** still leave trails, because the particle layer covers only the standard path. No game uses one. *Medium.*
- **Traced models of the wrong place.** *Owner: Claude (Mac), in progress.* The scene that bounce light and reflections trace takes its models in the order of the project until its 196,608 rows are full (`Planner::trace` in `crates/render/src/visual_traced.rs`). Models that the game hides in the present level take their room all the same. In Dreadnaught the groves of the first two starting places fill it, so in `start-b3` and `start-b4` all 6,545 placements are hidden, nothing is traced, and rays see boxes instead. No picture has shown a clear difference in the cabin, where all four starts begin. **To see it:** `metrics.graphics.meshTracing.scene.available` is false after a start there. **Idea:** fill it again with what is visible once a level has drawn its first frames, if models were refused, and put the nearest first. Before that, compare pictures and times in the forest with `available` true and false. *Medium, measure first.*
- **Graphics driver errors on the Windows PC, cause unknown.** On 2026-12-23, with four 1440p renderers beside the render tests, the driver logged 143 errors (event 153) in one second and one reset, and three minutes later the computer crashed. The stop code was 0x10E with 0x2E: a call that unmaps graphics memory failed inside the driver. The same event and engine timeouts are in this PC's log from December 2025, before this project began.
  - Our part: a check of the hardware ray path found one fault, now fixed, that this load did not trigger. wgpu 31.0.1 keeps ray models alive only through the last build of their scene (`validate_acceleration_structure_actions` in `wgpu-core/src/command/ray_tracing.rs`), so a live swap freed models that a frame could still trace. `Scene::replaced` in `ray_query.rs` holds them. Closing a device waits for its work, on both backends.
  - Ruled out for that load: hardware rays in the renderers are not needed (errors came with `PSYCHOENGINE_RAY_QUERY=off` too), and the errors came before the tests were cut off, not at that moment. Validation of a small scene is clean on Vulkan and Direct3D 12.
  - *Next: run heavy graphics work one at a time. Another driver version is the untested step.*
- **Marks under things that cast no shadow.** *Owner: Claude (gaps-work), in progress.* A model with `castsShadow:false` still darkens the sunny ground right below and beside it, up to about 0.5 m far. `sun_contact_shadow` in `screen.wgsl` looks for the sun in the depth of the picture, which doesn't say what casts a shadow. It needs one bit per pixel from the draw, for example beside the identity in the thin targets. To see it, stand a box with `castsShadow:false` on flat ground in low sun and compare with ambient occlusion off. *Small.*
- **Glass casts the shadow of a solid, and shows it as grain.** *Owner: Claude (gaps-work), in progress.* A model's glass is drawn into the shadow maps like any other surface, so a windscreen darkens the seats behind it as if it were painted. The soft edge of that shadow falls on the glass itself too. Its noise stays, because the filter over time keeps next to no history of glass (`out.motion` of `fn transparent` in `crates/render/src/shaders/main.wgsl` marks it with .93): speckles of about 2 pixels on a car's windscreen, still there after 32 frames. *Check:* a closed car with clear windows in the sun, seen from 6 m. The windows are even, and the sun reaches the seats. *Medium.*
- **Hills past 128 m.** The ground past the detailed sheet has a point every 8 m at first and every 64 m at the end, so a car on `form:"hills"` can sink or float by up to the relief there. Finer rings near the camera would fix it, as [landscapes](terrain.md) have. *Medium, optional: use a landscape for large hills.*
- **Weather fields have no sender.** `crates/world/src/climate/field.rs` can decode a grid of wind, clouds and light from a plugin, and the sky solver, NPC sight and `play.inspect` take one, but since the old plugin runtime left every caller passes `None`. Remove the packet format, its `provider` report and the unused `extensions` and `providers` of the renderer report, or feed it from `AtmosphereField`. *Small.*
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

*Large, optional.* *Owner of the first step: Claude (Windows), in progress.* Models that only cells place now draw with their own materials, and any number of placements share one copy. That copy is still in the first download and stays resident, so many different models on one map count in full. The game's 7.5 million vertices only drop with this step. Its trees haven't been moved into cells and measured yet, which is worth doing first.

**Measured on 23 December** with a generated world of 60 models of 40,000 triangles, 10 of them near the start: the largest cost isn't the geometry (6.5 MB of the download, 14.6 MiB on the card) but the cluster tables, computed at 110 MiB on Standard. They are reserved for every copy that could be live, of every model in the world, and split evenly, so some near models keep clusters for only 9 of 25 copies. The first step lets the tables follow the live cells, which existing exports get too. Loading the models of a cell on demand is a change of its own. *Owner: Claude (gaps-work), written and being tested.* Each larger model that only cells place gets a file and shares the pool of the detail pages, with a time limit for the stand-in. It changes `visual.rs`, `visual_cells.rs`, `far_field.rs` and `far_stands.rs`, adds `visual_pages.rs` and leaves the cluster tables as they are.

What a solution needs, read from the code and not tried:

1. **Cook.** A page per model that only cells place, with the bounds and ranges that the player computes at load today. Live replacement must leave those pages out of its signature.
2. **Pool.** Detail pages load per model but are never evicted. The pool in `residency.rs` evicts and moves pages, so prototypes need that one or a second one, and piece offsets must be read each frame.
3. **Readiness.** Keep the stand-in box until the page is in. The handover starts when the cell is live and the page is installed, whichever is later. Only drawing may wait, never the simulation.
4. **Requests.** Want the models of live cells plus a margin, and hold a model for a while before it leaves.
5. **Budget.** `game.budgets.geometry` would then mean the pool and not the sum of all models.

### Smaller streaming items

- **What distant models leave out.** Dreadnaught and Stillwater have no models in cells (all of theirs are in the shared scene), so this shows only in other streamed worlds. Past the live cells, models that can move show nothing, and models with a skeleton or blend shapes and `Prop` components draw as boxes. Split screen, headsets, a world with very many different looks and other graphics cards than Apple's weren't looked at. *Medium, low priority.*
  - **Shadows on the ground** are missing. The way is to draw the cards of `far_stands.rs` into the two distant sun cascades (384 and 1,024 m), which far ground already reads. That needs:
    1. a place at the end of the static draws in `Distant::record` that hands out the pass and the light view,
    2. one card for each tree there, turned to the sun, with its picture as alpha test,
    3. the version of the list, the fades of its cells and the origin in the static hash of both layers, or a held layer keeps old shadows,
    4. cards that lie behind their own crown as seen from the sun, or trees shade themselves,
    5. no card for a tree whose model already stands past the live cells, because that casts.
    - Estimate for 24 trees in each 32 m cell: 3,500 and 24,500 cards, about 1 ms for each redraw of a layer, every second and fourth frame at most. Not measured.
- **Distant lamps and the bounce light.** While the camera moves, the lamps that fade with distance change in steps of about 3 percent, and each step counts as a change of light for `Transport::update` in `crates/render/src/lighting.rs`: it wakes the probes in their reach and lets all reflection volumes trace again, also when no lamp reaches a volume. With the probes from before 23 December, a full list of 256 lamps cost 0.4 to 0.6 ms more processor time a frame in the browser. Nobody has measured it with the new ones. If it still costs, count a change only if the lamp reaches a grid or the box of a volume, before or after it. *Small, measure first.*
- **A lamp inside a distant house lights the ground around it** until its cell goes live, because nothing blocks light in cells that aren't live (`sample` in `crates/render/src/lamps/cells.rs`). A game can give such a lamp a `Driver`, and then it waits for its cell. *Medium.*
- **Lamps with `far.standins` at 0** still shine only while their cell is live. The far cells are read for the distant models, and that setting turns them off. What lamps past the live cells cost in the browser wasn't measured, because no game has lamps in cells. *Small, low priority.*
- **More than 32 lamps in one light cluster** can't all shine. Distant villages make that likelier than before. Nobody has seen it in a game. *Check only.*
- **A thin dashed line between live and far ground** shows in some pictures at night. *Small, low priority.*
- **Bounced light** sees a cell's models as boxes and shared models as triangles, so the tint near them differs a little. *Medium, low priority.*
- **Fog volumes and reflection probes stay where the level opened.** *Owner: Claude (gaps-work), in progress.* *The reflection probes are done by Claude (Mac), in `lighting.rs`, and come to `main` with the sea of streamed worlds. Only the atmosphere is left.* The renderer now moves fog volumes along when the origin of a streamed world moves. The atmosphere service of the simulation and the reflection probes don't: they take their places from the settings as they are (`Transport::new_with_water` in `crates/render/src/lighting.rs`). Check with a fog volume and a probe beside the start of a streamed world, before and after a `level.rebased` event. *Small.*
- **Water height after a move in height.** *Owner: Claude (gaps-work), in progress.* The `water` of a terrain query and the picture now follow when the origin moves up or down. Other readers of `water_y` (effects, vehicles, sound) don't yet. Only worlds with `cells.stream` layers above each other are affected. *Small.*
- **A camera cut can be missed** *(owner: Claude (gaps-work), in progress)* when several ticks pass before the next picture and the cut was not in the last one. In the tick of a `level.rebased` event a cut of less than 8 m and 30 degrees counts as motion too (`leaped` in `crates/world/src/arcade/seats.rs`). The picture then smears for a few frames. *Small, low priority.*
- **Patterns of custom materials change once every 16 km** in a streamed world, unless their period divides 16,384 m (`opening_place` in `global.wgsl`, described in [custom materials](custom-materials.md)). *Low priority.*
- **The ocean isn't drawn in streamed worlds.** *Owner: Claude (Mac), in progress.* Boats float, but there is no water to see: `shell()` in `crates/world/src/levels/stream/region.rs` takes `ocean` out of the settings that the renderer gets, since the plugin was compiled in on 22 December. *Medium.*
- **Wakes and coasts far from the focus.** Wakes of hulls and the simulated coast only exist within 64 m of the frame's origin, so a boat far from the focus of a streamed world leaves no wake. *Medium.*
- **Coarse surfaces after a jump of the camera.** *Owner: Claude (gaps-work), in progress.* After a cold restore or a cut to a new place, streamed surfaces are coarse until their tiles arrive. On an M2 Max that takes 8 frames at 60 Hz on the desktop (237 tiles at 1280×720) and 0.15 to 0.18 s in the browser (128 tiles). To hide the rest, hold play for a few frames after a restore, with simulation, sound and progress still and with a deadline, so that a missing tile never blocks the load. *Optional.*

## Captures and films

### Checks left from native captures

- **The interface in captures and films** hasn't run on Windows, nor on the injury route of Stillwater. *Check only.*

### Smaller film items

- **Noise between runs** is a limit of the graphics card, not a fault to fix. At the edges of triangles, screen derivatives (`dpdx`, `dpdy`) of identical draws can differ by the smallest step, also on a plain WebGPU page without the engine. Here they enter through `spec_var` in `shade_surface` (`main.wgsl`): 6 of 6,620 identical draws differed, in 1 to 4 color values, and none of 27,885 with that term at zero. The lighting probes are identical. An analytic derivative would avoid it but change every film. Measured in Chrome on an Apple GPU. That the forest film's 1 or 2 brightness steps on up to 115 pixels have the same cause is a guess. *Optional.*
- **Lamp shadows in films** have the limit of live play: where a plant sways, an exposure draws shadow maps for only 4 lamp faces, and the others get the coarser shadow. A film has time to draw all of them, but that changes the pictures of existing films. *Small, a decision about looks.*
- **The start of a short film.** One frame of Dreadnaught early in a take now renders in about 42 s instead of 60 s or more, on a busy Mac. About 18 s of that is the start of the browser: launching it takes 4 to 5 s, reading 80 MB of world JSON 5.6 s, and loading all geometry and textures 7 s. The film could load only what its shots show. *Medium.*
- **The first plan of a long take** *(owner: Claude (Mac), in progress)* needs about 1,010 s for 28,813 ticks of Dreadnaught. Later plans of the same take need about 10 s. In a take of 240 ticks, the digests and the ledger made up 81 percent of the time. *Medium.*
- **Recordings with fields of removed commands** *Owner: Claude (Mac), in progress.* don't load. The recording of ER-73 stops with "unknown field `groups`", and it also has `target`, `point`, `facing` and `append`. These fields went with the old battle modes. No document promises that such a recording still loads, so first decide whether empty fields of this kind should be skipped. *Small.*
- **The sea's foam starts over at a camera cut,** like after a seek, because the ocean asks for `frame.reset` in `plugins/ocean/src/render.rs`. Since 23 December `FrameView` also has `restart`, which leaves camera cuts out and which the detailed fluids use. The foam should ask for that one, and only what is gathered per pixel for `reset`. *Small, for whoever has the ocean.*
- **Fire, splashes and foam of plugins in films.** *Owner: Claude (gaps-work), in progress.* The detailed fluids and the sea keep part of their picture on the graphics card and step it from frame to frame (`should_step_sim` in `plugins/fluids/src/render.rs`, `delta_ticks` in `plugins/ocean/src/render.rs`). A film doesn't step them on the way to an exposure, because `film_simulates` in `crates/render/src/cinema.rs` asks only about cloth, hair, ribbons and droplets. So flames, splashes and foam aren't developed, and a frame may depend on the one drawn before it (read in the code, not tried). Check with the campfire recipe and a rough sea: one frame alone, the same frame within the whole film, and the player at that tick. *Medium.*
- **Very fine cutouts.** A pixel seen only through a very fine hole can show a coarser texture tile. In the forest this changed at most 15 pixels a frame by at most 2 steps. *Small, low priority.*
- **Speed at master quality.** Settling tiles added about 9% in a slow shot and 27% in a very fast one. That was before the last speed-up, so time it again on a quiet machine. *Small.*

## Characters, navigation and physics

### Smaller character items

- **A script's pose for a child that has neither `Driver` nor `Body`** *Owner: Claude (gaps-work), in progress.* isn't drawn, and nothing says so. The child follows the nearest ancestor that has one, as [models](models.md) says (`Anchor::resolve` in `crates/world/src/visual/placement.rs`). Seen with the doors of a car, where an empty `Driver` on the child helps. A notice from the script or a check in `scene.patch` would do. *Small.*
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

### Speed of rigid bodies

- **One large island is solved on one thread.** A pile of 2,048 spheres takes 8.6 ms a tick on 16 threads and 12.5 ms on one, on a Windows laptop at 2.3 GHz. About 4 ms of that, and 7 ms once the pile is complete, is the solver, which must keep the order of its constraints. The order leaves room, though: constraints that share no moving body can swap places without changing a bit. For 2,882 constraints and all 8 iterations, the longest chain that depends on itself is only 124 steps, so about 190 constraints could run at once. Two ways use that. Threads need about 500 meeting points a tick, and one that the system interrupts holds up the rest. Packing independent constraints side by side in vector registers has no such risk, also helps one thread, and would work across the small islands of box stacks. Compiling the present loop for wider registers brought nothing. *Medium.*
- **One moving body keeps the whole world busy.** *Owner: Claude (Windows), in progress.* A world without any movement skips its ticks. As soon as one body moves, 4,096 sleeping boxes take about 5 ms a tick again, on one thread or on 16, spread evenly over copying bodies, bounds, pairs, comparing poses, recording contacts and publishing. A tick could leave out every sleeping group that no moving body comes near, because such a group is at rest by itself. The groups must be found from the padded pair list, a moving body that reaches one in the middle of a tick must bring it in, and the contact events of those left out must still be listed. *Medium.*
- **Stacks creep on uneven ground.** *Owner: Claude (gaps-work), in progress.* Single boxes fall asleep on hills within two seconds, but stacks do not. Of 30 stacks of three half-metre boxes on ground with only 0.1 m of relief, all were awake after 10 s and half after 30 s. They slide at 1 to 4 cm/s. Such a stack costs full ticks for as long as it creeps, and it looks wrong as well. The contacts of a box on uneven ground are probably the place to look. A fix changes results. *Medium.*

## Startup and long frames

- **A slow first frame on the desktop.** The first frame of Dreadnaught takes 0.10 to 0.18 s on the graphics card, against 0.03 s later, and the third frame waits for it. Distant sun shadows are about 20 ms of the difference. The wait was once 0.46 to 1.56 s when memory was short. That didn't come back in 22 launches with 8 GB or more free. The game clock that once stood still for about 0.47 s early in a run was most likely the same wait: `Runtime::frame` in `crates/desktop/src/runtime.rs` counts at most 0.24 s of a frame, so a wait of 0.71 s holds the clock for 0.47 s. *Check only.*
- **ER-46, first launch of a new build.** A cold launch is down from 44 s to roughly 11 to 14 s on an M3 Max, behind a loading screen that keeps moving. Still to measure in the game: an ordinary launch from the Finder, a repeat with fresh data, and the worst pause in the first movement. *Check only.*
- **ER-71, frame time in the starting cabin.** *Owner: Claude (Mac), in progress.* The graphics card now takes 23 ms a frame there instead of 32, and 19 instead of 26 outside, at 1280×720 and half resolution on a busy M3 Max. The processor now takes about 7 ms for the update and 11 ms for encoding, and a whole frame 20 to 22 ms in the cabin and 19 to 21 ms outside. What is left is mostly the planner, which walks all 19,000 pieces in every frame although few of them move or can be seen. *Investigation.*
- **Calls between the engine and scripts.** *Owner: Claude (Windows), in progress.* Each call of a script module builds its rows as JSON, the script engine turns them into its own values, and the answer comes back the same way (`crates/world/src/sdk/dispatch.rs`). With 1,000 active behaviours that should cost a third of what it does now, with the same digests, saves and error texts. *Large, measured first.*
- **Cook folders of older engines** in the system's temp folder have no lock, so they go only when their process has ended and they are over a day old. Nothing to do unless `ls -d $TMPDIR/cook-*` still lists old ones a day after an export with a current engine. *Check only.*

## Custom builds

- **Commands of a plugin that was left out.** *Owner: Claude (gaps-work), in progress.* In a `--target pe` build without `pe-pcg`, `geometry.convex` and the other `geometry` commands only answer `unknown_operation`, "Use search to find an available operation". `get` in `crates/engine/src/registry.rs` knows no command of a plugin that isn't linked. A game that needs `pe-navigation` or `pe-npc` does name the plugin. Check with `pe build --custom --target pe --plugins ocean --compile` and one `geometry` command. *Small.*

## Shipping a desktop game

- **Native faults on Linux** leave no report of the engine's own. A panic and an error that ends the game do. What else is kept depends on the distribution. `crates/desktop/src/crash/signal.rs` does it for macOS and could be extended. Release builds for Linux have no frame pointers, so the calls need the unwinder instead. *Small to medium, needs a Linux computer.*
- **Crashes on Windows without a report.** A heap that Windows finds damaged, a call to `abort` in a library and an allocation the system refuses end a program past its own handler. Catching them needs a second process that watches the game. *Investigation.*
- **The message box after a crash is in English,** whatever language the game has. *Decision.*
- **Crash reports on Linux.** Nothing of them has been compiled or run there. *Check only:* `cargo test -p desktop crash::`, then an exported game with `--crash-test panic`.
- **Closing a game.** *Owner: Claude (Windows), in progress.* A game's menu has no command that ends the game. Closing the window, signing out and shutting down end it at once: a save that was asked for in the last frame can be lost, and the game is not asked. *Medium.*
- **Screen and sleep.** *Owner: Claude (Windows), in progress.* Nothing tells Windows that somebody plays with a controller or watches a film, so the display goes dark. A game does not notice that the computer slept. *Small.*
- **Controllers that drop out, and other makes.** *Owner: Claude (Windows), in progress.* The game goes on when the controller in use is gone. On Windows only controllers of the XInput kind are read. *Medium.*
- **Two copies and the recovery save.** *Owner: Claude (Windows), in progress.* A second copy of a game writes to the same saves. After an error the player keeps a recovery save and never offers it. *Medium.*
- **The window.** *Owner: Claude (Windows), in progress.* Its size, place and monitor are forgotten, and an author cannot make full screen the default. *Small to medium.*
- **Sign-in, certificates.** Players do not sign in anywhere, and the engine signs nothing. *Decision.*
- **Installer.** The engine makes a zip and no installer. [The reasons and what one would need](native-player.md#ship-it-sign-then-zip). *Decision.*

## Not checked yet

**Windows.** The change of graphics backend is tested without a window by `crates/render/src/opening_tests.rs`: a failure at the device, the compile and the level's contents, a missing `dxcompiler.dll`, a device lost while shaders compile, and a change to another graphics card and quality tier. `desktop_backends.py` plays the changes in both orders, and `desktop_windows.py` watches a cold compile. What still needs a look at a real window (see also [platform checks](platform-checks.md)):

1. The picture's size after one backend gives way to another and the quality tier changes with it.
2. A double-click start with no backend left: whether the message box appears. It does for a game without its content, and a scripted start stops within 30 s with every reason.
3. The words in the window title while the device opens or the shaders compile for longer than 60 s.
4. Whether a window that is fully covered or on another virtual desktop still answers while Direct3D 12 opens after Vulkan. The last backend's loading screen draws on the window's thread there (`advance_opening` in `crates/desktop/src/runtime.rs`), and getting a Vulkan image can wait up to a second when nothing takes the frames, as with a display that is off. A minimised window is safe, since `Platform::frame` in `platform.rs` draws nothing for it. Windows reports no other hidden window, and `covered` in `main.rs` only knows macOS. A window that was never shown did get its frames taken: `opening_tests.rs` measured 38 ms at most. To check, start a game with `PSYCHOENGINE_BACKEND_FAIL=vulkan` behind another window and on a second desktop, and time the answers to `WM_NULL`. *Check only.*

**Tests of `render` without a graphics card.** *Owner: Claude (gaps-work), in progress.* The tests in `crates/render/src` that open their own device pass without having tested anything when there is no card, and several also when the card does not open. The note that some print stays hidden. The plugins' tests show it, fail when the card does not open, and with `PSYCHOENGINE_TESTS_NEED_GPU=1` also fail without a card. Do the same in `render`: `git grep -n request_adapter crates/render/src` lists the places, and `without_gpu` in `plugins/ocean/src/tests.rs` is the helper. *Small.*

**Browsers.** Loading in a hidden tab was checked in Chromium and in WebKit, the engine of Safari, but not in Firefox.

**Particle counts in the games.** Emitters that fire in bursts take a `burst` value since ER-38. Suggested for Dreadnaught: report 6, muzzleGlow 6, plume0 3, plume1 3, plume2 2. The game sets these, not the engine.

**Controllers.** Recording between the players was checked with scripted controllers, not real ones.
