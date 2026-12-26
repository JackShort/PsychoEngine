# Cinematic direction

Use `studio().film` for offline stills and movies. The same API is available as `film.direct` through the CLI and MCP. See `guide cinema` for frame tracks, passes and the individual operations. For fast edits use `render.capture` instead.

## Direct a camera

Run this Psychoscript with script.run. A blank project includes a camera named camera. Set focus to a distance in metres or a subject ID. The camera can also be "$game" or an inline object with eye, target and vertical fov in degrees.

```js
const {film} = studio()
const shot = film.shot({camera:"camera", tick:160, duration:3, aperture:2.8, focus:8})
const proof = await shot.preview()
const still = await shot.still({quality:"master", resolution:"1080p"})
return {plan:proof.plan, still}
```

A short-form still freezes the simulation at the requested 60 Hz tick. A movie begins exposure at the shot origin and samples the centers of frame intervals. Select a frame of a stored sequence with `film.still({sequence:"arrival",frame:24})`. Use the same method with fromPreview to sample a saved preview's film clock.

## Keep the horizon steady

For an overhead move, set `stabilization` on a shot. This Psychoscript example carries the horizon over a fixed point. A separate roll track adds a deliberate bank in radians.

```js
const {film}=studio()
const move=film.sequence([{
  id:"overhead", camera:"camera", duration:1, tick:0,
  stabilization:{version:1,mode:"transport",up:[0,0,-1]},
  tracks:{
    eye:{keys:[{frame:0,value:[-.6,4,0]},{frame:23,value:[.6,4,0]}]},
    target:[0,1,0], roll:{keys:[{frame:0,value:0},{frame:23,value:.09}]}
  }
}], {fps:24})
return await move.preview({frames:[0,11,12,23]})
```

`transport` starts from an optional world-space up vector at each cut and carries the unbanked axes between film centres. `worldUp` projects a fixed up vector at each sample. Choose an axis that stays clear of the viewing direction. Both modes hold damping weights at shot and level boundaries. To keep the historical defaults or use `tracks.rotation`, omit stabilization. Inspect the final axes with `sequence.sample` in `views[].camera.stabilization`.

Use the same setting in a version 1 timeline, in a single `film.shot` or in each entry of `film.direct.shots`. A short-form shots entry can also include `follow`, `lookAt`, `local`, `dampingFrames` and `lights`.

## Set the depth interval

Specify `nearMeters` and `farMeters` as fixed values on a short-form shot or inside its inline camera. Use one location for each. In a full sequence, use `tracks.nearMeters` and `tracks.farMeters` for constants or keyed movement.

```js
const {film}=studio()
const camera={eye:[0,2,0],target:[0,2,-4],fov:42}
const insert=film.shot({camera,nearMeters:.012,farMeters:12,focus:.045})
return await insert.estimate()
```

Distances follow the camera axis in metres. The original range is 0.07–490. A directed range must stay within 0.01–10000. Separate the planes by at least 0.01% of near and keep far/near at most 100000. Check `sequence.sample` for `camera.focusOutsideClip`, `subjects[].depthClip` and the clearance test's near-plane contacts. Check `film.schedule` for the actual `camera.filmClip` pair at each shutter sample.

## Cut, estimate and deliver

```js
const {film} = studio()
const cut = film.sequence([
  {id:"wide", camera:"camera", tick:0, duration:2},
  {id:"near", camera:{eye:[3,2,7], target:[0,1,0], fov:38}, duration:2}
], {title:"Arrival", fps:24})
const estimate = await cut.estimate({quality:"review",benchmark:true})
const proof = await cut.preview()
return {cost:estimate.estimate, plan:proof.plan, image:proof.imagePath}
```

Durations are seconds rounded to the nearest frame with at least one frame per shot. A missing tick follows the sequence clock. Use dissolve on the incoming shot for an overlap in frames. Use tracks inside a shot for animated camera properties. For full control pass a stored sequence ID or version 1 timeline object in sequence. Use take for a saved route or recordingText to retain the exact recorded inputs. With neither, the engine replays from the opening state without player input.

Preview selects first, midpoint and last frame of each of the first 16 shots. Use frames or frame for another selection. Inspect the returned images before delivery. Promotion pins the approved revision, build, replay, camera and clock. It creates a fresh output plan covering the full sequence, including frames between the preview tiles. Keep the aspect ratio. To change the scene or timing, make another preview.

```js
const {film} = studio()
return await film.promote(ctx.input.plan, {quality:"master", resolution:"4k", format:"mp4", waitMs:0})
```

To deliver without a proof, call `shot.render(options)`, `cut.render(options)` or `film.render({camera:"camera",duration:2})`. A movie uses WebM by default. MP4 uses AVFoundation on macOS or a configured FFmpeg adapter. The default mix is stereo WAV. Use audio:false for silence or format:"png" for an image sequence without movie encoding. Master also retains OpenEXR. Successful results include the verified plan, imagePath, previews and, for a movie, videoPath and encoding.decoded. MCP returns inline JPEG previews. Check state and error before reporting delivery.

| Quality | Default resolution | Temporal × spatial | Warmup draws |
| --- | --- | --- | --- |
| preview | 640×360 | 1 × 1 | 2 |
| review | 1280×720 | 3 × 2 | 4 |
| master | 3840×2160 | 8 × 4 | 8 |

Use resolution "720p", "1080p", "4k" or an even [width,height] pair. Estimate reports draw counts and memory and storage estimates. Optional benchmark:true renders one sample frame with the requested settings. Its render time projection excludes encoding, audio, additional master formats and changes in scene complexity.

## Path trace a film

Add `pathTrace:{samples:256,denoise:true}` to the film options to follow light through the scene instead of using the game's renderer. Depth of field and motion blur are traced too. The samples are shared by the eight moments of a frame with an open shutter. Try one frame first and read `pathTrace.notTraced` and the frame's seconds. `film.resume` goes on after a stop and keeps finished frames. The native authoring player draws it: run `./scripts/native.sh` once. See `docs/path-tracer.md`.

## Check sharpness before rendering

Use `subjects:["hero","companion"],focusTolerancePx:1` in sequence.sample, film.plan, film.preview or the film options above. Sample at the target resolution. Each view's `depthOfField.rangeMeters` gives the acceptable focus interval. Inspect `subjects[].depthOfField.diameterPx` for predicted anchor blur. `view.depthOfField.anchors.suggestion` gives a shared focusMeters and minimumFNumber. Check excluded subjects and feasible before changing focus or aperture. For full subject depth use bounds.suggestion instead. These are geometric predictions at the shutter center. Visibility is measured separately.

`apertureSampling.pupilSampled` is false for a one-sample pinhole preview. Try temporal:1 and spatial:8 for a still that previews depth of field. A finished plan with this measure can expose defocusPx, boundsDefocusPx and minimumFNumber through film.metrics with a subject.

## Jobs and recovery

Preview and estimate are synchronous. A render or still waits up to waitMs after queuing, 90000 by default and 180000 maximum. Use zero to return the job immediately. Inspect job.status or use `await film.wait(ctx.input.job, 120000)` in a fresh script. Reusing the original key returns the saved receipt. A queued or running state needs another wait. Only cancel your own jobs with job.cancel. Keep the session open until delivery.

If interrupted, use job.wait to reconnect. For a failed job inspect error and film.preflight. Retry the same cut and delivery with a new key to reuse verified passes. If only encoding failed, use film.verify and film.encode on the retained plan. Use film.compare in pose mode to confirm shared frames kept the same camera and clock across resolutions.

`PLAN` is the `plan` that the preview returns, and `JOB` the job that the render returns. The plan of a still cannot be delivered this way.

```sh
pe --session "$SID" film.direct --action still --camera camera --tick 160 --quality review --key still-1
pe --session "$SID" film.direct --action preview --camera camera --duration 2 --quality review --key proof-1
pe --session "$SID" film.direct --action render --from-preview "$PLAN" --format webm --wait-ms 0 --key deliver-1
pe --session "$SID" job.wait --job "$JOB" --timeout-ms 120000
```
