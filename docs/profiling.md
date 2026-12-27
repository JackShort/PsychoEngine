# WebGPU measurements

The `wire` metric counts response bodies on the cold navigation. On a warm profile the first navigation primes the cache and supplies this measurement. `coldTransfer` records bytes received for startup files, direct `.br` requests, repeated transfers and allowances for declared startup items without a request by the menu. Each observed representation is charged at its own size, including retries. Unrequested assets use the negotiated host policy. Wire cost is at least the observed total for the first load. Missing entry or manifest data yields `null`. `observedBytes` measures traffic up to the ready menu on the measured navigation itself. Headers and transport overhead are outside these body counts. See [startup delivery](startup.md) for fallback tests.

`profile.measure` drives a sealed, independent web player over loopback. It clicks a real enabled control from the portable interface, waits for active play, issues declared actions and observes game timing marks. It does not attach development tools, read images or replace the renderer. Each request launches a fresh browser. Set `warm: true` to prime its cache and navigate again before measuring. The test server limits all response streams against one shared wire budget. Standard uses a 1920 × 1080 viewport, 20 Mbit/s and 50 ms latency. Compact uses 1280 × 720, 10 Mbit/s and 80 ms. Report the real viewport, compressed startup bytes, observed bytes through first play and the first accepted input separately.

`profile.measure` accepts a build, session and unique requestKey. Supply `profile` and `seconds` and optionally `start` and `actions`. Otherwise it reads the project’s `presentation.workload`. A sample schedule is `[{"at":0.25,"down":"ArrowRight"},{"at":0.6,"up":"ArrowRight"},{"at":0.82,"node":"look"}]`. Times are fractions of the measured window. Keyboard taps use `key`. `scale` locks spatial resolution to 0.46 through 1. Omit it for normal automatic play.

The browser and desktop adapters keep an independent scale for the spatial buffers and resolve them through **TSR (Temporal Super-Resolution)** (`screen.wgsl`). Sub-native frames (`scale < 0.99`) reconstruct each resolve-grid pixel with a sub-pixel jitter-aware Lanczos-2 / Blackman-Harris 3×3 filter in Karis tone-mapped space (preserving thin lines and HDR highlights without ringing), extend the Halton(2, 3) jitter sequence from 8 phases (`scale >= 0.95`) to 16 phases (`scale < 0.95`) for full 2×2 sub-pixel coverage at 50% scale, combine closest-depth velocity dilation with depth-plane consistency, velocity-divergence, and spatial variance-ratio disocclusion checks (keeping Reverse-Z viewmodel layers strictly isolated), scale temporal accumulation horizon with the upscale factor while honoring `vectors.z` reactive masks, and apply bounded AMD-style RCAS micro-contrast recovery in `present` (active gently only when `scale < 0.99` on the Film curve; strictly zero at native `scale >= 0.99`, in debug/Neutral/Linear bypass modes, or when `shading.tsrSharpening: false`). Live TSR telemetry (`mode`, `internal`, `resolve`, `scale`, `active`, `rcasEnabled`, `rcasGain`, `jitterPhases`) is exposed under `renderer.report().shading.upscaling`. Offline film captures (`film.is_some()`) never run temporal resolve or RCAS.

Dynamic scaling consumes timestamp batches by submitted frame ID, waits for sustained pressure unless the reading is far over the budget, quantizes scale steps to clean even pixel dimensions (`quantizeScale` / `quantize_scale`), enforces a minimum resize dwell cooldown, and uses asymmetric hysteresis with oscillation damping (raising `promoteWindows` from 6 up to 18 and tightening the rebound headroom margin after drop-promote-drop reversals) so borderline loads never sawtooth-chatter or thrash render targets. Promoting the scale requires at least six qualifying windows. The current p90 GPU duration must fit both 65% of the GPU budget and 88% of the current presentation interval multiplied by the square of the current scale divided by the proposed scale (scaled by the rebound margin after reversals). This reserves room for the extra pixels on fast displays. The recorded `promotionBudget` is the lower limit in milliseconds. A missed-frame fallback operates when GPU timing is absent. Changes are recorded with the measurement. Resizing clears temporal reconstruction. Automatic resolution stops at a floor: `0.50` on Standard, in the browser as on the desktop, and `0.58` on Compact and Mobile in the browser. In a dense forest at 2560×1440 on an M2 Max, a scale of `0.50` took 15.2 ms and `0.66` took 18.4 ms. In motion both flickered alike (11 to 14% and 10 to 14% of the edge pixels), but 18% of the edges were clearly off from the full-size picture instead of 7 to 9%. Stopping earlier costs more, because features go at the floor: in a cabin lit by lamps, the picture at `0.50` was off from the full-size one by 0.56 of 255 on average, the one at `0.66` without traced light by 1.5, and without soft shadows as well by 1.8. When timed GPU p90 stays above `1.8×` the profile GPU budget for two consecutive windows at the floor, `QualityController` (`Relief` on the desktop) steps down optional shading toggles in least-noticeable order (`meshTracing` → `sunDetail` → `softShadows`/`localSoftShadows` → `ambientOcclusion` on Standard; `sunDetail` → `ambientOcclusion` on Compact/Mobile) and promotes back to full quality over six qualifying headroom windows (`< 65%` of budget) before raising scale above the floor. Fixed-scale, planar, and offline capture modes never activate quality relief. Memory is weighed separately, by the same rule in both players. The budget is the one the renderer resolved for the game (`game.budgets.rendering.gpuBudgetMiB` when the project sets it, otherwise 384 MiB on Standard and 192 MiB on Compact and Mobile; project overrides do not apply to those two). Over budget, the scale drops until the estimate fits, and it is not raised to a size that would not fit. On Standard, when even the floor would not fit, memory leaves the scale alone and only the GPU decides, because a lower scale frees just the scene's own targets. Compact and Mobile still drop to the floor. `inspect().metrics.resolution.memory` reports `bytes`, `budget`, `leastBytes` (the estimate at the floor), `over` and `scaleCanFit`: `over` without `scaleCanFit` means the content itself needs trimming or a larger budget. Active relief state and transition history are exposed in `inspect().metrics.qualityRelief`, `inspect().metrics.resolution.relief`, and `game-resolution` performance marks. The projection, live GI, full population, display-size interface and fixed simulation tick are preserved. The planar renderer ignores this policy. Project JSX can call `command("resolution",{scale:0.8})` or `command("resolution",{scale:"auto"})`. `ui.game.display` exposes the profile, mode, current scale and active relief tier. This is local player state.

**What counts as the frame's GPU time.** It runs from a small mark ahead of the frame's first pass to the end of its last one, so work without timestamps of its own counts too, such as the compute work of plugins. When a frame begins while the one before is still being drawn, that time belongs to the earlier frame. Unless somebody looks at the single passes, one frame in five is measured, because the GPU has to finish a frame before its times can be read. The frame before it then only notes when it ended. A measured frame reads up to a tenth less than the others take, as no next frame is drawn alongside its end. This is the first number of each row that `renderer.timings()` returns and the `p50` and `p90` below. Work that is submitted ahead of the frame, such as uploads, isn't in it. Without timestamps the controller goes by missed frames.

**When the scale goes down.** Readings come in windows of about 32 frames, and the budget is 12 ms on Standard and 24 ms on Compact and Mobile.

- *Over the budget* (`p90`) for two windows: one step of 6 to 18%, with the reason `gpu`.
- *Far over it*, when the middle reading `p50` is above 1.5 times the budget: at once after one window, to the scale at which the time would fit if all of it went into pixels. The reason is `gpu far over`. A few long frames don't move the middle one, so loading or a dragged window lowers nothing. If that scale is within 0.02 of the floor, it goes to the floor.
- *Little gain.* Once steps down have taken a quarter of the pixels, the controller looks at what they saved. If that is less than a quarter of what fewer pixels could save, the time goes into something else, for example a simulation. If two such windows follow each other, the scale returns to where it stood, with the reason `little gain` and the part in `saved`. It then stays for loads within a factor of 1.25 of those that it tried, whose least and greatest reading `unhelpedMs` gives. That ends after 24 windows within the budget, or with a pause, another scene or another size.

**Fewer lines on a fine display.** The desktop player has one more step between the floor and the shading. It is for a scene on Standard or above whose size nobody picked, on a display with at least 1,600 lines. If pictures at the floor take over 3% longer than they should for two windows, and the GPU works for at least 80% of that time, the scene is put together from two thirds of the display's lines, but at least 1,440, at a scale of 0.65. The interface keeps every pixel of the display. All lines come back after six windows in which they would fit the budget, judged by what the step saved. The reason in `history` is `gpu relief` with the label `fewer-lines`, `resolve` gives the new size, and `u.game.display.outputSize` follows it.

In a bombed city at 3456 × 2114 on an M3 Max, the floor with all lines took 18.7 ms between two pictures and the step 15.8 ms, with all shading on. The four steps of shading that used to come first saved about 1 ms together.

`metrics.resolution.history` lists every step with its frame, reading and reason. A step comes after a number of frames, not of seconds, so compare runs with the same number of frames.

## Shader compilation at startup

The browser player compiles its startup pipelines together and shows the loading screen until they are ready. The operating system caches compiled shaders, so the first visit after an install, an engine update or a cache eviction takes longer than later ones. On an M3 Max, a small game reached its menu in about 8 seconds with no cache and under 1 second with one. In Chrome on Windows with an RTX 4090 Laptop GPU, Echo took 12 to 14 seconds with no cache.

The loading screen waits only for the pipelines that the opening world draws with. The renderer reads them from the world's models and environment. Families of materials that no model uses, blended surfaces and volumetric clouds compile afterwards, one at a time, while the game runs. If a frame needs one before it is ready, the renderer creates it for that frame, which can cause one long frame. The distant ground and models of a [streamed world](streaming.md) belong to its opening pipelines, and so does the light of lamps on them if it has a lamp. Particles that lamps light or that play a sheet belong to them too. When an edit adds the first lamp to a running game, the ground stays unlit until they are ready. Films, captures and previews do wait.

macOS gives each running copy of a browser its own cache file. A browser started while others are open can therefore compile everything again, which makes a parallel test run look intermittently slow. To repeat a load without the cache, start the browser with `MTL_SHADER_CACHE_SIZE=0` in its environment.

If the browser still waits after 60 seconds, the loading screen says so, with how many shaders are compiled. The console names those that the graphics driver has not returned, again at twice that age and so on. The load goes on, since a driver at work cannot be interrupted. A page of your own gets the same text in a `load` message with `slow: true`.

If the browser's GPU process stops before the game is ready, the player starts its graphics again once, and `metrics.restarts` in the `ready` message is 1. A second stop ends on the failure screen, which advises a reload. Only a browser that offered the page no graphics processor at any time is told to check its settings and driver.

In the browser, level and scene changes that need new surface pipelines still create them one at a time. The desktop player compiles those together too, on its own threads. Its [launch report](native-player.md) times startup compilation separately.

## Long frames in the desktop player

`inspect` in a [scripted run](native-player.md) reports under `metrics.frameTime` where the main thread spent each frame. The player always records and keeps the last 1,024 frames by default. A desktop script can set `{"traceFrames":4096}` before a run and write one trace afterward. In a CPU Frame event, `args.tick` gives the game tick at draw time and can repeat. A frame without presentation has null tick and ID. That costs well under a microsecond a frame and is separate from automatic resolution and pacing, which never read it.

A frame starts with the redraw callback that draws it and ends where the callback that draws the next one starts. `metrics.frameMs` measures the same interval, but only in active play and over 180 frames. The frame being drawn during the inspection is not included yet. Hiding the window ends the record, so hidden time is not a long frame.

`frames`, `ms`, `partsMs` and `unexplainedMs` are totals over the kept frames. `longCount` counts the frames longer than 1.5 times their target interval, and `long` lists up to 32 of them, the longest ones, in the order they were drawn. In this example the player process was paused for 0.8 seconds, which happened to fall inside `submit`:

```json
{"frame": 387, "ms": 871.739, "targetMs": 16.667,
 "partsMs": {"eventWait": 0.007, "events": 0.004, "update": 9.329, "acquire": 8.873, "encode": 5.992,
             "submit": 847.161, "present": 0.055, "after": 0.313, "script": null, "skipped": null},
 "unexplainedMs": 0.005, "eventWaits": 1, "longestEventWaitMs": 0.007, "offscreen": false,
 "gpu": {"status": "pending", "spanMs": null, "passSumMs": null, "outsidePassesMs": null}}
```

| Part | Time the main thread spent |
| --- | --- |
| `eventWait` | Inside the system's event loop, waiting for the next event. `eventWaits` counts the waits and `longestEventWaitMs` is the longest. Many short waits are the frame limit at work. One long wait means the system did not wake the player. |
| `events` | Delivering window and input events after a wake |
| `update` | Input, simulation and the interface model, before the draw |
| `acquire` | Getting a surface image. It blocks while earlier frames still hold every image, so a slow GPU or compositor appears here. It also waits while the GPU has two frames left to draw, so a slow first frame shows up as a wait in the third. |
| `encode` | The rest of the draw: preparing and encoding the frame |
| `submit` | Handing the frame's command buffers to the GPU, not running them |
| `present` | Queueing the image for display, not showing it |
| `after` | Streaming and statistics after the draw, or replacing a lost device |
| `script` | The scripted run's own steps, not the game. Saving a `capture` picture often takes about a second. Work a step asks for is here too, such as a live swap. It is `null` in normal play. |
| `skipped` | Redraw callbacks that drew nothing because no frame was due |

`unexplainedMs` is the frame's time minus its parts. A part that did not happen is `null`, and zero is a measurement. `frame` is `null` when the surface gave no image. `offscreen` marks a scripted frame drawn while the window was covered: `acquire` then waits for the GPU and `present` is `null`.

`gpu` belongs to the listed frame, matched by ID. GPU times arrive up to about a hundred frames late, so `status` says what a `null` means: `pending` can still arrive, `missing` was skipped by the renderer although a newer frame was measured, or belonged to a replaced device, and `unavailable` has no timestamp support. `outsidePassesMs` is the part of `spanMs` that the ten named passes cannot cover. They can overlap, so it is a minimum.

A measured `gpu` also has `partsMs`, which splits the same span by pass. It names every pass that has a timer: the ten core ones and, among others, `transparent`, `lampShadows`, `occlusionFilter`, `sunCasters`, `reflectionRays`, `screenPrograms` and `interface`. A pass that did not run is not listed. One that begins while another still runs is charged from the end of that one, so the parts and `unnamedMs` come to `spanMs`. `unnamedMs` is what no timer covers, such as the work of plugins. `frameTime.gpu` adds the same up over all kept frames whose GPU times have arrived, and its `frames` says how many those are.

These are wall-clock times. A part also grows when the system runs other programs instead of the player, and nothing here names the program responsible. On macOS, a player that crawls while its GPU spans stay normal may be napping. `log show` lists each change under the `runningboardd` process as `Set AppNap state`. GPU and CPU clocks are not aligned, so a GPU span cannot be placed inside a part.

### Times by name on the graphics card

The passes with a timer leave out copies, compute work between them and all plugins. To name those as well, a script turns on more timers with `{"command": {"kind": "platform", "name": "measureGpu", "data": {"on": true}}}`. They are off otherwise and then cost nothing. While they are on, `encode` and `submit` take longer: by up to 0.13 ms a frame with Vulkan and 0.32 ms with Direct3D 12 on an RTX 4090 Laptop at 1080p and 1440p. The times on the graphics card stay within about 1 %. So take the times of the main thread from a run without this.

- `timed` in `frameTime.gpu` is `allWork` for frames measured this way and `timedPasses` for the others. The totals hold only the first kind as soon as one such frame has arrived.
- A plugin appears as `plugin.<id>.<stage>`.
- `aheadMs` is work submitted before the frame, such as `rayStructures`. It is not in `spanMs`, but the parts include it.
- Uploads and copies for streaming go to the card on their own and are in neither.
- Not every graphics card can time work between passes. Apple cards cannot. The player then writes a note and keeps to the timed passes.

The script step `{"trace": "frames.json"}` writes the kept frames as a trace for `ui.perfetto.dev` or `chrome://tracing`. The main thread and the graphics card have a lane each. Their clocks are not aligned, so compare lengths and `frame` numbers between the lanes, not places. On the graphics card each part lies where it ran. On the main thread the parts of a frame are totals, laid end to end.

`python3 tests/e2e/scene_speed.py desktop SCENE --parts` prints an average frame by name, the dearest part first, and the path of its trace. A card that is mostly idle lowers its clock and every part then takes longer, so compare scenes only at the same clock.

## Reading a result

A first response contains the metrics, checks and `evidence` ID. Use `artifact.read` with `offset` and `bytes` to retrieve full records in chunks. `scripts/artifact.py` is a command-line reader. For the frame, CPU and GPU sample arrays see the matching `columns` array. Rows have distinct IDs. A GPU timestamp belongs to the matching submitted frame, even if received later. Missing measurements are unavailable. GPU timers can overlap, so summing individual pass times does not measure the frame. The temporal upscaler has four programs, with and without a finer picture to make and with and without something held before the eye. A frame runs one of them, always under the name `temporal`. Worker encoding, simulation, callback intervals, GPU execution and display scanout are distinct. The browser does not establish physical display scanout. Memory totals are engine estimates.

`profile.compare` takes `left` and `right` `evidence` IDs. It checks the browser, platform, adapter, profile, viewport, harness and workload before subtracting measured scalar metrics. `changes` reports build, module, manifest and revision differences. These are useful when comparing a change on the same workload. The caller interprets the difference, sample variance and significance. For an in-progress instance use `runtime.window` and `runtime.trace` with a profiling subscription. That separate instrumented path includes detailed custom spans, counters and GPU lanes.

## Compare two versions of a pass

The times of single passes mislead when a change moves work around. What counts is the time between two pictures.

- Let the frame rate run free: on the desktop, turn [VSync](portable-ui.md) off and set the frame limit above what the game reaches. With VSync a picture of 13 ms and one of 16 ms look the same.
- Compare the same moment of the game, late enough that everything is there. A battle of 20 to 40 seconds has far more smoke, wrecks and lights than one of 5.
- Take several runs in turn, one of each version. Another program that uses the card changes everything.
- Leave the pass out altogether to see what it can save at most. Often that is far less than its own time says.

On Apple's cards three things explain most surprises. The vertex stages of a picture run ahead of its pixels, but only about four passes that have yet to draw. So a pass that needs little can hold up the start of the next picture, and it pays to have few of them after the upscaler. Compute passes go to three queues in turn, and one that waits holds up all behind it in its queue. Passes that draw pixels never overlap each other, while compute can run beside them.

## Automated perf triage & spike root-cause analysis (`profile.triage`)

`profile.triage` turns raw profiling data into an actionable root-cause report. It accepts any of:

- A committed headless `run` (replayed with full native instrumentation via `run.profile`),
- A retained `profile.measure` JSON evidence ID (`evidence`),
- A retained `runtime.trace` gzipped Perfetto/Chrome trace evidence ID (`evidence`), or
- A `baseline` + `target` pair (any combination of `run` or evidence IDs) for structured regression diffing.

```sh
./pe --session "$SID" profile.triage '{"run": "run_abc123", "budgetMs": 16.667}'
./pe --session "$SID" profile.triage '{"baseline": "ev_before", "target": "ev_after"}'
```

Each response contains:

1. **`callTree` and `flamegraph`**: Hierarchical call-tree JSON and folded flamegraph stacks aggregated across CPU stages (`cpu.tick`, `cpu.physics`, `cpu.queries`, `cpu.navigation`, `cpu.locomotion`, `cpu.perception`), Psychoscript module VM vs host marshaling (`hostPrepareMs`, `inputBytes`, `outputBytes`, `queryVisits`, `heapGrowthBytes`, nested `span.*`), Wasm extension phases (`extension.<id>.<phase>`), and GPU pass timings (`gpu.frame` / `gpu.*` when browser evidence is supplied).
2. **`bottlenecks`**: Ranked list sorted by weighted frame/tick impact and spike correlation, reporting exclusive `selfMs`, `% of frame/tick budget` (`budgetPct`), `spikeCorrelation`, `spikeSharePct`, conservative `estimatedSavingsMs`, supporting counters (`evidence`), and concrete engine-specific `remediation` advice (such as narrowing `sdk.actorView`, switching behaviors to `batch: true` / `onBatch`, staggering NPC `senseEvery`/`decideEvery`, trimming `queryVisits`, or isolating offending GPU passes).
3. **`spikes`**: Top spike ticks/frames with their primary contributing stage or pass.
4. **`regression`** (when `baseline` is supplied): Overall mean/p95 deltas, verdict (`"regressed"`, `"improved"`, `"unchanged"`), ranked regressions and improvements, and per-bottleneck counter deltas (`inputBytes`, `queryVisits`, `heapGrowthBytes`, `instructions`, `hostPrepareMs`).

For the submitted pass order, logical texture lifetimes, physical slots and an image-equivalence check, see [WebGPU passes](graphics.md#allocation-and-measurement).

## Isolating diffuse lighting and forward shading cost

In `profile.measure` the `gi` metric is just the probe update, and `gpuPasses` reports pass overlap (`overlapRatio`, `overlapped`), normalized non-overlapping pass shares, and exact sweep-line `attributedMs` / `watermarkDeltaMs` from `renderer.report().timing` so async/TBDR overlap (such as Metal 3 WebGPU) does not misattribute cost to downstream passes. `renderer.report()` also exposes `opaqueTriangles`, `overdraw`, `localLightShadowModes`, and `sunCascadeRefresh` without GPU readback.

`profile.forward` runs matched ABBA/BAAB shading toggle trials (`meshTracing`, `softShadows`, `localSoftShadows`, `ambientOcclusion`, `sunDetail`, `lightClusters`, or a custom `features` list) at a fixed tick, camera and scale without advancing simulation or reading back images. It ranks features by overlap-immune whole-frame GPU median delta (`gpuBlockMedianMs`) alongside `forwardBlockMedianMs`, `giUpdateBlockMedianMs`, interquartile spread (`gpuBlockIqrMs`), and unexplained residual GPU cost.

`gi.cost` separately samples update plus integration for one fixed pose. The two controls use the same shader, all resident pages, shadows, probe updates, camera, time and tick. Only the indirect term switches off in the control. Subtract control forward time from full forward time and add the measured full update. Keep negative differences to show noise. The order alternates ABBA and BAAB. A settling frame precedes every arm. The report includes every matched pair, a signed block median, combined p95 and a coverage check. Below 95% timestamp coverage the timing cannot pass.

Use `shot` for a project camera, or supply `camera` with `eye`, `target` and optional `fov`. A tick and an even 16 to 256 `pairs` are optional. Set `scale` to match the recorded release route. The default is full size. This test fixes subpixel jitter and uses a passive offscreen camera with no visible HUD. Use `gi.measure` for the independent response, blocker, leakage, second-bounce and movement checks. A working probe pass alone does not qualify a build.

## Budget the sun shadow cache

Live sun maps always keep their chosen resolution. An optional pool keeps copies of static depth so a moving caster can be drawn over a saved layer. On a miss, the renderer redraws the complete live map. Disabling backups still lets unchanged live maps skip work. This setting leaves local light shadows, simulation and replay unchanged.

* **Auto** is the default. Saved copies take what the live maps leave of the [shadow pool](graphics-memory.md). The rest of the frame has no say, so a high resolution or a full texture pool never turns them off. A host can instead pass a whole-MiB allowance for the entire renderer as `gpuBudgetMiB` to `Renderer.draw`. Each frame then subtracts the estimate of everything else from it, and an already oversized scene gets no automatic backups. The estimates exclude driver overhead, other apps and transient copies.
* **Fixed** sets a whole-MiB cap for backups alone. This overrides Auto and can go over the shadow pool. Zero turns off all backups. A 2048-square depth layer takes 16 MiB, a 1024-square layer 4 MiB and a mobile 768-square layer 2.25 MiB. The pool accepts only complete layers, up to five. It allocates on demand and releases layers immediately under pressure. Auto keeps 1 MiB in reserve when growing to avoid repeated allocation near a boundary.
* Each cascade earns priority for refreshes where static depth can be reused. Demand decays every frame. Ties favor near layers, and incumbents get one refresh of credit to prevent rapid switching. Eviction preserves the live depth and invalidates the backup before reassigning the texture.

For a fixed cap, pass `shadowCacheMiB: 16` in the camera options to `Renderer.draw`. Omit it for Auto. The browser platform exports `setShadowCacheBudget(16)`, `setShadowCacheBudget(0)` and `setShadowCacheBudget('auto')`. The preference persists per origin under `game.renderer.shadowCacheMiB` when storage is available. The platform command is `{kind:"platform", name:"shadowCache", data:{mib:16}}`.

Read `renderer.report().sunCascadeRefresh.staticCache` or the equivalent field on a `game-passes` mark or `inspect().metrics.graphics`. Sizes are bytes unless named MiB. `memoryEstimate` includes the live depth array and optional backups. Full-size lens and refraction targets are allocated on first use and retained until targets are rebuilt.

| Field | Meaning |
| --- | --- |
| `mode`, `requestedMiB` | Auto (null), off (zero) or a fixed cap |
| `memoryBudgetBytes`, `nonCacheBytes`, `headroomBytes` | The shadow pool, the live depth in it and the space left for copies. With a `gpuBudgetMiB` from the host, its allowance, the estimate of everything else and the difference |
| `budgetBytes`, `usedBytes`, `layerBytes` | Current pool limit, allocated backup storage and cost per layer |
| `capacity`, `layers` | Whole slots allowed and names of actual owners |
| `hits`, `builds`, `patches`, `fullDraws` | Reuses, static builds with composition, builds of [some tiles](lighting-depth.md#what-changes-in-a-wide-map) and full redraws |
| `bypasses`, `evictions` | Eligible refreshes denied a slot and layers released or reassigned |

Use counter differences within the same renderer and shadow layout. Compare identical cameras, motion and resolution across trials. Report near and far timestamps separately because GPU work can overlap. Use the whole-frame time to judge the trade-off.

## Repeat a trial

From the engine folder with Chromium WebGPU, Playwright, and an existing authoring receipt, run the following. Supply project-specific shot names.

```sh
python3 scripts/benchmark.py target/four-banners08 --out target/measurement \
    --shot overview --shot clash --shot rider
```

Use `--notes` to record the machine, power and thermal conditions. Default runs include five cold starts and five warm 60-second routes per profile. Match the selected shots at the highest scene scale seen in that profile. For development, use `--profiles compact --cold 1 --warm 1 --seconds 6 --pairs 16`. A short trial does not qualify a device. Preserve the folder to resume with identical request keys, or choose a fresh folder for an independent measurement. `summary.md` links to the raw, gzipped JSON records. `summary.json` includes the settings, `evidence` IDs, adapter and conditions, individual misses and aggregate statistics. The report qualifies only the measured checks. Physical devices, other browsers, visual review and the other gates need independent verification.
## Offline comparison

`python3 -B scripts/benchmark-audit.py PATH --out REPORT.json` checks a saved benchmark folder without reopening the project. It validates the expected sequence, raw record hashes, camera requests, scale choice, verdicts and controls, then computes the aggregate again. The compact report omits local project paths and command identifiers. Its `measuredChecksPass` flag is independent of whether the consistency audit itself succeeds.

## Browser frame pacing

The browser adapter measures animation callback intervals separately from submitted frames. Automatic pacing starts at 60 Hz on Standard or 30 Hz on Compact. When the browser supplies at least 80 callbacks per second, a faster target needs two qualifying GPU windows. The first qualifying window alone suffices if it is the initial measurement, includes at least 24 distinct GPU samples and its p95 fits 56% of the faster target interval. A change records the sample count, p80, p95 and reason. The upper limit is 120 Hz on Standard or 45 Hz on Compact. On a 120 Hz display the respective upper targets are 120 and 40 Hz. Two slower batches can bring the rate back down. Without timestamp queries the initial target remains active. The worker takes one request at a time. Missed slots do not build up a queue.

A game may expose `command("output",{mode:"hdr"})` in JSX to choose `auto`, `sdr` or `hdr`, as [HDR output](hdr-output.md) describes. Read `ui.game.display.output` for the requested and live modes. A game may expose `command("frameLimit",{hz:60})` in JSX. Supported settings are 30, 40, 60, 90, 120 and `"auto"`. The preference is local. Read `ui.game.display.frameLimit` and `targetHz`. An attached development instance returns `metrics.cadence` with callback rate, submitted target, timing percentile and recent transitions. Rate, interval, GPU cost and observed scanout are different measurements. The player has no sensor for physical scanout. The fixed simulation step is unchanged.

Use `profile.measure` with `frameLimit` to hold the presentation target at 30, 40, 60, 90 or 120 Hz for a portable UI game. Leave it out to exercise automatic pacing. Each trial opens a fresh context. It uses the same local frame cap setting the game reads. A check compares the requested cap with the actual player mode. A fixed cap sets a ceiling and cannot guarantee that frame rate.

```js
const measurement = await call("profile.measure", {
  session, build, requestKey, profile: "standard",
  warm: true, seconds: 30, frameLimit: 90, scale: 0.88
})
return measurement.pacing
```

`pacing.groups` splits the measured window by the target at submission. Each group includes frame count, elapsed interval sum, average rate and timing distributions in milliseconds. `displayMs` estimates the browser refresh interval. `submitDelay` starts at the animation callback timestamp and ends when the player has collected inputs. `receipt` covers the worker round trip. `inputGap` measures spacing between consecutive input samples. `replyGap` measures spacing between corresponding worker replies. Both omit the first sample, changes of target, gaps in the sequence and missing observations. `busyCallbacks` counts callbacks during an outstanding frame. `heldCallbacks` counts callbacks the scheduler skipped when the worker was idle. Some busy callbacks would also have been early. Neither count establishes missed scanouts. GPU timestamps match by frame ID. Ambiguous and missing rows count toward `unmatchedGpu`. A player without the extra columns reports `pacing.available: false` and retains its overall measurements.

Repeat tests at a fixed cap and scale to separate scheduling differences from GPU work. A comparison that changes one environment filter without moving the camera describes that specific scene and hardware, and cannot replace the complete route protocol.
