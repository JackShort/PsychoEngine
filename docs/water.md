# Water surfaces

A water body defines a moving height field or vertical sheet in world metres. Its low-frequency waves, current, slope and dry cutouts are shared by the renderer, physics and script queries. Write the water in the [code of the scene](scene-recipes.md), with the words `water`, `open_sea` and `dry_box`. `land("flat", water: "dry")` takes the water of the ground away, and `water: "sea"` keeps it.

## A moving deck and a drifting buoy

This is the `scene()` of `recipes/main.scene.venom` in a blank project. The module `game` is below. The bed is two metres below the origin. Places are relative to that bed, so the buoy starts one metre above the mean waterline.

```venom
pub fn scene() needs { Scene } {
    game("Water", script: "game")
    environment(weather(vegetation: 0.0))
    terrain(land("flat", elevation: -2.0, water: "dry").text("waterColor", "#214e58"))
    place("buoy", shape(ball(0.47), color: "#EB712C", segments: 32.0), [-2.0, 3.0, -0.42],
        with: [loose(ball(0.47), 200.0).with(r#"{"buoyancy":2.1,"canSleep":false}"#)])
    place("skiff", shape(box([2.0, 0.6, 1.2]), color: "#775C3B"), [-4.0, 2.0, -2.0],
        with: [steered(box([2.0, 0.6, 1.2])).with(r#"{"buoyancy":2,"velocity":[3,0,0]}"#)])
    water([
        lake("bay", [0.0, 0.0], [9.0, 6.0], height: 0.0, flow: [0.2, 0.17], drag: 6.0, waves: [wave([1.0, 0.0], 0.2, 8.0, 2.0)])
        river("inlet", 2.0, [[12.0, 3.0, -8.0], [12.0, 2.0, 0.0]], speed: 1.5)
        waterfall("cascade", [11.0, 0.0], [13.0, 0.0], 2.0, -1.0, speed: 5.0)
    ])
    dry_box([0.0, 0.0, 0.0], [1.95, 1.6, 1.15], on: "skiff")
}
```

```venom
@derive(std.Json)
pub struct State { pub depth: f64 = 0.0 }

@derive(std.Json)
struct Sensor { r#type: str, point: [f32; 3] }

@derive(std.Json)
struct Water { depth: f64 }

pub fn step(mut s: State, mut f: pe.Frame) {
    f.request("pool", Sensor { r#type: "water", point: [2.0, -0.5, 1.0] })
    if f.result<Option<Water>>("pool") is .Some(.Some(last)) { s.depth = last.depth }
}
```

A request sent on tick `n` samples the frame's completed state at `(n−1)/60` seconds. Read the answer with `f.result` on the next tick. A dry point answers `null`, so ask for an `Option`. A query sees the whole batch before any changes to actors that tick.

## Inspection

The command names are the same in the CLI and in a script. The MCP surface replaces the dot with an underscore. For example, `water.sample` is `water_sample`.

| Operation | Input | Result |
| --- | --- | --- |
| `water.inspect` | optional `revision`, `level` | Configuration, fallback, clock, shader storage and limits. |
| `water.sample` | `points`, optional `revision`, `level`, `tick` | Authored poses and the wave phase at that tick, default zero. |
| `water.query` | `run` and `points` | Committed poses, including attached decks and moving hulls, and the current wave phase. |
| `terrain.sample` or `geometry.sample` | XZ points and optional `tick` | Terrain height, water level, water depth and walkability. Supply `tick` per item for geometry batches. |

All levels have the same water. The thing that a dry box moves with must have a Body in every level.

Each water request accepts 1–256 `[x,y,z]` world points within ±10,000 m. Results preserve input order. Samples return `id`, `kind`, `height` (surface Y), `normal`, `velocity` (m/s), `edge` (distance inside a footprint), `depth` (distance below the surface), `waterDepth` (distance from the bed to the surface or `null` over a void baseline such as [Partitioned 3D Mesh Terrain](terrain.md)), `submerged`, `foam` and `wake`. Points above water report zero depth. Below the terrain, within a dry box, outside all water, or over land covering the water surface, the result is `null`. A point within a waterfall reports its top, its horizontal normal and downward speed with zero standing depth. A pool receiving a fall takes over below its waterline. The terrain query instead returns the geometric water level even when the bed is higher.

## Surface definitions

`water([...])` takes bodies made with `ocean`, `lake`, `river` and `waterfall`. They write the fields below, and `.number("thickness", 0.4)` or `.with("{…}")` after one of them writes a field that has no option of its own. In the words, turns are in degrees and `foam:` is `shoreFoam`. [`open_sea`](../plugins/ocean/README.md) is a sea with waves from the wind.

Each body has a unique `id`. All sizes use metres and all speeds use metres per second. `flow` is an additional constant `[x,z]` velocity, default `[0,0]`. `density` scales lift, default 1. `drag` damps motion relative to the liquid, default 2.5 per second. Increase drag to reduce the first rebound of a floating object. `shoreFoam` sets how much foam the shoreline draws where the water is less than about 24 cm deep, from 0 to 1, default 1. That foam comes without any motion, so set it to 0 for a puddle or a still pond. Foam from wakes and currents stays, and queries do not change.

| `kind` | Shape and movement |
| --- | --- |
| `ocean` | A plane at `height`, default `environment.waterY`. |
| `lake` | An ellipse with `center:[x,z]`, `radius:[rx,rz]`, optional Y-axis `yaw` in radians and optional `height`. |
| `river` | A polyline of `points:[[x,y,z],…]`, full `width` and optional downstream `speed`, default 1. The centreline sets the elevation and gradient. Internal corners are round. The start and end are trimmed at the specified points. |
| `waterfall` | A vertical curtain between `edge:[[x1,z1],[x2,z2]]`, `top` and `bottom`. Flow points down at `speed`, default 4. The force region has full `thickness`, default 0.25. Align the last river point with the upper edge. |

Each nonvertical surface can add up to four `waves`. Each wave uses `amplitude`, `wavelength` and a nonzero XZ `direction`. The optional `phase` is in radians. A positive `speed` moves the wave along its direction. An omitted speed follows deep-water dispersion. The analytic slope and time derivative give the normal and vertical velocity, including motion along the current. The solver, shader and sensors all read the same coefficients. The sum of amplitude times `2π / wavelength` must be at most 1. Keep overlapping sheets simple. The uppermost height governs flotation, and the renderer shades the nearest visible intersection.

`dry_box` takes the centre, the full size and optionally `turn:` in degrees. With `on:` these are body-local and the box inherits all three axes of rotation. Size the box high enough for the largest wave to cross it. It cuts out the surface and prevents water forces inside. The owning hull still displaces water. Give a physical deck a collider for passengers to stand on.

## Simulation and rendering

Set `Body.buoyancy` above zero for a body that interacts with water. In uniform water the equilibrium displaced volume fraction is `1 / (buoyancy × density)` if that product exceeds one. Buoyancy one in density one gives neutral lift only at full immersion. Spheres use the spherical-cap volume and centroid against the tangent plane. Boxes and capsules sample weighted sections to estimate lift, drag and restoring torque. [Convex solids](convex.md) use clipped volume and its centroid. [Compound bodies](compound.md) sample the surface separately at each part’s geometric centre and combine forces about one pivot. A single large part uses one tangent plane, so consider dividing long hulls that span a bank or steep wave. The solver evaluates each split substep at its own time on the 60 Hz match clock. Standing water supports bodies. A waterfall applies downward drag. This is a free-surface and displacement approximation. The simulation does not solve fluid volume transfer or deform the water when a hull enters.

Still-water levels and static dry boxes set navigation wading depth, vegetation exclusion and beach tint. Transient waves and moving decks leave the navigation bake intact. A moving deck's rigid surface participates in contacts separately.

The frame carries up to 24 patches, including one per river segment, 32 waves, 12 dry boxes and 16 wake emitters in 4096 bytes. The analytic V-shaped wakes use current hull poses and relative speed. Fast moving kinematic hulls can supply `velocity`. Wakes disappear when their emitter stops, with no persistent wave history. Wakes, foam and micro-ripples are cosmetic. They never change a reported height, pressure or normal. The view uses the same dry mask and surface to compute camera immersion.

Grazing views compress many metres into one pixel. For the visible water pass the renderer projects each harmonic's phase gradient into the ray footprint. A Gaussian with the second moment of a tent filter attenuates undersampled wave heights and slopes. The solver uses the same weights for every iteration on that ray. The residual mean-square slope widens the reflection highlight. Capillary normals use a separate three-band filter. This can change the apparent silhouette of distant crests. Physics, particle contacts, camera immersion and point queries always evaluate the unfiltered height field.

An ocean wave observed along its crest can retain high contrast all the way to the horizon. For the reflected light the player estimates how much of the remaining slope is coherent over the long axis of a projected pixel. From 0.045 to 0.275 radians of phase per footprint, a smooth weight transfers that slope energy to reflection roughness. Rays directed below the open ocean horizon fade to environment lighting to avoid reflecting the seabed. This is a visual approximation of a sea with a range of crest directions. It preserves the directional height filter, geometric normals and all camera-independent queries. Lakes, rivers and waterfalls retain their previous response. The [paired views](foliage.md#ground-cover-and-grazing-views) report the tradeoffs.

## Repeat the checks

Run `./scripts/with-env venom test --release plugins/ocean/src/ocean_tests.blood` for water sampling, buoyancy, authoring and shader checks, and `plugins/ocean/src/world_plugin_tests.blood` in the same way for water in a running game. After building the release CLI and web player, run `scripts/with-env node tests/e2e/bounded-water.mjs`. It creates a river, exports the project and checks that Chromium presents a frame using WebGPU. The [atmosphere guide](atmosphere.md#recorded-check) has older measurements of temporal stability across an open sea.
