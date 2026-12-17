# Atmosphere 0.5.4

This packaging update adds the MIT license and third-party notices. The executable modules are unchanged from 0.5.3.

Atmosphere adds programmable local weather to PsychoEngine. The same portable guest runs headlessly and in the WebGPU player. Psychoscript and project data own storm tracks, surface accumulation, sound choices and game rules. Core keeps the physical sky, basic clouds, volumetric integration, lighting, rain, snow and wind when the package is absent.

Read the [generated method reference](METHODS.md) for installed signatures, coordinate limits and defaults. Start with the [one-shot probe](examples/use.psy), [editable presets](presets/README.md) or [standalone studies](examples/README.md). All measurements use metres, seconds, world XYZ with +Y up and 60 ticks per second. Orientation uses unit quaternions in XYZW order.

## Testing retained coatings and thunder

The [preset helpers](presets/README.md#receiver-history) now keep initial surface values, sample the receiving deck independently of a remote station, and continue project-defined drying, runoff and melt while sheltered. Existing dry-start presets keep their original defaults. This change is in Psychoscript. The guest and shaders use the same contracts as 0.5.1.

```sh
python3 -B tests/deposition.py "$OUT/deposition.json"
python3 -B tests/delay.py "$OUT/delay.json"
```

The first check compares the scripted and committed values against a separate calculation over 18 ticks at three gauge positions, including cover moving across the deck. It revisits ticks 2, 8 and 18. The second uses a 343 m listener at 343 m/s. At 60 Hz, the strike at tick 3 must trigger one voice at tick 63. Both flash gains must produce identical audio before and after seeking.


## Surface and particle lighting

Version 0.4 requires the scene lighting interface in core 204 on post and draw passes. Both use the existing `gpu.scene` grant. The shared lighting record costs 1,200 bytes for the graph. Look for `extensions.lighting` and the two pass declarations in a WebGPU inspection.

The surface pass applies geometric sun visibility to highlights and snow and samples up to eight local lights from the current horizontal tile. It adds diffuse light to new snow and a view-dependent highlight to wet areas. The background already includes ordinary scene lighting. Falling rain, hail and snow sample both hemispheres of the first four slots at each sprite centre. Surface impacts use the upper hemisphere. A sample that exhausts the host's proxy traversal contributes no direct local light. Projected cloud shade stays independent of the shadow cascades. The added response does not change cloud interiors, authoritative weather or lightning timing.

Run a fixed-view test from the package root with a fresh output path. Both profiles include a night view with the authored lamps, a dark control, daylight and a repeat. The optional comparison uses a local, independently verified 0.3.2 archive.

```sh
python3 -B tests/lamps.py /path/to/new-output
python3 -B tests/lamps.py /path/to/comparison --reference /path/to/previous/atmosphere --digest "$PREVIOUS_SHA"
```

The comparison reports how much the lamps change scene-linear RGB, with each build's unlit result subtracted. It measures the complete image and two screen bands. Those bands can include either sky or ground. Geometry, gameplay and weather packets are checked separately.

## Local lightning

This version requires the public `lights.write` grant in core 206. Version 0.4.1 remains available for projects that only read scene lighting. Each strike defaults to zero local light. Set `lightLumens` on the strike to enable a point source at its XYZ impact position.

```js
const sky = f.extension("atmosphere").methods
if (f.tick === 1) sky.configure("zone", {seed:73, flashGain:.25})
if (f.tick === 5) sky.strike("quay", {
  id:73, point:[1,5,-0.5], height:61, attack:2, decay:4,
  intensity:1, lightLumens:2400, lightRadius:23,
  listener:[344,5,-0.5], speed:343, cue:5
})
```

Power in lumens ranges from 0 to 200,000. Radius in metres ranges from 0.1 to 100 and defaults to 32. For a local emitter each coordinate must lie within ±10,000 m. Unlit strikes retain the wider weather domain. The installed authoring tools accept both fields in each `strikes` entry. The guest multiplies requested power by the evaluated flash envelope, including intensity and `flashGain`. The point source uses linear RGB [0.64, 0.78, 1], scattering 0.45, priority 20 and the original strike ID. Effect bit 8 controls both the flash and its local light. Reducing brightness preserves branch, flash and thunder cue IDs and timing.

The `bolts` v1 channel carries up to eight 64-byte guest rows. Positions and previous power follow each event through sorting and replay. Zero-power records are removed, and ending the last flash, disabling the provider, clearing bit 8 or reconfiguring clears the channel. Read `events` for the requested fields and `emittedLumens`, then `budget.lightBytes` for total active bytes. These readings describe the publication. Verify actual scene assignment in the renderer's `pluginLights` report.

The spatial renderer admits up to 16 combined guest sources in remaining slots among 64 scene lights. Authored and film lights take precedence. Higher guest priority wins, then ascending package ID and light ID. Each tile holds at most eight sources across the scene. A source can miss a tile, be occluded or fall outside a camera's range. A camera `lights` override suppresses guest admissions. The emitter does not reserve its own shadow map. Film and live frames share the same committed packet.

Run both commands on the reviewed SDK with a fresh destination. The generated quay omits authored point lamps so the camera control can isolate this source. The visual test peaks at 600 lm on this small deck where bright sources can clip the camera. The native stress test independently exercises 180,000 lm and eight concurrent 200,000 lm sources. The film test records the simulation and renderer before sampling the flash in both time directions. The exported scene also compares the three precipitation types, shelter and independent wet, pooled and snow-covered surfaces.

```sh
python3 -B tests/discharge.py "$OUT/discharge"
node tests/discharge.mjs "$OUT/discharge"
```

## Install and inspect

Use [the generated TypeScript declarations](api/extensions.d.ts) alongside the gameplay declarations from `sdk.types`. The build regenerates this file from `plugin.inspect` with `id:"atmosphere", sdk:"typescript"` in an isolated project. The installation test compares the bytes with the installed schema.

In a project session, call `plugin.package.install` with the current base revision, local path and `dryRun:true`. Review `details.required`. Install the same path with reviewed grants under `allow.atmosphere` and a fresh request key. Call `plugin.inspect` and check that `providers["atmosphere.field"]` names Atmosphere, version 1, channel `climate`. The SDK rejects a competing provider before committing the revision.

| Grants | Reason |
|---|---|
| `time.tick`, `weather.sample` | Read the fixed clock and scripted weather independently of the previous field |
| `lights.write` | Emit optional scene point lights during lightning flashes |
| `transform.read` | Read attached actor poses |
| `method.read`, `method.write` | Validate typed calls and return results |
| `channel.write`, `atmosphere.write` | Publish the weather field, presentation packet and active motion data |
| `gpu.frame`, `gpu.channels`, `gpu.compute`, `gpu.storage`, `gpu.scene`, `gpu.render` | Read the camera, lighting, scene colour and depth, compute volumes and render effects |

Call `plugin.package.test` with `id:"atmosphere", examples:true`. The package starts inactive. Before configuration, `sample` and `field` return scripted weather. A project that omits the package can use `f.scene([{type:"atmosphere",point}])[0].sample`. The [project helper](presets/library.psy) takes an installation flag and checks command results on the next tick.

[The weather station](examples/README.md#play-without-the-plugin) can also finish its field assignment in a project that has never installed Atmosphere. Use `tests/core.py` to export a dry station, script core rain or snow, or compare a clean game with the same game after plugin removal. The station shows unavailable wind velocity as **N/A** and retains the core scalar for inspection.

## Create a project document

Use a project session with the reviewed package installed. From a copy of the same release run the following commands, replacing the session value. The [preview program](cook/preview.psy) drafts a new weather front in an unused document named `quay`. Inspect the installed release hash before running it.

```sh
printf '%s\n' '{"id":"atmosphere"}' | engine --session "$SESSION" plugin.tools --args -
engine --session "$SESSION" script.run cook/preview.psy --key preview-quay-1
```

The [installed authoring tools](cook/README.md) use `read` and `execute`. The preview also calls `plugin.apply` in dry run mode. Use a session with `stage` and `commit` for the complete workflow. Review `result.plan`, `result.review` and `result.cost`. To save, send that plan plus a new `requestKey` to `plugin.apply` at the same revision. Use `plugin.documents` to read the source and its digest. Supply the prior digest as `expected` on replacement. Recompute after a revision change.

For CLI edits, send `plugin.cook` the installed `id`, reviewed release `sha256`, `method:"edit"`, `args:{patch:{...}}`, `files:[{id:"source",document:"quay"}]` and a fresh request key. With `engine mcp --session "$SESSION" --tools plugin`, the session-specific `pkg_atmosphere__edit` tool accepts the same files, args and request key plus `session`. It already pins the package, method and release. Inspect the returned JSON products before applying. Saving source leaves gameplay unchanged. Pass the reviewed source to the [project weather helper](presets/library.psy) or drive the runtime directly as below.

## Direct a front

Use this fragment inside a game step with Atmosphere installed. The enclosing game supplies `f` and persists `f.state`.

```js
const m = f.extension("atmosphere").methods
if (f.tick === 1) {
  m.configure("weather", {seed:73})
  m.setRegion("front", {
    id:7, mask:8192|16384|262144|4|16,
    center:[-240,40,0], radii:[120,100,160], fade:30,
    wind:[12,0,3], rain:.9
  })
}
for (const key of ["weather", "front", "move"]) {
  const ack = f.results[key]
  if (ack && !ack.accepted) f.state.weatherError = ack
}
if (!f.state.weatherError && f.tick > 1 && f.tick <= 1201) {
  m.setRegion("move", {id:7, mask:8192, center:[-240+(f.tick-1)*.4,40,0]})
}
const quay = m.sample({point:[0,2,0]})
f.state.localRain = quay.rain
```

`configure` resets all features. Use `m.enabled("off",{active:false})` to withdraw all active publications while retaining authored features. Scripted weather transitions continue. Unbind project scripts and remove the package to release the provider and render graph.

## Regions, wind and precipitation

IDs are integers 1–16,777,215, unique per feature type. Region 0 is the global fallback. Each project can keep eight local regions, eight clouds, eight surface boxes, eight concurrent transitions and eight strike records. Patch the same ID by combining mask bits with bitwise OR. A field changes only when selected. Selecting a bit and omitting its value writes the wire default. The `clear` argument on `setRegion` removes an override to restore inheritance. A bit cannot be set and cleared simultaneously.

| Region mask | Authored value |
|---|---|
| 1, 2 | Optical density multiplier and additional extinction per metre |
| 4 | Mean velocity XYZ in m/s |
| 8, 16, 32 | Sky coverage, rain and snow fractions |
| 64, 128 | Direct and ambient light multipliers |
| 256 | Hail fraction |
| 512, 1024 | Gust amplitude XYZ and local turbulence amplitude in m/s |
| 2048, 4096 | Turbulence length in metres and gust period in seconds |
| 8192, 16384 | Centre XYZ and positive half extents XYZ |
| 32768, 65536 | Shape and rotation |
| 131072, 262144 | Integer priority and inward fade in metres |

Region 0 accepts the first 13 bits. Other regions can be a box (1), sphere (2, radius X) or ellipsoid (3). Each radius must be at least 0.001 m. Box distance uses the nearest inward plane. Ellipsoids use normalized radial distance to the boundary times the shortest radius. Fade cannot exceed the limiting radius. Zero fade includes the boundary. Positive fade uses cubic smoothstep of inward distance divided by fade. Starting with scripted weather, apply global selections, then blend selected values in ascending priority and ascending ID order.

`setFlow` adds radial and tangential speeds in m/s around a nonzero axis. Flow vanishes on the axis and outside the radius. At distance fraction `u`, the gain is `smoothstep(0,1,20u) × (1 − smoothstep(0,1,u)) / (1 + falloff × u)`. Minimum radius is 0.001 m. Set both speeds to zero to remove the contribution. `sample` reports `mean`, procedural `gust`, additive `flow` and their sum `wind`. A scripted scalar has no implied heading. Check `windAvailable` before forwarding a vector. Supply a global mean explicitly for a complete vector throughout a fade.

`setPrecip` replaces a complete profile. Each triple is ordered rain, snow, hail. Sizes are metres, fall speeds positive m/s and wind response a multiplier. Impact and splash are fractions. A local profile inherits region 0 until authored. Read it with `profile`. Particle detail is cosmetic. Analytic rates, shelter and material values are gameplay inputs.

## Clouds and surfaces

| Cloud mask | Authored value |
|---|---|
| 1, 2 | Base centre XYZ and extent [half width, full thickness, half depth] |
| 4, 8 | Deck (1), bank (2), cumulus (3) or tower (4), and feature seed |
| 16, 32 | Coverage and optical density |
| 64, 128, 256, 512 | Anvil spread, erosion, edge softness and deformation |
| 1024, 2048 | Drift XYZ in m/s and shadow strength |
| 4096, 8192 | Procedural distribution flag and layer 1 or 2 |

Variation depends on project seed, feature ID, feature seed and time. Each extent must be at least 0.001 m. Changing extent, shape, seed, anvil, erosion or procedural distribution increments the structural rebuild count once per patch. Changing position, drift, optical controls or layer leaves that count unchanged. The GPU separately reports density and lighting refreshes. `cloud` returns the evaluated base position. A placement cut takes effect without an extra drift step. The analytic sample separates interior density from shadow below a cloud. Fine voxel erosion and light integration belong to the renderer.

`setSurface` uses bits 1, 2 and 4 for centre, half extents and rotation. Bits 8, 16 and 32 independently write wetness, standing water and snow cover. Bit 64 declares an occupied shelter box from deck to roof. Inside overlapping boxes, the highest ID supplies material values and any shelter suppresses precipitation. Retained material values can outlast a storm. `surfaceAvailable` distinguishes a dry receiver from a missing one. The render pass applies inputs to visible surfaces through depth-aware HDR composition after core lighting, leaving source materials unchanged.

`attach` binds a feature to a typed actor ID. Kinds 1, 2 and 3 select a region, cloud or surface. The SDK must expose a pose. A bodyless probe entity may lack one. The default rotates the offset with the pose and aligns oriented boxes to its axes. With `orient:false`, offsets stay world-aligned. Clouds stay upright. Attached positions and rotations are under pose control until detached, and attached clouds suspend drift. Use a null target to detach at the current location. If the pose becomes unavailable or leaves supported bounds, the last valid pose is retained and `attachment` reports `available:false`.

## Timing, events and recovery

`transition` schedules one region bit or one cloud bit with `cloud:true`. The target is XYZ for vectors and X for scalars. Duration is ticks. Easing 0 is linear and 1 is smoothstep. Interruptions begin at the evaluated value of that tick. Duration zero cuts the selected control. Discrete fields switch at the absolute `switchTick` or at the end. A direct patch cancels the matching curve. Patch a quaternion directly. Overlapping shape, radius and fade changes must keep all endpoint combinations valid. Project helpers handle identity changes and other script-driven tracks.

`strike` schedules one event. Start tick zero means the current tick. Attack and decay are ticks, height is metres, and intensity and flash gain are fractions. The project chooses its cue. The guest computes `thunderTick` by rounding distance × 60 / sound speed. The branch, flash and sound keys are independent of flash gain. `events` filters retained history by inclusive tick range. The oldest expired record can be recycled after both the flash and delayed cue have elapsed. Use unique IDs and deduplicate the pair of sound key and event tick in saved script state. The [project helper](presets/library.psy) demonstrates a replay-safe queue.

Commands return a success flag, code, field and limit. The field uses the SDK's FNV-1a key for the offending name. Code 1 requires configuration, 2 requires compatible bounds or masks, 3 requires an existing feature or available pose, 4 requires freeing a slot, 5 requires a unique ID, 6 requires a valid tick interval and 7 requires a supported transition. The limit identifies the relevant bound, conflicting ID or controlled mask. Rejected edits leave prior state unchanged. Wire type failures and invalid publications stop the host tick before commit.

## Inspect the delivery path

- `sample` evaluates continuous inputs. `sampleBatch` consumes up to four points. Use `contribution` with kinds 1, 2 and 3 to list regions, clouds and surface boxes at a position. Follow `next` while `more` is true in the same committed snapshot. `inspect`, `cloud` and `surface` find an ID or enumerate with a zero ID and cursor.
- `field` reconstructs the trilinear grid and outer fade. The eight lane bits match region bits 1–128. Signed scalar wind is opt-in with bit 4 and a nonzero `windAxis`. The guest projects total velocity onto its normalized direction and clamps to ±10. If no mean vector is available, scripted wind remains. Clipping bits 1, 2 and 4 mark density, extinction and scalar wind. A field query reports clipping anywhere in the packet.
- `status` reports the committed tick, last field publication tick, accepted input revision, owner key, actual spacing, requested size and published size. The `unsupported` mask lists channels unavailable to field v1. Bits 1, 2, 4, 8 and 16 cover vector wind, hail, material inputs, detailed cloud interiors and timed events. Use typed queries and the presentation channel for these.
- The field has 1–8 samples per axis, up to 256 cells, and uses 48 + 32 × cells bytes. A singleton axis samples its centre. The 4,096-byte presentation packet keeps continuous feature data. At high feature counts a deterministic estimate reduces the largest grid axes to keep the post-physics hook inside 1.5 million fuel. Check `budget.limited` and `status.resolution`. Point queries retain full precision.
- Effects bits 1, 2, 4, 8, 16 and 32 enable clouds, precipitation, material response, lightning, flow tracers and impacts. Compact draws one layer at 192×108 with 32 segments and half the cosmetic slots. Standard and offline use 384×216 and 64 segments, with the second layer opt-in after measuring cost. Each feature volume uses 64×40×64 voxels. `budget.rendererCostAvailable` is false because renderer timing belongs to the presentation host.
- Read `stormMetrics` for optical depth, transmittance, projected shadow and range. Read `stormMask` for material inputs and shelter. `stormReceivers` contains per-box precipitation and wind. `stormStats` counts cosmetic slots and impacts, while `stormCache` distinguishes density refresh from relighting. The source [effects.py](effects.py) describes exact readback offsets. Check the resolved GPU order in a multi-plugin project. An opaque water pass after precipitation can obscure rain.

## Motion across weather edits

Version 0.3 accumulates rain, snow and hail travel on each committed 60 Hz tick. Changing wind, response or fall speed affects the next displacement. Three groups span 45 ticks each and start 15 ticks apart. Their opacity fades overlap. A new trajectory starts at zero opacity. Each slot caps its peak opacity before the fade so that simultaneous fade-in and fade-out preserve the intended weighting. Near and far volumes each use a jittered 7 × 7 × 7 distribution. Each new generation independently shifts the entire grid. The slots balance precipitation type, age group and quality tier so Compact retains a representative subset. Each group remembers the region centre at birth, and a stable region ID follows it through priority edits. A save or seek restores the displacement directly. Additional draws and camera cuts never advance it.

A rotational field integrates rise and six angular speed bands in turns. Its visible tracers use a smoothed radial response. Point samples retain the continuous radial and tangential field. `budget.travelBytes` reports 256 bytes per active region, including the global fallback, up to 2,304 bytes. This channel withdraws when both precipitation and tracer effects are off. The 16 KiB simulation state and grants are unchanged. Use the package version that recorded the game when opening an older save.

The demonstration measures movement of cosmetic slots. Uniform air and the gust envelope are integrated per region. Fine turbulence for travel is sampled at the centre, while local particle orientation and intensity use the current position. Overlapping partial fields blend regional travel at each anchor. Sharp volume edits, a removed region, periodic camera wrapping or an entering shelter can change visibility immediately. The rendering approximation is unsuitable for gameplay collision or measuring rainfall volume. For game rules read the authoritative `sample` or `sampleBatch`.

## Reproduce

Use the source registry with `ENGINE` set to the reviewed SDK launcher. The build uses public Rust guest bindings obtained from `plugin.inspect`. No installer executes Python. These maintainer commands use isolated blank projects.

```sh
python3 -B build.py
python3 -B ../../tools/cookguest.py . --test --attach
python3 -B tests/weather.py --report /tmp/atmosphere-field.json
python3 -B tests/fuel.py --report /tmp/atmosphere-cost.json
python3 -B presets/check.py --export --report /tmp/atmosphere-direction.json
```

The installed-package checks include an independent eight-lane interpolation reference, command failures, replay, a malformed test publication, rollback and removal. Read [the browser study guide](examples/README.md) for matched captures, live inspection, cinema, graphics recovery and three interactive scenes. Keep human review of interiors, motion and surface response separate from numerical checks.

### Signed movement test

Use an empty output directory and a reviewed release digest from `plugin.package.inspect`. Set `ENGINE_HOME` and `PIN` to the same verified SDK used to build the package. The test uses the public player harness.

```sh
python3 -B tests/travel.py "$OUT" --sha256 "$RELEASE_SHA256"
node tests/travel.mjs "$OUT"
```

To compare an earlier release, rerun the Python command with another output path, `--package` pointing to the control and its reviewed digest. The JavaScript option `--baseline` records the legacy errors without requiring the newer motion bounds. Use the same current test files for both runs.

Add `--series` to the JavaScript command for synchronized JPEGs of T240–249 and T258–269. Four PNG pairs also show the mountain pass and a second view of the rotational field. The report includes the sum of slot opacities and its peak-to-peak variation. The constant-intensity check from T238 to T254 requires the range to stay below 8.5% of the mean for each precipitation type. Opacity is a presentation diagnostic. It does not measure image luminance or rainfall.

The fixed mountain camera sees mixed rain, snow and hail. A separate view observes a small rotational field. At T243 the wind and swirl reverse, at T247 fall speed and swirl change, and at T251 and T253 an unrelated region earlier in the sort order enters and exits the ordering. T255 and T257 withdraw and restore the package. A signed gust starts at T259 and clears at T268. T270 and T272 withdraw and restore only the motion effects.

`motion.json` records Standard and Compact observations. The test inspects all 12,288 drop slots. It uses slots visible on consecutive ticks, above 0.015 opacity and inside nine metres, keeping the displacement sample off the periodic boundary. Nominal per-tick drift is wind times response divided by 60. Speed variation and snow flutter contribute to the remaining error. The candidate fails if any observed displacement differs from the nominal vector by 4 cm or more. It also checks direction, cross-profile positions, native state digests and five seeks with extra draws after a cut. Tracer movement has a separate 23 cm bound for this fixture.

## Moving wet and snowy surfaces

When a dock rolls, a ship moves or a prop rotates, update the receiver centre and rotation together. A surface can also follow a pose using `attach`. The active receiver supplies both the mask and local texture coordinates. The highest surface ID wins an overlap. Any occupied shelter still blocks precipitation. The retained puddle pattern and partial snow move with the receiver. The sky reflection, actual lighting and slope test stay in world space. Ripples continue to evolve in simulation time.

One large receiver that remains at the origin defines a stationary weather field. Use a smaller receiver for the part of an object that should carry its coatings. Moving just the weather region does not move that object. For example, while moving an existing oriented receiver whose local +Y points up, submit the following update from a project step.

```js
const sky=f.extension("atmosphere").methods
sky.setSurface("followDeck", {
  id:4, mask:5, center:[2.65,1,1.73], rotation:[0,0,0,1]
})
```

The mask only updates pose. The existing size, wetness, standing water and snow are retained. Centre coordinates are metres and the quaternion order is XYZW.

Run the plate check from the package root with the public SDK, the full declared grant set including `lights.write`, a fresh output directory and the normal WebGPU browser prerequisites.

```sh
python3 -B tests/coating.py "$OUT/plate"
node tests/coating.mjs "$OUT/plate" standard
node tests/coating.mjs "$OUT/plate" compact
```

The test moves a matte platform and its camera through five poses under fixed illumination. It measures partial snow, standing water, a bare plate and deep snow at each pose. It subtracts the matching bare image from each material in the central crop to reduce lighting bias. The result files include unadjusted display hashes, camera, tick, mask, GPU receiver, frame and measured brightness differences. The test requires visible contrast so a uniform coating cannot pass the motion check. Wet highlights can change when the camera rotates, so the reflection checks use translation.
