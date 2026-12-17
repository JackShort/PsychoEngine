# Installed Atmosphere methods

Generated from the same declarations as `plugin.json`. Read [the package guide](README.md) for units, mask bits, error codes, cross-field validation and examples. The SDK validates bounds per coordinate. A missing control with a selected bit uses the listed wire default. An unselected bit retains the previous value.

Every command returns `accepted: bool`, `code: u32`, `field: u32` and `limit: u32`. Results arrive on the next tick. Queries return the current committed snapshot.

## configure · command

Reset the domain, clear features, and enable the selected publications.

Fuel reservation per invocation is 16,000.

| Parameter | Type | Default | Inclusive range |
|---|---|---|---|
| `seed` | `u32` | `73` | 0 to 16777215 |
| `center` | `vec3` | `[0,40,0]` | -100000 to 100000 |
| `span` | `vec3` | `[800,240,600]` | 0.01 to 200000 |
| `resolution` | `vec3` | `[7,5,7]` | 1 to 8 |
| `fade` | `f32` | `0` | 0 to 100000 |
| `lanes` | `u32` | `251` | 1 to 255 |
| `windAxis` | `vec3` | `[0,0,0]` | -1 to 1 |
| `effects` | `u32` | `63` | 0 to 63 |
| `flashGain` | `f32` | `1` | 0 to 1 |
| `layers` | `u32` | `1` | 1 to 2 |

## attach · command

Follow a live entity pose or detach with a null target. Kinds 1, 2 and 3 select a region, cloud or surface.

Fuel reservation per invocation is 16,000.

| Parameter | Type | Default | Inclusive range |
|---|---|---|---|
| `id` | `u32` | required | 1 to 16777215 |
| `kind` | `u32` | `1` | 1 to 3 |
| `target` | `entity` | `null` | SDK type |
| `offset` | `vec3` | `[0,0,0]` | -100000 to 100000 |
| `orient` | `bool` | `true` | SDK type |

## attachment · query

Read the committed attachment, including whether a pose was available.

Fuel reservation per invocation is 12,000.

| Parameter | Type | Default | Inclusive range |
|---|---|---|---|
| `id` | `u32` | required | 1 to 16777215 |
| `kind` | `u32` | `1` | 1 to 3 |

Returns `tick: u32`, `id: u32`, `kind: u32`, `found: bool`, `attached: bool`, `available: bool`, `target: entity`, `offset: vec3`, `orient: bool`.

## enabled · command

Withdraw or resume publication without replacing project weather.

Fuel reservation per invocation is 12,000.

| Parameter | Type | Default | Inclusive range |
|---|---|---|---|
| `active` | `bool` | `false` | SDK type |

## effects · command

Replace the presentation flags, flash gain and permitted layer count.

Fuel reservation per invocation is 12,000.

| Parameter | Type | Default | Inclusive range |
|---|---|---|---|
| `effects` | `u32` | `63` | 0 to 63 |
| `flashGain` | `f32` | `1` | 0 to 1 |
| `layers` | `u32` | `1` | 1 to 2 |

## setRegion · command

Patch selected values and clear individual inherited lanes. ID 0 is global.

Fuel reservation per invocation is 64,000.

| Parameter | Type | Default | Inclusive range |
|---|---|---|---|
| `id` | `u32` | `0` | 0 to 16777215 |
| `mask` | `u32` | `0` | 0 to 524287 |
| `clear` | `u32` | `0` | 0 to 8191 |
| `center` | `vec3` | `[0,0,0]` | -100000 to 100000 |
| `radii` | `vec3` | `[50,50,50]` | 0 to 100000 |
| `rotation` | `quat` | `[0,0,0,1]` | SDK type |
| `shape` | `u32` | `1` | 1 to 3 |
| `priority` | `i32` | `0` | -32768 to 32767 |
| `fade` | `f32` | `0` | 0 to 100000 |
| `density` | `f32` | `1` | 0 to 4 |
| `extinction` | `f32` | `0` | 0 to 1 |
| `wind` | `vec3` | `[0,0,0]` | -120 to 120 |
| `coverage` | `f32` | `0` | 0 to 1 |
| `rain` | `f32` | `0` | 0 to 1 |
| `snow` | `f32` | `0` | 0 to 1 |
| `direct` | `f32` | `1` | 0 to 4 |
| `ambient` | `f32` | `1` | 0 to 4 |
| `hail` | `f32` | `0` | 0 to 1 |
| `gust` | `vec3` | `[0,0,0]` | -120 to 120 |
| `turbulence` | `f32` | `0` | 0 to 120 |
| `scale` | `f32` | `50` | 0.1 to 100000 |
| `period` | `f32` | `6` | 0.05 to 3600 |

## removeRegion · command

Remove the named feature and its pending transitions.

Fuel reservation per invocation is 24,000.

| Parameter | Type | Default | Inclusive range |
|---|---|---|---|
| `id` | `u32` | required | 1 to 16777215 |

## setFlow · command

Replace a local radial and rotational velocity contribution.

Fuel reservation per invocation is 16,000.

| Parameter | Type | Default | Inclusive range |
|---|---|---|---|
| `id` | `u32` | required | 1 to 16777215 |
| `axis` | `vec3` | `[0,1,0]` | -1 to 1 |
| `radius` | `f32` | `50` | 0 to 100000 |
| `radial` | `f32` | `0` | -120 to 120 |
| `swirl` | `f32` | `0` | -120 to 120 |
| `falloff` | `f32` | `1` | 0.05 to 20 |

## setPrecip · command

Replace the entire precipitation profile. Vectors are ordered rain, snow and hail.

Fuel reservation per invocation is 16,000.

| Parameter | Type | Default | Inclusive range |
|---|---|---|---|
| `id` | `u32` | `0` | 0 to 16777215 |
| `size` | `vec3` | `[0.025,0.05,0.04]` | 0.0001 to 2 |
| `speed` | `vec3` | `[8,2,12]` | 0.01 to 200 |
| `response` | `vec3` | `[0.8,1,0.35]` | 0 to 4 |
| `impact` | `f32` | `1` | 0 to 1 |
| `splash` | `f32` | `1` | 0 to 1 |

## setCloud · command

Patch a seeded deck, bank, cumulus or tower by ID.

Fuel reservation per invocation is 48,000.

| Parameter | Type | Default | Inclusive range |
|---|---|---|---|
| `id` | `u32` | required | 1 to 16777215 |
| `mask` | `u32` | `0` | 0 to 16383 |
| `center` | `vec3` | `[0,0,0]` | -100000 to 100000 |
| `extent` | `vec3` | `[100,40,100]` | 0 to 100000 |
| `shape` | `u32` | `3` | 1 to 4 |
| `seed` | `u32` | `9` | 0 to 16777215 |
| `coverage` | `f32` | `0.85` | 0 to 1 |
| `density` | `f32` | `1` | 0 to 4 |
| `anvil` | `f32` | `0` | 0 to 1 |
| `erosion` | `f32` | `0.25` | 0 to 1 |
| `softness` | `f32` | `0.2` | 0 to 1 |
| `deformation` | `f32` | `0.1` | 0 to 1 |
| `drift` | `vec3` | `[0,0,0]` | -120 to 120 |
| `shadow` | `f32` | `0.55` | 0 to 1 |
| `procedural` | `bool` | `false` | SDK type |
| `layer` | `u32` | `1` | 1 to 2 |

## removeCloud · command

Remove the named feature and its pending transitions.

Fuel reservation per invocation is 24,000.

| Parameter | Type | Default | Inclusive range |
|---|---|---|---|
| `id` | `u32` | required | 1 to 16777215 |

## setSurface · command

Patch a world-space receiver or occupied shelter volume by ID.

Fuel reservation per invocation is 32,000.

| Parameter | Type | Default | Inclusive range |
|---|---|---|---|
| `id` | `u32` | required | 1 to 16777215 |
| `mask` | `u32` | `0` | 0 to 127 |
| `center` | `vec3` | `[0,0,0]` | -100000 to 100000 |
| `radii` | `vec3` | `[50,50,50]` | 0 to 100000 |
| `rotation` | `quat` | `[0,0,0,1]` | SDK type |
| `wetness` | `f32` | `0` | 0 to 1 |
| `standing` | `f32` | `0` | 0 to 1 |
| `snowCover` | `f32` | `0` | 0 to 1 |
| `shelter` | `bool` | `false` | SDK type |

## removeSurface · command

Remove the named feature and its pending transitions.

Fuel reservation per invocation is 24,000.

| Parameter | Type | Default | Inclusive range |
|---|---|---|---|
| `id` | `u32` | required | 1 to 16777215 |

## transition · command

Schedule one masked control. Scalar targets use value.x. Discrete controls switch at an absolute tick.

Fuel reservation per invocation is 40,000.

| Parameter | Type | Default | Inclusive range |
|---|---|---|---|
| `id` | `u32` | `0` | 0 to 16777215 |
| `field` | `u32` | required | 1 to 262144 |
| `cloud` | `bool` | `false` | SDK type |
| `value` | `vec3` | `[0,0,0]` | -16777215 to 16777215 |
| `duration` | `u32` | `0` | 0 to 16777215 |
| `easing` | `u32` | `0` | 0 to 1 |
| `switchTick` | `u32` | `0` | 0 to 16777215 |

## strike · command

Schedule a flash, an optional scene point light and a listener-relative thunder tick.

Fuel reservation per invocation is 16,000.

| Parameter | Type | Default | Inclusive range |
|---|---|---|---|
| `id` | `u32` | required | 1 to 16777215 |
| `point` | `vec3` | `[0,0,0]` | -100000 to 100000 |
| `startTick` | `u32` | `0` | 0 to 16777215 |
| `seed` | `u32` | `9` | 0 to 16777215 |
| `height` | `f32` | `80` | 0.01 to 100000 |
| `intensity` | `f32` | `1` | 0 to 1 |
| `attack` | `u32` | `1` | 0 to 3600 |
| `decay` | `u32` | `15` | 1 to 3600 |
| `listener` | `vec3` | `[0,0,0]` | -100000 to 100000 |
| `speed` | `f32` | `343` | 1 to 10000 |
| `cue` | `u32` | `0` | 0 to 16777215 |
| `lightLumens` | `f32` | `0` | 0 to 200000 |
| `lightRadius` | `f32` | `32` | 0.1 to 100 |

## sample · query

Evaluate continuous weather and exposed surface values.

Fuel reservation per invocation is 80,000.

| Parameter | Type | Default | Inclusive range |
|---|---|---|---|
| `point` | `vec3` | `[0,0,0]` | -100000 to 100000 |

Returns `tick: u32`, `active: bool`, `mean: vec3`, `gust: vec3`, `flow: vec3`, `wind: vec3`, `windAvailable: bool`, `rain: f32`, `snow: f32`, `hail: f32`, `coverage: f32`, `density: f32`, `extinction: f32`, `direct: f32`, `ambient: f32`, `cloud: f32`, `shadow: f32`, `wetness: f32`, `standing: f32`, `snowCover: f32`, `surfaceAvailable: bool`, `sheltered: bool`, `clipped: u32`, `scriptWind: f32`, `seed: u32`, `version: u32`, `unsupported: u32`.

## sampleBatch · query

Evaluate up to four points. Supply four positions and consume the first size results.

Fuel reservation per invocation is 240,000.

| Parameter | Type | Default | Inclusive range |
|---|---|---|---|
| `points` | `vec3[4]` | `[[0,0,0],[0,0,0],[0,0,0],[0,0,0]]` | SDK type |
| `size` | `u32` | `4` | 1 to 4 |

Returns `tick: u32`, `active: bool`, `size: u32`, `mean: vec3[4]`, `gust: vec3[4]`, `flow: vec3[4]`, `wind: vec3[4]`, `windAvailable: bool[4]`, `rain: f32[4]`, `snow: f32[4]`, `hail: f32[4]`, `coverage: f32[4]`, `density: f32[4]`, `extinction: f32[4]`, `direct: f32[4]`, `ambient: f32[4]`, `cloud: f32[4]`, `shadow: f32[4]`, `wetness: f32[4]`, `standing: f32[4]`, `snowCover: f32[4]`, `surfaceAvailable: bool[4]`, `sheltered: bool[4]`, `clipped: u32[4]`.

## field · query

Reconstruct the delivered trilinear field, including the host boundary fade.

Fuel reservation per invocation is 32,000.

| Parameter | Type | Default | Inclusive range |
|---|---|---|---|
| `point` | `vec3` | `[0,0,0]` | -100000 to 100000 |

Returns `tick: u32`, `inside: bool`, `weight: f32`, `mask: u32`, `density: f32`, `extinction: f32`, `wind: f32`, `clouds: f32`, `rain: f32`, `snow: f32`, `direct: f32`, `ambient: f32`, `clipped: u32`.

## status · query

Inspect ownership, the actual published domain and the requested resolution.

Fuel reservation per invocation is 12,000.

No arguments.

Returns `tick: u32`, `published: u32`, `active: bool`, `regions: u32`, `clouds: u32`, `surfaces: u32`, `events: u32`, `cells: u32`, `seed: u32`, `version: u32`, `mask: u32`, `effects: u32`, `layers: u32`, `rebuilds: u32`, `windAxis: vec3`, `requested: vec3`, `resolution: vec3`, `center: vec3`, `span: vec3`, `spacing: vec3`, `fade: f32`, `clipped: u32`, `script: vec4`, `flashGain: f32`, `unsupported: u32`, `owner: u32`.

## budget · query

Read work and storage counters. GPU costs require renderer instrumentation.

Fuel reservation per invocation is 12,000.

No arguments.

Returns `tick: u32`, `steps: u32`, `cells: u32`, `updates: u32`, `work: u32`, `climateBytes: u32`, `stormBytes: u32`, `travelBytes: u32`, `lightBytes: u32`, `rebuilds: u32`, `activeTransitions: u32`, `hostCalls: u32`, `rendererCostAvailable: bool`, `limited: bool`.

## events · query

Filter lightning history by an inclusive tick interval and cursor.

Fuel reservation per invocation is 16,000.

| Parameter | Type | Default | Inclusive range |
|---|---|---|---|
| `from` | `u32` | `0` | SDK type |
| `to` | `u32` | `2147483647` | SDK type |
| `cursor` | `u32` | `0` | 0 to 9 |

Returns `found: bool`, `tick: u32`, `id: u32`, `next: u32`, `more: bool`, `point: vec3`, `seed: u32`, `intensity: f32`, `flash: f32`, `thunderTick: u32`, `cue: u32`, `branchId: u32`, `flashId: u32`, `soundId: u32`, `height: f32`, `attack: u32`, `decay: u32`, `lightLumens: f32`, `lightRadius: f32`, `emittedLumens: f32`.

## branch · query

Inspect a deterministic event branch key by index.

Fuel reservation per invocation is 12,000.

| Parameter | Type | Default | Inclusive range |
|---|---|---|---|
| `id` | `u32` | required | 1 to 16777215 |
| `index` | `u32` | `0` | 0 to 7 |

Returns `found: bool`, `id: u32`, `tick: u32`, `seed: u32`, `branchId: u32`.

## inspect · query

Find a region by ID or enumerate from the global fallback.

Fuel reservation per invocation is 24,000.

| Parameter | Type | Default | Inclusive range |
|---|---|---|---|
| `id` | `u32` | `0` | 0 to 16777215 |
| `cursor` | `u32` | `0` | 0 to 9 |

Returns `found: bool`, `tick: u32`, `id: u32`, `next: u32`, `more: bool`, `mask: u32`, `seed: u32`, `center: vec3`, `radii: vec3`, `rotation: quat`, `shape: u32`, `priority: i32`, `fade: f32`, `density: f32`, `extinction: f32`, `wind: vec3`, `coverage: f32`, `rain: f32`, `snow: f32`, `direct: f32`, `ambient: f32`, `hail: f32`, `gust: vec3`, `turbulence: f32`, `scale: f32`, `period: f32`, `axis: vec3`, `radius: f32`, `radial: f32`, `swirl: f32`, `falloff: f32`.

## profile · query

Read the selected or inherited precipitation profile.

Fuel reservation per invocation is 16,000.

| Parameter | Type | Default | Inclusive range |
|---|---|---|---|
| `id` | `u32` | `0` | 0 to 16777215 |
| `cursor` | `u32` | `0` | 0 to 9 |

Returns `found: bool`, `tick: u32`, `id: u32`, `next: u32`, `more: bool`, `authored: bool`, `size: vec3`, `speed: vec3`, `response: vec3`, `impact: f32`, `splash: f32`.

## cloud · query

Inspect a cloud including evaluated drift and structural revisions.

Fuel reservation per invocation is 20,000.

| Parameter | Type | Default | Inclusive range |
|---|---|---|---|
| `id` | `u32` | `0` | 0 to 16777215 |
| `cursor` | `u32` | `0` | 0 to 9 |

Returns `found: bool`, `tick: u32`, `id: u32`, `next: u32`, `more: bool`, `rebuilds: u32`, `featureSeed: u32`, `center: vec3`, `extent: vec3`, `shape: u32`, `seed: u32`, `coverage: f32`, `density: f32`, `anvil: f32`, `erosion: f32`, `softness: f32`, `deformation: f32`, `drift: vec3`, `shadow: f32`, `procedural: bool`, `layer: u32`.

## surface · query

Inspect an oriented receiver box and its three independent material inputs.

Fuel reservation per invocation is 16,000.

| Parameter | Type | Default | Inclusive range |
|---|---|---|---|
| `id` | `u32` | `0` | 0 to 16777215 |
| `cursor` | `u32` | `0` | 0 to 9 |

Returns `found: bool`, `tick: u32`, `id: u32`, `next: u32`, `more: bool`, `center: vec3`, `radii: vec3`, `rotation: quat`, `wetness: f32`, `standing: f32`, `snowCover: f32`, `shelter: bool`.

## contribution · query

Enumerate active spatial inputs at one position.

Fuel reservation per invocation is 32,000.

| Parameter | Type | Default | Inclusive range |
|---|---|---|---|
| `point` | `vec3` | `[0,0,0]` | -100000 to 100000 |
| `cursor` | `u32` | `0` | 0 to 9 |
| `kind` | `u32` | `1` | 1 to 3 |

Returns `found: bool`, `tick: u32`, `id: u32`, `next: u32`, `more: bool`, `kind: u32`, `mask: u32`, `priority: i32`, `weight: f32`, `flow: vec3`, `mean: vec3`, `seed: u32`, `rain: f32`, `snow: f32`, `hail: f32`, `cloud: f32`, `shadow: f32`, `sheltered: bool`, `wetness: f32`, `standing: f32`, `snowCover: f32`.
