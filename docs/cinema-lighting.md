# Lighting a shot

Add a `lights` map to any shot in a version 1 sequence. The game still owns its light rigs and their replayed animation. Each view in a cut or dissolve can add temporary point lights or spots and attenuate selected scene lights. These edits exist only in the film renderer.

## A moving key and a practical

This example assumes a `hero` entity with an animated `head` node and a separate scene `Light` named `lantern`. The key follows the head. The camera carries a blue fill, and the lantern fades as the key strengthens.

```js
const sequence = {
  version:1, fps:[24,1], aspect:[16,9], shutter:180,
  bindings:{face:{entity:"hero", rig:{node:"head"}}},
  shots:[{
    id:"reveal", range:[0,48], camera:"game", focusOn:"face",
    lights:{
      key:{
        follow:"face", lookAt:"face", color:"#ffe3cc",
        tracks:{
          position:[1.25,.54,1.55], target:[0,-.38,0],
          lumens:{keys:[{frame:0,value:32},{frame:47,value:90}]},
          radius:3.8, inner:17, outer:32
        }
      },
      fill:{
        cameraRelative:true, color:"#93baff",
        tracks:{position:[-1.4,1,1.8], lumens:42, radius:4}
      },
      fade:{
        source:"lantern",
        tracks:{dimmer:{keys:[{frame:0,value:1},{frame:47,value:.25}]}}
      }
    }
  }]
}
```

Use [the public Psychoscript program](../examples/programs/cinema-lighting.psy) to light one shot, sample both ends and pin a film. Supply `build`, a saved `take` or `recording`, a `sequence`, `shot` ID, `subject` entity or binding and `settings` for `film.plan`. Supply `revision` as well to preserve the exact plan identity when a project head has moved. The program returns the plan ID, take and state hashes, and resolved fixture positions, directions and power. Submit the ID to `film.render` for offline frames.

## Coordinates and curves

Each track accepts a constant or the same global frame keys as a lens track, with linear, hold or cubic interpolation. The worker evaluates the light and anchor at each shutter time. Film motion, reverse playback, retiming and actor pose layers all affect a tracked source.

* `tracks.position` is a world point in metres. With `follow`, it is an offset from the entity, socket or rig binding. An omitted offset is zero. Set `local:true` to rotate this offset with the binding.
* With `cameraRelative:true`, the position is in metres right, up and **forward** from the resolved central eye. Framing, collision correction and roll apply. Individual lens samples cannot shift the light. Choose either `cameraRelative` or `follow`.
* `lookAt` or `tracks.target` creates a spot. Target is a world point, or a world-axis offset from the `lookAt` binding when present. Keep the target at least 1 mm from the source. `inner` and `outer` are half-angles in degrees from 0 to 89, with a minimum separation of 0.1. Defaults are 15 and 30.
* The required `lumens` track accepts 0–200,000. `radius` controls cutoff from 0.1 to 100 m, default 8. `scattering` ranges from 0 to 4, default 0. It can light an enabled participating medium.
* Set `color` to an sRGB hex triplet such as `"#fff5dc"`, or animate `tracks.linearRgb` with three scene-linear values from 0 to 1. Omit both for white.
* A cue with `source` accepts just `tracks.dimmer`, from 0 to 1. The dimmer multiplies the current simulated intensity. It cannot turn on a hidden or disabled lamp. Each light may have at most one dimmer per shot.

## Capacity and diagnostics

A shot may have up to eight cues. The scene and added lights together may contain up to 64 sources. The engine keeps each original light's ordering and shadow map assignment. Additional lights use its proxy visibility and contribute to direct and bounced illumination. They do not allocate extra shadow maps. An existing mapped practical can be dimmed when accurate projected shadows matter.

Local lighting uses [light clusters](lighting-depth.md#light-clusters): three nested 16 × 16 grids of 8 m, 32 m and 128 m cells in X and Z around the camera focus. Both ends of each axis clamp to the edge cell beyond the widest grid. Each cell accepts the first 32 active sources whose horizontal radius bounds overlap it, with all gameplay lights first. Added sources follow in cue ID order. Sources at zero power keep their identity but use no cell slots.

The worker rejects a positive-power film light omitted from every overlapping cell. A partial overlap can leave affected surfaces dark. Every affected pass records `reports[pass].lighting.partialFixtureWarnings` with the shot and cue IDs, first zero-based sample and count across the shutter. Reduce the radius, reposition a source or dim a practical to zero to free space. `lightOverflow` counts missed cell assignments for the last sample. During overflow, `partialLightSlots` and `omittedLightSlots` are zero-based indices into that sample's light list. The `lastSampleLights` field records that list and the scene's shadow report when the last view uses cues.

Use `sequence.sample` to inspect `views[].camera.lighting.filmLights` at frame centers. `film.schedule` resolves the shutter samples. To compare two renders, keep `samplingSeed`, replay, lens, pass settings and resolution fixed. The renderer version check requires a client with `filmLightVersion` for any shot with cues. Select a matching offline player with `ENGINE_CINEMA_CLIENT` for a historical build.

To scan a whole take for partial losses without opening a browser, query the first warning's count. Each affected frame has at least one entry. `partial.ranges` contains half-open frame intervals and `rows` previews the first two frames.

```js
const field = "/reports/beauty/lighting/partialFixtureWarnings/0/count"
const report = await call("film.metrics", {
  plan:ctx.input.plan, fields:[field, "/reports/beauty/lighting/lightOverflow"],
  test:{field, op:"gt", value:0}, limit:2
})
return {partial:report.matches, summary:report.summary, rows:report.rows}
```

## Witchlight comparison

[Private project measurements](evidence/film-lights-witchlight.json) compare three frames from the unchanged `ascent` route, build `864141c44e881b38530e`. The isolated development renderer used 640 × 360, 24 fps, a 180° shutter, three temporal samples, one spatial sample, five warm-up draws, 64 GI rays and seed 194. These are small review frames. The original production masters are unchanged.

The first render uses the game lights. The second adds a 62 lm warm key and a 165 lm cool edge light to the current head pose. The camera, exposure gain of 1.29, sample jitter and replay were identical across the nine pairs of shutter samples. All 406 simulation states matched. Every full-frame object ID image was byte-identical to its counterpart. In the summit views the new lights reveal the shoulders, clothing and head while retaining the dark background.

| View | Visible character pixels | Median linear luminance before | After | Mean direct diffuse before → after | Mean indirect diffuse before → after |
| --- | ---: | ---: | ---: | ---: | ---: |
| Wood | 8,109 | 0.03182 | 0.04148 | 0.00061 → 0.01318 | 0.00055 → 0.00064 |
| Summit | 7,695 | 0.00320 | 0.01895 | 0.00044 → 0.01645 | 0.00138 → 0.00140 |
| Beacon | 7,363 | 0.00622 | 0.01590 | 0.00331 → 0.01876 | 0.00163 → 0.00165 |

These values come from full-character ID masks in scene-linear OpenEXRs. `face` identifies the tracking point on the head. The mask isolates the entire character. Direct and indirect rows use their own diffuse passes. The beauty also includes specular, atmosphere and effects. Neither setting overflowed the light grid.

The game and its rendered frames remain in a private project copy. Reproduce with a separate project copy at `OUT/project` and a compatible offline player.

```sh
ENGINE_CINEMA_CLIENT="$PWD/target/client" python3 -B tests/film-lights.py \
  --engine target/release/engine --out OUT --witchlight 864141c44e881b38530e
```

## Testing the renderer

The [synthetic comparison record](evidence/film-lights-synthetic.json) includes the build, pinned host and player digests, comparison frame hashes and observed motion and light values. The two pictures show the same moving sphere at the same shutter times. The shot dimmed the orange practical, tracked the subject with a warm spotlight and carried a cool fill with the camera. The original practical kept all six shadow faces while powered. When the dimmer reached zero its allocation was released.

| Game lights | Shot lights |
| --- | --- |
| ![Glossy sphere lit from the left](evidence/film-lights-before.png) | ![Matching frame with warm key at the right and a blue reflection at the left](evidence/film-lights-after.png) |

The engine rejected 17 invalid declarations and another cubic dimmer that exceeded its bounds between keys. A separate two-view dissolve used 24 subframes. Across the aperture samples, the light tied to the rolled camera stayed fixed in world space. The light on the other side of the dissolve rotated with the actor. A dense tile test flagged a partial loss on both shutter samples, rejected a fully omitted key and recovered after a dimmer freed a slot.

### Both ends of the grid

A two-metre-radius light at X = +80 m used to disappear because the renderer failed to assign it to the last tile. At X = −80 m the first tile received its counterpart. Clamping both ends of each interval on both axes restores symmetry. The masks at both positions contained exactly 7,724 pixels.

| Earlier assignment at +80 m | Corrected assignment at +80 m |
| --- | --- |
| ![Unlit test card](evidence/film-lights-positive-old.png) | ![Test card receiving the point light](evidence/film-lights-positive-new.png) |

Mean absolute change in scene-linear direct diffuse luminance against an unlit control stayed at 0.0625100 on the negative side and rose from 0 to 0.0625077 on the positive side. The residual difference between the two sides was 0.0036%. The images and EXRs used the same build, camera tracks, take and optical seed. The pre-fix player was a private test variant with the new shot interface and the previous tile assignment.

Run the synthetic tests from the engine directory on a paired build. Omit `--headless` to render, verify and compare the EXRs.

```sh
python3 -B tests/film-lights.py --engine target/release/engine --out target/light-proof --headless
python3 -B tests/film-lights.py --engine target/release/engine --out target/light-proof
```

## Release 195 check

[The release record](evidence/film-195.json) repeats both lighting tests through CLI `76f51e351a27` and WebGPU player `816c565be922`. Twelve synthetic PNGs matched their reference files byte for byte. Against the earlier implementation, the three directed Witchlight views matched every decoded channel under test, including beauty, PNG, object IDs and both diffuse passes. All object masks and both diffuse passes were also exact in the game-light controls.

Two game-light control PNGs differed by at most two 8-bit code values. Their 99th-percentile absolute difference was zero. The largest scene-linear beauty RMSE was 0.0000311. Both hosts used the same reported device. `film.compare` marked every tested channel within tolerance and reported a strict overall mismatch because the renderer fingerprints differ.

The same release also passed the multi-room game, visit-ledger rejection and restoration, camera seed, motion, aperture and triangle-clearance tests. A separate run paired the new CLI with archived 192 media and its original renderer pin. It reproduced the original plan ID and verified the unchanged manifest.
