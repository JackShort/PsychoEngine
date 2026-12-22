# Detailed fire, smoke, liquids and mud

A region can opt into a second, much finer simulation that runs on the GPU. It is for the picture only. The small committed solver still answers every query, event and force, and it steers the detailed one so the two roughly agree. A project that never calls `detail` keeps its state digests, saves, recordings and picture.

| | Committed solver | Detailed layer |
| --- | --- | --- |
| Runs in | Wasm guest, every platform | WebGPU, only while something is drawn |
| Size | Up to 320 cells and 96 parcels | 262,144 cells and 131,072 particles on Standard, 65,536 cells and 32,768 particles on Compact |
| Used for | Queries, contacts, volume, light, saves, network play | Flames, smoke, shadows on the ground, water, mud, spray |
| Exactness | Bit-exact on every platform | Repeats on one device. Another GPU can differ in the last bits |

Use it on `gas3d`, `shallow` and `flip3d` regions in combined or visual mode. Planar solvers and gameplay-only regions reject it with code 5.

## Start from a preset

| Preset | What it shows |
| --- | --- |
| [campfire](templates/campfire.json) | A 2.2 × 3.2 × 2.2 m fire that lights its surroundings |
| [blaze](templates/blaze.json) | A burning building with flames from two windows and the roof, and rolling smoke that shades the street |
| [burst](templates/burst.json) | A ruptured pipe: a jet, spray, foam and a pool around a crate |
| [mud](templates/mud.json) | A slow mud slide that piles up against two rocks and keeps its shape |

Create one with the installed tools, or pass the file to [prepare.psy](templates/prepare.psy).

```js
const fluids = (await studio().plugin("fluids")).methods
const made = await fluids.create({preset: "campfire"})
return made.report.allocation.detail
```

In a recipe, add a `detail` object to a region and an optional `nozzle` object to an emitter. `enabled` must be explicit.

```json
{"id": "trench", "solver": "shallow", "material": "water", "mode": "combined",
 "detail": {"enabled": true, "foam": 1.1, "capacity": 4.3},
 "emitters": [{"id": "rupture", "flowM3s": 0.11, "center": [0, 0.55, 0], "velocity": [2.1, 6.2, 0.9],
   "nozzle": {"shape": 2, "center": [0, 0.62, 0], "half": [0.07, 0.03, 0.05], "velocity": [2.1, 6.2, 0.9]}}]}
```

From a running game, call `detail` after `create`. A repeated call replaces all settings. The picture continues unless the grid itself must change.

```js
const gas = f.extension("fluids").methods
if (f.tick === 2) gas.detail("look", {region: 1, enabled: true, turbulence: 5, fuelRatio: 1.5})
```

## Settings

| Field | Default | Range | Meaning |
| --- | ---: | --- | --- |
| `share` | 1 | 1–2 | 1 gives the region the whole cell and particle pool. Two detailed regions must both use 2 |
| `follow` | 0.6 | 0–20 | Pull towards the committed velocity, per second |
| `shadow` | 1 | 0–1 | How much of the region's shade on the scene is drawn |
| `turbulence` | 0 | 0–40 | Small eddies in gas, m/s² |
| `fuelRatio` | 0 | 0–20 | Fuel released with the emitter's heat. Zero gives smoke without flames |
| `ignition` | 0.15 | 0–1 | Heat at which fuel starts to burn |
| `burnRate` | 3 | 0–60 | Fuel burned per second |
| `heatRelease` | 1.6 | 0–20 | Heat gained per unit of burned fuel |
| `expansion` | 0.8 | 0–10 | How strongly burning gas pushes outwards |
| `soot` | 0.6 | 0–10 | Smoke made per unit of burned fuel |
| `flameK` | 1,900 | 800–6,000 K | Colour temperature of the hottest flame |
| `coolingGain` | 1 | 0–50 | Multiplies the material's cooling in the detailed gas only |
| `buoyancyGain` | 1 | 0–10 | Multiplies the material's buoyancy in the detailed gas only |
| `cohesion` | 0 | 0–50 | How strongly loose liquid pulls together, m/s² |
| `yieldStress` | 0 | 0–5,000 Pa | Stress below which the liquid stands still. Mud uses 70 |
| `splash` | 0.95 | 0–1 | 1 keeps every splash lively, 0 is calm and thick |
| `foam` | 0.6 | 0–4 | Rate at which fast, colliding water turns white |
| `capacity` | 0 | 0–1,000,000 m³ | Largest liquid volume to plan for |

The region's `material` still sets density, viscosity, damping, tint, absorption, roughness and glow for both layers. `emitter`, `drain`, `collider`, `field`, wind and `openFaces` drive both as well.

`nozzle` moves or narrows the opening of one emitter in the detailed layer. The committed cells are often half a metre wide, so a 7 cm pipe has to be wider there. The committed emitter still decides how much fluid enters. It takes `region`, `source`, the same shape fields as an emitter, and `remove`.

`detailInfo` returns the chosen grid, cell size, particle count and liquid capacity for both profiles. The [authoring tools](cook/README.md) report the same numbers before anything runs, together with warnings.

### Choosing the size

- Cells are nearly cubic. A 2.2 × 3.2 × 2.2 m campfire gets cells of about 4 cm on Standard and 6 cm on Compact. A building 20 m wide gets cells of 30 cm or more, so its flames are broad shapes, not fine tongues.
- A liquid particle carries one eighth of a cell. Set `capacity` to the largest volume the region will hold. Cells grow until the pool can hold it. Beyond that limit the detailed layer removes the excess evenly, while the committed volume stays right. `budget` warns when planned flow passes the limit and says after how many seconds.
- A box or disc emitter on a gas or shallow region feeds only the committed cells whose centre is inside it. If it covers none, nothing enters. `validate` warns about this.
- The committed light comes from the committed gas. Tune `cooling` and `buoyancy` for a steady light, then use the two gains to shape the flames.

## Pause, seeks, saves, cameras and film

- **Pause and extra views.** The simulation moves once per committed tick. Drawing the same tick again, from any camera, does not change it.
- **Camera cuts** keep the simulation.
- **Skipped ticks.** Gaps of up to 12 ticks keep the simulation and still release the exact amount of liquid. The motion itself advances by at most three ticks per drawn frame.
- **Seeks, restores and lost devices.** The detailed state is never saved. After a longer jump, a rewind, a restore or a new device, the layer starts again from the committed state. A liquid returns at once with the right volume and shape. Smoke returns in its coarse shape, and flames need about a second to build up again.
- **Film.** Pass `pluginHistory: "ticks"` to `film.plan`, `film.preview` or `film.direct`. Frames then repeat exactly on one device, in any order. Without it, each frame starts from the committed state and shows no developed flames or splashes.
- **Split screen.** The engine draws only one view per frame when any render plugin is installed. It refuses a `views` request with two entries. This is not specific to the detailed layer.

## Cost

Whole-frame GPU time on an Apple M2 Max, from timestamp queries. Each value is the middle one of three runs of 100 frames. "Off" is the same scene and camera with `enabled: false`, so it still includes the package's older reconstruction of the fluid.

| Preset | Standard, 1920 × 1080: off | on | on, 95th percentile | Compact, 1280 × 720: off | on | on, 95th percentile |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| campfire | 23.3 ms | 24.3 ms | 26.1 ms | 8.5 ms | 10.0 ms | 11.0 ms |
| blaze | 18.7 ms | 21.0 ms | 22.3 ms | 7.2 ms | 8.9 ms | 9.7 ms |
| burst | 20.2 ms | 22.5 ms | 23.5 ms | 8.0 ms | 9.6 ms | 10.4 ms |
| mud | 22.4 ms | 26.8 ms | 27.9 ms | 8.7 ms | 11.3 ms | 12.1 ms |

The detailed layer therefore added 1.0 to 4.4 ms on Standard and 1.5 to 2.6 ms on Compact. At 1080p on Standard these demo scenes were already slower than 60 frames per second without it. Mud costs most, because its viscosity needs extra solver passes.

**Projects that install the package but do not use `detail` also pay a little.** The engine can skip an unused draw pass, but not a compute pass, so those passes start and stop at once. In the older fire and flood scenes this took about 0.6 ms on Compact, and between 0 and 1.2 ms on Standard, where runs varied by about as much.

The package reserves its GPU memory when it is installed, whether or not a region uses `detail`: 63,842,624 bytes instead of 17,592,896 before. It declares 28,443,658 compute invocations, 793,377 vertices and 52 passes. All of this fits the existing package limits, and no limit was raised. The renderer's own estimate for a whole scene was 304 to 339 MB on Standard and 142 to 155 MB on Compact. The two new channels bring the reserved channel bytes to 38,016.

The package asks for **no new permission**.

## How it works

One pool holds up to 512 bricks of 8 × 8 × 8 cells, or 128 bricks on Compact. The guest picks a brick grid that fits the region's shape and publishes 1,280 bytes per region and tick: material, sources, solids, fields, and running totals of released liquid. Counts are totals, so a renderer that misses ticks still releases the exact volume.

**Gas.** Velocity, smoke, heat, fuel and a short-lived reaction trace move with MacCormack advection [1, 2]. Fuel above the ignition level burns at a constant rate, which releases heat and soot and expands the gas, a simple form of the thin-flame model [3]. Buoyancy, cooling with a fourth-power term for hot soot, vorticity confinement [4] and small moving eddies follow. The grid stores velocity at cell centres, so the pressure step is an approximate projection [5], with a filter for the checkerboard mode that such grids allow.

**Liquid.** Particles carry the liquid and a staggered grid makes it incompressible, blended from FLIP and PIC [6]. Cell faces next to solids and terrain are partly open according to their area [7]. A density term keeps particles from bunching up [8]. Viscosity is solved implicitly. A yield stress becomes a very large viscosity wherever the shear is small, so mud flows when pushed and stands in heaps otherwise (a Bingham fluid). Cohesion pulls along the gradient of the smoothed liquid density [9, 10]. Foam grows where fast particles collide or thin out, after the trapped-air and wave-crest measures in [11].

**Pressure.** Each brick is relaxed in workgroup memory in red-black order. Two brick colours alternate, so the result does not depend on scheduling. A small system over whole bricks then removes the slow, large-scale error.

**Repeatable particles.** New particles are spread over the pool by rank among the free slots. Drains and trimming decide by a hash of each particle's own position. The same take gives the same particles on the same device.

**Agreement.** Each brick compares its mean velocity with the committed velocity there and is pulled towards it at the rate `follow`. This follows the idea of guided fluid simulation [12]: large motion from the coarse solver, detail from the fine one. Liquid volume follows the committed ledger. The tests allow a 3% difference, and measured 0.5% or less.

**Drawing.** Rays march through each region at up to 512 × 288 on Standard and 320 × 180 on Compact. A full-resolution pass then adds the scene's shadows and blends by depth. Flame colour is a softened black-body curve. Hot bricks light the smoke around them. A liquid is blurred into a smooth surface field, then traced with refraction, reflection, absorption and foam. Loose particles are drawn as drops.

**Shade on the scene.** The layer is projected along the sun into a small map that stores how much light is lost with depth, similar to Unreal's Beer shadow map for heterogeneous volumes [13]. A pass then darkens only the estimated sunlit part of each pixel. This works through the existing plugin interface, so the engine renderer needed no change.

## Limits

- It is a visual approximation. Flames do not follow a real fuel, and mud follows a simple yield rule.
- Smoke shades solid surfaces. It does not shade water, light shafts, fog, or anything seen only in a reflection. The sunlit share of a pixel is an estimate, because the engine does not pass its light terms to plugins.
- Colliders are boxes and spheres, at most four per region, as in the committed solver. Terrain is sampled on a 32 × 32 grid per shallow region.
- Liquid thinner than about one cell breaks into drops. Bubbles, wet surfaces and marks left behind are not modelled.
- The detailed layer never pushes bodies. Only the committed solver supplies contacts.
- Two detailed regions share one pool, so each gets half the cells.
- A visual cache cannot play back in a region that uses `detail`.
- Numbers here were measured on one Mac. Windows and Linux GPUs were not tested.

## Sources

Where a choice was open, we looked at Unreal Engine first, then Unity, Godot and Bevy, and at published papers. We found no public documentation for fluids in Unreal Engine 6. No code was copied from any engine.

- Unreal Engine 5 simulates gas on a 3D grid and lights it by ray marching ([Niagara Fluids reference](https://dev.epicgames.com/documentation/en-us/unreal-engine/niagara-fluids-reference-in-unreal-engine)). Its 3D liquids use FLIP particles drawn from a grid surface ([overview](https://dev.epicgames.com/documentation/en-us/unreal-engine/fluid-simulation-in-unreal-engine---overview)). We chose the same two families.
- PB-MPM (Lewin, [A Position Based Material Point Method](https://media.contentapi.ea.com/content/dam/ea/seed/presentations/seed-siggraph2024-pbmpm-paper.pdf), SIGGRAPH Talks 2024) was considered for mud. We kept FLIP so that water and mud share one solver, and because PB-MPM is soft at few iterations.

1. J. Stam, *Stable Fluids*, SIGGRAPH 1999.
2. A. Selle, R. Fedkiw, B. Kim, Y. Liu and J. Rossignac, *An Unconditionally Stable MacCormack Method*, Journal of Scientific Computing, 2008.
3. D. Q. Nguyen, R. Fedkiw and H. W. Jensen, *Physically Based Modeling and Animation of Fire*, SIGGRAPH 2002.
4. R. Fedkiw, J. Stam and H. W. Jensen, *Visual Simulation of Smoke*, SIGGRAPH 2001.
5. A. S. Almgren, J. B. Bell and W. G. Szymczak, *A Numerical Method for the Incompressible Navier–Stokes Equations Based on an Approximate Projection*, SIAM Journal on Scientific Computing, 1996.
6. Y. Zhu and R. Bridson, *Animating Sand as a Fluid*, SIGGRAPH 2005.
7. C. Batty, F. Bertails and R. Bridson, *A Fast Variational Framework for Accurate Solid-Fluid Coupling*, SIGGRAPH 2007.
8. T. Kugelstadt, A. Longva, N. Thuerey and J. Bender, *Implicit Density Projection for Volume Conserving Liquids*, IEEE TVCG, 2021.
9. J. U. Brackbill, D. B. Kothe and C. Zemach, *A Continuum Method for Modeling Surface Tension*, Journal of Computational Physics, 1992.
10. N. Akinci, G. Akinci and M. Teschner, *Versatile Surface Tension and Adhesion for SPH Fluids*, SIGGRAPH Asia 2013.
11. M. Ihmsen, N. Akinci, G. Akinci and M. Teschner, *Unified Spray, Foam and Air Bubbles for Particle-Based Fluids*, The Visual Computer, 2012.
12. M. B. Nielsen and R. Bridson, *Guide Shapes for High Resolution Naturalistic Liquid Simulation*, SIGGRAPH 2011.
13. Epic Games, [Heterogeneous Volumes in Unreal Engine](https://dev.epicgames.com/documentation/en-us/unreal-engine/heterogeneous-volumes-in-unreal-engine).

Background reading for grid fluids on a GPU: M. J. Harris, *Fast Fluid Dynamics Simulation on the GPU*, GPU Gems, 2004, and K. Crane, I. Llamas and S. Tariq, *Real-Time Simulation and Rendering of 3D Fluids*, GPU Gems 3, 2007.
