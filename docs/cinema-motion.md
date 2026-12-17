# Turning an overhead camera

When a camera flies over a subject, a small change in its bearing can put the world vertical almost parallel to the line of sight. A view built from those two axes can spin abruptly even though the camera moves smoothly. Choose a horizon per shot before reviewing the shutters.

## A vertical move in Psychoscript

Use this in a regular `script.run` program with a completed build. The target stays fixed while the camera crosses directly overhead. The final tilt around the lens axis is deliberate.

```js
const {film}=studio()
const cut=film.sequence([{
  id:"overhead", camera:"camera", tick:0, duration:1,
  stabilization:{version:1,mode:"transport",up:[0,0,-1]},
  tracks:{
    eye:{keys:[
      {frame:0,value:[-.6,4,0]},
      {frame:23,value:[.6,4,0]}
    ]},
    target:[0,1,0], focalMm:32,
    roll:{keys:[{frame:0,value:0},{frame:23,value:.09}]}
  }
}], {build:ctx.input.build,fps:24,resolution:[640,400]})
return await cut.preview({frames:[0,11,12,23]})
```

The [runnable program](../examples/programs/cinema-motion.psy) accepts `build`, optional `center` in world metres and `render`. It returns camera poses and a cost estimate. Set `render` to true for a preview. A single `film.shot` can set `stabilization` beside `camera`. With `film.sequence`, put it inside each participating shot. The same field works in version 1 timelines for `sequence.create`, `sequence.patch`, `sequence.sample`, `film.plan`, `film.preview` and `film.direct`. Use `engine describe film.direct` or the equivalent MCP schema to discover the choices.

## Which mode to use

| Shot | Setting | Result |
| --- | --- | --- |
| Crane, fly-through, orbit over a subject | `{version:1,mode:"transport"}` | Rotate the unbanked horizon by the shortest turn that tracks each new view. A vertical crossing retains its orientation. |
| Plan view, map or survey | `{version:1,mode:"worldUp",up:[0,0,-1]}` | Keep a chosen world direction at the top by projecting it on the image plane every sample. |
| Existing delivery or explicit `tracks.rotation` | Omit `stabilization` | Preserve the original world-up and damping behavior, along with the existing camera and listener wire format. |

The optional `up` value is a nonzero world vector. Transport uses it at the start of the shot and on each level entry, including a restart of the same level. Without a hint the initial seed is +Y unless the shot starts almost vertical, where it is −Z. After initialization, world tilt can accumulate naturally along a curved path. Use `tracks.roll` in radians to adjust it. A cut resets the reference. The two cameras in a dissolve advance independently.

`worldUp` defaults to +Y. Choose an axis that stays well away from the line of sight throughout the shutter. Directions parallel to the requested axis are rejected. An abrupt half-turn between transport keys has no unique rotation plane. Insert an intermediate look direction or a cut. Do not combine either mode with an authored orientation quaternion.

## Precision, damping and sound

Transport follows the shot's integer film centres, including on reverse takes and holds. Fractional shutter times rotate from their preceding centre along the shortest arc. An opening shutter can sample before its first centre. It then uses the first centre of that shot or visit. The cache belongs to the immutable take. Seeking, rendering one frame, changing the readback stripe height or rendering frames out of order cannot alter the rotation history. Changing the frame rate or reauthoring a path can alter its sampled history. This discrete method does not reconstruct rotations faster than the film frame rate.

With either mode selected, `dampingFrames` keeps the same triangular weights near the ends of a tracking shot. Out-of-range taps hold the nearest legal time instead of dropping out of the sum. Two-subject framing uses the same edge policy on its trailing window. A level boundary limits the window to the active visit. Hard cuts, teleports, constraints and authored discontinuities are still visible.

The same resolved axes drive subject projections, framing, camera-relative lights, entrance-pupil offsets, depth and ID masks, motion vectors and the stereo listener. In `sequence.sample`, inspect `views[].camera.stabilization.right` and `.up` after bank, along with `trajectory.angularSpeedRadiansPerSecond`. The `film.schedule` field `camera.filmUp` is the resolved up vector. The reported shutter eye already includes pupil jitter. Track the path with centre samples. For a custom `audio.render` listener, `up` is an optional world reference before `roll`. When copying the resolved film up vector, send `roll:0` to apply the bank once.

Rendering a stabilized shot requires a player with `filmStabilizationVersion()`. Plans fail early with an older player. Rebuild the web player or pin a matching offline player using `ENGINE_CINEMA_CLIENT`. Existing plans and player pins keep their original behavior.

## Reproducible camera study

The [CLI fixture](../tests/film-motion.py) makes a new project with a dial, asymmetric hands and one gold marker. A seven-frame hold moves the lens 18 cm along a horizontal rail 3 m above the dial. A separate take follows a moving sphere forward and backward. The fixture uses the public Psychoscript example, short-form direction, a version 1 sequence, the offline WebGPU renderer, headless inspection and native and in-browser stereo.

| Legacy shutter at frame 2 | Transport at frame 2 |
| --- | --- |
| ![Two marker images during a single exposure](evidence/film-motion-legacy.png) | ![The marker stays in the lower right](evidence/film-motion-transport.png) |

[Release 198 measurements](evidence/film-motion-198.json) used the same game build `268d5095a8d9f95087c1`, four temporal samples, identical seed and no camera-relative light changes in the image pair. The old camera chose an alternate up axis near the pole. Double-precision inspection and the single-precision player crossed the threshold on different frames, so the marker also disagreed with its predicted projection. The new camera sends its already rotated up axis to the player.

| Quantity on this fixture | Legacy | Transport |
| --- | ---: | ---: |
| Peak angular speed | 37.70 rad/s | 0.240 rad/s |
| Largest step between marker centres, 320 × 200 | 102.37 px | 0.15 px |
| Largest marker projection error against object ID EXR | 102.28 px | 0.14 px |
| Peak median marker motion vector length | 101.92 px | 0.087 px |
| Backward steps in 192 forward damping samples | 8 | 0 |
| Range of measured stereo balance, (RMS right − RMS left) / total | 0.896 | 0.043 |

The centre of the moving camera was measured with a zero-lumen fixture so that the pupil jitter did not enter the path measurement. Stabilized forward and reverse sweeps advanced between 2.53 mm and 4.22 mm per sample in their intended direction. The graph mixer also held one continuous voice for 14,000 stereo frames with balance varying by 0.00005. A separate native and JavaScript probe agreed on four listener poses, including a reversed horizon and a quarter-turn bank.

At 1280 × 800 and 8 × 2 samples, rendering frames 2–3 and then seeking directly to frame 3 produced byte-identical PNG, beauty EXR, motion and object ID passes using 128-row and 41-row readback stripes. The small and large versions passed pose comparison. On the same local device, omitting stabilization retained every frame digest, listener hash and all 14,000 stereo PCM frames from release 195. An older renderer correctly rejected a stabilized request. These measurements apply to this sequence and renderer pair.

Run with a matching built engine, web player and muted Chromium harness. Use an isolated output directory.

```sh
python3 -B tests/film-motion.py --engine target/release/engine --out target/motion-check
```

For a backward comparison, first run with the older matching binary, client and engine home plus `--baseline-only`. Use the same output directory with the new engine home, host and `ENGINE_CINEMA_CLIENT`. Add `--legacy-player PATH` to check the rejection. Use `--headless` to check the contracts and listener calculations without requesting a GPU render.

