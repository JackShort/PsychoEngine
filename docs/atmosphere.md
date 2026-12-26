# Core atmosphere and the version 1 field interface

An empty project renders a physical sky without downloaded assets or extensions. Set `environment.sun` to a nonzero direction towards the sun in Y-up world space. Its Y component may be negative. The brighter visible source supplies the directional shadow maps. The default moon is opposite the sun. Both sources illuminate the sky.

## Inspect a sky before a build

Use `sky.inspect` through CLI, MCP or Psychoscript. This example previews a low sun in a blank project. It keeps existing weather and volume controls. Remove `environment.sky` to switch a project from [panorama or constant lighting](environment.md) to the integrated background.

```js
const {game} = await call("project.inspect",{revision:ctx.revision})
const air = game.environment.atmosphere || {}
const optics = air.optics || {}
const value = {...game.environment, sun:[.26,.115,-1], fog:.6,
  atmosphere:{...air,optics:{...optics,aerosolDepth:.082,moonLux:.25}}}
const edit = await call("scene.patch",{
  base:ctx.revision,ops:[{op:"game.set",field:"environment",value}],
  requestKey:ctx.task+"/light"
})
return await call("sky.inspect",{
  revision:edit.revision,profile:"compact",eye:[0,2.7,8],seconds:0,
  directions:[[0,1,0],[.26,.115,-1],[.26,0,-1],[-.26,0,1]]
})
```

The default profile is `standard`. Pass `compact` or `offline` for another integration budget. The default eye is [0, 1.7, 0] m at zero seconds. An optional `level` selects another world. Supply 1–128 nonzero directions. Omitting `directions` samples six axes. The returned `optics` includes all resolved defaults.

Each direction gives clear `background` radiance, incident `radiance` with the ambient multiplier, normalized `diffuse` irradiance, and for the integrated sky, view `transmittance`. The diffuse estimate integrates 192 cosine-distributed samples. It approximates the lower hemisphere with a Lambertian ground if the scene contains terrain. The renderer uses the live geometry and probes. Surface roughness affects the receiving BRDF. A panorama has separate, prefiltered mip levels. The engine treats a panorama or constant tint as supplied distant light, applies the requested tint, brightness and ambient multipliers, and keeps the encoded image unchanged.

### Units and controls

Set these fields in `environment.atmosphere.optics`. Distances are world metres. Vectors are XYZ or linear RGB. The table gives the default values.

| Parameter | Default | Meaning |
| --- | --- | --- |
| `planetRadiusM`, `topM`, `seaLevelM` | 6,371,000 / 100,000 / 0 | Sphere radius, atmosphere thickness, world Y datum |
| `molecularHeightM`, `aerosolHeightM` | 8,000 / 1,200 | Density scale heights |
| `aerosolDepth`, `aerosolG`, `aerosolAlbedo` | 0.082 / 0.76 / 0.91 | Vertical optical depth at 550 nm, phase asymmetry and scattering fraction |
| `ozone`, `groundAlbedo` | 1 / [0.17, 0.19, 0.14] | Absorption profile multiplier and diffuse reflectance |
| `solarRgb`, `moonRgb` | [1, 0.98, 0.95] / [0.66, 0.79, 1] | Relative incident spectra |
| `moonDirection`, `moonLux` | opposite / 0.25 | Initial unit direction and unattenuated full-moon illuminance in lux |
| `nightGain` | 18,000 | Upper limit on artistic moonlight amplification. Set 1 for unamplified illumination |
| `darkExposureStops` | 2.65 | Additional display exposure at dusk in stops, 0–8. Zero locks exposure |
| `fogHeightM` | 14 | Exponential near-ground fog scale height |
| `orbitPeriodS`, `orbitAxis` | 0 / [0, 0, 1] | Revolution time in seconds and rotation axis. Zero disables orbital motion |

One scene irradiance unit represents 25,000 lux. `environment.sunStrength` multiplies a 1.28-unit source before path attenuation. Lunar phase is half of one minus the sun–moon dot product. `nightGain` ramps up from solar elevation sine −0.045 to −0.24. `darkExposureStops` compensates a procedural sky as the sun moves between elevation sines 0.035 and −0.046. The gain at full dusk is `2^darkExposureStops`. This last factor applies at display transfer. Explicit camera exposure, an authored display grade, a panorama, a constant sky and offline rendering retain the specified exposure. Keep `nightGain` and the display factor separate when comparing HDR values.

The existing `environment.dayCycle` rotates both sources around Y in milliradians per second. An optional orbit rotates those directions again around `orbitAxis`. This is a geometric orbit with a phase estimate. It does not require astronomical ephemerides or date and location inputs.

### Integration and limits

The solver uses three spectral bands at 650, 550 and 450 nm. Molecular extinction follows the inverse fourth power of wavelength. Aerosols use a Cornette–Shanks phase function. Ozone absorption varies between 10 and 40 km with a peak at 25 km. Spherical path lengths include the geometric horizon dip at the observer altitude. Quadrature concentrates samples near the tangent. The CPU computes single scattering along the path and estimates successive diffuse orders from the hemispheric mean, scattering albedo and ground return.

| Profile | Lookup | View samples | Samples per source path | Scattering orders | GPU texture bytes |
| --- | --- | ---: | ---: | ---: | ---: |
| Compact | 64 × 24 | 13 | 8 | 3 | 12,288 |
| Standard | 96 × 36 | 20 | 12 | 4 | 27,648 |
| Offline | 96 × 36 | 32 | 20 | 6 | 27,648 |

The way of the sunlight and moonlight through the air to each point comes from a table that lasts as long as the optics stay the same, so a moving sun costs a third of the full integral. Offline quality and `sky.inspect` integrate it exactly, which differs by up to 2 percent with a low sun, and by 4 in Compact. The azimuth integral interpolates from three angular positions per row and applies the directional phase at each texel. The lookup uses elevation and angular distance from the dominant source. Off-axis secondary sources receive a lower-order azimuth estimate. Below-horizon directions clamp to the low row. The real-time height cache uses canonical two-metre bins. Direct light always uses the actual observer altitude and Offline also integrates the sky at that altitude. The table uploads only on invalidation. It adds no sky file to startup downloads. The analytic disks use a 0.00465 radian radius and a pixel footprint. Disk highlights are limited for display, with incident energy preserved for shading.

The baseline `fog` scalar multiplies 0.0015 m⁻¹ near the ground and a uniform 0.0011 m⁻¹. Rain multiplies both by `1 + 0.65 × rain`. Snow adds 0.008 m⁻¹ at full cover. The viewer samples free air once, then the shader integrates the exponential height term over each segment. Finite ellipsoid volumes are separate. Each samples density at its moving centre. Light shafts sample both the sun cascades and the volumetric cloud shadow map (`cloud_shadow(p)`), which also folds in the primary light's chord through finite volumes.

### The grid behind fog volumes and shafts

Fog volumes, light shafts and the glow of lamps in the air come from a grid of cells that follows the view: 120 × 68 × 48 in Standard and up to 192 × 108 × 64 in Ultra. Its slices are spaced logarithmically. They cover the stretch where there is something to light, so a camera far above a city still sees the mist in its streets:

- A volume counts from its near side to its far one, at any distance. One more than 320 m away counts only while it is in view.
- Shafts of sun count around the point that the camera looks at, up to 144 m from it, and 96 m in Compact.
- With a lamp in the air within that distance of the eye, the grid starts at the eye.

Cells that lie wholly behind what is drawn are skipped. The report has the stretch as `startMeters` and `reachMeters`. It changes in steps, because a grid that has just changed blurs its own history. One wide volume next to the eye and another at the horizon share the same slices, and the far one gets few of them.

## Planet-scale volumetric clouds

Set `environment.clouds` to a scalar `0–1` coverage (backward-compatible shorthand) or author a declarative cloud object on `environment.clouds` (normalized into `environment.atmosphere.clouds`) or `environment.atmosphere.clouds` directly. Clear-sky scenes (`coverage = 0`, `cirrus = 0`) and authored panorama/constant skies (unless `enabled: true` is set explicitly) stay on a zero-cost dormant fast path with no LUT allocation, no shadow bake and no raymarch dispatches.

```js
const value = {
  ...game.environment,
  clouds: {
    baseAltitude: 1200,
    thickness: 2200,
    planetRadius: 6371000,
    coverage: 0.68,
    cloudType: 0.62,
    density: 1.1,
    detail: 0.72,
    erosion: 0.48,
    curl: 0.42,
    anvil: 0.35,
    cirrus: 0.35,
    cirrusAltitude: 9200,
    multiScatter: 0.72,
    silverLining: 0.58,
    wind: [18, 6],
    evolution: 0.25,
    seed: 42,
    shadows: { strength: 0.85, reach: 2400 }
  }
}
```

| Field | Default | Range | Meaning |
| --- | --- | --- | --- |
| `baseAltitude`, `thickness` | 1,200 / 2,000 m | 50–30,000 / 100–20,000 m | Cloud deck floor above sea level and vertical slab thickness |
| `planetRadius` | `optics.planetRadiusM` (6,371,000 m) | 20,000–50,000,000 m | Curved-planet shell radius (supports Earth scale and stylized small planets) |
| `coverage` | inherits `weather.clouds` | 0–1 | Macro sky fraction; composes cleanly with `weather.clouds` and `atmosphere.field` |
| `cloudType` | 0.55 | 0–1 | Continuous strata profile: stratus (0) → stratocumulus → cumulus → cumulonimbus (1) |
| `density` | 1.0 | 0–4 | Optical extinction scale |
| `detail`, `erosion`, `curl` | 0.65 / 0.45 / 0.40 | 0–1 | High-frequency 3D Worley detail, edge erosion and horizontal curl shear |
| `anvil` | 0.30 | 0–1 | Upper-tropopause cumulonimbus anvil spread |
| `cirrus`, `cirrusAltitude` | 0 / 9,000 m | 0–1 / 1,000–40,000 m | High-altitude wispy ice-crystal deck coverage and shell altitude |
| `multiScatter`, `silverLining` | 0.68 / 0.55 | 0–1 | Multi-octave Beer–Powder energy conservation and forward Henyey–Greenstein lobe |
| `wind`, `evolution`, `seed` | [14, 5] / 0.20 / 42 | ±200 m/s / 0–4 / u32 | Advection velocity, vertical boiling speed and deterministic noise seed |
| `shadows.strength`, `shadows.reach` | 0.82 / 2,400 m | 0–1 / 256–20,000 m | Sun-aligned 2D cloud shadow attenuation and half-width around view focus |
| `enabled` | auto | bool | Explicit override (required to layer volumetric clouds over an authored panorama/constant sky) |

Live weather edits (`weather.set`) also accept optional `cloudType`, `cloudDensity` and `cirrus` fields alongside `clouds`, and simulation determinism is preserved: GPU temporal cloud buffers never feed back into simulation state.

### Procedural LUTs, raymarching and coupling

On first activation, the renderer bakes deterministic tileable GPU textures directly on the device with zero external downloads:

| Resource | Format | Standard | Compact / Mobile |
| --- | --- | --- | --- |
| 3D Base Shape LUT (Perlin–Worley + 3-octave Worley FBM) | `Rgba8Unorm` | 128³ (8 MiB) | 64³ (1 MiB) |
| 3D Detail Erosion + Curl LUT | `Rgba8Unorm` | 32³ (128 KiB) | 32³ (128 KiB) |
| 2D Weather / Macro Coverage + Cirrus LUT | `Rgba8Unorm` | 256² (256 KiB) | 128² (64 KiB) |
| 2D Volumetric Cloud Shadow Map (transmittance, base/top altitude, tau) | `Rgba16Float` | 256² (512 KiB) | 128² (128 KiB) |
| Cloud-coupled Sky Reflection Dome | `Rgba16Float` | 128 × 64 (64 KiB) | 64 × 32 (16 KiB) |

- **All camera altitudes & 3D depth intersection:** Cancellation-free curved-sphere shell intersection supports ground views below the deck, true 3D fly-through inside the cloud layer, high-altitude views looking down from mountain peaks or aircraft, and orbital heights (100+ km). Half-resolution `cloud_trace` and `cloud_resolve` read full-resolution scene depth and composite with depth-aware bilateral upsampling in `compose`, so terrain, towers and vehicles pierce the clouds without silhouette haloing. Each multi-view / stereo eye owns its own half-res temporal history while sharing the LUTs, shadow map and sky dome.
- **Temporal reprojection & deterministic offline path:** Interactive frames use a 2×2 Bayer update pattern with weighted 3D cloud-depth reprojection, silhouette/disocclusion detection, 3×3 neighborhood variance clamping and exact camera-cut reset (`reset` discards stale history bit for bit). Offline film captures (`cinema`) and diagnostics bypass temporal reprojection and run the full deterministic 84-step raymarch.
- **Shadows, god rays and sky/GI coupling:** `cloud_shadow_bake` marches optical depth along `f.sun` into a texel-snapped sun-aligned shadow map read by forward surfaces, water, DDGI probes, the path-traced reference and `inject_medium` (creating cloud-filtered crepuscular sun shafts). When procedural sky and clouds are both active, `cloud_sky_bake` composites the cloud deck into the reflection sky dome (`@binding(22)`) and the sky solver projects overcast bounce into the 9-band diffuse spherical harmonics (`sky_diffuse`). They light what lies past the probe grids, streamed ground and distant models. By default this estimate takes the cover setting itself for the part of the sky that clouds hide, which makes it 3 to 6 times too bright at a cover of 0.45. Set `environment.atmosphere.drawnLight` to `true` to take the light of the clouds that are drawn. They hide almost nothing below a cover of about 0.7, half the sky near 0.9 and nearly all of it at 1, and the estimate then stays within about a third of the light of the drawn sky. It also darkens haze and fill light, so check the exposure of a finished game after turning it on. New games should set it.
- **Inspection & diagnostics:** `sky.inspect` includes `clouds` (`resolved`, `overcastFactor`, `meanTransmittance`). Renderer reports expose `atmosphere.clouds` (`active`, `temporal`, `shadowActive`, `skyCoupled`, `resolution`, `shadowMapSize`, `skyDomeSize`, `bytes`, `timing.gpuMs`). `view.diagnose` and `view.buffer` expose the `"cloud"` channel (`radiance`, `transmittance`, `depthKm`, `opacity`).

## Read live weather and visibility

Enable `play.sdk.version = 1`. Call `f.scene` from `step` or `c.scene` inside a behavior with Transform read access. The query uses the current tick's medium positions.

```js
const air = f.scene({type:"atmosphere",point:[0,2.7,8],to:[0,.8,-18]})
const mist = air.transmittance < .38
return {state:{mist,wind:air.sample.wind,primary:air.primary}}
```

The optional `to` defaults to `point`. Scene queries share the 64-item SDK tick budget. For committed observations call `play.inspect` with up to 64 `sightLines` entries containing `from` and `to`. Inspect `air.optics` for the gameplay camera and `air.lines` for individual paths. The `weather` field returns the scripted controls, and `sample` holds their wind, clouds, rain and snow. Read `clearDepth` and `clearTransmittance` for free air, and `transmittance` for the complete medium including 12 density samples per intersected volume. These rays exclude solid geometry. Combine them with a raycast where appropriate. Enabling `atmosphere.sight` applies the same atmospheric test to NPC perception.

Renderer reports expose `atmosphere.optics` with spectral transmittance, primary direction, incident light, volume densities, lookup resolution, last upload size, CPU integration time, invalidation reason and history reset flags. The frame graph includes `atmosphere.history` and the most recent completed GPU timings for the shared forward, composition and temporal passes. These are full-pass costs. Timings can be unavailable on unsupported devices, before a 32-frame batch completes or after the host drains it. The local scattering grid reports its own timing when active.

The [atmosphere plugin](../PLUGINS.md) adds local weather regions, wind and precipitation. Compiled plugins read its field through `AtmosphereField`.

## Recorded check

A development build of December 16 matched headless replay in 159 native and Wasm state comparisons. All 12 screenshots per device profile matched their original PNG bytes in that run. The compact diagnostic read 32 visible sphere fragments at tick 2. Each geometric visibility channel equalled the separate shadow readback. The script of this check has since been removed.

| Observation | Standard | Compact |
| --- | ---: | ---: |
| Day-to-moon shadow pixels changed | 42,348 | 20,672 |
| Visible shaft increment in linear luminance | 0.00809 | 0.00809 |
| Occluded shaft increment | 0 | 0 |
| Lookup bytes while resident | 27,648 | 12,288 |
| Largest motion residual over open water | 0.00016 | 0.00046 |

The water check rendered a three-metre swell with a fixed phase at eye heights of 4 and 13 metres. It turned the camera by 0.375 pixels and compared the resulting far-field rows to a resampled first image. The table rounds the worst linear luminance RMS up. Before directional wave filtering the residual ranged from 0.0187 to 0.0276. With filtering the peak change in mean water contribution beside the opaque depth limit was under 0.0058. The near-field strip retained at least 0.0137 RMS contrast. These measurements concern the built-in finite view and its surface filter. They do not establish high-altitude ocean visibility.

Use `view.diagnose` to read `airVisibility` on the same visible surfaces as `shadow`. Use `view.buffer` to read the linear `shadow`, `cloud`, `clearAir` and `coverage` components.

## Photographed backgrounds

When a project owns a 2:1 panorama at least 4096 pixels wide and 2048 high, `fab.import` can retain a finer background. Keep the original entry, exposure and explicit ZIP member when renewing an existing binding. Use the digest of the download already accepted for this project.

```js
const {digest, file, id} = ctx.input
return await call("fab.import", {
  base: ctx.revision, id, digest, kind: "sky",
  settings: {file, backgroundWidth: 4096}, requestKey: ctx.task + "/background"
})
```

Select the imported asset as the scene sky. Use `sky.inspect` to compare `packageSha256`, direction samples and `backgroundDetail` on the new revision. A 4096 image requires 32 MiB of additional GPU memory. The compressed packet also consumes transfer bytes. Omit `backgroundWidth` or use 2048 to keep the base image alone.

The 2048 image, lighting coefficients, reflections and filtered mips stay unchanged. Compact starts with the 1024 level and never requests the extra image. During Standard play the renderer continues to draw the base while the page verifies and decodes the optional image and uploads at most 64 rows per stream step. It switches the sky draw after all 2048 rows are resident. A missing or damaged packet leaves the base in place. Replacing the base or level cancels the previous upload.

Inspect `sky.background` in the renderer report for the displayed width, detail flag, upload rows, staged packet and allocated texture bytes. Full-detail film frames and Standard diagnostic views require the declared background before drawing. No separate background is required on a constant or procedural sky.
