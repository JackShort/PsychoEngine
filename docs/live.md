# Inspect a running game

`runtime.open` runs a game for development in one of two places:

| Request | Where it runs |
| --- | --- |
| With `build`, or with `visible: true`, `editable: true` or a `profile` | In a development browser, on a sealed build. Without `build` the revision is built first. This page describes it |
| Without any of these | In the [desktop player](daemon.md#running-games) of the service, on a revision, with no window and no build |

`runtime.list` shows the games of both. The other commands go to the game that they name.

With a build, `runtime.open` starts a development browser on it. The host connects a private, local inspector to that game’s page and its actual worker. It verifies the original scripts and appends inspection hooks in memory for that browser only. The simulation and renderer use the same Wasm module as the static export. `runtime.list` discovers still-running instances in the project owned by the current actor. Use `runtime.attach` to join one. Opening another instance or playing a route starts a different world.

`runtime.open` answers once the loading screen is gone, so the first `runtime.input` already reaches the menu. It also reads every file of the build and compares it with its digest, while the browser starts. It fails if one is damaged. After that, `runtime.preflight` and `runtime.apply` read only the files whose digest differs from the build that runs. Of the others they check that they are there in full length, and the page compares each one that it loads. For a build that no open game was started or changed with, they read everything.

The development observer binds to the worker’s own `player.js` module, even when the renderer starts through a dynamic import. It uses the same game and renderer instances for the full attachment lifetime. The loader regression test checks static and dynamic imports with both renderers. The standalone check independently launches the export and checks that the development controls are absent.

The default attachment is read-only. A host created with `controls:true` also accepts a separate `access:"control"` attachment if the caller has the execute grant. Reads, control requests and direct interventions are distinct. `runtime.input` logs actions with receipts. Only use ordinary key or pointer actions to show what a player can do. A direct node activation, viewport override or injected screen is an experiment. `runtime.detach` releases that attachment and its watches. The game continues. `runtime.close` ends the instance and all its attachments. A hidden idle host expires after 30 minutes by default. Set `idleMs` from 60,000 to 86,400,000 on open.

Set `profile` on `runtime.open` to `auto`, `mobile`, `compact`, `standard`, `high` or `ultra` to select a starting renderer profile independently of viewport dimensions. The host sets preferences in an isolated browser context. With no override the game chooses. Confirm `renderer.profile` on the actual frame. Live config/input updates carry separate build and revision fields on the frame stamp.

## Optional threaded browser player

Source builds can overlap gameplay and geometry decoding with rendering on machines that support shared WebAssembly memory. WebGPU stays on the player worker. The ordinary player is the default. Launch the browser from a secure context (localhost works) with cross-origin isolation. `runtime.open` supplies the isolation headers. If you host a sealed export yourself, send `Cross-Origin-Opener-Policy: same-origin` and `Cross-Origin-Embedder-Policy: require-corp`. Check any embeds and cross-origin assets for compatibility.

Use the pinned Venom compiler from `scripts/get-venom.sh`, Python 3, Node.js, Clang and `wasm-ld`. The standard player has no host imports. The threaded player imports one shared WebAssembly memory. The loader reserves a separate stack for each worker. GPU submission stays on the player worker.

**The simulation's crew.** Everything that calls `std.sync.SimPool` runs on several threads, as in the desktop player: the islands of the physics, the search for pairs, sweeps, clip sampling and the jobs of plugins. The simulation worker has workers of its own for that, its crew. It hands out the pieces, works along and waits for the rest, so a tick ends in the same bits with any number of threads. The drawing thread never waits for the crew, and the crew never takes a job of it. Short jobs, such as pose clocks and particle trails, go to the crew too. On a computer with too few cores for a crew, idle draw workers help with the short ones only, because a long job would keep them from the next picture. Between two jobs a worker of the crew watches for the next for about a tenth of a millisecond and then sleeps.

The crew has one worker less than half the cores that the browser reports, at most seven: 4 cores give 1, 8 cores give 3, 16 cores give 7. For tests and timings, `localStorage['game.simulation.threads']` sets how many threads compute the simulation, the worker itself included, from 1 to 16. `profile.measure` does the same with `threads`.

100 figures of 16 bodies and 15 joints each, all moving, in a sealed game in Chrome on an M3 Max with 16 cores and little else to do. Every run drew all 240 pictures of its 4 seconds. Median times in milliseconds:

| Threads | Tick | Encoding a picture |
| --- | --- | --- |
| 1 | 14.7 | 2.1 |
| 2 | 8.9 | 2.2 |
| 4 | 6.4 | 2.4 |
| 8 | 4.9 | 2.5 |

The drawing thread waits for nobody in the crew, but busy cores slow each other down a little. Each worker of the crew also takes about 2.5 MiB of the shared memory, most of it for its stack.

[`scripts/wasm_threads.py`](../scripts/wasm_threads.py) puts the crew behind the two functions through which `SimPool` reaches its threads, when a player with threads is linked. So neither the physics nor a plugin knows about it, and the ordinary player has none of it. `SimPool.set_threads` and `SimPool.with_threads` have no effect in the browser.

Each thread keeps the free memory blocks of up to 8 KiB that it used last, at most 2 MiB. What it has too much of goes to shelves that all threads share, at most 32 MiB, and only the rest goes back to the heap, which one thread at a time can use. So blocks that the simulation allocates and the cleanup worker frees go round without waiting. The head of [`scripts/wasm_threads.ll`](../scripts/wasm_threads.ll) describes this, and `scripts/with-env node tests/bench/wasm-allocator.mjs --against <revision>` compares its speed with an earlier version.

- Run `PE_WEB_THREADS=1 scripts/wasm.sh web` to build the stock player into `target/client-threaded`.
- For custom games run `PE_WEB_THREADS=1 pe build --custom "$PROJECT" --target web --compile --release --output "$OUT"`. Set `PE_WEB_CLIENT` to the absolute `build.threadedClient` directory in the result.
- Pass `PE_WEB_THREADS=1` and any client override to the engine process that plans and seals the game. Serve the local export with `PE_WEB_THREADS=1 pe serve "$EXPORTED_DIR"`.
- To target browsers without isolation, unset both variables before building a separate ordinary export. Each seal contains one player pair.

After the stock threaded build, run `scripts/with-env node tests/e2e/threaded-player.mjs` to compare worker results with serial simulation, also for a crowd of jointed bodies on 1, 2, 4 and 8 threads. `scripts/with-env node tests/bench/threaded-physics.mjs` times that crowd in Chrome for each number of threads. With `--game SITE --route ROUTE.json` it plays a recorded route of an exported game instead, and `--profile FOLDER` keeps a CPU profile of every thread and prints the functions that took longest (`scripts/wasm.sh web --verification` builds a player with their names). On a WebGPU browser, run `scripts/with-env node tests/e2e/threaded-webgpu.mjs` to exercise drawing and simulation together. Both tests accept an optional player directory for a custom build.

`tests/e2e/graphics-loss.mjs EXPORT` ends Chrome's graphics process under an exported game, ordinary or threaded, and expects the picture back after one recovery. It also lets the graphics worker fail and hang.

Periodic large-scene telemetry samples up to 32 lights and 32 particle sources. See `omittedLights` and `effects.simulation.modeled.omittedSources` for the counts excluded from a sample. In large page sets the periodic geometry report marks `summary: true`. Ask for a fresh display or renderer inspection to get the full lists.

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

Substitute values from the JSON responses. Use `--visible` on open if a person wants to play. The same operations are available through MCP with the runtime domain loaded, or in the `calls` of a Venom script. For example, this script watches one entity for a few frames:

```venom
@deterministic
pub fn run(_state: str, _input: str) -> Result<str, str> {
    .Ok(r#"{"calls":[
      {"op":"runtime.attach","args":{"instance":"$input.instance","requestKey":"$task/attach"}},
      {"op":"runtime.subscribe","args":{"attachment":"$calls.0.attachment","entities":["$input.entity"],"motion":true,"coverage":true,"profile":true,"requestKey":"$task/watch"}},
      {"op":"runtime.poll","args":{"attachment":"$calls.0.attachment","mode":"frames","after":"$calls.1.status.frame","limit":4,"timeoutMs":500}},
      {"op":"runtime.query","args":{"attachment":"$calls.0.attachment","entity":"$input.entity"}},
      {"op":"runtime.detach","args":{"attachment":"$calls.0.attachment","requestKey":"$task/detach"}}],
      "return":{"build":"$calls.3.build","instance":"$calls.3.instance","stamp":"$calls.3.stamp","actor":"$calls.3.entities.rows.0","frames":"$calls.2.rows","next":"$calls.2.next","gap":"$calls.2.gap"}}"#)
}
```

In a portable player, inspect `input.cursor` to distinguish the requested policy, browser support and actual pointer lock. The input stream includes `pointerlockchange` and locked mouse movement deltas grouped by submission. Each relative motion row has `dx`, `dy`, `samples` and arrival times. In the frame stream, `input` still reports held levels. `pulse.tick` and `pulse.values` identify a one-step action such as a look displacement even if several simulation ticks committed before the same rendered frame. Correlate `inputCursor` and the input serial with `presentedBy`. An input that arrived without a committed step can still be pending.

A poll may return fewer than four rows. Use its `next` cursor on the next call. Cursors belong to separate streams of `frames`, `events` and `inputs`. A gap indicates lost history. Keep the attachment for continuous monitoring. Polling never advances the simulation on behalf of the caller. A live game may advance independently. Keep watch sets small. A running instance can follow up to 16 specific entities. The page keeps at most 720 frames, 512 inputs and 1,024 events.

## Read the observations

- Pair `instance` and `build` with `stamp` and `presentation`. A committed simulation tick, the interpolation between ticks, a submitted GPU frame and the browser's next rendering opportunity are separate observations. A superseded frame may never have been visible. Browser APIs here cannot verify physical scanout.
- `runtime.query` accepts a `parts` array containing `entities`, `groups`, `physics`, `gameplay`, `events`, `camera`, `input`, `ui`, `audio`, `lights`, `shadows`, `display`, `renderer`, `passes` and `memory`. Use `start` and `limit` for pages. Numeric zero is a valid sample. An unavailable measurement has a reason or an absent reading. Timestamp results can arrive after their frame.
- `runtime.capture` retains the drawn image as a private artifact. Read `artifact.id` with `artifact.read` in chunks. For a fixed replay camera, overlays, isolations and depth buffers see [visual diagnostics](visual-diagnostics.md). These inspections have different identities from a live presentation.
- `runtime.feel` uses a motion and coverage subscription. Follow an entity through key press, first accepted tick, acceleration, braking, rest, pose transitions, visibility and camera obstruction. Sound scheduling is observable without recording physical speaker output.
- `runtime.window` and `runtime.trace` take a tick-independent frame range or a spike name, center and radius. Pin the same range for later pages. [Performance observations](profiling.md) include render-pass and simulation timings. Browser and GPU clocks are distinct.
- `runtime.ui` returns the engine interface tree. `ui.reload` requires compatible state and a control attachment. The running interface survives a rejected edit. See [portable UI](portable-ui.md).

## Live graphics & display settings (`runtime.graphics`)

An agent working alongside a developer in live mode can inspect and adjust the running game's graphics and display settings without editing the project or requiring an in-game settings menu:

- **Read current state (any attachment):** `runtime.graphics({attachment})` returns the live `display`, `graphics`, `graphicsOptions`, `shading`, and `upscaling` state.
- **Change settings live (control attachment):** Pass any combination of `quality` (`auto`, `mobile`, `compact`, `standard`, `high`, `ultra`), `outputResolution`, `resolution` (`"auto"` or `0.46..2`), `antiAliasing` (`tsr`, `fxaa`, `off`), `frameLimit`, `output` (`auto`, `sdr`, `hdr`), `shadowCacheMiB`, `shadows`, `ambientOcclusion`, `reflections`, `geometry`, `surfaceDetail`, `postProcess`, `bloom`, `motionBlur`, `depthOfField`, `tsrSharpening`, `reset` (resets graphics groups), or `resetAll` (restores the display and graphics defaults, including a fixed internal scale of 1.0).
- **Session-scoped by default:** Live changes apply immediately in the running session without overwriting saved preferences unless `persist: true` is supplied, and never enter simulation state or standalone exports.
- **F1 Studio sync:** When opened with `editable: true` (for example `pe play --edit`), press **F1** and click **Graphics** next to **Sun cache** to adjust the same live controls interactively. Changes made by an agent via `runtime.graphics` and by the developer in the F1 Studio drawer stay synchronized in the same live window.

## Inspect the sun shadow cache

In a spatial game launched with `pe play --edit`, press **F1** and choose **Sun cache**. The panel shows estimated GPU memory, the number and names of cached layers, reuse and eviction counters, and separate near and far GPU times when timestamps are available. Enable **Show in play** to keep a compact readout when you resume. Choose **Auto**, **Off** or a fixed MiB limit to compare settings. The browser saves the choice for this origin. Select Auto to restore adaptive allocation. The overlay is development-only.

See [Budget the sun shadow cache](profiling.md#budget-the-sun-shadow-cache) for the renderer options, memory estimates and counter definitions.

## Check light before display processing

Pass `hdrPoints` to `runtime.query` or `runtime.capture`. Provide 1–128 normalized `[u,v]` positions from the upper left of the canvas. Each requested texel is copied from the same frame’s HDR history after temporal resolution. The async readback owns its staging buffer so subsequent frames can run. A previous build or a planar renderer can return `hdr.unavailable`. Check the result before comparing samples.

```venom
@deterministic
pub fn run(_state: str, _input: str) -> Result<str, str> {
    .Ok(r#"{"calls":[
      {"op":"runtime.capture","args":{"attachment":"$input.attachment","parts":["renderer","camera"],"hdrPoints":[[0.25,0.5],[0.5,0.5],[0.75,0.5]],"requestKey":"$task/light"}},
      {"op":"grade.inspect","args":{"samples":"$last.hdr.samples","exposure":"$last.hdr.exposure","grade":"$last.hdr.grade","height":"$last.hdr.height","fov":"$last.hdr.fov","optics":"$last.hdr.optics"}}],
      "return":{"frame":"$calls.0.stamp","image":"$calls.0.artifact","hdr":"$calls.0.hdr","display":"$last"}}"#)
}
```

If `hdr.unavailable` is set, there are no samples to compare. Use the result only if `hdr.gpuFrame` equals `frame.gpuFrame`.

The [display prediction](grading.md) takes one scene-linear value at a time. A screen capture can also include glow, focus blur, sharpening, dither and the interface. Compare the samples against regions that avoid these effects or measure with the effects disabled. GPU readback has a cost. The submission copies eight bytes per location, including the depth channel.

## Editing by hand

Open the game with `editable: true` and `controls: true` and press **F1**. Click an object to choose it. Its handles stand at its own point, and the panel on the right shows its numbers.

| Tool | Mouse | Arrow keys |
|---|---|---|
| **Move (G)** | Pull an axis, or the yellow middle along the ground | Along the ground as seen on the screen, <kbd>PgUp</kbd> and <kbd>PgDn</kbd> up and down, 0.1 m each |
| **Rotate (R)** | Pull a ring | Left and right about the upright axis, up and down tip it, <kbd>PgUp</kbd> and <kbd>PgDn</kbd> roll it, 15° each |
| **Scale (T)** | Pull an axis, or the yellow middle for all three | One axis, <kbd>+</kbd> and <kbd>-</kbd> all three, a tenth each |

- **Several objects.** Hold <kbd>Shift</kbd> and click to add or leave out one. Or pull a frame over the picture: it takes the objects that lie wholly inside. <kbd>Shift</kbd> adds them to those already chosen. Up to 256 objects move, turn and scale together around their common middle, and what hangs on one of them follows it. **Frame (F)** brings them all into view.
- **By name.** <kbd>/</kbd> goes to the **Find** box. <kbd>Enter</kbd> chooses every object whose name or ID has these words. <kbd>Ctrl</kbd>+<kbd>A</kbd> takes all that lie wholly in the picture.
- **Copy and delete.** <kbd>Ctrl</kbd>+<kbd>D</kbd> puts copies beside the objects and chooses them. Or hold <kbd>Alt</kbd> while you let go of a handle of Move: the objects stay and copies go where you pulled. <kbd>Del</kbd> removes them. What hangs on an object is copied or removed with it.
- **Undo and redo.** <kbd>Ctrl</kbd>+<kbd>Z</kbd> takes back the last change made in this editor, <kbd>Ctrl</kbd>+<kbd>Y</kbd> or <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>Z</kbd> does it again. Each change is one step, however many objects it has. Later work of an agent stays. If both changed the same thing, the change is kept and a notice says why. With none of its own changes left, undo goes back through the history of the branch.
- **Together with an agent.** If somebody else has changed another part of an object meanwhile, both changes stay. If they moved it too, your place counts and the line of the history ends with `after somebody else had moved it`. Undo then brings back their place. If they removed it, nothing is written, a notice names it, and the picture shows the newest state.
- **Place from a list.** <kbd>P</kbd> lists the models and prefabs of the project. Choose one, and an outline of its size follows the mouse over the ground and over other objects. Its white edge is the side of +Z. Click to put it there, or hold <kbd>Shift</kbd> to put down several. <kbd>R</kbd> turns it by 15°. **Along the slope (O)** makes it lean with the surface. With the keyboard, <kbd>Down</kbd> goes from the search to the list and <kbd>Enter</kbd> puts the model in the middle of the picture.
- **Steps.** Hold <kbd>Ctrl</kbd> (or <kbd>⌘</kbd>) while you pull to move and scale by tenths and to turn by 15°. With the arrow keys, <kbd>Shift</kbd> makes a step larger and <kbd>Alt</kbd> smaller.
- **Grid (B).** Choose its size next to the tools. Moved and placed objects then stand on its lines with their own point, for several objects that of the first one. An arrow key goes to the next line.
- **Edges (V).** While you pull or place an object, its sides and its middle line up with those of an object up to 3 m away, and a blue line shows where. <kbd>Ctrl</kbd> with an arrow key moves up to the next object.
- **To the ground (End).** Sets each object down on what is below its middle: the ground, or the top of the box around another object. A room counts as such a box, so its floor isn't found.
- **Numbers.** Type into the panel. They are the ones the project stores: without a parent, Y counts from the ground, and with one, everything counts from the parent.
- **Axes.** Move and rotate use the axes of the world. **Own axes (L)** uses those of the object. Scaling always does.
- **Without a mouse.** <kbd>N</kbd> chooses the next object and <kbd>Shift</kbd>+<kbd>N</kbd> the one before. Presses in a row become one change, after a short pause or with <kbd>Enter</kbd>. <kbd>Tab</kbd> reaches every button and number. <kbd>Escape</kbd> gives up a pull, arrow steps or a typed number.

While you pull, the object follows the mouse with all that hangs on it, and a yellow outline marks it. A new model from the list shows the same way if the scene has loaded it already for something else and it has no skeleton. For any other, and for a prefab, the outline stands in. Lamps and decals on an object follow once it is let go.

Only the picture knows of this. The game, its physics, the project and a playtest have the object where it was, and a picture that somebody asks for (`runtime.capture`, `hdrPoints`) shows the project. For it, the object leaves the picture on the page for a moment. The poses travel with each frame that needs them, so a game that nobody edits does no work for this.

When you let go, it is a revision and one of the [edits by hand](scene-recipes.md#how-a-build-works) that lie on top of the code. It comes with a line that says what was done, such as `Moved Desk 1 (desk-1) by 2 m along X`, so `revision.list` tells an agent what a hand has changed. If the running game can't take the change, the project gives it back.

The object stays where the hand let it go, with a dashed outline until the game itself has the change. In a large scene that can take a moment, and the objects can be moved on meanwhile. The project gets every change at once, and the game then shows the newest state.

If physics or a script has moved an object, its handles stand where the picture shows it, and a change stores that place too. A body that physics drives then stands still there and moves on from it. **Bake Pose (K)** writes down where every actor of the scene is just now, one with a parent relative to that and any other above the ground, so that the next start finds them there. That is one step for undo. A body that is still moving goes on with its motion.

`runtime.selection` tells an agent about the hand as well. `hand.objects` are the ones chosen, `hand.handles` says where on the page each handle is, `hand.busy` stays true until the last change is in the picture, and `hand.notice` is the last line the editor has shown, with `error` if something went wrong.

The arithmetic is in `tools/live/hand.mjs`, the handles and keys are in `tools/live/handles.mjs`, and the list is in `tools/live/place.mjs`. Verified by [the arithmetic](../tests/unit/hand.test.mjs), [the broker](../tests/unit/studio-broker.test.mjs) and [a mouse and a keyboard in a live game](../tests/e2e/hand-editing.test.mjs).

In a project whose scene is made by a [recipe](scene-recipes.md), each change by hand is also kept in the list beside it, and the next build of the recipe leaves it alone.

### A change shows before its build is finished

A change by hand, undo and redo included, goes through `runtime.draft` first. If only places and the look of `Visual` objects differ (`color`, `roughness`, `metallic`, and where parts stand), the engine makes the one file that changes, `world.json`, and the ID that the whole build will have. The game shows this draft with `runtime.preflight` and `runtime.apply` as it does a build, and the host makes the build behind it, one at a time and only of the newest state.

- **The ID is checked, not trusted.** If the finished build has another ID, or can't be made, the host takes the change back in the project and in the picture and says so. From then on every change in this game waits for its build.
- **A draft is not a build.** It lies in `.engine/drafts` and is in no list. `build.create`, `build.verify` and `runtime.open` know the ID once the build is finished. An agent that builds the same revision meanwhile gets a job of its own and a whole build.
- **What takes a whole build:** another shape, name, script, material or number of objects; objects with a `Prop`, `Light`, `Clearing` or plugin data that move, also with their parent; projects with levels or baked light; and turning or scaling in a project where rays see models coarser than they are drawn.

## Studio Activity Feed, Diff & One-Click Revert

When an instance is opened with `editable: true` and `controls: true` (for example via `runtime.open` or `pe play --edit`), the development-only Shadow DOM studio overlay (`tools/live/studio.mjs`) exposes a collapsible **History / Activity Feed** drawer. Press **F1** to pause into live-edit mode and press **H** (or click **History (H)**, or call `runtime.edit` with `historyOpen: true`) to open it. Neither `tools/live/studio.mjs` nor `tools/live/edit.mjs` is ever bundled into standalone exports.

The drawer communicates exclusively with the local engine-side broker (`tools/live/host.mjs`), which stays gated to `editable && controls` sessions and drives audited engine commands:

- **`revisionList` / `revisionFeed`**: Calls `revision.list` and enriches each revision with a concise `revision.diff` op summary, change count, `LIVE` / `HEAD` / `SNAP` badges, and affected `invalidated` subsystems (`geometry`, `light`, `history`, `rules`, `interface`, `package`, etc.). Comparing two revisions of a large project can take seconds. With `includeDiffs: false` the rows come at once, and a row that nobody has compared yet is `pending`. The drawer shows the rows like that and asks `revisionDiff` for one after the other.
- **`revisionDiff`**: Expands a structured diff panel grouped by **Entities** (component/field `before → after`), **Scripts**, **UI**, **Environment**, **Assets**, and **Game**. When viewport snapshots have been captured on both a revision and its parent (via **Snap** / `captureSnapshot`, which retains evidence via `runtime.capture`), a **Visual Diff** tab compares them with `view.compare` (`Changed %`, `MAE`, `Peak`, exposure delta, edge alignment) alongside Side-by-Side, Before, After, and amplified Pixel Diff views.
- **`revertRevision`**: One-click **Revert** invokes transactional `revision.revert`, builds the reverted revision, validates compatibility with `runtime.preflight`, and hot-swaps the running browser in place via `runtime.apply`. If preflight rejects the edit or any live swap step fails, `runtime.apply` rolls back earlier swaps and the broker immediately reverts the failed revert commit in the journal, keeping both the session head and the live instance consistent and reporting the rollback in a toast notification.

Verified by [the Studio Activity Feed test](../tests/e2e/studio-activity-feed.test.mjs).

## Zero-Hitch Live Asset Swaps & Persistent Mesh Tracing

Live `replaceModels`, `replaceMaterials`, and `replaceScene` swaps prepare GPU buffers alongside resident resources inside validation/OOM error scopes before committing at an exact simulation tick:

- **Objects that only moved or changed colour:** The page compares the files of both builds by digest and loads only what differs. If that is nothing but `world.json`, `rearrangeScene` gives the objects their new places and looks in the scene that is there. Meshes, textures, streamed pages, baked maps and the histories of the picture stay. Its answer has `rearranged`, the number of objects. A renderer that needs a new scene for a change says so before it touches anything, and `replaceScene` then takes the files that the page already holds. This applies to scenes without levels.
- **Coalesced surface reconciliation:** Visuals, skin subsurface scatter, virtual-texture tile feedback, material detail banks, and render-to-texture (`RTT`) admission are reconciled in a single pass (`reconcile_surface_programs`). A swap that introduces multiple features at once compiles surface pipelines at most once, preserves warm `Targets`, temporal `history`, auto-exposure, and refraction copies whenever forward MRT formats do not change, and only resets temporal `generation = 0` when geometry or materials actually changed.
- **Dynamic traced acceleration growth:** When `replaceModels` introduces more traced mesh triangles than the initial level capacity, `Transport::install_traced` grows the occluder/traced storage buffer by `1.5×` (capped cleanly by `TRACED_ROW_BUDGET` and `device.limits().max_storage_buffer_binding_size`), preserves static/rigid box proxy rows in `[0..rigid::ROWS]`, rebuilds native hardware ray-query BLAS/TLAS structures when active, updates `Transport.bytes`, and automatically rebinds steady and target bind groups so mesh tracing stays active without reloading the level.
- **Swap telemetry:** Every `replaceModels`, `replaceMaterials`, and `replaceScene` JSON reply reports `swapMs`, `pipelinesRebuilt`, `targetsRebuilt`, and `tracedGrown` alongside its existing fields.
- **Runtime parameters:** A value that was set in `game.play.params` survives an edit of the scene. If the edit removes the parameter, or no longer allows the value, the running game remembers it. The next edit that declares the parameter again sets it at the following tick, unless something else has set it by then. Undoing the edit therefore needs no `params` of its own. A parameter that only scripts may write starts at its default. A trigger that comes back goes on with its count.

## Unified Venom live hot-reload (`pe play --edit` and `psychoengine-player`)

During development, run `pe play ./my-game --edit` or `psychoengine-player ./my-game` directly — **zero `link.json`, zero `package.blood`, and zero `PE_DEV_GAME` env var are required** for single `.venom` files, multi-file `scripts/` trees, convention `package.blood` projects, or compiled `venom:<pkg>` menus:

- **Zero-manifest 4-tier auto-discovery:** The desktop player and `pe play --edit` automatically discover project sources in precedence order: (1) explicit `--dev-game <path>` / `PE_DEV_GAME=<path>` override (manifest file or directory), (2) project-local `<project>/link.json` or `<project>/scripts/link.json`, (3) convention local `package.blood` packages (depth ≤ 3) matching gameplay and `ui/config.json`'s `"entry": "venom:<pkg>"` menu, and (4) single-file or multi-file `scripts/` (`*.venom` / `*.blood`, excluding `*_tests.*`).
- **Seamless growth with automatic polling:** Split `scripts/game.venom` into `scripts/game.venom` + `scripts/combat.venom` / `scripts/helpers.blood` with zero gameplay API changes and zero manifest. Every 250 ms the player re-scans all discovered `.venom`, `.blood`, `package.blood`, and `link.json` files (including newly added or removed files) and computes selective game-closure and menu-closure SHA-256 digests without requiring any edit to `world.json`.
- **State-mode-aware atomic hot-reload:**
  - **JSON state (`enter` + `step`):** Works across single `.venom`, multi-file `scripts/`, and multi-package `package.blood` games — hot-reloads **in-place** preserving live JSON state across v1 → v2 edits (running `migrate` and `on_reload` when defined).
  - **Recorded / private state (`enter_recorded` + `step`, optional zero-copy `level()`):** Works across single `.venom`, multi-file `scripts/`, and multi-package projects — compiles the new BLAKE3-cached `cdylib`, starts a fresh run at tick 0 with fresh `Level`, and deterministically replays recorded inputs `0..target_tick` before swapping.
  - **Compiled `venom:<pkg>` menus:** Editing menu `.blood` files recompiles only the menu `cdylib` (`compile_dev_menu`), hot-swapping `UiScriptRuntime` while preserving live UI state (`rt.state`) without interrupting gameplay ticks.
  - **Safe failure recovery:** If compilation, confinement, migration, or replay fails, the failed digest is deduplicated and the previous live `GameLibrary`, simulation state, and menu remain completely intact.
- **Same source for shipping:** When ready to ship, run `pe export --project <project> --target web` or `--target native`. A game in packages gets its player built on the way (see [Run a game as a desktop program](native-player.md#unified-venom-scripting-dev-auto-discovery-vs-production-linking)).

## Reproduce

`scripts/with-env node --test tests/e2e/live-graphics.test.mjs` opens a game in the development browser and changes its graphics through a read and a control attachment. `scripts/with-env node --test tests/e2e/live-desktop.test.mjs` runs games in the desktop player of a service: it steps them, changes their revision, goes back and ends the service in several ways.
