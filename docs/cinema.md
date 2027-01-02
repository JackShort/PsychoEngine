# Directing films with the engine

Offline film is an execution mode alongside headless simulation and real-time play. A native worker verifies a sealed game build and deterministic input take, evaluates a sequence at exact frame times, then drives the same WebAssembly game and WebGPU renderer used for play. The browser uses an offscreen surface. There is no editor to operate, game window to capture, external scene export or dependency on playback speed.

An image sequence and a separate PCM mix are the delivery masters. Movie encoding is an optional step that reads those files. It does not supply geometry, lighting, effects, animation or a substitute renderer.

See the [G11 acceptance record](#g11-acceptance-record) for the local Four Banners production.

## Current scope

A local native worker runs the build's verified simulation and drives the engine's WebGPU renderer inside headless Chromium. Supported outputs are opaque RGB PNG, opaque RGBA beauty EXR, separate EXR passes and stereo PCM16 WAV. Each pass has its own file and checksum. The GPU must hold the full image. Readback stripes bound transfer size. Rendering a sequence with transparent backgrounds, multilayer EXRs or a resolution beyond the configured device limits requires additional work.

Camera direction includes lens and crop, a tracked focus plane, keyframed rails, automatic framing and cut-aware sampling. Visibility masks measure rasterized pixels. Use [actor direction and camera clearance](cinema-actors.md) to animate individual joints, layer clips, steer IK, aim at rig attachments or test camera paths against static mesh triangles. Driven and deformed surfaces still use bounds for geometric clearance. Free-form render graph nodes and independent controls for every atmospheric or reflection algorithm remain outside this implementation.

The [color and focus guide](grading.md) covers project grades, shot overrides and keyframed controls. In film worker 1.5, per-view settings are recorded with the frame and applied to the display copy after integration. The linear master keeps the ungraded light. Old receipts can still be inspected. Frame repairs require their pinned worker and build.

[Filming a level transition](cinema-levels.md) explains replay-aware scene selection, entry ticks, masks and local ID dictionaries. It includes a two-room before-and-after test and a six-frame camera check on Witchlight.

[Turning an overhead camera](cinema-motion.md) shows how to keep the image, motion vectors, camera-relative lights and stereo field aligned during vertical moves.

[Camera clipping planes](cinema-clipping.md) covers macro focus, near and far tracks, subject visibility, clipping checks and GPU depth in metres. [Focus in output pixels](cinema-focus.md) shows how to estimate aperture blur and find a common focus for two or more subjects.

[Lighting a shot](cinema-lighting.md) covers animated key and rim lights, following a rig joint, camera-relative fill, dimming an existing lamp, and diagnosing tile capacity.

## First shot

Use the same operation names through the CLI, MCP or a Venom script. Obtain a session with execute access to a project and its completed browser build. For direct MCP schemas, select the `sequence` and `film` domains with `pe mcp --session "$SID" --tools sequence,film`. A film is a part of the game's [code](scene-recipes.md). Write this into `scene()` and build it with `scene.build`, which needs a session that may edit:

```venom
film("arrival", [
    shot("follow", 0.0, 24.0, [], camera: "game")
    shot("wide", 24.0, 48.0, [
        moves("eye", [key(24.0, [0.0, 3.0, 12.0]), key(48.0, [7.0, 5.0, 9.0])], way: "cubic")
        holds("target", [0.0, 1.0, 0.0]), holds("focalMm", [35.0]), holds("aperture", [4.0])
    ])
], aspect: [16.0, 9.0], more: fields().text("title", "Arrival").number("sensorMm", 36.0).number("shutter", 180.0))
```

That makes the file `routes/film.arrival.json`, and the commands take the film by its name. The words are those of a [cutscene](cutscenes.md#what-is-seen). No player ever sees a film.

`BUILD` is the ID of the build and `RECORDING` the inner `recording` object that `run.recording` returns. For a project with a saved route, replace `--recording "$RECORDING"` with `--take route-name`.

```sh
pe --session "$SID" sequence.validate --build "$BUILD" --recording "$RECORDING" --sequence arrival
pe --session "$SID" film.preview --build "$BUILD" --recording "$RECORDING" --sequence arrival \
  --frames '[0,23,24,47]' --key arrival-proof \
  --contact-sheet '{"columns":2,"width":320,"labels":["shot","frame","timecode"]}'
```

This example assumes a take spanning at least two seconds and a subject near the origin. The first shot requires a scripted game and uses its recorded camera. Adapt the second shot's coordinates to the game. For a camera-only test, call `sequence.sample` with the same source and frame list. It runs on the CPU and does not open a GPU worker.

Pin `revision` alongside `build` when reopening a project. With no explicit revision, the sequence and named take come from the current session head. The engine checks actor, lamp and camera references against that source and the sealed build. A reference that exists in the build alone can fail validation on a different branch. A camera-only revision may be newer than the game build. The answers name both as `sourceRevision` and `buildRevision`. If the sequence names something that the build does not have, the engine answers `not_in_build`. A build that does not exist is `unknown_build`.

The command line accepts a JSON object on standard input, including the session and source. For example, `pe sequence.sample - < sample.json`. `sequence.read` gives the finished timeline of a film. To try another version without changing the game, give `sequence` such a timeline as an object in place of the name. Keep the source revision explicit when comparing alternatives.

A multiplayer authority can provide the same film source. Ask `network.recording` for `lossless: true` and give `sequence.validate`, `sequence.sample`, `film.preview` or `film.plan` its `recordingText` alongside the original sealed build. Use one of `take`, `recording` or `recordingText`. Passing the exact text avoids a JavaScript conversion of a numeric token such as `1.0` to `1` that could otherwise change the command digest. New recordings never hold `1.0`, and the engine restores the spelling of an older player recording when that gives back its recorded digest, so only other sources need the exact text. The engine still verifies the entire replay.

### Select a build

`film.direct` and `film.preview` use the current revision of the session unless you name a `revision` or a `build`. Later scene edits therefore change what the next call shows. To keep several calls on one state of the scene, give all of them the same `build`. `render.capture` and `render.sweep` follow the same rule for explicit builds.

### Learn how long a film takes

`film.direct` with `action: "estimate"` counts frames, passes and storage without drawing. Add `benchmark: true` to draw the first two frames with the planned settings as well. The answer then has `estimate.timing`:

| Field | Meaning |
| --- | --- |
| `firstFrameSeconds` | The first frame, with the start of the player |
| `frameSeconds` | The second frame, which is what each further one costs |
| `projectedRenderSeconds` | The first frame plus `frameSeconds` for all others |

Sound, video encoding and changes in how much a scene shows are not in it. Nothing that a benchmark draws is kept.

## Example programs

Each program in `examples/programs` runs with `script.run` and returns its result. Start with `cinema-arch.venom` in a blank project. It builds an arch and two people who walk through it, saves the take `stroll` and films it in the sequence `arch`. The others work on that film, or on yours if you name it in the input. They need no build and no player unless the table says so.

```sh
pe --session "$SID" script.run examples/programs/cinema-arch.venom --key arch
pe --session "$SID" script.run examples/programs/cinema-focus.venom --input '{"shot":"arch","frame":150,"limitPx":0.2}' --key focus
```

| Program | What it does |
| --- | --- |
| [cinema-arch](../examples/programs/cinema-arch.venom) | Builds the stage, the take and a film of four shots, and compares a frame before and after a jump. |
| [cinema-review](../examples/programs/cinema-review.venom) | Fits two people into a safe frame with a free and a locked camera, and sends a camera into the arch to see the collision. |
| [cinema-focus](../examples/programs/cinema-focus.venom) | Finds one focus and f-number for several subjects. See [Focus in output pixels](cinema-focus.md). |
| [cinema-lighting](../examples/programs/cinema-lighting.venom) | Adds a portrait light that follows somebody. See [Lighting a shot](cinema-lighting.md). |
| [cinema-clipping](../examples/programs/cinema-clipping.venom) | Tries a near and a far plane and says which subjects they cut. See [Camera clipping planes](cinema-clipping.md). |
| [cinema-motion](../examples/programs/cinema-motion.venom) | Flies straight over a point without a flip of the horizon. See [Turning an overhead camera](cinema-motion.md). |
| [cinema-attach](../examples/programs/cinema-attach.venom) | Mounts a camera on an actor or on a joint. See [Actor direction](cinema-actors.md#direct-a-prepared-rig). |
| [cinema-contact](../examples/programs/cinema-contact.venom) | Measures the distance between two points on actors and fails if it is off. |
| [cinema-sampling](../examples/programs/cinema-sampling.venom) | Shows that one `samplingSeed` gives two recordings the same camera samples. |
| [cinema-render](../examples/programs/cinema-render.venom) | Plans the delivery with all outputs. `"queue":true` renders it and needs the authoring player. |
| [cinema-cues](../examples/programs/cinema-cues.venom), [cinema-monitor](../examples/programs/cinema-monitor.venom) | Check the sound and the measurements of a rendered plan. |
| [cinema-levels](../examples/programs/cinema-levels.venom), [cinema-check](../examples/programs/cinema-check.venom) | Run in the projects `examples/witchlight` and `examples/periastron`. |

## Time and tracks

A running game can play sequences of the same format as [cutscenes](cutscenes.md).

The names below are those of the finished timeline. In code `local` is `turns_along`, `lookAt` is `look_at`, `focusOn` and `focusFrom` are `focus_on` and `focus_from`, `dampingFrames` is `smooth`, `interpolation` is `way`, and `framing`, `stabilization`, `grade`, `actors` and `lights` are `.framed`, `.upright`, `.graded`, `.actor` and `.light`. Fields of a shot without a word go into `.with(r#"{"startTick":220,"speed":0.5}"#)`, and those of the whole film into `more`.

[Named sound instances](sound-cursors.md) follow the shot's source clock across cuts, seeks, pauses and rate curves. The mixer selects the dominant listener during a dissolve. Use `film.audio` with `view:"cues"` to inspect the scheduled intervals after delivery.

Every interval is half-open in film-global frames. At `fps: [p, q]`, frame `i` covers seconds `i q/p` through `(i+1) q/p`. Its central replay pose is sampled halfway through that interval. Integer keyframe labels denote frame centers. Audio boundaries are `floor(i × 48000 × q / p)`. Subtract the two absolute boundaries for a clip, including at 24000/1001 fps. Rendering faster or slower does not change this clock.

* A version 1 sequence has 1–256 shots, 1–120 fps and up to 600 seconds or 72,000 frames within the project's simulation limit. Supply an ordered list of unique shot IDs and ranges starting at zero. A hard cut joins adjacent ranges. For a dissolve of N frames, start the incoming shot N frames before the outgoing end and give it `dissolve: N`. During the overlap each view retains its own history, weight and measurements. Triple overlap and gaps are errors.
* A shot's optional `startTick` is its take-time origin. By default the origin is the sequence's `startTick` plus elapsed film time. `speed` scales take time from that origin and accepts −8 through 8. Set `muteEvents: true` for a hold or reverse. Camera keys, music and manually placed cues remain on the film clock.
* To ramp playback, set `tracks.speed` in place of a constant shot speed. For example, `{"keys":[{"frame":0,"value":0.5},{"frame":24,"value":1.5}]}` advances through 24 source-frame durations while accelerating from half to one-and-a-half speed. Rate keys lie on frame boundaries. The engine integrates the curve continuously for each exposure and inverts that same integral for replay events and footfalls. Changing speed moves their trigger times. It leaves a cue's own pitch and playback duration alone. Cubic overshoot and mid-shot reversals count when checking speed limits and take coverage. Use `muteEvents: true` if the rate reaches zero or reverses. For a ramp, `camera.playbackRate` gives the instantaneous speed at center and `camera.takeInterval` gives source ticks at both boundaries.
* Use a constant, or a track with `keys: [{ frame, value }, ...]` and `interpolation: "hold" | "linear" | "cubic"`. Keys must increase strictly, 1–4096 per layer. A final key at the exclusive end can guide interpolation. A key can override its outgoing interpolation. Cubic scalar and vector curves are Hermite curves with optional per-frame `inTangent` and `outTangent`, defaulting to zero. Quaternion rotations use shortest-arc interpolation and cubic easing. Add up to eight `additive` layers with their own keys, interpolation and weight from zero to one.
* A shot can use a scene camera ID, `camera: "game"` in a scripted game, or an explicit `eye` and `target`. Coordinates are in metres, with +Y up. A normalized `rotation` quaternion [x, y, z, w] points the camera's negative Z axis and excludes `target` and `lookAt`.
* A shot may opt into `stabilization: {version:1, mode:"transport", up:[0,0,-1]}` to carry a horizon through a vertical move. Set `mode:"worldUp"` to project the chosen direction every sample. Use `tracks.roll` in radians for bank. Both modes hold damping weights at shot and level edges. Omit the setting for historical orientation and damping. A quaternion rotation controls the whole orientation and excludes stabilization.
* A binding maps a stable name to an entity. For example, `bindings: { lead: { entity: "scout", socket: "top", screen: [0.5, 0.35] } }`. Estimated sockets are `root`, `center` and `top`. For a prepared actor, use `rig: { role: "hand.L" }`, `rig: { socket: "grip" }` or `rig: { node: "#12" }` in place of the estimate to read the [animated transform](cinema-actors.md#select-an-attachment). Supply `offset`, `center` or `size` in local metres to refine the anchor or bounds. `part` is always `full`. `screen` is a desired normalized anchor for composition measurements.
* `follow` and `lookAt` accept bindings or entity IDs. Their `eye` and `target` tracks are offsets. Set `local: true` to rotate offsets with the subject. `dampingFrames` smooths tracking using up to 24 neighboring poses on either side. `clearance` raises the eye above the baseline heightfield terrain by 0–20 metres when active (skipped under `form: "void"` 3D rooms and [Partitioned 3D Mesh Terrain](terrain.md) caves). A separate collision review checks obstacles.
* Control the depth interval with `tracks.nearMeters` and `tracks.farMeters`, both measured along the viewing axis. Omit both for the historical 0.07–490 m projection. For a close-up, the near plane can move to 1 cm. Check `camera.focusOutsideClip` and individual subject `depthClip` results before rendering.
* `sensorMm` sets sensor width in millimetres. `aspect` constrains output dimensions. A normalized `crop: [left, top, right, bottom]` changes the optical center and gate. `focalMm`, `aperture`, `roll` in radians, `shutter` in degrees, and `exposure` are independent tracks. For depth of field use a fixed or animated `focusMeters`, or track `focusOn` with an optional world-space `focusOffset`. To rack focus, add `focusFrom` and animate `focusMix` from zero to one. Focus interpolation is linear in dioptres.
* Use `sun`, `strength`, `fog`, `rain` and `wind` for shot-local environment direction. Without a keyed override the camera uses recorded weather on the committed tick. A scripted world can also overlay a shot's `actors` map on entities with a Driver or Body. Each entry has an optional animation `clip` and presentation tracks for `translation`, `rotation`, `scale`, `seconds`, `tint`, `opacity` or `emission`. Its optional [pose](cinema-actors.md#direct-a-pose) adds masked layers, local joint transforms, morph targets, look constraints and IK. The recorded world, collisions and gameplay digest are unchanged.

## Review before delivery

Choose a single `frame`, explicit `frames`, a named `shot` or a half-open `range` with optional `stride`. Repeated indices and order survive in measurements and sheet tiles. Files are rendered only once per unique frame. Set `width` and `height` to the intended viewport, preserving any authored aspect ratio.

`sequence.sample` returns camera and replay data without drawing a frame. `film.preview` uses a private, lower-cost render plan and returns clean PNGs, a numbered contact sheet and measurement artifacts. It does not enqueue a master. Keep the summary and artifact ID when the raw rows exceed the response budget.

| Measure | Interpretation |
| --- | --- |
| `trajectory` | Position, path length, linear and angular velocity, acceleration and cuts. Motion resets at a discontinuity. |
| `screenBounds` | Projected anchor, unclipped shape bounds, viewport and motion, with normalized and pixel coordinates measured from the top left. |
| `composition` | Occupancy, edge margins, headroom, requested anchor error, separation and safe-area violations. |
| `focus` | Focal plane distance and signed error for a tracked subject. |
| `depthOfField` | Predicted circle of confusion in output pixels, near and far focus limits, and shared focus suggestions. Set `focusTolerancePx` for a custom criterion or use the 1 px default. |
| `clearance`, `obstruction` | Swept camera sphere, near-plane tests and independent sight lines against sampled terrain and conservative scene proxies. These geometric checks do not establish exact pixel visibility. |
| `meshClearance` | Test the camera volume, finite near plane and anchor rays against the finest triangles of what stands still. Reports [fallback geometry](cinema-actors.md#test-camera-clearance), terrain and animated scenery at rest. |
| `visibility` | In a GPU preview, compare a subject-only mask with a full-scene depth test at shutter center. Red records the isolated silhouette, green the visible pixels. Return visible area, occluders and contiguous intervals. Missing, offscreen and unmeasured subjects remain distinguishable. A zero-area silhouette has no fraction. |

Supply up to 16 distinct `subjects` and the required `measures`. An interval summary records the worst frame, first violation, duration and whether measurement was exhaustive. Sparse sampling only establishes what happened at those samples.

For a two-person rail, add `.framed` to the shot. This example locks a 50 mm lens and allows 4 m of lateral travel, 3 m of pedestal and 12 m of dolly.

```venom
shot("rail", 0.0, 48.0, [holds("eye", [3.0, 2.0, 5.0]), holds("target", [0.0, 1.0, 0.0]), holds("focalMm", [50.0])])
    .framed("lead", "partner", safe: [0.05, 0.05, 0.95, 0.95], locks: ["lens"], offsets: [4.0, 3.0, 12.0], smooth: 4.0)
```

The solver projects eight shape corners per subject. It preserves orientation, respects position locks, tests permitted lens limits from `lens` when unlocked, then checks that damping still obeys the constraints. An impossible fit reports the offending frame, subject and limit. Actors remain on the recorded path. Fitting two silhouettes inside a rectangle does not ensure both faces are unobstructed.

A `contactSheet` accepts 1–8 columns, tile `width` from 128 to 720, up to 64 selected `frames`, and `labels` from `shot`, `frame`, `timecode`, `lens` or `index`. Set `overlays` to any of `safe`, `bounds`, `anchors` and `thirds`. Labels and overlays are drawn only on the sheet. The `tiles` index links each tile to a clean image and measurement.

## Render a master

The same source can be passed to the following operations. `PLAN` is the `id` that `film.plan` returns and `JOB` the `id` that `film.render` returns. Leave long jobs in the engine's queue and collect them with `job.wait`.

```sh
pe --session "$SID" film.plan --build "$BUILD" --recording "$RECORDING" --sequence arrival \
  --preset review --graph '{"id":"film-v1","stems":["music"]}' --outputs '["png","exr","wav"]' \
  --passes '["direct","indirect","depth","motion","objectId"]' --key arrival-plan
pe --session "$SID" film.render --plan "$PLAN" --key arrival-render
pe --session "$SID" job.wait --job "$JOB"
```

Each mutating request takes its own key. Reuse a key for an identical retry only. The returned plan identifies the sealed build, source revision, input take, renderer and mixer hashes, output selection, settings and comparison tolerances. Plans live in `.engine/films/film_<digest>/`. A preview cannot be promoted or counted as a completed master. A read-only build and a new camera revision can share the same take.

| Preset | Size | Temporal × spatial | GI warm-up draws | Rays | Shadow size |
| --- | --- | --- | --- | --- | --- |
| `preview` | 640 × 360 | 1 × 1 | 2 | 16 | 2048 |
| `review` | 1280 × 720 | 3 × 2 | 4 | 32 | 2048 |
| `master` | 3840 × 2160 | 8 × 4 | 8 | 96 | 4096 |

Override `width` and `height` with even dimensions from 64 × 64 to 3840 × 2160. Set `temporal` and `spatial` independently from 1 to 32, with at most 256 samples per exposure, `warmup` from 0 to 64, `rays` from 1 to 192, and `shadows` to 2048 or 4096. `tileSize` is a readback stripe height of 1–256 rows. A fast object leaves one faint copy per sample. In a test with bright balls, copies 3 pixels apart blended into a smooth blur and copies 12 pixels apart stayed visible. So an object that crosses 100 pixels while the shutter is open needs about 32 samples. The camera, GI, filters and full-resolution GPU attachments span the complete image. A smaller stripe does not make an oversized image fit device memory.

A film is drawn at the graphics tier of its project, or at Standard when the project names none. `profile` on `film.plan`, `film.preview` or `film.direct` asks for `standard`, `high` or `ultra`. Mobile and Compact have a smaller renderer that cannot film, so a project for one of them is filmed at Standard, and naming one is refused. The report and the manifest give the tier in `tier`.

Every view starts from a reconstructed replay and fresh GI state. `gpuSim` particles start afresh with it: every particle still alive is flown from its birth to that moment, so a frame rendered alone matches the same frame of the whole film. The detail level of each model is chosen anew for every exposure, without the margin that live play keeps against flicker. [Live cloth, hair, ribbons and droplets](#cloth-hair-ribbons-and-droplets) are simulated up to it, and so are [fire, splashes and foam](#fire-splashes-and-foam). Warm-up draws integrate the engine's dynamic irradiance field. A centered shutter samples motion within each exposure, and every sample has its own time in it, `temporal` × `spatial` in all. With `temporal: 1` all samples share one time, so nothing blurs. Stratified subpixel and lens samples default to a deterministic rotation tied to the take, shot and frame. Supply an explicit [sampling seed](#lock-camera-sampling-across-takes) to compare different recordings. Parallel pupil shifts preserve the focused plane. The worker accumulates radiance in floating point before display mapping. It does not consume real-time adaptive resolution, TAA or wall-clock animation state. The GI and shadow algorithms remain those of the WebGPU game renderer, but an exposure draws the [shadow map](local-shadows.md#shadow-atlas) of every lamp face that has changed, where live play draws only a few in one frame.

### Cloth, hair, ribbons and droplets

[Live cloth and hair](cloth.md), and the ribbons and `subEmitter` droplets of `gpuSim` particles, depend on where they have been. When a level has any of them, the worker simulates its way to each exposure one tick at a time, without drawing. It uses the poses, weather and camera that the shot has at each tick, and its first or last frame outside of it. There is nothing to switch on, and a level without any of them costs nothing extra.

- The way starts from rest 480 ticks (8 seconds) before the first tick that the shot shows, or where the level was entered if that is later. A shot longer than 1,800 ticks (30 seconds) starts over from rest every 1,800 ticks, again 480 ticks ahead and out of sight.
- The start depends on the shot and the frame alone. A frame rendered by itself, after a resume or within the whole film is therefore the same. Consecutive frames go on from each other, so only the first frame of a worker or a shot pays for the whole way.
- After 480 ticks a cape, a flag or long hair no longer shows how it started, unless its `damping` and `drag` are both 0. Tears in cloth that are older than the start are not there.
- Films simulate cloth and hair on the CPU and live play uses the GPU, except for cloth that can tear. Cloth and hair move the same in both.
- Droplets start where and when they do in live play, and scatter in other directions. Every picture of one moment shows the same ones, as long as the pool of an emitter is large enough for them.
- Particles collide with the scene and not with `depthBuffer`, whose picture would be that of another moment.
- `reports.<pass>.simulation` in `frames/<frame>.json` gives the `ticks` and `seconds` that a pass or the interface spent on the way. Visibility masks come first in a frame and are not counted.

### Fire, splashes and foam

[Detailed fluids](../plugins/fluids/DETAIL.md) and the sea of the [ocean plugin](../plugins/ocean/README.md) step part of their picture on the graphics card: flames, smoke and splashes, and foam, swash, wet sand, wakes and spray. A film steps them on its way to each exposure as well, by the same ticks, from the same start and with the same poses, weather and camera as [cloth](#cloth-hair-ribbons-and-droplets). A frame is the same by itself, after a resume or within the whole film. Other plugins show what the game's state says at a tick, or make their picture anew for each draw, and cost nothing extra.

- If the way starts where the level was entered, flames and foam closely follow a player that drew every tick. Further into a level a fire is developed too, but its flames have other shapes and heights, because small differences grow in a fire. Foam and wet sand older than 8 seconds are missing.
- The state before an exposure is held on the graphics card for its passes and for the next frame, 15 MiB for detailed fluids and 3 MiB for a sea. States from every 64 ticks also stay, for a shot that runs backwards, up to 128 MiB in all.
- Only the beauty and motion passes and the interface step them. The other passes do not show water or fire.
- [Stills and clips](#stills-and-clips) go the same way.
- Their ticks and seconds count in `reports.<pass>.simulation` too.

A compiled plugin with its own renderer takes part when it implements `keeps_history`, `resume` and `history` of `RenderPluginInstance`.

#### Stills and clips

`render.capture`, `render.sweep`, `view.capture`, `view.diagnose`, `gi.inspect` and `view.visibility` bring cloth, hair, ribbons, droplets, fire, splashes and foam to the tick of their picture in the same way, natively and in the browser. A still, the last frame of a clip and a film frame at one tick therefore show the same folds and the same flames, as long as the tick is at most 480 after the level was entered. Later than that the way of a clip starts 480 ticks before its first frame and that of a still 480 ticks before the still. Both show a developed fire, with other shapes in its flames, and cloth that differs by millimetres.

On the way nothing is drawn, and a project with none of these takes as long as before. With them a picture takes longer the later its tick, up to 480 ticks. On an Apple M2 Max that other programs kept busy, a still of the `campfire` preset took 4 s at tick 2 and 8 s at tick 300 with the native player, and 2 s and 6 s in the browser. A flag, twelve strands of hair and an emitter with ribbons and droplets took 0.5 s at tick 3 and 2 s at tick 300, natively and in the browser. The views of one still share the way of cloth, hair and particles. Fire, splashes and foam go the whole way again for another view. The next frame of a clip goes on from the last, and so does the next tick of one series in a sweep during the first 8 seconds of a level.

### Channels and sound

* `png/NNNNNN.png` contains 8-bit display RGB with the engine's bloom, film curve, vignette and sRGB transfer. `exr/NNNNNN.exr` contains unclipped scene-linear half RGBA in the sRGB/D65 primaries within half precision's finite range. The header includes frame number, frame rate, camera metadata and display exposure. Compression is lossless ZIP or PIZ.
* `passes/<name>/NNNNNN.exr` provides shutter- and pupil-integrated half RGB for `direct`, `indirect`, `specular`, `emission` and `atmosphere`. The first two isolate direct and bounced diffuse light before atmosphere. Surface lighting alone does not include sky, water, atmospheric transmittance or secondary screen effects.
* The dominant view at shutter center supplies `albedo` in linear half RGB, signed world `normal` in half XYZ, `depth` in float Z from the half-float camera raster, `motion` in half XY pixels since the previous frame, and `objectId` or `materialId` as integer ID channels. Positive X is right, positive Y is down. Motion resets at cuts. On current builds, [motion pairs](cinema-actors.md#reconstruct-the-prior-exposure) preserve camera and joint changes through holds, reverse playback and sparse extracts. Look up integer IDs in `ids.json`.
* `mix.wav` is 48 kHz, stereo, interleaved PCM16. WAV requires contiguous frame coverage. The game's own player mixes it offline, with the recordings, cues, sound graphs, score and ambient beds of the project. It follows the camera listener and bus tracks `gain.master`, `gain.music`, `gain.ambient`, `gain.effects`, `gain.dialogue` and `gain.ui`. Select any non-master bus in `graph.stems` for a separate WAV. A timeline or plan with the older bus names `sfx`, `ambience` and `voice` still works, and they mean `effects`, `ambient` and `dialogue`. Timeline `cues` accept `frame`, `cue`, `gain`, `pitch`, `bus`, optional world position `at`, `caption` and an optional integer `offsetSamples` within the frame. At 24 fps use 0–1999. At a fractional frame rate, subtract the two adjacent sample boundaries to find the exact duration of that frame. `mix.json` records scheduling, listener and event data. A cue that the project does not have stops the render and is named in the message. A film does not measure walls, as [Spatial audio](spatial-audio.md#film) describes. Audio timing and PCM lengths are checked before image work starts.
* Ambient and music beds swell with the game's `ui.tension` as they do in play, also across a cut or a jump in the take. They start at the level of the film's first tick. A film that starts in the middle of a swell therefore has the full level at once, and the same stretch of a longer film reaches it a moment later. The two are within 5% of the change after about a second.
* Continuous game sound graphs use the dominant listener during a dissolve. Across adjacent source intervals a running instance keeps playing. At a jump in the take, the mixer restores the active instance names, source ages, motion and parameter ramps from the recording. An earlier one-shot or a stopped graph stays silent. A muted window releases those game voices. Inspect `sourceElapsed` in `mix.json` for the 48 kHz sample offset of a restored voice. This uses the live player's late join. Sample readers and oscillators advance using the current parameter values. The normal entry fade plays and filters, noise and delays start fresh. Include preceding frames in the same shot and request a frame range if the exact history of those effects is needed.
* `frames/NNNNNN.json` binds the sample schedule, measured camera, pass reports and SHA-256 digests. `states.json` has the digest of every tick in the native replay. The browser compares those of the ticks that it draws. `manifest.json` binds receipts, timing, device capabilities, settings, channels, credits, contact sheet, measurements and audio. Estimates in the plan describe uncompressed sizes. Actual space and time depend on the scene and hardware.

### The player's interface

A film shows the scene alone. Set `interface` on `film.direct`, `film.plan` or `film.preview` to add the packaged interface, with captions, damage borders and fades. `"layer"` writes `interface/NNNNNN.png` beside the clean frames, as 16-bit RGBA with straight alpha. `"composite"` also lays that layer over the PNG beauty, and so over the contact sheet and encoded movie. OpenEXR and the other passes stay clean. A full-screen blackout drawn by the interface is part of the layer, so without this option a film shows the lit scene behind it.

The interface runs from tick 0, one frame per tick, and is drawn at the frame's own tick after color and shutter integration. It has no motion blur. Markers placed in the world follow the film's camera and hide behind its scene. Text or gauges that the game draws on scene surfaces are part of the scene. A recording holds game input and not menu choices, so the interface has the state it opens with.

`interface` also takes `{mode, phase, size, settings, viewport}`. `phase` is what `ui.game.phase` reports, `"playing"` by default. `size` is the window in CSS pixels. A 3840 × 2160 master with `size: [1920, 1080]` has the layout of a 1080p window at twice the pixel density. `settings` and `viewport` set what a player would, such as `{captions: false}`, or `{textScale: 1.5, contrast: true, reducedMotion: true}`.

### Inspect the mix

Use `film.audio` with a plan after its PCM receipt is committed. The operation checks both the WAV files and cue ledger before reading the samples. It works while image rendering is in progress. Choose a frame, frame list, range or shot and optionally a `stem` such as `effects`. The default stem is `master`.

```sh
pe --session "$SID" film.audio --plan "$PLAN" --shot rail --view cues --cue hoof --limit 8
```

The events are in `rows`, their number in `total` and the levels in `selection.pcm`.

* In `view: "frames"`, the default, rows follow the requested order, including repeats. Each row covers `[startSample, endSample)` and reports channel peaks, RMS, signed stereo correlation, the first nonzero peak position and counts of full-scale integer codes. Correlation is the normalized stereo dot product and is null for a silent channel. An integer code at the limit may have come from rounding. The mixer's `clipped` count measures actual over-range components before quantization across the complete file.
* In `view: "cues"`, rows follow trigger order. Each event appears once. `sample` locates the trigger in the film, `fileSample` in the selected WAV and `inFrame` within its frame. Each index counts stereo sample frames starting at zero. The trigger is the scheduled playback time. A recording may start with silence or a slow attack. The `cue` filter applies to event counts and cue rows. A stem selects the PCM being measured. All stems share the same event ledger.
* The summary includes each selected frame once. Use `offset` and `limit` for pages of up to 64 rows, or `limit: 0` for summary alone. `preRollCues` counts triggers before the WAV origin. Their tails may still be audible. For a contiguous extract the mixer reconstructs earlier playback, evaluates the next gain key, and ranks footstep voices across the complete final 100 ms window before trimming to the requested samples.

To check an event against its PCM window, ask for the `frame` of its row again without `view`. `startSample` plus the `inFrame` of the cue is its `sample`. `film.inspect` with the same `frame` and `channels: ["png"]` shows the corresponding PNG once available.

### Check a plan before starting or resuming

`film.preflight` is a read-only check on a saved plan. Ask for a summary before scheduling a long job. In a script, a full UHD scan can exceed the time budget of the script host. Use a smaller frame selection there or invoke the operation from CLI or MCP.

```sh
pe --session "$SID" film.preflight --plan "$PLAN" --verify true --probe true --limit 0
```

If `queueEligible` is false, read `blockers`, `queue` and `dependencies`. If `images.firstIncompleteFrame` is null and `audio` is committed or not requested, `film.verify` tells whether the film is complete. Otherwise render what is missing:

```sh
pe --session "$SID" film.resume --plan "$PLAN" --key arrival-resume
```

* `compatible` covers the engine version, sealed build, distribution flags on the pinned build revision, authoritative replay and exact renderer and mixer fingerprints. Check `blockers` and `dependencies` for a changed runtime, unavailable build or failed replay. Existing images remain readable when a runtime change prevents new renders.
* `queueEligible` also requires a master plan, no active job on that plan and a free job slot for the caller. See `queue.planBusy` and `queue.atCapacity`. This is a snapshot. The queue reserves a slot on submission, and the worker rechecks the pinned inputs.
* A default scan checks sealed frame receipts and image sizes. Set `verify: true` to read image SHA-256 hashes and reconstruct pass schedules against the replay. If the take is unavailable, `images.schedulesChecked` is false. Audio checks include media hashes and, when available, the replay's mix inputs. `hasManifest` reports presence only. Run `film.verify` for a delivery decision.
* Set `probe: true` for an actual offscreen WebGPU launch at the plan's resolution, geometry residency and a comparison of the end of the take in the native and the WebAssembly game. A dependency failure skips launch. A successful probe returns `probe.state` of `attested` and the device report. It creates no frames or new mix. The result does not reserve GPU memory or disk space.
* The image inventory accepts a single frame, explicit frame list, range with optional stride, or shot. Rows preserve request order and repeats. Counts cover distinct selected frames. Use `offset` and `limit` up to 128 rows or `limit: 0` for totals. `candidateBytes` covers selected pass and mask files. `estimate` still describes the whole plan. `passesToRender` counts missing or invalid image passes. Review masks and audio have separate fields.
* `retained` covers complete passes from prior frame receipts. `staged` covers passes saved before frame publication. A beauty pass can produce both PNG and EXR. A missing or damaged output invalidates that pass. A staged pass is never counted as a delivered frame.

### Resume and verify

Use `job.status` or `job.wait` with the job ID. After interruption or a space failure, retain the plan directory and call `film.resume` with the plan ID and a fresh request key. The engine replays and verifies the take, validates checksums and sample schedules, skips intact outputs and repairs the missing passes. A committed PCM mix with matching input identity and checksums is reused. This avoids tiny platform-dependent rounding changes from an unnecessary second Web Audio evaluation. If the build or renderer changed, restore the pinned runtime or make another plan.

During a job, `progress` includes `phase`, frame number, pass name, zero-based pass index, sample count and completed frame and pass counts. A failed film job preserves its latest status under `error.lastProgress` when available. Use `job.cancel` to stop work. An in-flight draw may finish before the worker observes cancellation. The engine writes one pass while the next is drawn, so `frame` can be ahead of the completed count, and a film that stops still commits the frame it has drawn.

After each complete pass the worker atomically writes a private checkpoint at `pending/NNNNNN.json`. Its digest binds the plan, frame, previous frame receipt for that number, saved sample and pass set. Resume rejects a stale checkpoint, rechecks every candidate image hash and regenerates any pass whose sample schedule changed. A new frame appears in `frames/` after all its passes succeed. The result's `recoveredPasses` count is the subset of `reusedPasses` salvaged from interrupted frames. `reusedPasses + renderedPasses` equals `passesProcessed`. Checkpoint metadata is disposable after commit.

Use `film.replay` with `plan` to run the original sealed game headlessly from its recorded commands. This path does not evaluate cameras, launch a browser or render images. It compares the digest of every tick, including the initial state, against `states.json`. It also checks the input recording and complete event hash. A mismatch reports its first tick and both digests. `matchesPlan` checks the headless result against the intended recording. `matchesLedger` checks the stored tick, event and [level visit ledger](cinema-levels.md#auditing-the-level-history). Before a worker writes that ledger the latter is null. Set `offset` to the first tick to inspect and `limit` to a page size from 0 to 256. Every invocation still validates the entire take. Use `film.verify` for file integrity.

Use `film.schedule` with `plan`, `frame` and an optional `channel` to reconstruct the exact GPU command digest. The result includes shutter weights, lens offsets, subframe take times, cut resets, previous motion pose and whether the receipt agrees. `offset` and `limit` page through the samples, up to 64 at a time. No GPU work is submitted.

Before committing a new cut, use `film.diff` with an original `left` plan and proposed `right` plan. It returns half-open replacement ranges by pass, changed global settings, mix and stem invalidations, and whether delivery depends on an affected output. `replaceMovie: null` means a movie is unavailable or a partial selection cannot establish that the whole movie is still valid. Compare smaller selections if the target exceeds 1,024 frames or 131,072 combined samples. The result describes planned dependencies. Use the file verifier for actual file integrity.

Use `film.metrics` for a fast scan of frame receipts during or after the job. It works without a GPU. For example, to find large changes in exposure-adjusted luminance and chart probe coverage over a shot, run this command.

```sh
pe --session "$SID" film.metrics --plan "$PLAN" --shot wide --limit 16 \
  --fields '["luminance","lightChangeStops","indirect","/reports/beauty/irradiance/resolved/valid"]' \
  --test '{"field":"lightChangeStops","op":"gt","value":0.25}'
```

Each metric reports the sample count, first and last values, extrema with frame numbers, mean and missing count. `uncommitted` and `invalid` count unavailable receipts separately. An absent measurement is null. Measured zero remains zero. Fields may be JSON pointers to numeric or Boolean values in a receipt, where false and true measure as 0 and 1. The defaults include byte counts, sample count, clipping, exposure, mean linear luminance after exposure, peak linear RGB before exposure and mean irradiance before and after GI integration. `lightChangeStops` and `exposureChangeStops` are absolute changes in stops. They require positive values on consecutive selected frames and reset across cuts or gaps.

For a subject, pass its stable binding name in `subject`. The engine looks up that name on each frame, so reordering actors across cuts does not change which actor you measure. Use `shot` to select an entire shot. For selected frames, use `viewShot` to choose one contributing camera through a dissolve. Otherwise the camera with the greatest weight is selected, with a tie going to the incoming shot. A shot that is inactive at a requested frame returns `inactiveShot`. A binding absent from a camera's measurements returns `notSampled`. Neither yields a numeric value.

With `subject`, the default fields are `anchorX`, `anchorY`, `anchorDistancePx`, `motionPxPerSecond`, `headroom`, `minimumSafeMargin`, `occupiedFraction`, `depthMeters`, `focusErrorMeters`, `absoluteFocusErrorMeters`, `visibleFraction`, `visiblePixels` and `isolatedPixels`. For a plan with `depthOfField`, request `defocusPx`, `boundsDefocusPx` or `minimumFNumber` explicitly. Motion is the magnitude of the measured two-dimensional velocity. The three visibility fields need a preview that rendered masks. For example, to locate intervals with less than half of one rider's silhouette visible in a two-subject preview, use this call.

```sh
pe --session "$SID" film.metrics --plan "$PREVIEW" --subject oak-rider --shot rail \
  --fields '["visibleFraction","minimumSafeMargin","absoluteFocusErrorMeters"]' \
  --test '{"field":"visibleFraction","op":"lt","value":0.5}'
```

A test accepts `lt`, `le`, `gt`, `ge`, `eq` or `ne`. `matches.ranges` lists the first 128 half-open intervals where the test passed, with `more` if truncated. Statistics count each distinct frame once in time order. Paged rows preserve the request order and duplicates. Use the returned `next` as `offset` or set `limit: 0` for the summary alone. Receipt scans check metadata. Use `film.verify` to detect deleted or changed media.

Run [cinema-monitor.venom](../examples/programs/cinema-monitor.venom) with `{"plan":"film_..."}`. It returns the first, lowest, highest and last frame of one signal, `lightChangeStops` unless `field` names another. With a `subject` it is `visibleFraction`. `shot`, `viewShot`, `range` and `frames` choose the frames. `"images":true` adds an inspection sheet of these frames, and for a change also of the frame before each one.

Run `film.verify` with `plan`. Its counts and issues are meaningful for partial runs too. By default it checks up to three frames in parallel and reports issues in frame order. Use the host variable `ENGINE_CINEMA_VERIFY_THREADS` from 1 through 8 to set a different cap. A single frame can never start more than one checker. Then inspect committed files using `film.inspect` with `plan`, a selection of up to 64 frames, optional `channels` and `tileWidth`. Choose `png`, `beauty` or a pass name. The tool reads back actual files and validates channel storage, extent and color metadata. It emits a contact sheet and per-channel statistics, including linear luminance, extrema, coverage and integer ID counts where applicable. Use smaller groups when a sheet would exceed 8192 pixels per side or 16 megapixels.

Use `film.compare` with `left`, `right`, the common frame selection and `mode: "pose"` to compare replay, cut, camera, crop and clock across resolutions. In `mode: "pixels"`, both plans must also agree on rendering configuration, GI budget and per-pass sample schedules. Identical file digests establish exact equality. Set `decode: true` to force pixel comparison even then. The default profile permits mean absolute display error up to 0.75 code values, 99th-percentile error up to 3 and linear RGB RMSE up to 0.0025. Geometry diagnostics, semantic IDs and alpha are exact. Record browser and device alongside results. Browser adapter fields can be anonymized and GPU identity across machines is not guaranteed.

When both plans have PNG frames of the same aspect ratio, add `sheet: true` to `film.compare` and choose a `tileWidth`. A pose comparison puts both images side by side. Pixel mode also shows the largest per-channel difference in each reduced pixel, multiplied by eight. Numeric tolerances always apply to the full images.

### Lock camera sampling across takes

Use `samplingSeed` on `film.plan`, `film.preview` or `film.direct`. Choose an integer from 0 through 4,294,967,295. Zero is a valid lock. Omitting the field retains the recording-integrity key of existing plans. A preview promotion inherits its seed and rejects a conflicting value.

To see that two recordings of one build get the same sampling, plan both with one seed and compare their schedules. `FIRST` and `SECOND` are two recordings from `run.recording`, and `PLAN` is the `id` of one plan. This does not start a renderer.

```sh
pe --session "$SID" film.plan --build "$BUILD" --recording "$FIRST" --sequence arrival \
  --preset preview --temporal 3 --spatial 1 --sampling-seed 0 --key seed-first
pe --session "$SID" film.plan --build "$BUILD" --recording "$SECOND" --sequence arrival \
  --preset preview --temporal 3 --spatial 1 --sampling-seed 0 --key seed-second
pe --session "$SID" film.schedule --plan "$PLAN" --frame 3 --limit 1
```

With an explicit seed the rotation depends on the seed, shot ID and absolute destination frame. A different command label, idle suffix, package lock or transfer stripe cannot change that pattern. The four digit-reversed sequences use bases 2 and 3 for the image plane and 5 and 7 for the pupil. The shutter time, weights and simulation seed do not change. At one total sample the camera stays centered. A geometric pass such as depth uses the dominant central view independently of jitter.

The plan, preflight, schedule, manifest and verification expose `samplingSeed` and `sampling.mode`. In a signed explicit frame, `sample.sampling.views` lists each shot and resolved rotation. The numeric `seed` on a shutter sample is this derived value. Take integrity, replay hashes, build and command receipts stay attached to their respective plans. Two different takes may have identical sampled cameras and pixels while `film.compare.sameTake` and its strict top-level `match` remain false. Use `rows[].channels.png.sameSchedule` and `equalPixels` to inspect the camera and image comparisons separately.

The 189 sampling check used a static striped scene with a future command renamed from `shotA` to `shotB`. With seed zero, all three subframe cameras and all 122,880 decoded RGB values matched across a queued render and a separate preview. Extending the recording by one idle tick also retained the same schedule. Changing only the seed moved image edges by subpixel amounts. The largest RGB8 difference was 124 levels and depth stayed identical. The two takes retained distinct provenance. CLI, MCP and a script all exercised the lock.

The backward-compatibility check used the 189 host on five plans created by host 187 without `samplingSeed`. All 203 checked files and 18 sampled channel schedules matched their receipts. Recreating a 13-frame plan with the original player and inputs yielded the same plan ID byte for byte.

## Optional movie delivery

Use `film.encode` with `plan`, `format` and a fresh `requestKey`. A movie requires contiguous PNG coverage. The engine verifies the master first, writes a temporary movie, decodes the result and checks frame count, duration and any audio before publishing `delivery.mp4` or `delivery.webm`.

Set both `width` and `height` for an additional smaller viewing copy such as `delivery-1280x720.webm`. Use even dimensions of at least 64 and preserve the master aspect ratio. The encoder downsamples the verified PNG sequence without rerendering the scene. The full-size movie and PCM remain available.

The built-in WebCodecs and AVFoundation adapters compare an 8 × 6 grid of RGB means against the source at up to 12 points across the movie. The delivery receipt reports these samples in `gridChecks` and the largest mean error in `maxGridError8`. The browser seeks the muxed WebM for this comparison and decodes every encoded video packet for the frame count. AVFoundation decodes the completed MP4.

The delivery receipt records decoder delay handling. With audio it also contains `waveform`, a comparison of the decoded stereo signal against the PCM master. The worker selects up to 12 high-energy windows across the take and estimates delay by normalized cross-correlation. Positive offsets mean the delivered sound occurs later. Inspect the anchors, measured correlation, search radius and offset in samples. A quiet or repetitive signal can make the offset ambiguous. A missing track, a failed duration check or a clear timing shift exceeding one frame rejects delivery.

* WebM defaults to the local WebCodecs adapter with VP9 and Opus. The adapter decodes one local image URL at a time and releases the source after each frame. The receipt reports `pngFrames` and `pngBytes` so a long take can be checked for complete source coverage.
* On macOS, MP4 defaults to AVFoundation with H.264 and AAC when no alternative FFmpeg path is configured. This adapter requires the Swift command-line tool and access to the system codecs.
* `adapter: "ffmpeg"` uses an optional local FFmpeg and ffprobe installation, and MP4 defaults to it on Windows and Linux. The engine finds both programs on `PATH`, or in `ENGINE_FFMPEG` and `ENGINE_FFPROBE` when the host operator sets them. An engine that was running before FFmpeg was installed keeps its old `PATH` until it restarts. The adapter checks encoders before use. No project script supplies shell flags.
* `tests/e2e/film_delivery.py` delivers a short film with sound as MP4 and WebM through FFmpeg.
* `tests/e2e/whole_film.py` films a flash and a click of the same tick and measures how far apart they are in the movies. It also compares colors, the interface and the seams of a film made in pieces, and cancels films halfway.
* On Windows, a program that shows a movie can keep it from being replaced. `film.encode` then says so before it encodes.
* Encoder absence leaves the frame and audio sequences available for inspection and delivery. A movie is an additional file. It is never the replay source.

## Local review page

Run `node tests/plugins/cinema-review.mjs "$PROJECT" "$PLAN"` after generating a preview or master. Open the printed HTML file locally. It uses relative links to files beside the source project. It does not copy or upload footage. The page checks the frame receipt digests, original mix and any encoded movies. Run `film.verify` for the complete media check.

Use the shot names, sequence markers, arrow keys or transport buttons to select frames. Choose **Source PNG** to inspect the exact original image behind a movie frame. Select a point on the charts to see the exposure-adjusted linear luminance, mean irradiance and peak audio level. Each chart uses the ordered set of rendered frames. Gaps and cuts break the light and irradiance curves. A focus target and error appear where the sequence supplies a measurement. Links open the selected frame receipt, image and EXR passes.

The original mix section shows the current frame's first and last absolute sample and peak levels for the left and right channels. Filter the scheduled cues by name. **Previous** and **Next** jump to their frames and cue the WAV to the exact event time, including multiple triggers on one frame. The number in parentheses is the offset from the start of that frame. **Cue WAV to frame** moves back to its first sample. The browser audio controls play the original mix separately from movie playback.

Use **Framing guides** to see the chosen subject's projected bounds and anchor in gold, the requested safe rectangle in dashed white and the measured visible rectangle in teal when available. The anchor trail covers up to half a second of consecutive samples. It restarts on a cut, missing subject, camera change or gap. The accompanying measurements use pixels in the original frame and show motion per second and the smallest signed margin inside the safe rectangle.

A preview with masks adds a subject selector, a chart of visible area and a jump to the minimum measured fraction. On the source image, teal marks the visible part of the selected silhouette and red marks the hidden part. Clear **Overlay** for the unmodified image. **Mask** opens the original two-channel mask image. During a dissolve the overlay follows the contributing view with the greater weight.

Pass a third argument for an explicit HTML output path. A fourth argument can supply a complete acceptance report. Its comparison sheets and isolated frames appear beside the contact sheet. The report also links separate local pages for the two-subject rail and deliberate obstruction when it includes those preview plans. Regenerate the page after rendering or adding a viewing copy.

Look at the resulting page in a browser: each movie, frame navigation, the WAV cue positions, the mask overlays, the links, and both desktop and phone layouts.

## Worker operation and tests

The worker requires Node.js, Playwright and a Chromium build with WebGPU. The private browser origin serves a fixed runtime and allowlisted sealed resources on loopback. The browser's proxy is that same server, which refuses every other address, so nothing in the page, a worker or a popup reaches the network or another local port. A host can select an older compatible offline player with `ENGINE_CINEMA_CLIENT`. Its JavaScript and WebAssembly hashes are pinned. Repeated GPU readback requests can otherwise accumulate in a browser automation session. The native worker rotates the browser after a readback budget, only between complete operations, and rechecks the end of the take and the device. If the game needs at most 2 GiB on the graphics card, the next browser opens beside the last frames of the one at work. `ENGINE_CINEMA_BROWSER_MIB` defaults to 2048 MiB and accepts 1–4096. This transfer budget excludes Chromium, GPU allocations and native working memory.

The frames of a film with `pathTrace` come from the native authoring player instead, with the same requests, schedule and checks and without a browser ([path-tracer.md](path-tracer.md)). The browser starts for such a film only when it has sound, subject masks or an interface. The manifest's `device` then describes the player, and `helperDevice` the browser. `ENGINE_CINEMA_RESERVE_GIB` and `ENGINE_CINEMA_DELAY_MS` hold for both.

The browser opens and loads the build while the native engine still checks the take. It goes on from the checkpoints of the native planner, described below, instead of replaying the take. Before the first exposure it goes on from the last one and compares the end of the take, its digest and its inputs with the native plan. For a sample far from the last one it goes on from the checkpoint before its tick. It compares the digest of the tick of every sample before it draws, once for samples in a row that share a tick. On the [way there](#cloth-hair-ribbons-and-droplets) it compares one tick in 64, because the digest of a large game takes several times as long as its tick. If one differs, it replays the take and goes that way again. Only [the interface](#the-players-interface) still goes through every tick, because it starts at tick 0. A take without checkpoints is replayed and compared from tick zero, tick by tick, before the first exposure. So is one whose checkpoint does not lead to the digest in the plan. The worker then sends progress every 120 verified ticks and at the end.

The 30-minute inactivity timeout restarts only when the caller receives a later tick with the matching native digest. After the start it restarts when a sample, texture tile, tick of a simulation on the graphics card, written block or stretch of the sound mix is finished, so a slow frame or a long mix has no limit of its own. A worker that stalls still times out. Cancellation is checked while waiting and on progress. Each replacement browser goes through the same start again.

The native planner replays a take only once. It writes a checkpoint every 120 ticks to `.engine/takes`. The next plan, sample, check or job on the same take reads them and replays only the stretches that its shots show, and the ticks after the last checkpoint. This also holds for a changed sequence. If a later input changes, the replay starts at the last checkpoint before it.

A checkpoint belongs to one build of the engine, one version of the game, one seed and seat, and the inputs up to its tick. After a change to any of these, the take is replayed from tick zero. The plan and the film are the same with and without checkpoints, and a damaged file counts as missing. The folder holds at most 256 MiB, and what was used longest ago goes first. A take whose states need more than 192 MiB keeps every second one, or every fourth and so on. You can delete it at any time. `film.replay` never reads it.

Set a local free-space reserve in whole GiB with `ENGINE_CINEMA_RESERVE_GIB`, default 1. At UHD keep additional room for the readback buffer, temporary writes and platform swap. For timing tests `ENGINE_CINEMA_DELAY_MS` can add up to 250 milliseconds per sample without changing frame times. Resolution, geometry, take length, GPU limits and readback all affect throughput.

For a short check, run [cinema-check.venom](../examples/programs/cinema-check.venom) through `script.run` in a session on `examples/periastron`. It validates a four-frame timeline at a rational frame rate, samples its cameras on the CPU and compares a frame before and after a jump. `{"preview":true}` renders the frames as well.

An interruption test, since removed, cancelled a private four-frame job during the third pass, checked its first two staged passes through MCP and damaged one staged image without changing its size. Resume kept the intact beauty files and PCM without rewriting them, and a changed renderer was identified before launch.

The Four Banners project of this film is not in the repository. The [example programs](#example-programs) show the same steps on a small stage.

The master is resource intensive. At 3840 × 2160 it renders 576 full frames, each with 32 subframe samples per integrated pass, plus independent frames for comparison. Budget hours of GPU time and tens of GiB of free storage in addition to the worker reserve and system swap.

## G11 acceptance record

**Verified locally on December 16, 2026.** The Four Banners film *Under the Arch* used build `7370824ac42db53b494e`, revision `r_f6ca2c8d2c33ba65133a3860a41e3185`, sequence `valley`, take `oak-run`, worker `0.1.0-film-v1.4` and Chromium 147.0.7727.15 through WebGPU. The browser reported an anonymized adapter.

| Check | Observed result |
| --- | --- |
| Direction | The authoring programs ran through the public CLI. The MCP retry returned the original job and receipt. Two evaluations of frame 364 around a seek to frame 143 returned the same pose. All eight preview samples matched the master's pose and clock, including both sides of each cut. The preview queued zero master jobs. |
| Separate camera revision | Both riders fit the requested 5% safe rectangle at 50 mm for all 192 frames at 640 × 360. Constraining the rail produced 192 infeasible frames. The worker decoded 400 paired masks. A green standard reduced the companion's visible silhouette to 11.6% at frame 185. Framing alone does not guarantee visibility. |
| Deliberate obstruction | The masks showed that `tree_8` obscured part or all of the rider in 336, 347). It was the dominant occluder in [336, 346). A separate camera collision test reported contact with the arch proxy near frame 336.35. The final master used the original camera revision. |
| Images | 576 PNGs at 3840 × 2160 and 24 fps. Each frame also has linear half-float beauty, direct and indirect EXRs. The two diffuse passes precede atmospheric and display effects. The verifier checked 2,889 files totaling 48,153,069,925 bytes. |
| Sampling | Each integrated pass used 8 temporal × 4 spatial samples and 8 warm-up draws. The job recorded 55,296 integrated samples and 13,824 warm-up draws, with 96 GI rays per probe and 4096-pixel shadows. |
| World and tracking | All 1,441 states including tick zero agreed with the headless take. The roster retained 200 people, 40 horses and eight siege models. The 85 mm shot reached the tracked rider at frame 364 with zero measured focus error. |
| Sound | The 48 kHz stereo WAV contains 1,152,000 sample frames. All 279 cues landed at their scheduled samples, including 276 hoofbeats. No sample clipped. A separate render of frame 364 matched the full mix in all 4,000 PCM values. |
| Recovery | After frame 351, the test withheld the indirect EXR for frame 144. Verification correctly found 351 intact frames. Resume retained them, repaired the one pass, rendered the outstanding range and reused the original audio and event ledgers. The repaired file changed checksum. Its linear RMSE was 0.0000032743 against a 0.0025 limit. Earlier controlled stops after 91 and 111 frames allowed browser recycling and a mix checkpoint. |
| Independent renders | Frames 144, 364 and 480 matched camera and sample schedules with 53-row readback stripes in place of 128 and a 17 ms delay per sample. Across all three, maximum linear RMSE was 0.0000510. The largest mean display error was 0.0019443 on an 8-bit scale. The 99th percentile was zero, with individual differences up to 67 codes. |
| Delivery | AVFoundation produced an H.264/AAC UHD MP4. WebCodecs read all 5,911,419,468 source PNG bytes and produced a VP9/Opus 1280 × 720 WebM. Both decoded to 576 frames and 1,152,000 stereo sample frames over 24 seconds. Each passed 12 color checks and showed zero measured waveform offset. With FFmpeg and ffprobe unavailable, the worker reopened frame 364 and verified the complete master again. |
| Review | Chromium played both movies and exercised source images, framing guides, mask overlays, WAV cue seeking, chart navigation, and local links at viewport widths of 1320 and 390 pixels. A later compatible WebGPU player matched camera and take at the eight preview samples. The full pixel checks apply only to the pinned worker. |

### Locate or regenerate the local review

All paths below start in the engine directory.

* The recorded local page is `target/cinema-build/test/review-arch.html`. Open it beside the original project to review both movies, the mix, the two camera revisions, comparison sheets and every frame receipt.
* The film directory is `examples/four-banners/.engine/films/film_0ebeb2a98d03d379895faaef35c1ac2a489896ddff298f4153c25bb1d34c8669/`. It contains `manifest.json`, `plan.json`, `contact.png`, `delivery.mp4`, `delivery-1280x720.webm`, `mix.wav`, `mix.json`, `states.json`, `frames/`, `png/`, `exr/`, `passes/` and `inspections/`.
* Keep the associated preview and comparison directories under the project's `.engine/films/` when moving the full archive. The 44.85 GiB master and both movies remain in the local project.

The recorded results and their checks have since left the repository. The complete media hash check is `film.verify`.

To rebuild the local page after moving the project or clearing the build cache, run the following from the engine directory. This reads the archived project without a simulation worker or an encoder.

```sh
node tests/plugins/cinema-review.mjs examples/four-banners "$PLAN"
```

A new engine, player, camera or build changes the plan fingerprint. Compare the resulting metrics under the declared rendering and timing conditions.

### Reopen an existing production

Repeat audits used three subsequent CLI builds against the original production. They verified the same 3,747 files totaling 48,259,739,879 bytes across four plans and independently replayed all 1,441 authoritative states with zero differences. The master accounted for 2,889 files. The other plans supplied the 192-frame two-rider rail, 16-frame obstruction test and eight cut samples. The audit decoded 400 paired masks again. Both riders met the 5% framing margin, all 192 constrained frames reported an infeasible fit, and the shot comparison matched all eight original poses. It also checked 154 timed hoof cues in the rail, played both original viewing copies and checked the 25 local review links.

The original private job records show interruptions after 91, 111 and 352 complete frames. The last resume retained 351 frames and the existing audio. It generated 225 frames and 673 passes including the single withheld indirect pass. A separate four-frame Periastron test exercised current queue, repair, CLI, MCP, scripts, MP4 and WebM delivery without changing the original UHD frames. Each movie decoded to four frames and 8,008 stereo sample frames.

The audit script has since been removed. A verified archive remains readable when its original worker is unavailable. Repairing missing media still requires the matching renderer and mixer fingerprints.

### Pass-level repair on a later worker

A later release host ran the interruption test on a Periastron build. The GPU probe attested 12 simulation states. The job stopped while rendering indirect light on frame zero. MCP saw two staged passes and zero committed frames. A one-byte change to the direct pass left its size intact. The SHA-256 scan identified the changed file. A script called `film.preflight` and `film.resume` in one program. The worker reused the beauty pass and all 8,008 PCM sample frames, rendered the remaining 15 passes and verified all four frames. A separate render with a different stripe height matched the decoded PNG, linear beauty and direct pixels exactly on that device.

The same host sampled the archived Four Banners frames `[364, 143, 364]`. It checked all six distinct pass schedules, 185,925,307 image bytes, 1,441 replay states and the original mix. The preflight identified changed worker files and marked the plan ineligible for repair with the new runtime. It left the original manifest untouched. This compatibility check used no GPU worker for the archive.
