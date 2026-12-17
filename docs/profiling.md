# WebGPU measurements

`profile.measure` drives a sealed, independent web player over loopback. It clicks a real enabled control from the portable interface, waits for active play, issues declared actions and observes game timing marks. It does not attach development tools, read images or replace the renderer. Each request launches a fresh browser. Set `warm: true` to prime its cache and navigate again before measuring. The test server limits all response streams against one shared wire budget. Standard uses a 1920 × 1080 viewport, 20 Mbit/s and 50 ms latency. Compact uses 1280 × 720, 10 Mbit/s and 80 ms. Report the real viewport, compressed startup bytes, observed bytes through first play and the first accepted input separately.

`profile.measure` accepts a build, session and unique requestKey. Supply `profile` and `seconds` and optionally `start` and `actions`. Otherwise it reads the project’s `presentation.workload`. A sample schedule is `[{"at":0.25,"down":"ArrowRight"},{"at":0.6,"up":"ArrowRight"},{"at":0.82,"node":"look"}]`. Times are fractions of the measured window. Keyboard taps use `key`. `scale` locks spatial resolution to 0.46 through 1. Omit it for normal automatic play.

The browser adapter keeps an independent scale for the spatial buffers. It consumes timestamp batches by submitted frame ID, waits for sustained pressure, and requires longer sustained headroom before raising quality. A missed-frame fallback operates when GPU timing is absent. Changes are recorded with the evidence. Resizing clears temporal reconstruction. The projection, live GI, full population, display-size interface and fixed simulation tick are preserved. The planar renderer ignores this policy. Project JSX can call `command("resolution",{scale:0.8})` or `command("resolution",{scale:"auto"})`. `ui.game.display` exposes the profile, mode and current scale. This is local player state.

## Reading a result

A first response contains the metrics, checks and evidence ID. Use `artifact.read` with `offset` and `bytes` to retrieve full records in chunks. `scripts/artifact.py` is a command-line reader. For the frame, CPU and GPU sample arrays see the matching `columns` array. Rows have distinct IDs. A GPU timestamp belongs to the matching submitted frame, even if received later. Missing measurements are unavailable. GPU timers can overlap, so summing individual pass times does not measure the frame. Worker encoding, simulation, callback intervals, GPU execution and display scanout are distinct. The browser does not establish physical display scanout. Memory totals are engine estimates.

`profile.compare` takes `left` and `right` evidence IDs. It checks the browser, platform, adapter, profile, viewport, harness and workload before subtracting measured scalar metrics. `changes` reports build, module, manifest and revision differences. These are useful when comparing a change on the same workload. The caller interprets the difference, sample variance and significance. For an in-progress instance use `runtime.window` and `runtime.trace` with a profiling subscription. That separate instrumented path includes detailed custom spans, counters and GPU lanes.

For the submitted pass order, logical texture lifetimes, physical slots and an image-equivalence check, see [WebGPU passes](graphics.md#allocation-and-measurement).

## Isolating diffuse lighting cost

In `profile.measure` the `gi` metric is just the probe update. `gi.cost` separately samples update plus integration for one fixed pose. The two controls use the same shader, all resident pages, shadows, probe updates, camera, time and tick. Only the indirect term switches off in the control. Subtract control forward time from full forward time and add the measured full update. Keep negative differences to show noise. The order alternates ABBA and BAAB. A settling frame precedes every arm. The report includes every matched pair, a signed block median, combined p95 and a coverage check. Below 95% timestamp coverage the timing cannot pass.

Use `shot` for a project camera, or supply `camera` with `eye`, `target` and optional `fov`. A tick and an even 16 to 256 `pairs` are optional. Set `scale` to match the recorded release route. The default is full size. This test fixes subpixel jitter and uses a passive offscreen camera with no visible HUD. Use `gi.measure` for the independent response, blocker, leakage, second-bounce and movement checks. A working probe pass alone does not qualify a build.

## Repeat a trial

From the engine folder with Chromium WebGPU, Playwright, and an existing authoring receipt, run the following. Supply project-specific shot names.

```sh
python3 scripts/benchmark.py target/four-banners08 --out target/measurement \
    --shot overview --shot clash --shot rider
```

Use `--notes` to record the machine, power and thermal conditions. Default runs include five cold starts and five warm 60-second routes per profile. Match the selected shots at the highest scene scale seen in that profile. For development, use `--profiles compact --cold 1 --warm 1 --seconds 6 --pairs 16`. A short trial does not qualify a device. Preserve the folder to resume with identical request keys, or choose a fresh folder for an independent measurement. `summary.md` links to the raw, gzipped JSON records. `summary.json` includes the settings, evidence IDs, adapter and conditions, individual misses and aggregate statistics. The report qualifies only the measured checks. Physical devices, other browsers, visual review and the other gates need independent evidence.
## Browser frame pacing

The browser adapter measures animation callback intervals separately from submitted frames. Automatic pacing starts at 60 Hz on Standard or 30 Hz on Compact. When the browser supplies at least 80 callbacks per second and repeated GPU batches show headroom, it can try a higher rate up to 120 Hz on Standard or 45 Hz on Compact. On a 120 Hz display the respective upper targets are 120 and 40 Hz. Two slower batches can bring the rate back down. Without timestamp queries the initial target remains active. The worker takes one request at a time. Missed slots do not build up a queue.

A game may expose `command("frameLimit",{hz:60})` in JSX. Supported settings are 30, 40, 60, 90, 120 and `"auto"`. The preference is local. Read `ui.game.display.frameLimit` and `targetHz`. An attached development instance returns `metrics.cadence` with callback rate, submitted target, timing percentile and recent transitions. Rate, interval, GPU cost and observed scanout are different measurements. The player has no sensor for physical scanout. The fixed simulation step is unchanged.

Repeat tests at a fixed cap and scale to separate scheduling differences from GPU work. A development comparison with `tests/radiance.mjs` changes one environment filter without moving the camera. Its results describe that specific scene and hardware, and cannot replace the complete route protocol.
