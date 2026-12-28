# Preview and authoring jobs

Use a fresh key for a new observation. Identical retries can return the original evidence and timings. Run in a session with read and execute grants, plus stage and commit for edits. By default (`backend: "auto"`), `render.capture`, `render.sweep`, and `view.diagnose` run natively on the warm headless `psychoengine-player` GPU worker (Metal/Vulkan/D3D12, zero Node/Playwright/Chromium download required). Pass `backend: "browser"` (which provisions Node, Playwright, and Chrome for Testing on demand) only when verifying browser parity, DOM shells, or `export.web` bundles.

## Capture

In a .psy authoring program, start with `const {scene,render}=studio()`. The initial revision is ctx.revision. Use scene.snapshot() for the current revision ID, await scene.update(ops) to commit and await scene.undo() to invert the last update. An explicit undo argument identifies the **edit to revert**. Earlier commits survive a later script error.

```js
const {scene, render} = studio()
const bow = {eye:[12,1.98,11], target:[5,1.4,0], fov:38}
const shot = await render.capture({camera:bow,tick:160,warmup:16})
const sheet = await render.capture({
    views:["camera","$game",bow,{eye:[0,24,18],target:[0,0,0]}],
    tick:160, resolution:[640,360]
})
const clip = await render.capture({
    camera:bow, tick:80, duration:2, fps:24, audio:true, format:"mp4"
})
await render.close()
return {image:shot.image.id, sheet:sheet.image.id, video:clip.videoPath, audio:clip.audioPath}
```

A camera ID uses its authored transform. $game uses the gameplay camera. Omit camera to use gameplay with an opening camera fallback. Use an inline lens for a temporary view, fov in degrees. Name additional cameras by creating entities with a Camera component. Captures start at the opening state or use a supplied recording. Ticks are absolute at 60 Hz. Clips sample the nearest tick for each frame. Verify digest and tick before comparing.

On the default native backend (`backend: "auto"` or `"native"`), omitting `build` stages `world.json`, compiled `orders.venom`, and cooked assets directly from the revision without bundling `player_bg.wasm` or Brotli archives. Subsequent captures reuse the warm `psychoengine-player` GPU worker (keeping `wgpu::Device` and compiled shader pipelines resident) and hot-reload only the changed tier—scripts/lighting, materials, visual models, or full level commit—in place. When `build` is explicitly pinned or `backend: "browser"` is selected, the host seals/loads the web build instead. Check `backend`, `warm`, `loaded`, `reloaded`, `build`, and `elapsedMs`. The worker expires after three idle minutes; `render.close` releases it early and stops a capture in progress. A capture can start in any level and cross into another.

Resolution defaults to 1280×720 per view, min 64×64 and max 3840×2160. Warmup defaults to 16 draws at the same tick and accepts 0–96. Materials with virtual texture tiles load the view's tiles first, as extra draws reported in `virtualTiles`. `settled:false` means the view still wanted tiles. Textures are always at full detail here, even where a full texture pool blurs them in the player. Use `source:"live"` to see that. Live cloth, hair, ribbons and droplets, fire and splashes of detailed `fluids` and the foam of an `ocean` are simulated on the way to a picture, from up to 8 seconds before it. That can add several seconds to a picture of a detailed fire. In a streamed world `streamedCells` reports the same way whether the ground and objects of every cell in view were loaded. Choose 1–8 still views up to 16 million combined pixels or one camera with up to 600 frames (`frames: 2..600` or `duration` in seconds up to 60 s) at 1–60 fps and 300 million total pixels. Clips encode to verified VP9 WebM (`format: "webm"`, default) or H.264 MP4 (`format: "mp4"`, even width/height required, using AVFoundation on macOS or FFmpeg elsewhere) with a PNG poster and JPEG thumbnail. Set `audio: true` on any clip to synthesize the deterministic 48 kHz stereo simulation mix (music, ambient beds, cues, procedural DSP graphs, continuous streams and spatial listener movement), mux it into the video (Opus in WebM, AAC in MP4) with verified waveform alignment, and retain the standalone WAV in `audioPath`. `audioReport` counts the `cues` that started and the sounds `dropped`. `maxDriftSamples` is the largest gap between where a sound was asked for and where it began, and `null` when none started. `continuous` holds the state of the stream that plays continuous sounds. Set optional `pass` (`beauty`, `direct`, `indirect`, `specular`, `normals`, `shadows`, `albedo`, `bounce`, `emission`, `fog`, `material`, `localRadiance`, `airVisibility`) on any still or video clip to inspect lighting or G-buffer behavior in motion. Set `interface: "composite"` to draw the player's interface into the picture or clip, or `"layer"` to get it beside a clean still as a PNG with alpha (`interfaceLayers`). It runs from tick 0, so captions and transitions stand where they stood in the game. Menu choices are not in a recording. Pass `{mode,phase,size,settings,viewport}` for another phase, `settings` such as `{captions:false}`, `viewport` fields such as `textScale`, or the window's `size` in CSS pixels when the picture is smaller or larger than the window. Without it a capture has no interface. Each artifact is capped at 64 MiB. Use `film.render` / `film.direct` for larger deliveries.

A capture has no time limit while it advances through its replay, frames, audio and encoding. It fails within a minute if the worker hangs, at once if the worker dies, and after four minutes without getting further, even if the worker still answers. The error names the phase and frame it reached. Hanging up, for example by stopping the CLI, cancels it.

For a long still or clip set `background:true`. The call seals the build and returns a job `id`. Poll `job.status` for `progress`: `phase` is `load`, `queued`, `replay`, `frames`, `listen` (the simulation run for sound), `audio` or `encode`, with `completed` and `total` where they are known. `job.wait` returns the usual capture in `result`. `job.cancel` stops it within a few seconds. One session renders one capture at a time, so others wait behind it.

```sh
pe --session "$SID" render.capture --camera '$game' --duration 22 --audio true --format mp4 --resolution '[992,558]' --background true --key long-1
pe --session "$SID" job.status --job "$JOB"
```

For a picture with exact light, soft shadows, reflections of everything and real refraction, add `pathTrace:true` or its settings to a still. It is slow and never what players see. Read `pathTrace[0].notTraced` in the result before you trust it: it names what the picture leaves out. The first picture of a project compiles its shader, 10 to 30 seconds. `film.*` and `runtime.capture` take the same setting. It needs the native authoring player: run `./scripts/native.sh` once. See `docs/path-tracer.md`.

```sh
pe --session "$SID" render.capture --camera camera --tick 160 --resolution '[1280,720]' --path-trace '{"samples":256,"denoise":true}' --key traced-1
```

Use `await render.compare(before,after)` for equal-size images. A fail verdict reports visible differences, which may be intended. Check `conditionsMatch`, `mismatches` and `difference.changed`. CLI preview paths point to project-local evidence (`previews`, `videoPath`, `audioPath`). MCP includes up to four recent JPEG thumbnails for image-only models plus `resource_link` references (`video/mp4`, `video/webm`, `audio/wav`) on MCP 2025-06-18+ so native video/audio models can consume clips directly. Use `artifact.read` for original bytes. Direct CLI examples follow.

```sh
pe --session "$SID" render.capture --camera camera --tick 160 --resolution '[960,540]' --key preview-1
pe --session "$SID" render.capture --camera camera --tick 80 --duration 2 --fps 24 --audio true --format mp4 --resolution '[960,540]' --key clip-1
```

## Budget and recovery

| Command | Default steps / heap MiB / timeout ms | Maximum |
| --- | --- | --- |
| script.run | 10,000,000 / 64 / 190,000 | 20,000,000 / 128 / 190,000 |
| script.submit | 100,000,000 / 128 / 600,000 | 500,000,000 / 512 / 1,800,000 |

Use --max-steps, --heap-mib (or JSON heapMiB) and --timeout-ms. Script execution uses thread CPU time. The host also checks elapsed time before each call. An in-flight host call has its own deadline. Keep source within 128 KiB, each call under 1 MiB, total host results within 8 MiB and at most 128 calls. Inspect usage and subtract hostLines from error line numbers. Gameplay limits are independent.

```sh
pe --session "$SID" script.submit ship.psy --max-steps 150000000 --key ship-1
pe --session "$SID" job.status --job "$JOB"
pe --session "$SID" job.wait --job "$JOB" --timeout-ms 120000
```

Use `await checkpoint(25,{next:4})` in submitted scripts. Store a small JSON cursor within 64 KiB. Poll progress.checkpoint, then read result.result and result.previews on success. Repeat job.wait if still running. To cancel use `job.cancel "$JOB" --key stop-1`. Cancellation withdraws the lease. Work already running may finish, but the worker checks its lease at host calls and before publishing. Resume from progress.checkpoint or error.lastProgress.checkpoint by passing the cursor as input to a new submission and reading ctx.input. Verify any previously committed edits first. Checkpoints store only the JSON data you supply.

## Inspect a synchronized frame

Use `passes` for diagnostic capture. Without that option the regular preview, sheet and clip workflow is unchanged. Run this as a `script.run` body in a session with read and execute access.

```js
const {render} = studio()
const frame = await render.capture({
  tick: 360, resolution: [960, 540],
  passes: ["beauty","depth","normals","albedo","objectIds","direct","indirect","shadows"],
  previewStops: {indirect: 4}
})
const pixel = await frame.inspectPixel(480, 270)
const region = await frame.inspectRegion({x: 450, y: 240, width: 60, height: 60})
const files = await frame.export("./diagnostics")
return {capture: frame.data, pixel, region, files}
```

Use `passes:"all"` for the complete renderer set, including cost, velocity, wireframe and `skin`, which shows how thin skin is and how much of its scattering the screen pass takes. Each request pins one build, camera and replay. Supply `build` and either `recording` or `run` to reproduce inputs. Set `camera.alpha` for sub-tick interpolation. A camera override is an object, not a camera ID. For frame comparison call `await frame.compare(previousFrame, "beauty", {threshold:2})` and inspect both differences and mismatched conditions. Return `frame.data` for JSON without methods.

`previews` lists the PNG files with the beauty picture first, and `paths` gives the file of each pass by name. `captures` holds their evidence IDs. Read the raw `buffers` handles with `view.buffer`. Top-left pixel coordinates are zero based. Object IDs, material IDs and depths share the sight buffer. Geometry samples refer to the front surface. Particles and postprocessing can affect the displayed beauty image independently. The 128 MiB readback limit applies to all requested channels together. Reduce resolution or request fewer passes if necessary. Optional `previewStops` adjusts only the PNG displays of selected direct, indirect, specular, localRadiance, bounce, emission and fog channels by up to 12 stops in either direction.

Look at the mesh itself when the light looks wrong. One `pass` or several `passes`, by problem:

| Problem | Pass and what the fault looks like |
|---|---|
| Dark seams, bumps lit from the wrong side | `tangentSign`: magenta |
| Texture mirrored, stretched, upside down | `uvChecker`: digits backwards, long squares, arrows down |
| Texture repeats or shows a neighbour's part | `uv`: blue |
| Faces missing, black or lit from behind | `backfaces`: red |
| Dents, pinches, facets | `matcap`, `geomNormals`: a break in the shading |
| Bent normal or bad normal map | `geomNormals` against `normals` |
| Wrong shine | `roughness`, `metallic`, `ao`: 0 black, 1 white |
| Wrong place | `position`, `depth`, `ids` |
| Wrong light | `direct`, `indirect`, `emission` |

With `pathTrace` a still gives the same passes from the path tracer. `direct`, `indirect` and `emission` then add up to the picture.

CLI and MCP use `render.capture` and `render.export` with a session and unique request keys. Export takes the returned `manifest` ID and a fresh single folder name. It writes PNGs, zlib-compressed numeric buffers and frame.json with channel layouts and checksums under the project's private .engine/captures directory.

For a running instance use `render.capture({source:"live",attachment:ctx.input.attachment,passes:"all",hdrPoints:[[0.5,0.5]]})`. This captures the next presented image, frame stamp, camera and requested normalized HDR samples on the attached instance. Replay-only channels appear in `unavailable`. Live capture never starts a replay, changes the camera or pauses gameplay.

To capture a synchronized live video + audio clip from a running development game (for motion, gameplay feel, VFX, UI transitions and live Web Audio inspection), pass `frames` (`2..300`), `durationMs` (`100..10000`) or `duration` (`0.1..10` s) with optional `fps` (`1..60`, default 24), `audio: true`, `buses` (default `["master"]`) and `format: "mp4" | "webm"` to either `runtime.capture` or `render.capture({source:"live", attachment, ...})`. If the game's `AudioContext` is not active yet (for example before a user gesture unlocks playback), the video still captures cleanly and reports `hasAudio: false` with the exact reason in `audioUnavailable`.
