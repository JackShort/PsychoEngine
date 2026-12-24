# Smoke and fire from recipes

An agent, or a person, can simulate smoke, fire, explosions and steam by describing them. A recipe is a short JavaScript program that says where gas comes from and what acts on it. `fluid.build` saves it, simulates it on the graphics card and draws it. `fluid.inspect` looks closer. There is no visual editor.

The studio is for authoring. A game holds neither the simulator nor a recipe. For fluid that moves while a game runs, see the `fluids` plugin (`fluids.describe`).

```js
const p = params({ size: 0.2 })
fluid({ cell: 0.02, seconds: 3, warm: 1 })
ground()
source("fire", cone(p.size, p.size * 0.6, 0.12).at(0, 0.07, 0), { fuel: 0.6, heat: 1200, rough: 0.7 })
turbulence({ strength: 3, scale: 0.25, speed: 2 })
```

```sh
pe --session "$SID" fluid.build --base "$REV" --id campfire --path recipes/campfire.psy --quality draft --key campfire-1
```

Read `pe guide fluid` for the way to work and `pe guide "fluid api"` for every function. `fluid smoke`, `fluid fire`, `fluid explosions` and `fluid loops` each have a recipe to start from, and `fluid checks` explains the numbers. Finished recipes are in [`plugins/fluid-studio/recipes`](../plugins/fluid-studio/recipes).

## What it needs

The simulation runs in the authoring player, the one that also draws [path-traced pictures](path-tracer.md). `scripts/native.sh` builds it. It needs a graphics card with Metal, Vulkan or Direct3D 12, and no window. Only Metal has been tried so far.

## Build

`fluid.build` needs `base`, `id` and a `requestKey`, or `dryRun`, which checks the recipe and simulates nothing.

| Argument | Meaning |
| --- | --- |
| `source`, `path` | The recipe, or a file inside the project that holds it. Leave out both to run the stored recipe. |
| `params` | Values for the recipe's `params()`, added to the stored ones. `null` returns one to its default. |
| `quality` | `draft` doubles the edge of a cell, `standard` keeps it, `high` halves it. |
| `views`, `moments`, `channels` | What to draw, as for `fluid.inspect`. |
| `waitMs` | How long the answer waits for the simulation, a minute by default. |

The recipe is saved as a revision of the project before it is simulated. A mistake in it returns `code`, `message`, `fix` and `line`, and nothing is saved. If the simulation itself fails, the recipe stays and the answer says why under `failed`.

A simulation that takes longer than `waitMs` goes on as a job. The answer then has `job`, `state` and `progress`. `job.wait` returns the pictures, `job.cancel` stops the work.

## Inspect

| Argument | Meaning |
| --- | --- |
| `views` | `front`, `right`, `back`, `left`, `top`, `hero`, or `{"azimuth": 30, "elevation": 10, "zoom": 2, "at": [0, 1, 0]}`. |
| `moments` | Seconds to show, or how many to spread over the run. |
| `channels` | `beauty`, `density`, `temperature`, `fuel`, `velocity`, `vorticity`, `slice` and `gas`. |
| `what` | `pictures`, `numbers` for every frame, or `recipe`. |

`slice` cuts through the middle and draws the outline of the bricks. `gas` is what a [sheet of particles](particle-sheets.md) reads: red is sunlight from the left that reaches the gas, blue is light of the sky, green is heat, and alpha is how much the gas hides. On the sheet that you get to see, the colors are multiplied by alpha.

`numbers` lists frame, bricks, smoke, hottest, fastest, fuel and `visible`, the corners of the gas that can be seen. A lens that widens with an explosion can be fitted to them.

## How it works

Space is divided into bricks of 8 × 8 × 8 cells. Only bricks with gas in them, and those around it, take memory. They wake ahead of the gas and are given back behind it. There is no limit to their number but `memory`, 4 GiB unless the recipe says otherwise. When that is not enough, the run ends before the frame that did not fit and `limited` says at which moment and what it would have needed. Nothing is left out of a frame without a word.

Each step moves the gas along the flow, there and back, to halve the error (Selle and others 2008). Fuel burns, heats the gas and makes it swell (after Feldman, O'Brien and Arikan 2003). Lift, whirls (Fedkiw, Stam and Jensen 2001) and the forces of the recipe act. A multigrid solver (after McAdams, Sifakis and Teran 2010) then finds the pressure on the sparse bricks. What it leaves over is measured in every step and reported as `divergence`.

The same recipe gives the same `digest` on the same machine. Another graphics card rounds differently.

## Where things are kept

Recipes are documents of the project, with its revisions and branches. An export leaves them out. Simulated frames are kept in `.engine/fluid`, up to 4 GiB, and the oldest runs go first. They can be deleted at any time.

A kept frame is a `.volume` file: a short head in JSON with the edge of a cell, the origin, the time and the number of bricks, then the position of each brick, the most that each brick holds at any point inside it, and the cells. `plugins/fluid-studio/src/volume.rs` reads and writes it. The upper bounds are there for a renderer that skips empty space.

## What it costs

Measured on a laptop with an M2 Max and 64 GB while other programs kept it busy, at a load of 60 to 75. An idle machine is faster.

- **Time.** 60 to 90 ms for a million cells and a step. The campfire recipe with cells of 1.75 cm took two minutes for 4 s, the explosion with cells of 6 cm less than two for 2.5 s.
- **Memory.** 100 to 150 MiB for a million cells. The largest run so far held 24,688 bricks, 12.6 million cells, in 1.9 GiB.
- **Pressure.** On average 0.005 1/s of swelling is left in a plume and 0.02 in an explosion. The worst step of the explosion recipe left 7 % of what it had to take out, others 1 to 3 %.
- **Smoke.** A puff that only drifts keeps its amount to 0.02 % over 3 s.
- **Rise.** A plume's front rises 1.96 to 2.23 times F^¼ t^¾, depending on where one takes its origin to be. Measured plumes have 2.1 to 2.7, so ours is at their slow end.

## Limits

- Gas only. There are no liquids yet.
- Sources and colliders are simple shapes. Models cannot be used yet.
- Pictures approximate how light bounces inside smoke. The path tracer does not draw these volumes yet.
- Up close, fast flames show faint stripes along the cells. Smaller cells hide them.
- `standard` and `high` runs of large scenes take minutes. Begin with `draft`.

## Tests

`cargo test -p pe-fluid-studio --features worker,author` runs simulations on the graphics card and prints what it measures: the same digest twice, the swelling that the pressure leaves, smoke that stays all there, bricks that are given back, a full memory, flow around a collider, thousands of bricks, the end of a loop against its beginning, and the rise of a plume against measured ones. `tests/e2e/fluid_studio.py` goes through both commands with the real program.
