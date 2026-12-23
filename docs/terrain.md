# Terrain with levels of detail

`terrain.landscape` turns the ground of a level into one square lattice of heights, up to 4,096 cells and 16 km on a side, with painted layers and holes. Everything that reads the ground reads the same lattice: drawing, shadows, bounce light, collision, scene queries, navigation and scattering. A level without `landscape` keeps the ground it had before.

Use it when a player can see or walk farther than about 100 m. For a small stage the plain [`terrain.configure`](../README.md) forms are enough. They are detailed out to 128 m from the origin. Past that, dry ground goes on in coarser tiles to 2,048 m, without plants, and hills there are too coarse to match what bodies stand on. Ground beside a sea ends at 128 m.

## Author one

```js
begin("Ridge","A mountain valley.",{sun:[-.5,.5,-.3]},{},[0,6,60],[0,8,-60],50,
 {form:"flat",elevation:0,water:"dry",
  surfaces:{ground:{material:"grass",meters:3}},
  landscape:{
   spacing:2,cells:2048,
   bands:[{relief:180,wavelength:1400,ridges:true},{relief:12,wavelength:140}],
   layers:[{id:"rock",material:"rock",meters:7},
           {id:"scree",material:"sand",meters:4,walkable:false}],
   paint:[{layer:"rock",points:[[-300,0],[300,80]],radius:60,core:.5}],
   holes:[{center:[24,16],size:[8,8]}]}})
```

Later edits are single operations. They work in `scene.patch`, in `tx.stage` and as commands of their own.

```js
await call("terrain.paint",{base:ctx.revision,requestKey:"rock-2",
 value:{layer:"rock",points:[[40,10],[60,-30]],radius:12,core:.6,weight:1}})
await call("terrain.hole",{base:ctx.revision,requestKey:"shaft",value:{center:[80,-12],radius:3}})
await call("terrain.sample",{points:[[40,10],[80,-12]]})
```

| Field | Meaning |
| --- | --- |
| `center`, `spacing`, `cells` | The middle of the square, metres between samples (0.25–16) and cells per side: 32, 64, … 4,096. The default, 2,048 cells of 2 m, is 4 km across. |
| `bands` | Up to 12 octaves of noise, each with `relief` in metres and a `wavelength`. `ridges:true` folds the noise into crests. They add to the form’s own height. |
| `heights` | A height map stretched over the square: `columns`, `rows`, `low`, `high` and `data`, which is base64 of little-endian unsigned 16-bit values, row by row from the smallest X and Z. A smooth curve runs through the samples, so a 129 × 129 map can carry the large shapes while `bands` add the small ones. |
| `layers` | Up to four painted layers: `id`, `material` (a surface asset), `meters` (repeat size), `walkable` and an optional `mask` with `columns`, `rows` and base64 `data` of one byte per sample. They lie over `terrain.surfaces.ground`, which is required. |
| `paint` | Brush strokes in order: `layer`, `points`, `radius`, `core` (the fraction of the radius at full strength) and `weight`. A later stroke covers earlier ones. A stroke without `layer` wipes paint away. |
| `holes` | A `center` with a `radius` or a `size`. Every cell whose middle lies inside is open. |

`terrain.brush` and `terrain.path` still shape the ground and draw roads. An entry of `terrain.surfaces.cover` can name a `layer`; its plants then grow only where that layer is painted, thinning with its weight.

## Holes and layers in the simulation

A hole has no ground. Bodies fall through it, rays and sweeps pass it, and walking routes go around it. Put your own floor, stairs or cave mesh below: near a hole the ground is a thin sheet that also stops bodies from underneath, and it has no side walls. `terrain.sample` and the `terrain` scene query report `hole:true` there, and `layers` with the painted weights where there are any. The height they report inside a hole is that of the missing ground. An entity’s `y` still counts from there, at its own `x` and `z`: a floor at `y:-4` lies 4 m below the surface. Give a room one pivot, or its parts follow the slope above them.

Rooms may reach past their hole. On a landscape with holes everything that lies under the ground belongs to the space below, so the ground above neither carries it nor lifts it out:

- **Water** whose surface lies below the ground fills the hole and the rooms beside it, the wave ocean included. Bodies and boats float there, and water queries answer with a `waterDepth` of `null`, because the floor is yours. A query deep in the soil beside a room finds the water as well: only you know where the walls are. A [dry box](water.md#surface-definitions) keeps a room below the water level dry.
- **Cloth and particles** that collide with the terrain fall through a hole. Below the ground they meet it as a ceiling.
- **Fluid regions** with `terrain:true` stand on their own floor over a hole and in a room.
- **Crowds** look for walkable ground at the height of their feet there.
- **Film cameras** may stand in a hole or in the room beside it, and a shot’s `clearance` does not lift them there. A camera has only sunk into a slope, and is lifted, when the straight line to its target comes up through the ground. A sound close below the ground is told apart in the same way.
- **Scattered objects** leave a hole free: `geometry.scatter`, `geometry.pcg` points placed on the terrain, and plants.

Without holes a thing under the ground has always just sunk into it.

A ray that hits painted ground reports the material of the layer that covers more than half of it. Walking routes avoid a layer with `walkable:false` by the same rule. Bodies can still be pushed onto it.

Heights are rounded to 1/1,024 m and computed in tiles of 64 × 64 samples when something first reads them, so a simulation that stays in one valley does not pay for the rest. Past the edge of the square the ground continues level at the height of the edge for collision, but it is not drawn. Replays of a project with a landscape carry their own simulation version. Projects without one keep their digests.

## How it is drawn

The renderer picks patches of 32 × 32 cells from a quadtree by the distance to the camera in three dimensions. All patches share one grid mesh, and the vertex shader reads their heights from the lattice. Each level doubles both the size of its cells and its distance, so the number of patches stays about the same wherever the camera stands. Toward the end of its range a patch slides every second vertex onto its neighbour. By the time the next level takes over, both have the same shape: edges meet without cracks or skirts and nothing pops.

This is the continuous distance-dependent method known as CDLOD. Nested rings around the camera (geometry clipmaps) draw with as little work, but they choose detail by horizontal distance alone, so a camera high above a valley pays for detail it cannot see, and holes and culling need extra passes. Precomputed sections with stitched borders switch a whole section at once and keep an index list per combination of neighbours. The quadtree needs neither, takes a hole as one bit per cell, and gives each shadow map its own selection.

- **Motion.** The slide belongs to the camera, not the ground, so motion vectors hold only the camera’s movement and the temporal filter keeps its history.
- **Shadows.** Every sun cascade and shadowed lamp selects its own patches. The sun’s come from the same rings as the view, so a coarse hill never lies in the shadow of its own finer shape. Cascades stay cached while their selection does not change. Lamps always see the finest cells.
- **Bounce light.** [Light probes](bounce-light.md) follow the camera’s target in height too, and give way to plain sky light at about 200 m, or 35 m above or below it. They read the ground within 320 m, with the painted layers’ mean colours. The fine probes reach into the room below a hole.
- **Plants.** Cover grows in 16 m tiles in a ring around the camera, at most one new tile a frame.
- **Far plane.** A camera on a landscape sees 1.5 times its side, up to 10 km, unless it sets `farMeters`.

A lattice of 2,048 cells takes 17 MB on the GPU, one of 4,096 takes 67 MB, and the maps of normals and painted weights add up to 45 MB. Look at `landscape` in the renderer’s report for patches, triangles and bytes.

## Limits

- One landscape per level, on a flat, hills or island form, and not together with [streamed cells](cells.md).
- Ground friction is one value for the whole level.
- A custom WGSL material named in `surfaces.ground` does not run its own code on a landscape.
- Sun shadows reach as far as the [sun cascades](lighting-depth.md).
- The height map and masks are part of the scene. A 1,025 × 1,025 map adds 2.8 MB of text to it.

[highland.psy](../tests/fixtures/highland.psy) is a complete 4 km example with four painted layers, a road, grass and two holes. Measure it with `tests/e2e/scene_speed.py scenes --only highland`. `node tests/e2e/landscape.mjs target/scene-speed/highland` then checks it in a browser: patches per view, the room under a hole, painted ground, and two camera moves without a sudden change.
