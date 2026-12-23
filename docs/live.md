# Inspect a running game

`runtime.open` starts a development browser on a sealed build. The host connects a private, local inspector to that game’s page and its actual worker. It verifies the original scripts and appends inspection hooks in memory for that browser only. The simulation and renderer use the same Wasm module as the static export. `runtime.list` discovers still-running instances in the project owned by the current actor. Use `runtime.attach` to join one. Opening another instance or playing a route starts a different world.

The development observer binds to the worker’s own `player.js` module, even when the renderer starts through a dynamic import. It uses the same game and renderer instances for the full attachment lifetime. The loader regression test checks static and dynamic imports with both renderers. The standalone check independently launches the export and checks that the development controls are absent.

The default attachment is read-only. A host created with `controls:true` also accepts a separate `access:"control"` attachment if the caller has the execute grant. Reads, control requests and direct interventions are distinct. `runtime.input` logs actions with receipts. Only use ordinary key or pointer actions to show what a player can do. A direct node activation, viewport override or injected screen is an experiment. `runtime.detach` releases that attachment and its watches. The game continues. `runtime.close` ends the instance and all its attachments. A hidden idle host expires after 30 minutes by default. Set `idleMs` from 60,000 to 86,400,000 on open.

Set `profile` on `runtime.open` to `standard` or `compact` to select a starting renderer profile independently of viewport dimensions. The host sets preferences in an isolated browser context. With no override the game chooses. Confirm `renderer.profile` on the actual frame. Live config/input updates carry separate build and revision fields on the frame stamp.

## Follow an instance

Open the browser once if no instance exists. Use a unique request key for each call that needs one. Retrying the same command with the original arguments and key returns the existing receipt.

```sh
./engine --session SESSION runtime.list
./engine --session SESSION runtime.open --build BUILD --key open-1 --controls
./engine --session SESSION runtime.attach --instance INSTANCE --key view-1
./engine --session SESSION runtime.query --attachment ATTACHMENT --parts '["camera","gameplay","passes"]'
./engine --session SESSION runtime.ui --attachment ATTACHMENT --details
./engine --session SESSION runtime.subscribe --attachment ATTACHMENT --profile --key subs-1
./engine --session SESSION runtime.poll --attachment ATTACHMENT --mode frames --limit 10
./engine --session SESSION runtime.capture --attachment ATTACHMENT --key image-1
./engine --session SESSION runtime.detach --attachment ATTACHMENT --key leave-1
./engine --session SESSION runtime.attach --instance INSTANCE --key view-2
```

Substitute values from the JSON responses. Use `--visible` on open if a person wants to play. The same operations are available through MCP with the runtime domain loaded, or through `call` inside a Psychoscript authoring program.

```js
const {instance,entity}=ctx.input
const k=ctx.task
const {attachment}=await call("runtime.attach",{instance,requestKey:k+"/attach"})
try {
  const watch=await call("runtime.subscribe",{
    attachment,entities:[entity],motion:true,coverage:true,profile:true,requestKey:k+"/watch"
  })
  const frames=await call("runtime.poll",{
    attachment,mode:"frames",after:watch.status.frame,limit:4,timeoutMs:500
  })
  const now=await call("runtime.query",{attachment,entity})
  return {build:now.build,instance:now.instance,stamp:now.stamp,
    actor:now.entities.rows[0],frames:frames.rows,next:frames.next,gap:frames.gap}
} finally {
  await call("runtime.detach",{attachment,requestKey:k+"/detach"})
}
```

In a portable player, inspect `input.cursor` to distinguish the requested policy, browser support and actual pointer lock. The input stream includes `pointerlockchange` and locked mouse movement deltas grouped by submission. Each relative motion row has `dx`, `dy`, `samples` and arrival times. In the frame stream, `input` still reports held levels. `pulse.tick` and `pulse.values` identify a one-step action such as a look displacement even if several simulation ticks committed before the same rendered frame. Correlate `inputCursor` and the input serial with `presentedBy`. An input that arrived without a committed step can still be pending.

A poll may return fewer than four rows. Use its `next` cursor on the next call. Cursors belong to separate streams of `frames`, `events` and `inputs`. A gap indicates lost history. Keep the attachment for continuous monitoring. Polling never advances the simulation on behalf of the caller. A live game may advance independently. Keep watch sets small. A running instance can follow up to 16 specific entities. The page keeps at most 720 frames, 512 inputs and 1,024 events.

## Read the observations

- Pair `instance` and `build` with `stamp` and `presentation`. A committed simulation tick, the interpolation between ticks, a submitted GPU frame and the browser's next rendering opportunity are separate observations. A superseded frame may never have been visible. Browser APIs here cannot verify physical scanout.
- `runtime.query` accepts a `parts` array containing `entities`, `groups`, `physics`, `gameplay`, `events`, `camera`, `input`, `ui`, `audio`, `lights`, `renderer`, `passes` and `memory`. Use `start` and `limit` for pages. Numeric zero is a valid sample. An unavailable measurement has a reason or an absent reading. Timestamp results can arrive after their frame.
- `runtime.capture` retains the drawn image as a private artifact. Read `artifact.id` with `artifact.read` in chunks. For a fixed replay camera, overlays, isolations and depth buffers see [visual diagnostics](visual-diagnostics.md). These inspections have different identities from a live presentation.
- `runtime.feel` uses a motion and coverage subscription. Follow an entity through key press, first accepted tick, acceleration, braking, rest, pose transitions, visibility and camera obstruction. Sound scheduling is observable without recording physical speaker output.
- `runtime.window` and `runtime.trace` take a tick-independent frame range or a spike name, center and radius. Pin the same range for later pages. [Performance observations](profiling.md) include render-pass and simulation timings. Browser and GPU clocks are distinct.
- `runtime.ui` returns the engine interface tree. `ui.reload` requires compatible state and a control attachment. The running interface survives a rejected edit. See [portable UI](portable-ui.md).

## Inspect the sun shadow cache

In a spatial game launched with `pe play --edit`, press **F1** and choose **Sun cache**. The panel shows estimated GPU memory, the number and names of cached layers, reuse and eviction counters, and separate near and far GPU times when timestamps are available. Enable **Show in play** to keep a compact readout when you resume. Choose **Auto**, **Off** or a fixed MiB limit to compare settings. The browser saves the choice for this origin. Select Auto to restore adaptive allocation. The overlay is development-only.

See [Budget the sun shadow cache](profiling.md#budget-the-sun-shadow-cache) for the renderer options, memory estimates and counter definitions.

## Check light before display processing

Pass `hdrPoints` to `runtime.query` or `runtime.capture`. Provide 1–128 normalized `[u,v]` positions from the upper left of the canvas. Each requested texel is copied from the same frame’s HDR history after temporal resolution. The async readback owns its staging buffer so subsequent frames can run. A previous build or a planar renderer can return `hdr.unavailable`. Check the result before comparing samples.

```js
const r = await call("runtime.capture", {
  attachment: ctx.input.attachment, parts: ["renderer","camera"],
  hdrPoints: [[0.25,0.5],[0.5,0.5],[0.75,0.5]], requestKey: ctx.task+"/light"
})
const h = r.hdr
if (h.unavailable) return h
if (h.gpuFrame !== r.stamp.gpuFrame) throw Error("Frame mismatch")
const query = {samples:h.samples, exposure:h.exposure, grade:h.grade,
               height:h.height, fov:h.fov}
if (h.optics) query.optics = h.optics
const display = await call("grade.inspect", query)
return {frame:r.stamp, image:r.artifact, samples:h.samples, display}
```

The [display prediction](grading.md) takes one scene-linear value at a time. A screen capture can also include glow, focus blur, sharpening, dither and the interface. Compare the samples against regions that avoid these effects or measure with the effects disabled. GPU readback has a cost. The submission copies eight bytes per location, including the depth channel.

## Measure a draw on the presented frame

An attachment with read access can request one installed plugin draw on the next observation. Use the plugin and pass IDs from the build. This example uses the overlapping layer fixture.

```js
const sample = await call("runtime.capture", {
  attachment: ctx.input.attachment,
  parts: ["renderer", "passes"],
  measureDraw: {plugin: "resonance", pass: "layers"},
  hdrPoints: [[0.5, 0.5]],
  requestKey: ctx.task + "/captured-layers"
})
const c = sample.coverage
if (c.unavailable) return {unavailable: c.unavailable}
return {
  instance: sample.instance, build: sample.build, stamp: sample.stamp,
  color: sample.artifact.id, mask: c.image, dimensions: c.size,
  surviving: c.depthPassed, contributing: c.positiveWeight,
  sameFrame: c.frame === sample.stamp.gpuFrame && c.tick === sample.stamp.tick
}
```

Use `runtime.query` with the same selector for counts alone. The observer instruments that draw once. Color, optional HDR points and the counters are copied from the same rendered frame before advancing. The next observation has no measurement unless requested. A capture retry with the same key returns the original capture. A live measurement may affect frame timing and adds four bytes per internal pixel plus readback storage. Collect performance baselines separately.

* `depthPassed` counts fragments that survived the depth test and shader discard. `positiveWeight` counts fragments with positive source weight. Later blending or opaque draws can still cover them. A particle center can be hidden even when some of its quad contributes.
* `pixels` counts covered pixels, `fragments` sums writes and `overlap` counts pixels with multiple writes. `mean` uses covered pixels. `fraction` uses the entire internal image. Bounds use an exclusive upper corner from the top left. Empty coverage has null mean and bounds. The histogram includes zero and uses the lower edges in `histogramStarts`. The last bin begins at 32.
* Each channel saturates at 2,048 writes per pixel. Treat affected sums, means and peaks as lower bounds when `lowerBound` is true. `saturated` counts those pixels.
* A capture can attach a second PNG, accessed by `artifact.read` using `coverage.image`. Black is uncovered, purple denotes surviving zero-weight writes only, cyan denotes one positive write, and orange denotes overlap. A mask larger than 2 MiB leaves the counts available and records `imageUnavailable`.
* Invalid selectors fail before observation. A host that cannot produce a measurement reports `unavailable`. Treat missing timings and unexecuted passes as unknown. The live observer stays outside a standalone export.

Run `python3 tests/live_coverage.py target/live-layers --engine /absolute/path/to/pe` for both profiles. The test uses a separate input handle to start the game, detaches it, reads from the moving instance, reconnects and checks the tick and GPU frame on each sample.

## Studio Activity Feed, Diff & One-Click Revert

When an instance is opened with `editable: true` and `controls: true` (for example via `runtime.open` or `pe play --edit`), the development-only Shadow DOM studio overlay (`tools/live/studio.mjs`) exposes a collapsible **History / Activity Feed** drawer. Press **F1** to pause into live-edit mode and press **H** (or click **History (H)**, or call `runtime.edit` with `historyOpen: true`) to open it. Neither `tools/live/studio.mjs` nor `tools/live/edit.mjs` is ever bundled into standalone exports.

The drawer communicates exclusively with the local engine-side broker (`tools/live/host.mjs`), which stays gated to `editable && controls` sessions and drives audited engine commands:

- **`revisionList` / `revisionFeed`**: Calls `revision.list` and enriches each revision with a concise `revision.diff` op summary, change count, `LIVE` / `HEAD` / `SNAP` badges, and affected `invalidated` subsystems (`geometry`, `light`, `history`, `rules`, `interface`, `package`, etc.).
- **`revisionDiff`**: Expands a structured diff panel grouped by **Entities** (component/field `before → after`), **Scripts**, **UI**, **Environment**, **Assets**, and **Game**. When viewport snapshots have been captured on both a revision and its parent (via **Snap** / `captureSnapshot`, which retains evidence via `runtime.capture`), a **Visual Diff** tab compares them with `view.compare` (`Changed %`, `MAE`, `Peak`, exposure delta, edge alignment) alongside Side-by-Side, Before, After, and amplified Pixel Diff views.
- **`revertRevision`**: One-click **Revert** invokes transactional `revision.revert`, builds the reverted revision, validates compatibility with `runtime.preflight`, and hot-swaps the running browser in place via `runtime.apply`. If preflight rejects the edit or any live swap step fails, `runtime.apply` rolls back earlier swaps and the broker immediately reverts the failed revert commit in the journal, keeping both the session head and the live instance consistent and reporting the rollback in a toast notification.

Verified by [the Studio Activity Feed test](../tests/e2e/studio-activity-feed.test.mjs).

## Zero-Hitch Live Asset Swaps & Persistent Mesh Tracing

Live `replaceModels`, `replaceMaterials`, and `replaceScene` swaps prepare GPU buffers alongside resident resources inside validation/OOM error scopes before committing at an exact simulation tick:

- **Coalesced surface reconciliation:** Visuals, skin subsurface scatter, virtual-texture tile feedback, material detail banks, and render-to-texture (`RTT`) admission are reconciled in a single pass (`reconcile_surface_programs`). A swap that introduces multiple features at once compiles surface pipelines at most once, preserves warm `Targets`, temporal `history`, auto-exposure, and refraction copies whenever forward MRT formats do not change, and only resets temporal `generation = 0` when geometry or materials actually changed.
- **Dynamic traced acceleration growth:** When `replaceModels` introduces more traced mesh triangles than the initial level capacity, `Transport::install_traced` grows the occluder/traced storage buffer by `1.5×` (capped cleanly by `TRACED_ROW_BUDGET` and `device.limits().max_storage_buffer_binding_size`), preserves static/rigid box proxy rows in `[0..rigid::ROWS]`, rebuilds native hardware ray-query BLAS/TLAS structures when active, updates `Transport.bytes`, and automatically rebinds steady and target bind groups so mesh tracing stays active without reloading the level.
- **Swap telemetry:** Every `replaceModels`, `replaceMaterials`, and `replaceScene` JSON reply reports `swapMs`, `pipelinesRebuilt`, `targetsRebuilt`, and `tracedGrown` alongside its existing fields.
- **Runtime parameters:** A value that was set in `game.play.params` survives an edit of the scene. If the edit removes the parameter, or no longer allows the value, the running game remembers it. The next edit that declares the parameter again sets it at the following tick, unless something else has set it by then. Undoing the edit therefore needs no `params` of its own. A parameter that only scripts may write starts at its default. A trigger that comes back goes on with its count.

## Reproduce

Use the three-client test with an existing Periastron session, an exported build ID and a new local output folder. It observes a movement through the same instance from CLI, Psychoscript and MCP, captures a frame, detaches, reconnects, checks standalone delivery and closes the test instance. The independent motion fixture exercises timing, an obstructed camera, custom spans and the Perfetto trace.
