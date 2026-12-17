# Water surfaces

A water body defines a moving height field or vertical sheet in world metres. Its low-frequency waves, current, slope and dry cutouts are shared by the renderer, physics and script queries. Use `water.configure` to replace `terrain.hydrology` in a project. `water.clear` removes it and restores the previous `water` setting, such as `dry` or `sea`. A terrain configuration can include `hydrology` directly.

## A moving deck and a drifting buoy

Apply these `scene.patch` operations to a blank project, adding a `script.set` for the `game` module below. The bed is two metres below the origin. Root translations are relative to that bed, so the buoy starts one metre above the mean waterline.

```json
[
  {"op":"game.set","field":"play","value":{"state":{},"sdk":{"version":1}}},
  {"op":"game.set","field":"environment.vegetation","value":0},
  {"op":"terrain.configure","value":{"form":"flat","elevation":-2,"water":"dry","waterColor":"#214e58"}},
  {"op":"create","id":"buoy","at":[-2,3,-0.42],"components":{
    "Body":{"kind":"dynamic","buoyancy":2.1,"canSleep":false,"shape":{"type":"sphere","radius":0.47}},
    "Visual":{"kind":"sphere","size":[0.94,0.94,0.94],"color":"#EB712C","segments":32}}},
  {"op":"create","id":"skiff","at":[-4,2,-2],"components":{
    "Body":{"kind":"kinematic","velocity":[3,0,0],"buoyancy":2,"shape":{"type":"box","halfExtents":[1,0.3,0.6]}},
    "Visual":{"kind":"box","size":[2,0.6,1.2],"color":"#775C3B","bevel":0.1}}},
  {"op":"water.configure","value":{
    "bodies":[
      {"id":"bay","kind":"lake","center":[0,0],"radius":[9,6],"height":0,"flow":[0.2,0.17],"drag":6,
       "waves":[{"direction":[1,0],"amplitude":0.2,"wavelength":8,"speed":2}]},
      {"id":"inlet","kind":"river","points":[[12,3,-8],[12,2,0]],"width":2,"speed":1.5},
      {"id":"cascade","kind":"waterfall","edge":[[11,0],[13,0]],"top":2,"bottom":-1,"speed":5}
    ],
    "dry":[{"center":[0,0,0],"size":[1.95,1.6,1.15],"follow":"skiff"}]
  }}
]
```

```js
function step(f) {
  const sensor = {type:"water", point:[2,-0.5,1]}
  f.request("pool", sensor)
  const last = f.results.pool
  if (last) {
    f.state.depth = last.depth
    f.state.matches = last.height === f.hits.pool.height
  }
  return {queries:{pool:sensor}}
}
return {step}
```

A request sent on tick `n` samples the frame's completed state at `(n−1)/60` seconds. Read the SDK result under `f.results` or the direct query result under `f.hits` on the next tick. Plain scripts can use `queries` without enabling the SDK. Dry points return `null`. A query sees the whole batch before any changes to actors that tick.

## Optional replacements

A [typed provider](providers.md) can own `water.surface` for committed sensors and buoyancy, `water.render` for the WebGPU draw, or both. Check `water.inspect` for selected slots and `water.query` for runtime owners and charged work. The ordinary fields below describe the built-in implementation. They remain installed when a plugin takes a slot and become active again on removal.

## Authoring and inspection

Use the same command names through the CLI or Psychoscript `call`. The MCP surface replaces the dot with an underscore. For example, `water.sample` is `water_sample`.

| Operation | Input | Result |
| --- | --- | --- |
| `water.configure` | `base`, `requestKey`, `value`, optional `level` | Replace the whole hydrology block without replacing the ground. Rebuild dependent scatter data on the base terrain. |
| `water.clear` | `base`, `requestKey`, optional `level` | Remove the block and restore the fallback mode. |
| `water.inspect` | optional `revision`, `level` | Configuration, fallback, clock, shader storage and limits. |
| `water.sample` | `points`, optional `revision`, `level`, `tick` | Authored poses and the wave phase at that tick, default zero. |
| `water.query` | `run` and `points` | Committed poses, including attached decks and moving hulls, and the current wave phase. |
| `terrain.sample` or `geometry.sample` | XZ points and optional `tick` | Terrain height, water level, water depth and walkability. Supply `tick` per item for geometry batches. |

To change just one level, pass its ID. If it inherited the project's terrain, this first copies that entire terrain into the level. The edit result reports `copiedTerrain`. Later edits of the base terrain do not propagate into such a local override. A referenced deck owner must have a Body in every level where its water field is active.

Each water request accepts 1–256 `[x,y,z]` world points within ±10,000 m. Results preserve input order. Samples return `id`, `kind`, `height` (surface Y), `normal`, `velocity` (m/s), `edge` (distance inside a footprint), `depth` (distance below the surface), `waterDepth` (distance from the bed to the surface or `null` over a void), `submerged`, `foam` and `wake`. Points above water report zero depth. Below the terrain, within a dry box, outside all water, or over land covering the water surface, the result is `null`. A point within a waterfall reports its top, its horizontal normal and downward speed with zero standing depth. A pool receiving a fall takes over below its waterline. The terrain query instead returns the geometric water level even when the bed is higher.

## Surface definitions

Each body has a unique `id`. All sizes use metres and all speeds use metres per second. `flow` is an additional constant `[x,z]` velocity, default `[0,0]`. `density` scales lift, default 1. `drag` damps motion relative to the liquid, default 2.5 per second. Increase drag to reduce the first rebound of a floating object.

| `kind` | Shape and movement |
| --- | --- |
| `ocean` | A plane at `height`, default `environment.waterY`. |
| `lake` | An ellipse with `center:[x,z]`, `radius:[rx,rz]`, optional Y-axis `yaw` in radians and optional `height`. |
| `river` | A polyline of `points:[[x,y,z],…]`, full `width` and optional downstream `speed`, default 1. The centreline sets the elevation and gradient. Internal corners are round. The start and end are trimmed at the specified points. |
| `waterfall` | A vertical curtain between `edge:[[x1,z1],[x2,z2]]`, `top` and `bottom`. Flow points down at `speed`, default 4. The force region has full `thickness`, default 0.25. Align the last river point with the upper edge. |

Each nonvertical surface can add up to four `waves`. Each wave uses `amplitude`, `wavelength` and a nonzero XZ `direction`. The optional `phase` is in radians. A positive `speed` moves the wave along its direction. An omitted speed follows deep-water dispersion. The analytic slope and time derivative give the normal and vertical velocity, including motion along the current. The solver, shader and sensors all read the same coefficients. The sum of amplitude times `2π / wavelength` must be at most 1. Keep overlapping sheets simple. The uppermost height governs flotation, and the renderer shades the nearest visible intersection.

A dry box takes `center`, full `size` and optional `yaw`. With `follow` these are body-local and the box inherits all three axes of rotation. Size the box high enough for the largest wave to cross it. It cuts out the surface and prevents water forces inside. The owning hull still displaces water. Give a physical deck a collider for passengers to stand on.

## Simulation and rendering

Set `Body.buoyancy` above zero for a body that interacts with water. In uniform water the equilibrium displaced volume fraction is `1 / (buoyancy × density)` if that product exceeds one. Buoyancy one in density one gives neutral lift only at full immersion. Spheres use the spherical-cap volume and centroid against the tangent plane. Boxes and capsules sample weighted sections to estimate lift, drag and restoring torque. [Convex solids](convex.md) use clipped volume and its centroid. [Compound bodies](compound.md) sample the surface separately at each part’s geometric centre and combine forces about one pivot. A single large part uses one tangent plane, so consider dividing long hulls that span a bank or steep wave. The solver evaluates each split substep at its own time on the 60 Hz match clock. Standing water supports bodies. A waterfall applies downward drag. This is a free-surface and displacement approximation. The simulation does not solve fluid volume transfer or deform the water when a hull enters.

Still-water levels and static dry boxes set navigation wading depth, vegetation exclusion and beach tint. Transient waves and moving decks leave the navigation bake intact. A moving deck's rigid surface participates in contacts separately.

The frame carries up to 24 patches, including one per river segment, 32 waves, 12 dry boxes and 16 wake emitters in 4096 bytes. The analytic V-shaped wakes use current hull poses and relative speed. Fast moving kinematic hulls can supply `velocity`. Wakes disappear when their emitter stops, with no persistent wave history. Wakes, foam and micro-ripples are cosmetic. They never change a reported height, pressure or normal. The view uses the same dry mask and surface to compute camera immersion.

Grazing views compress many metres into one pixel. For the visible water pass the renderer projects each harmonic's phase gradient into the ray footprint. A Gaussian with the second moment of a tent filter attenuates undersampled wave heights and slopes. The solver uses the same weights for every iteration on that ray. The residual mean-square slope widens the reflection highlight. Capillary normals use a separate three-band filter. This can change the apparent silhouette of distant crests. Physics, particle contacts, camera immersion and point queries always evaluate the unfiltered height field.

An ocean wave observed along its crest can retain high contrast all the way to the horizon. For the reflected light the player estimates how much of the remaining slope is coherent over the long axis of a projected pixel. From 0.045 to 0.275 radians of phase per footprint, a smooth weight transfers that slope energy to reflection roughness. Rays directed below the open ocean horizon fade to environment lighting to avoid reflecting the seabed. This is a visual approximation of a sea with a range of crest directions. It preserves the directional height filter, geometric normals and all camera-independent queries. Lakes, rivers and waterfalls retain their previous response. The [paired views](foliage.md#ground-cover-and-grazing-views) report the tradeoffs.

## Repeat the checks

Run `cargo test -p world --features compiler --lib water` for shape validation, analytic derivatives, righting torque, drift, deck ownership, replay, script timing and navigation. After building the native engine, the `world` trace example and a web player, run `python3 tests/water.py --client target/client --browser`. The test authors this page's example through Psychoscript, tracks the buoy entering and leaving the moving skiff's wake, calls tools through the CLI and MCP, verifies a snapshot restore, checks every exported Wasm state against native and compares 3,176 CPU intersections with the actual WGSL in Chromium. The WebGPU check covers oblique and underwater rays, opaque occlusion, deck cutouts, waterfalls, wakes, directional wave filtering and the legacy fallback. The [atmosphere suite](atmosphere.md) measures temporal stability across an open sea on both profiles.
