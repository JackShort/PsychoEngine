# Fixed-tick GPU history for offline film

This page is about films of older builds, whose plugins came with GPU graphs of their own. Those graphs and their history left the renderer together, so current players refuse `pluginHistory`, and rebuilding a game does not bring it back. The cloth, hair, ribbons and droplets of a current build [go through every tick before an exposure](cinema.md#cloth-hair-ribbons-and-droplets) without an option, also when their materials stream virtual textures.

A recorded game contains the committed simulation, including plugin state and published channels. A renderer can also own long-lived GPU buffers and textures. Jumping straight to one presentation sample does not reproduce the intervening writes to those resources.

Use `pluginHistory:"ticks"` on `film.plan`, `film.preview` or `film.direct` for effects that depend on those writes. The CLI, MCP and Psychoscript accept the same option. Omit it to keep the existing presentation cadence and memory use. A preview promotion preserves the option.

The player must support `filmHistoryVersion()` version 1. Select a matching offline player directory with `ENGINE_CINEMA_CLIENT` before planning. Use the same player when rendering, comparing and resuming. Its fingerprint is part of the plan.

```js
const p = await call("film.plan", {
  build: ctx.input.build,
  sequence: ctx.input.sequence,
  frames: [41, 79],
  pluginHistory: "ticks",
  outputs: ["png", "exr"],
  passes: ["depth", "motion"],
  requestKey: ctx.task + "/history"
})
const schedule = await call("film.schedule", {plan:p.plan, frame:79})
return {plan:p.plan, policy:schedule.pluginHistory, estimate:p.estimate.pluginHistory}
```

Pass the plan ID to `film.render`. Inspect `profile.pluginHistory` on completion, or read `historyUsage` on the rendered `film.schedule` channel. `film.resume` rechecks the pinned schedule and reconstructs missing media from the same clock. A fresh worker reconstructs its own cache. No GPU state is written into the game save or loaded from another project.

## How the clock works

1. The native director resolves one unjittered, centered camera per committed source tick. This includes camera tracks, tracked subjects, actor layers, weather, shot lights, level changes and speed ramps. When the timeline visits a source time repeatedly, the first visit wins. In uncovered gaps, the nearest shot endpoint holds its authored track time. The game camera, scene, weather and subject transforms still come from the actual source tick. A missing required binding fails planning. A hold, dissolve or reverse does not run the simulation backward.
2. The browser verifies all replay state hashes against the native ledger. The GPU clock starts at tick zero with initialized storage. A committed level transition or same-room restart creates a new graph at that entry tick. Earlier levels have no surviving GPU resources to replay. Each retained history is scoped to the versioned timeline, sealed build, take integrity, state hashes, level visit, viewport and shadow resolution.
3. Each canonical tick refreshes game inputs and channels, runs eligible initialization, update, particle and compute passes in the validated order, then retains needed writable GPU resources. The first delta is zero. Later canonical deltas are one. `oe.ids.z` is the source tick plus one in this mode. Authored camera cuts reset the previous projection while preserving plugin storage.
4. Each presentation sample starts from the committed checkpoint for that tick. View-dependent compute still executes for the requested camera. Its writes are discarded before another presentation or canonical update can observe them. GI warmup, aperture and shutter samples, masks and motion predecessors cannot feed back into the timeline. The sample shader still sees the actual view and exposure. Author accumulated state in `update` or `particle` and use `compute` for per-view scratch.
5. The worker pins all distinct ticks for a continuous exposure before it starts integrating. This protects GI and motion history. Reverse or out-of-order requests restore the nearest cached predecessor within that visit, then run consecutive committed ticks. Sparse checkpoints support long seeks. Binomial checkpointing divides the remaining replay interval into smaller sections for reverse playback. Worker batches, new sessions and resume can repeat preroll. They share no cross-process GPU handles.

The source clock is independent of selected output frames, pass order and sampling seed. A deliberate change to the sequence camera, shutter distribution, projection, coloring or renderer can still change the image. Exact pixel comparisons require the same device, deterministic shaders and equivalent sample inputs. GPU data races, device-dependent floating point and genuinely different exposure intervals remain outside this guarantee.

## Work and limits

Simple compute graphs use camera and environmental uniforms directly. They avoid meshes, rasterization, shadow maps, GI and presentation. If compute needs scene color, depth, opaque normals, IDs or scene lighting, its canonical tick renders a cold scene at the planned resolution with eight rays. In package order, a previous package may write color or depth before another package samples it. Those earlier draws run in their original order. The renderer skips all remaining plugin draws, final post effects and film accumulation. Even one scene-dependent compute pass can make a long initial seek expensive.

| Bound | Behavior |
|---|---|
| 16,384 source ticks, including zero | A longer required history fails planning. |
| 16 MiB of camera rows and 8 million tick–span comparisons | Split long takes or simplify speed keys. |
| Up to 32 GPU checkpoints within 192 MiB of declared writable storage | Capacity depends on graph resource sizes. A continuous exposure requiring more distinct ticks than fit fails with the required and available slot counts. |
| Per worker, eight times the source tick count, clamped to 256–65,536 updates | Excessive reverse work stops explicitly. Re-attesting a new browser batch creates a fresh counter. |

The plan reports presentation draws separately from `estimate.pluginHistory`. Actual per-invocation costs include canonical `ticks`, `computeOnly` ticks, fallback `sceneDraws`, checkpoint `saves`, `restores`, cache `hits`, `copyBytes` and peak declared resident checkpoint bytes. `seconds` measures wall time around history work, including simulation seeks, bounded GPU queue drains and restore submission. It is not a timestamp-query GPU duration. Reused frames retain their original per-channel receipts. Reported copy volume excludes CPU channel uploads, scene copies and driver overhead.

## Reproduce

Use a locally built CLI, the matching older WebGPU player and the standard browser prerequisites. The following tests create private blank projects. Only the fixture's own generated frame is deliberately interrupted for the resume check.

The public fixture publishes a CPU channel, advances a recurrence through a storage buffer and texture, and deliberately writes per-view scratch. The visible channels provide a numerical comparison with an independent scalar reference. It also exercises an explicit browser restart, 30 and 60 fps, a backward revisit, multiple GI and lens samples, isolated output, and a missing-frame resume. The scene variant samples depth and the color of an earlier package. The level variant seeks between visits to the same room.

The seek case visits ticks 240, 122, 122 and 240 in that order. The second visit to each tick must reproduce its first PNG exactly, and the first rewind must use a checkpoint. The fixture measures a four-second take with synthetic shaders. Larger packages and scene inputs can have very different time and memory costs.

An identical single-sample subset must match the full render byte for byte. A second isolated test deliberately changes the exposure to six samples, adds two GI warmups and requests motion and depth. Accumulation in 32-bit float can round a uniform color differently, so this comparison checks a linear mean difference below 0.000001 and a maximum display difference of one RGB8 code value. `film.compare` also reports that these schedules differ.

In the measured 192×128 WebGPU run, the first seek needed 241 canonical updates. The rewind needed 15 more and both repeats used cached snapshots. Both pairs matched byte for byte. Preroll used no scene draws, 500 bytes of peak checkpoint storage, 600 bytes of GPU copies and 116.4 ms of wall time on this run. These measurements cover the generated fixture only. The separate CPU schedule checks model the cache with integer storage and do not measure GPU throughput.

The single-sample subset matched all 73,728 RGB channel values. The six-sample isolation test differed by one code value in two channels. The linear mean changed by 1.8 × 10⁻⁸. Its overall `film.compare` match is false because that check also requires identical schedules. Using the same six-sample schedule, the scene-dependent and compute-only fixtures returned byte-identical PNGs.
