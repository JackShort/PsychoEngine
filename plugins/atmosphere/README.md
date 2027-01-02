# Atmosphere

Regional weather for a game: wind, gusts, rain, snow, hail, clouds, lightning and wet or snowy surfaces. The game script reads the weather at any point, so boats, plants and sounds can follow it.

## Use it

- The word `atmosphere` in the [code of the scene](../../docs/scene-recipes.md) turns the plugin on. `weather_area`, `cloud_bank`, `wet_area`, `shelter` and `lightning` put weather into a place, as below. `atmosphere.create` starts a weather document from a preset (`harbour`, `mountain` or `thunder`), and `atmosphere.compile` turns it into the calls for the game script.
- Every command is listed by `./pe api`. `sdk.types` lists the methods of the game script with their arguments.
- In the game script, `f.plugin("atmosphere")` has the queries and commands. `query` answers at once with the state of the tick before. `call` takes a unique key first, and the answer is in `f.result(key)` on the next tick.

```venom
atmosphere(preset: "harbour", everywhere: air(wind: [4.0, 0.0, 1.0], haze: 1.1), without: ["splashes"])
weather_area([0.0, 10.0, -60.0], [40.0, 20.0, 40.0], air(rain: 0.9, gust: [3.0, 0.0, 1.0]), shape: "ellipsoid", fade: 12.0)
weather_area([0.0, 0.0, 40.0], [15.0, 30.0, 15.0], air(), shape: "sphere", whirl: whirl(6.0, 15.0, axis: [0.0, 1.0, 0.0]))
cloud_bank([0.0, 90.0, -60.0], [120.0, 40.0, 120.0], kind: "bank", cover: 0.8, drift: [2.0, 0.0, 0.0])
wet_area([0.0, 1.0, 0.0], [10.0, 2.0, 10.0], wet: 0.8, puddles: 0.3)
shelter([4.0, 1.5, 0.0], [2.0, 1.5, 2.0])
lightning([40.0, 0.0, -60.0], 12.0, lumens: 90000.0, radius: 60.0)
```

With `on:` an area, a cloud or a shelter moves with a thing. Each has a number, in the order of the code from 1, or the one of `id:`. The script uses it. A field of the setting that has no word is a setting of its own, such as `setting("pluginConfigs.atmosphere.active", "false")`, and `setting("pluginConfigs.atmosphere", "false")` turns the plugin off.

## Examples

- [use.venom](examples/use.venom) starts rain and reads the weather at one point.
- [weather.venom](examples/weather.venom) lets the front of the `harbour` preset cross a pier, with lightning at the press of a key and thunder that arrives later.

Run them with `script.run` in a blank project.

[METHODS.md](METHODS.md) lists every method with its ranges.

## Surface and particle lighting

The surface pass applies geometric sun visibility to highlights and snow and samples up to eight local lights from the current horizontal tile. It adds diffuse light to new snow and a view-dependent highlight to wet areas. The background already includes ordinary scene lighting. Falling rain, hail and snow sample both hemispheres of the first four slots at each sprite centre. Surface impacts use the upper hemisphere. A sample that exhausts the host's proxy traversal contributes no direct local light. Projected cloud shade stays independent of the shadow cascades. The added response does not change cloud interiors, authoritative weather or lightning timing.

## Local lightning

Each strike defaults to zero local light. Set `lightLumens` on the strike to enable a point source at its XYZ impact position.

Power in lumens ranges from 0 to 200,000. Radius in metres ranges from 0.1 to 100 and defaults to 32. For a local emitter each coordinate must lie within ±10,000 m. Unlit strikes retain the wider weather domain. The point source uses linear RGB [0.64, 0.78, 1], scattering 0.45, priority 20 and the original strike ID. Effect bit 8 controls both the flash and its local light. Reducing brightness preserves branch, flash and thunder cue IDs and timing.

Positions and previous power follow each event through sorting and replay. Zero-power records are removed, and ending the last flash, disabling the provider, clearing bit 8 or reconfiguring clears the channel. Read `events` for the requested fields and `emittedLumens`, then `budget.lightBytes` for total active bytes. These readings describe the publication.

Authored and film lights take precedence. One picture takes at most 128 lights from all plugins, by priority and then by how large they look from the camera. At most 64 lamps of any kind light one place. The flash has no shadow and gives no bounced light. Film and live frames share the same committed packet.

## Direct a front

`configure` resets all features. Use `m.enabled("off",{active:false})` to withdraw all active publications while retaining authored features. Scripted weather transitions continue.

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

`attach` binds a feature to a typed actor ID. Kinds 1, 2 and 3 select a region, cloud or surface. A bodyless probe entity may lack one. The default rotates the offset with the pose and aligns oriented boxes to its axes. With `orient:false`, offsets stay world-aligned. Clouds stay upright. Attached positions and rotations are under pose control until detached, and attached clouds suspend drift. Use a null target to detach at the current location. If the pose becomes unavailable or leaves supported bounds, the last valid pose is retained and `attachment` reports `available:false`.

## Timing, events and recovery

`transition` schedules one region bit or one cloud bit with `cloud:true`. The target is XYZ for vectors and X for scalars. Duration is ticks. Easing 0 is linear and 1 is smoothstep. Interruptions begin at the evaluated value of that tick. Duration zero cuts the selected control. Discrete fields switch at the absolute `switchTick` or at the end. A direct patch cancels the matching curve. Patch a quaternion directly. Overlapping shape, radius and fade changes must keep all endpoint combinations valid. Project helpers handle identity changes and other script-driven tracks.

`strike` schedules one event. Start tick zero means the current tick. Attack and decay are ticks, height is metres, and intensity and flash gain are fractions. The project chooses its cue. The branch, flash and sound keys are independent of flash gain. `events` filters retained history by inclusive tick range. The oldest expired record can be recycled after both the flash and delayed cue have elapsed. Use unique IDs and deduplicate the pair of sound key and event tick in saved script state.

Commands return a success flag, code, field and limit. Code 1 requires configuration, 2 requires compatible bounds or masks, 3 requires an existing feature or available pose, 4 requires freeing a slot, 5 requires a unique ID, 6 requires a valid tick interval and 7 requires a supported transition. The limit identifies the relevant bound, conflicting ID or controlled mask. Rejected edits leave prior state unchanged.

## Inspect the delivery path

- `sample` evaluates continuous inputs. `sampleBatch` consumes up to four points. Use `contribution` with kinds 1, 2 and 3 to list regions, clouds and surface boxes at a position. Follow `next` while `more` is true in the same committed snapshot. `inspect`, `cloud` and `surface` find an ID or enumerate with a zero ID and cursor.
- `status` reports the committed tick, last field publication tick, accepted input revision, owner key, actual spacing, requested size and published size. The `unsupported` mask lists channels unavailable to field v1. Bits 1, 2, 4, 8 and 16 cover vector wind, hail, material inputs, detailed cloud interiors and timed events. Use typed queries and the presentation channel for these.
- Effects bits 1, 2, 4, 8, 16 and 32 enable clouds, precipitation, material response, lightning, flow tracers and impacts. Compact draws one layer at 192×108 with 32 segments and half the cosmetic slots. Standard and offline use 384×216 and 64 segments, with the second layer opt-in after measuring cost. Each feature volume uses 64×40×64 voxels. `budget.rendererCostAvailable` is false because renderer timing belongs to the presentation host.

## Motion across weather edits

The plugin accumulates rain, snow and hail travel on each committed 60 Hz tick. Changing wind, response or fall speed affects the next displacement. Three groups span 45 ticks each and start 15 ticks apart. Their opacity fades overlap. A new trajectory starts at zero opacity. Each slot caps its peak opacity before the fade so that simultaneous fade-in and fade-out preserve the intended weighting. Near and far volumes each use a jittered 7 × 7 × 7 distribution. Each new generation independently shifts the entire grid. The slots balance precipitation type, age group and quality tier so Compact retains a representative subset. Each group remembers the region centre at birth, and a stable region ID follows it through priority edits. A save or seek restores the displacement directly. Additional draws and camera cuts never advance it.

A rotational field integrates rise and six angular speed bands in turns. Its visible tracers use a smoothed radial response. Point samples retain the continuous radial and tangential field. `budget.travelBytes` reports 256 bytes per active region, including the global fallback, up to 2,304 bytes. This channel withdraws when both precipitation and tracer effects are off.

## Moving wet and snowy surfaces

When a dock rolls, a ship moves or a prop rotates, update the receiver centre and rotation together. A surface can also follow a pose using `attach`. The active receiver supplies both the mask and local texture coordinates. The highest surface ID wins an overlap. Any occupied shelter still blocks precipitation. The retained puddle pattern and partial snow move with the receiver. The sky reflection, actual lighting and slope test stay in world space. Ripples continue to evolve in simulation time.

One large receiver that remains at the origin defines a stationary weather field. Use a smaller receiver for the part of an object that should carry its coatings. Moving just the weather region does not move that object.

The mask only updates pose. The existing size, wetness, standing water and snow are retained. Centre coordinates are metres and the quaternion order is XYZW.
