# WebGPU measurements

The browser report lists the fields in `columns.cpu`. A row covers one simulation tick. Use its tick number to compare it with a desktop profile. The four consecutive spans below sum to `simulationTick` in milliseconds. The separate `vm` time falls inside `prePhysics`.

| CPU field | Portion of a tick | Older column name |
| --- | --- | --- |
| `prePhysics` | Start through script execution, navigation and pre-physics hooks | `orders` |
| `physics` | Physics step, including contact and joint solving | `steering` |
| `commit` | Post-physics work up to the start of publishing the step | `crowd` |
| `trail` | Publishing, bookkeeping and accepting the result | `resolution` |

The older names remain available under `quantiles`. For render scale use `quantiles.scale`. To estimate how often a player sees a late frame in a fixed replay, use the intervals between frame receipts. Several ticks can arrive with one image.

The `wire` metric counts response bodies on the cold navigation. On a warm profile the first navigation primes the cache and supplies this measurement. `coldTransfer` records bytes received for startup files, direct `.br` requests, repeated transfers and allowances for declared startup items without a request by the menu. Each observed representation is charged at its own size, including retries. Unrequested assets use the negotiated host policy. Wire cost is at least the observed total for the first load. Missing entry or manifest data yields `null`. `observedBytes` measures traffic up to the ready menu on the measured navigation itself. Headers and transport overhead are outside these body counts. See [startup delivery](startup.md) for fallback tests.

`profile.measure` drives a sealed, independent web player over loopback. It clicks a real enabled control from the portable interface, waits for active play, issues declared actions and observes game timing marks. It does not attach development tools, read images or replace the renderer. Each request launches a fresh browser. Set `warm: true` to prime its cache and navigate again before measuring. The test server limits all response streams against one shared wire budget. Standard uses a 1920 × 1080 viewport, 20 Mbit/s and 50 ms latency. Compact uses 1280 × 720, 10 Mbit/s and 80 ms. Report the real viewport, compressed startup bytes, observed bytes through first play and the first accepted input separately.

`profile.measure` accepts a build, session and unique requestKey. Supply `profile` and `seconds` and optionally `start` and `actions`. Otherwise it reads the project’s `presentation.workload`. A sample schedule is `[{"at":0.25,"down":"ArrowRight"},{"at":0.6,"up":"ArrowRight"},{"at":0.82,"node":"look"}]`. Times are fractions of the measured window. Keyboard taps use `key`. `scale` locks spatial resolution to 0.46 through 1. Omit it to use the player’s normal render scale.

**Dynamic resolution is opt-in.** Browser and desktop players start at a fixed render scale of 1.0. The player chooses its output size separately, so a compact profile, a window resize, a headset or a device limit can still affect the dimensions. Automatic quality and frame pacing do not enable dynamic resolution.

Use `command("resolution",{scale:"auto"})` to opt in and `command("resolution",{scale:1})` to return to 100%. A number such as `0.8` locks a lower ratio. The browser and desktop players remember the selection. Older desktop builds saved `"auto"` even when the player never chose it. Those unmarked entries start fixed until the player opts in again. Older numeric preferences still apply.

The browser and desktop adapters keep an independent scale for the spatial buffers and resolve them through **TSR (Temporal Super-Resolution)** (`screen.wgsl`). Sub-native frames (`scale < 0.99`) reconstruct each resolve-grid pixel with a sub-pixel jitter-aware Lanczos-2 / Blackman-Harris 3×3 filter in Karis tone-mapped space (preserving thin lines and HDR highlights without ringing), extend the Halton(2, 3) jitter sequence from 8 phases (`scale >= 0.95`) to 16 phases (`scale < 0.95`) for full 2×2 sub-pixel coverage at 50% scale, combine closest-depth velocity dilation with depth-plane consistency, velocity-divergence, and spatial variance-ratio disocclusion checks (keeping Reverse-Z viewmodel layers strictly isolated), scale temporal accumulation horizon with the upscale factor while honoring `vectors.z` reactive masks, and apply bounded AMD-style RCAS micro-contrast recovery in `present` (active gently only when `scale < 0.99` on the Film curve; strictly zero at native `scale >= 0.99`, in debug/Neutral/Linear bypass modes, or when `shading.tsrSharpening: false`). Live TSR telemetry (`mode`, `internal`, `resolve`, `scale`, `active`, `rcasEnabled`, `rcasGain`, `jitterPhases`) is exposed under `renderer.report().shading.upscaling`. Offline film captures (`film.is_some()`) never run temporal resolve or RCAS.

**Outlines that move.** Where a figure passes a wall, or the camera passes a post, the two sides of the outline move differently. The history then follows the nearer side, as long as that side was in the last picture too. The share of the pixel it covers is kept, and what showed beside it is replaced by what lies behind it now. A place that an outline has just left starts anew, so nothing of the figure stays behind. Wherever there is no history to use, the pixel is smoothed along its edge within the current picture, and the next two pictures count as much as the first. A line thinner than a pixel is met in some pictures only. What is there now counts for most when it shows up again, and an outline is read from the history more sharply than the rest, so blades, ropes and hair neither widen nor fade.

When enabled, dynamic scaling consumes timestamp batches by submitted frame ID, waits for sustained pressure unless the reading is far over the budget, quantizes scale steps to clean even pixel dimensions (`quantizeScale` / `quantize_scale`), enforces a minimum resize dwell cooldown, and uses asymmetric hysteresis with oscillation damping (raising `promoteWindows` from 6 up to 18 and tightening the rebound headroom margin after drop-promote-drop reversals) so borderline loads never sawtooth-chatter or thrash render targets. Promoting the scale requires at least six qualifying windows. The current p90 GPU duration must fit both 65% of the GPU budget and 88% of the current presentation interval multiplied by the square of the current scale divided by the proposed scale (scaled by the rebound margin after reversals). This reserves room for the extra pixels on fast displays. The recorded `promotionBudget` is the lower limit in milliseconds. A missed-frame fallback operates when GPU timing is absent. Changes are recorded with the measurement. Changing the output size clears temporal reconstruction. A change limited to internal scale retains display-sized history and exposure. Automatic resolution stops at a floor: `0.50` on Standard, in the browser as on the desktop, and `0.58` on Compact and Mobile in the browser. In a dense forest at 2560×1440 on an M2 Max, a scale of `0.50` took 15.2 ms and `0.66` took 18.4 ms. In motion both flickered alike (11 to 14% and 10 to 14% of the edge pixels), but 18% of the edges were clearly off from the full-size picture instead of 7 to 9%. Stopping earlier costs more, because features go at the floor: in a cabin lit by lamps, the picture at `0.50` was off from the full-size one by 0.56 of 255 on average, the one at `0.66` without traced light by 1.5, and without soft shadows as well by 1.8. When timed GPU p90 stays above `1.8×` the profile GPU budget for two consecutive windows at the floor, `QualityController` (`Relief` on the desktop) steps down optional shading toggles in least-noticeable order (`meshTracing` → `sunDetail` → `softShadows`/`localSoftShadows` → `ambientOcclusion` on Standard; `sunDetail` → `ambientOcclusion` on Compact/Mobile) and promotes back to full quality over six qualifying headroom windows (`< 65%` of budget) before raising scale above the floor. Fixed-scale, planar, and offline capture modes never activate quality relief. Memory is weighed separately, by the same rule in both players. The budget is the one the renderer resolved for the game (`game.budgets.rendering.gpuBudgetMiB` when the project sets it, otherwise 384 MiB on Standard and 192 MiB on Compact and Mobile; project overrides do not apply to those two). Over budget, the scale drops until the estimate fits, and it is not raised to a size that would not fit. On Standard, when even the floor would not fit, memory leaves the scale alone and only the GPU decides, because a lower scale frees just the scene's own targets. Compact and Mobile still drop to the floor. `inspect().metrics.resolution.memory` reports `bytes`, `budget`, `leastBytes` (the estimate at the floor), `over` and `scaleCanFit`: `over` without `scaleCanFit` means the content itself needs trimming or a larger budget. Active relief state and transition history are exposed in `inspect().metrics.qualityRelief`, `inspect().metrics.resolution.relief`, and `game-resolution` performance marks. The projection, live GI, full population, display-size interface and fixed simulation tick are preserved. The planar renderer ignores this policy. Project JSX can call `command("resolution",{scale:0.8})` or `command("resolution",{scale:"auto"})`. `ui.game.display` exposes the profile, mode, current scale and active relief tier. This is local player state.

**What counts as the frame's GPU time.** It runs from a small mark ahead of the frame's first pass to the end of its last one, so work without timestamps of its own counts too, such as the compute work of plugins. When a frame begins while the one before is still being drawn, that time belongs to the earlier frame. This is the first number of each row that `renderer.timings()` returns and the `p50` and `p90` below. Work that is submitted ahead of the frame, such as uploads, isn't in it. Without timestamps the controller goes by missed frames.

**When the scale goes down.** Readings come in windows of about 32 frames, and the budget is 12 ms on Standard and 24 ms on Compact and Mobile.

- *Over the budget* (`p90`) for two windows: one step of 6 to 18%, with the reason `gpu`.
- *Far over it*, when the middle reading `p50` is above 1.5 times the budget: at once after one window, to the scale at which the time would fit if all of it went into pixels. The reason is `gpu far over`. A few long frames don't move the middle one, so loading or a dragged window lowers nothing. If that scale is within 0.02 of the floor, it goes to the floor.
- *Little gain.* Once steps down have taken a quarter of the pixels, the controller looks at what they saved. If that is less than a quarter of what fewer pixels could save, the time goes into something else, for example a simulation. If two such windows follow each other, the scale returns to where it stood, with the reason `little gain` and the part in `saved`. It then stays for loads within a factor of 1.25 of those that it tried, whose least and greatest reading `unhelpedMs` gives. That ends after 24 windows within the budget, or with a pause, another scene or another size.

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

## Time a recorded run on the desktop

```sh
./pe pace dist/game.app fight.report.json --size 1728x1080 --passes
./pe pace old/game.app fight.report.json new/game.app fight.report.json --turns 3
```

It plays what `--report` or a `record` step wrote, in a hidden window, in real time and to its last tick. For each quarter of the run it prints the time between pictures (median and 95th percentile), the time on the graphics card, and where the processor spent the rest. Pictures of the menu do not count. `--passes` times every pass by its own name and lists the means of the last quarter. Play it again with a smaller `--scale` (at least 0.5): what stays the same is the cost of the vertices, what shrinks with it is the cost of the pixels.

With several pairs the players take turns, so a warm or busy computer slows all of them alike. Nothing else should use the graphics card meanwhile. `--after '{"phase":"menu","node":"start"}'` names what to wait for before the run starts, `--tick` stops earlier, `--out DIR` keeps the files, and `--json` prints one value.

## Change a shader in a finished game

```sh
./pe verify --play dist/game --seconds 5 --shader main=try/main.wgsl --report try.json --pictures try
```

It opens the export in a browser with your copy of `packages/render/shaders/main.wgsl` in place of the one it was built with, and nothing is built again. Give as many `--shader NAME=FILE` as you like. NAME is a core shader or a plugin's, such as `atmosphere/clouds`. A finished game holds only what its scene needs, so each change goes where the words around it are found. `shaderOverrides` in the report says in which shaders that worked, and the command fails if it was none.

`gpuPassTimings` in the report has the time of every pass. To see what a step costs, take it out and compare `minMs`, the smallest time. On a computer that does other work it is the only one that stays the same from run to run, and even so take both in turns a few times.

## See what the threads do on a Mac

```sh
./pe profile dist/game.app fight.report.json --from 9000 --seconds 5
./pe profile 4711
```

The first plays a recorded run like `pe pace` and looks at all threads from that tick on, or from the middle of the run. The second looks into a program that runs already, such as the engine during a long command. Both list the functions by the time each spent and say how busy each thread was. The build needs its names: `PE_NATIVE_SYMBOLS=1 ./pe export … --target native --app`, `./scripts/native.sh --symbols` or `./scripts/build.sh --symbols`.

For a thread that shares work with helpers, a tree headed `alone` follows. It holds only what that thread did while its helpers had nothing to do. More threads cannot shorten that part, so look there first when a game is no faster on eight threads than on two. Functions that only pass on to a single other one are left out. Other programs that keep the cores busy do not move work into this list, but they make everything in it look longer. `--out FILE` keeps the whole profile with every call.

## Reading a result

A first response contains the metrics, checks and `evidence` ID. Use `artifact.read` with `offset` and `bytes` to retrieve full records in chunks. `scripts/artifact.py` is a command-line reader. For the frame, CPU and GPU sample arrays see the matching `columns` array. Rows have distinct IDs. A GPU timestamp belongs to the matching submitted frame, even if received later. Missing measurements are unavailable. GPU timers can overlap, so summing individual pass times does not measure the frame. Worker encoding, simulation, callback intervals, GPU execution and display scanout are distinct. The browser does not establish physical display scanout. Memory totals are engine estimates.

`profile.compare` takes `left` and `right` `evidence` IDs. It checks the browser, platform, adapter, profile, viewport, harness and workload before subtracting measured scalar metrics. `changes` reports build, module, manifest and revision differences. These are useful when comparing a change on the same workload. The caller interprets the difference, sample variance and significance. For an in-progress instance use `runtime.window` and `runtime.trace` with a profiling subscription. That separate instrumented path includes detailed custom spans, counters and GPU lanes.

## Find where the time went (`profile.triage`)

`profile.triage` reads timings that exist already. Name one source:

| Source | Argument | Steps | What it can tell apart |
| --- | --- | --- | --- |
| A run of this session | `run` | Ticks, on this computer | The phases of a tick and each script module |
| The report of `profile.measure` | `evidence` | Frames, in the browser | On the CPU `simulation`, `encode` and `streaming`. On the GPU each pass |
| A recording of `runtime.trace` | `evidence` | Frames, in the browser | The stages of the worker, the scripts and each GPU pass |

`target` takes either. A run is played again with clocks, so its times differ a little from one call to the next. Times of a run and of a browser do not compare.

```sh
./pe --session "$SID" profile.triage --run "$RUN" --budgetMs 4
./pe --session "$SID" profile.triage --evidence "$AFTER" --baseline "$BEFORE" --top 5
```

- `summary` has a row for each lane, `cpu` and `gpu`: the first and last step, the mean, the 50th, 95th and 99th percentile, the maximum, and how many steps took longer than `budgetMs`. The budget is a sixtieth of a second unless you give one. `status` is `over_budget` if any step did.
- `callTree` nests the parts by the time in which they ran. `ms` is the mean of a step, `selfMs` what is left without the parts inside. GPU passes can overlap, so their times may add up to more than the frame.
- `flamegraph` has the same as folded stacks with microseconds over all steps. Flame graph viewers read these lines.
- `bottlenecks` ranks the parts by `selfMs`. `slowMs` is the same mean over the slowest twentieth of the steps. A part whose `slowMs` is much larger than its `selfMs` makes the spikes.
- `spikes` lists the slowest steps over the budget, or over twice the median, and up to three parts that took longer in them than usual.
- `regression` is there with `baseline`, which is an earlier source of the same kind. `verdict` is `slower` or `faster` if the mean of a lane changed by more than a twentieth, and `changes` ranks the parts by the difference.

`center` and `radius` keep only the steps around one tick or frame, and `spike` those around the longest call of a part, such as `physics`. `top` limits the ranked lists, 8 by default. The answer gives no advice on how to fix what it finds.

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
| `hits`, `builds`, `fullDraws` | Reuses, static builds with composition and full redraws |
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

```sh
pe --session "$SID" profile.measure --build "$BUILD" --profile standard \
  --warm true --seconds 30 --frame-limit 90 --scale 0.88 --key pacing/90
```

`BUILD` is a sealed build with a web player. In the result `pacing.groups` splits the measured window by the target at submission. Each group includes frame count, elapsed interval sum, average rate and timing distributions in milliseconds. `displayMs` estimates the browser refresh interval. `submitDelay` starts at the animation callback timestamp and ends when the player has collected inputs. `receipt` covers the worker round trip. `inputGap` measures spacing between consecutive input samples. `replyGap` measures spacing between corresponding worker replies. Both omit the first sample, changes of target, gaps in the sequence and missing observations. `busyCallbacks` counts callbacks during an outstanding frame. `heldCallbacks` counts callbacks the scheduler skipped when the worker was idle. Some busy callbacks would also have been early. Neither count establishes missed scanouts. GPU timestamps match by frame ID. Ambiguous and missing rows count toward `unmatchedGpu`. A player without the extra columns reports `pacing.available: false` and retains its overall measurements.

Use `threads`, from 1 to 16, to say on how many threads an export with the [threaded browser player](live.md#optional-threaded-browser-player) computes its simulation. Without it the cores of the computer decide. The game stays the same, and `physics` and `simulationTick` under `quantiles` show what the threads save.

Repeat tests at a fixed cap and scale to separate scheduling differences from GPU work. A comparison that changes one environment filter without moving the camera describes that specific scene and hardware, and cannot replace the complete route protocol.
