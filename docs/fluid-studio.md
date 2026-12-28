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

Read `pe guide fluid` for the way to work and `pe guide "fluid api"` for every function. `fluid smoke`, `fluid fire`, `fluid explosions`, `fluid loops` and `fluid models` each have a recipe to start from, and `fluid checks` explains the numbers. Finished recipes are in [`plugins/fluid-studio/recipes`](../plugins/fluid-studio/recipes).

## What it needs

The simulation runs in the authoring player, the one that also draws [path-traced pictures](path-tracer.md). `scripts/native.sh` builds it. It needs a graphics card with Metal, Vulkan or Direct3D 12, and no window. On Windows its tests pass and `fluid.build`, `fluid.bake` and `fluid.export` work with Vulkan and with Direct3D 12, tried on one NVIDIA card.

## Build

`fluid.build` needs `base`, `id` and a `requestKey`, or `dryRun`, which checks the recipe and simulates nothing.

| Argument | Meaning |
| --- | --- |
| `source`, `path` | The recipe, or a file inside the project that holds it. Leave out both to run the stored recipe. |
| `params` | Values for the recipe's `params()`, added to the stored ones. `null` returns one to its default. |
| `quality` | `draft` doubles the edge of a cell, `standard` keeps it, `high` halves it. |
| `views`, `moments`, `channels` | What to draw, as for `fluid.inspect`. |
| `waitMs` | How long the answer waits for the simulation, a minute by default. |
| `background` | Do not wait at all. The answer names the job, and `job.status` says how far it is. |

The recipe is saved as a revision of the project before it is simulated. A mistake in it returns `code`, `message`, `fix` and `line`, and nothing is saved. If the simulation itself fails, the recipe stays and the answer says why under `failed`.

A simulation that takes longer than `waitMs` goes on as a job. The answer then has `job`, `state` and `progress`. `job.wait` returns the pictures, `job.cancel` stops the work.

## Inspect

| Argument | Meaning |
| --- | --- |
| `views` | `front`, `right`, `back`, `left`, `top`, `hero`, or `{"azimuth": 30, "elevation": 10, "zoom": 2, "at": [0, 1, 0]}`. |
| `moments` | Seconds to show, or how many to spread over the run. |
| `channels` | `beauty`, `density`, `temperature`, `fuel`, `velocity`, `vorticity`, `slice` and `gas`. |
| `what` | `pictures`, `numbers` for every frame, or `recipe`. |

`slice` cuts through the middle and draws the outline of the bricks. `gas` is what a [sheet of particles](particle-sheets.md) reads: red is sunlight from the left that the gas throws back, blue is light of the sky, green is heat, and alpha is how much the gas hides. On the sheet that you get to see, the colors are multiplied by alpha.

`numbers` lists frame, bricks, smoke, hottest, fastest, fuel, `visible`, the corners of the gas that can be seen, and `whole`, those of the bricks that hold any.

## Models that burn or stand in the way

`model("id")` is a shape like `sphere` or `box`, for a source and for a collider. It takes a model of the project, whether it was built from a recipe or imported. `parts` picks some of it, `scale` sizes it, and `clip` moves it. The run's key holds the shape of the model, so a changed model simulates again.

The simulator works out how far each cell near the surface is from it, on bricks like those of the gas. What a closed surface goes around is solid. A cell is also solid when the surface passes between it and another cell of air that it touches, even at a corner. So walls thinner than a cell become one cell thick and nothing gets through them. `notices` tells when that happens, and when a surface is not closed. For a model that moves this is done anew in each step, and the gas beside it takes the speed of the nearest bit of surface.

## Bake for a game

Both films and volumes accept optional `license` and `author` strings. Each field keeps the previous asset’s value when omitted on a rebake. New assets default to `MIT` and `this project`. Set the terms and attribution explicitly when these defaults do not apply. Use nonblank text without control characters, up to 4096 UTF-8 bytes for the license and 256 for the author.

`fluid.bake` films the stored fluid and saves two things a game can play without the studio: a surface with all pictures of the film, and an emitter that shows it on one particle. The scene lights the smoke and the fire glows, as [particle sheets](particle-sheets.md) describe.

```sh
pe --session "$SID" fluid.bake --base "$REV" --id campfire --entity camp --position '[2,0,-3]' --key bake-1
```

| Argument | Meaning |
| --- | --- |
| `as` | Name of the surface, `<id>-film` by default. Baking to the same name again replaces it. |
| `entity`, `position` | Put the emitter on this entity, new or not. `position` is where the recipe's origin goes. |
| `light` | `false` puts no lamp beside the emitter of `entity`. |
| `view` | From where it is filmed, as for `fluid.inspect`. `front` by default. |
| `hide` | `true` leaves out the gas that colliders hide from `view`, such as the smoke inside a house. The emitter then stands before them, and the film fits views from about that side. It is lit from where the sun of the game stands at the time. |
| `frames` | Pictures in the film, 4 to 256. 64 by default, 128 for more than 5 s. |
| `ease` | From 1 to 8. Above 1 the start of a film that plays once gets more pictures than its end. It keeps its true speed. 1.5 to 2 suits an explosion. |
| `size` | Edge of the whole sheet: 2048, 1024 or 512. |
| `maxBytes` | What the surface may add to a download, 3 MiB by default. A sheet that is too large is halved until it fits, and the answer says so. |

The answer has the `emitter`, its `place`, the `size` of the picture in metres, the `sheet` with its grid, frames and pixels, `bytes` in the project and `graphicsBytes` on the graphics card. `sharpFrom` is the distance in metres from which the film is as fine as a screen of 1080 lines. The picture shows eight moments as the particle plays them, above what was drawn.

A particle lights nothing around it, so with `entity` the fire also gets a lamp, `<entity>-light`. It gives the ground around what the fire gives it: the light of every cell, past its own soot and smoke and the solids that stand in it. That is less than one sees of the flames, and about three fifths of it for a log fire. A fire that stays has its mean light. The lamp stands where the light on the ground comes from, which is above the middle of the flames, as soot and logs hide the lower ones. If logs of the scene would still shade everything around, it goes up until it is clear of them, and gets its strength for that place. In a room only the directions count that the walls leave open. The lamp of an explosion follows it: `light.keys` in the answer say how many lumens and which color it has when, and a behavior named `film-light` plays them whenever the emitter starts. The bake adds that behavior and its script to the game. It needs `play.sdk`, which new projects have. If another lamp already stands where the fire is, none is added, and `light.stands` in the answer names it.

The lens follows from the pictures. It stands level with the place where the gas comes from, leaves out what is too thin to be seen, and widens with an explosion. The film of a recipe with `repeat` loops. Any other plays once.

Fast gas crosses much of a picture from one moment to the next. The bake compares every second picture with a blend of its neighbors. Where that is off by more than half a step of 255, it follows the gas from picture to picture (after Horn and Schunck 1981), and the particle [moves the pictures](particle-sheets.md#motion-between-the-frames) while it blends them. `blending` in the answer has the mean difference with and without. Slow smoke and small flames do without.

The fire has its color and its brightness [in two maps](particle-sheets.md#gas-that-the-scene-lights), so its thin edges are as bright and as yellow as they were drawn.

The smoke of `look()` decides how deep the shadows of the film are, and `color` of the emitter tints it. Light bounces about in pale smoke and fills its shade, so film soot as dark smoke.

A film is one picture that turns with the camera. It cannot show the gas from above, from inside or cut by a wall, and its two sides may be swapped, as the sun decides which one is bright.

`fluid.export` writes such a film as `dist/<name>.png` for other programs, with its grid, timing and channels in a JSON file beside it. The light of its fire is in `dist/<name>-fire.png` with its own colors, and the motion between its pictures in `dist/<name>-motion.png`, if it has them.

## Smoke and fire the camera can enter

Use a volume for an effect the camera can enter. Add `volumeEdge` to `fluid.bake` to get an animated three-dimensional asset and a `Gas` component.

    fluid.build  id: "stack" source: …
    fluid.bake   id: "stack" entity: "column" position: [2, 0, -3] volumeEdge: 32 frames: 48

- The volume stays in recipe space. Its origin sits at the entity position. The camera can move around it and walls cut through it at their actual depth.
- Choose 24, 32 or 48 samples per side, including a one-cell transparent rim. Each frame costs `4 × volumeEdge³` bytes unpacked. All instances of a clip share its texture. The limit per clip is 32 MiB unpacked and 24 MiB packed. Start with 32 and reserve 48 for close views.
- Use `heatRange: [600, 1725]` for an ember-to-white ramp at these temperatures above ambient in kelvin. Omit it to use the recipe's fire curve. `holdFrom: 2` on a complete one-shot holds solver pose 2 for earlier samples and keeps the simulation's full clock. Loops close at the end of their period.
- `Gas.density` and `Gas.fire` scale smoke extinction and radiance. `turbulence: 0` disables the finer moving detail. Use a `speed` multiplier and an `offset` in seconds to change playback, or `actorClock: true` to use the actor's seconds. The two `fade` values are times at the start and end of a one-shot.
- Volume playback uses the scene sun, lights and atmosphere. Place a light separately to illuminate the surroundings. The film options `size`, `view`, `light` and `hide` don't apply to volumes.

An ordinary film is useful for hundreds of tiny distant fires. Use separate asset names to bake both representations of one fluid. To check a transition, keep time, camera, exposure and simulation identical and examine the first flash, the darkening cloud, nearby walls and the interior. Avoid adding two full-strength copies of the same flame.

The Studio worker can replay the solver and stream small sampled grids to the bake. It only needs the current source volume in memory. A shared calibration across frames preserves the intensity of a dying plume. Moving crops keep the initial flash detailed in a long one-shot. The player reconstructs both adjacent poses in the common coordinate system before blending. It estimates fine motion once from the clip. This is recorded gas and doesn't run the fluid solver on the player's machine.

The real-time renderer integrates the gas along view rays up to solid depth, using local illumination and sky self-shadowing. It uses the local fog up to the plume. Several transparent surfaces crossing one pixel use a single opacity-weighted depth. Overlapping clips are sorted per instance. Strongly interleaved smoke and glass can therefore differ from a joint volume solve. `fluid.export` continues to write films.

## How it works

Space is divided into bricks of 8 × 8 × 8 cells. Only bricks with gas in them, and those around it, take memory. They wake ahead of the gas and are given back behind it. There is no limit to their number but `memory`, 4 GiB unless the recipe says otherwise. When that is not enough, the run ends before the frame that did not fit and `limited` says at which moment and what it would have needed. Nothing is left out of a frame without a word.

Each step moves the gas along the flow, there and back, to halve the error (Selle and others 2008). Whirls smaller than a cell mix its gas with that of its neighbors, the more the faster the flow changes there (Smagorinsky 1963). Without that, flames that rise straight up part into stripes as wide as a cell. Fuel burns, heats the gas and makes it swell (after Feldman, O'Brien and Arikan 2003). Lift, whirls (Fedkiw, Stam and Jensen 2001) and the forces of the recipe act. Fourth differences take out waves of two cells, which the cells cannot carry. Without that they stand as combs in slow gas, the whirls feed on them, and within seconds they rub the edge of old smoke into haze. What drifting adds to the smoke or the heat, or takes from them, is measured in each step and corrected. A multigrid solver (after McAdams, Sifakis and Teran 2010) then finds the pressure on the sparse bricks. What it leaves over is measured in every step and reported as `divergence`.

`detail` adds shape that the cells are too coarse for. The simulation carries two sets of marks with the gas, which say how far each bit has drifted since they were laid. A picture looks up a pattern of round bumps at the place where the gas came from, so the bumps move with it. Before the flow has pulled the pattern out of shape, a set is laid anew, and the two take turns so that this cannot be seen (after Neyret 2003). In a crease, a point shows the gas that lies further out. Detail therefore cuts into the smoke, and into the fire in it, and adds none. The cells blur the end of the gas over three or four of them. `crisp` draws it where the gas is half as thick as it gets nearby, as narrow as half a cell, and light meets the same edge. Flames, which hold young soot and little smoke, are treated in another way. The pattern for them is four times as long as wide. In the middle of a strand a point shows the gas that lies below it, so the strand reaches up, and between two strands the gas that lies above it, where the fire may already be out. `licks` says how far. `cracks` makes gas cooler the deeper it lies in a crease and the middle of a bump hotter, and bends the pattern so that no cell is round. The bumps shade each other, and the sky reaches less far into the creases. The gas is made round over one cell first, or thick smoke would show the steps of the grid.

The same recipe gives the same `digest` on the same machine. Another graphics card rounds differently.

macOS can break off work on the graphics card when it needs the card for its windows. The simulator then starts that run or picture again, up to five times, and after that fails with a word about it.

## Where things are kept

Recipes are documents of the project, with its revisions and branches. An export leaves them out. Simulated frames are kept in `.engine/fluid`, up to 4 GiB, and the oldest runs go first. They can be deleted at any time.

A kept frame is a `.volume` file: a short head in JSON with the edge of a cell, the origin, the time and the number of bricks, then the position of each brick, the most that each brick holds at any point inside it, and the cells. `plugins/fluid-studio/src/volume.rs` reads and writes it. The upper bounds are there for a renderer that skips empty space.

## What it costs

Measured on a laptop with an M2 Max and 64 GB while other programs kept it busy, at a load of 60 to 75. An idle machine is faster.

- **Time.** 60 to 90 ms for a million cells and a step. The campfire recipe with cells of 1.75 cm took two minutes for 4 s, the explosion with cells of 6 cm less than two for 2.5 s.
- **Memory.** 100 to 150 MiB for a million cells. The largest run so far held 24,688 bricks, 12.6 million cells, in 1.9 GiB.
- **Detail.** A blast of 36 m with cells of 25 cm took 16.1 s without and 17.5 s with it, and 12 % more room on the disk. Pictures take three to four times as long, a second each at 960 pixels.
- **Pressure.** On average 0.005 1/s of swelling is left in a plume and 0.02 in an explosion. The worst step of the explosion recipe left 7 % of what it had to take out, others 1 to 3 %.
- **Smoke and heat.** A puff that only drifts keeps its smoke and its heat to 0.02 % over 3 s.
- **Films.** The three recipes baked to sheets of 2048 pixels take 1.8 to 3 MB of a download and 12 MB on the graphics card. A bake simulates the run a second time and took two and a half to eleven minutes. Baking again from the same run, to another name or size, took one.
- **Films beside the simulation.** Played in a game at the size that they were drawn, smoke differs from the studio's picture by about 1 step of 255 and the flames of a campfire by 3. A burning explosion differs by 1 to 3 without `detail` and by 3 to 6 with it, most of all at its rim. A browser shows the same as the native player, to one step at most.
- **Rise.** A plume's front rises 2.03 to 2.32 times F^¼ t^¾, depending on where one takes its origin to be. Measured plumes have 2.1 to 2.7, so ours is at their slow end.

## Limits

- Gas only. There are no liquids yet.
- Morph targets of a model are left at rest, and a clip that is used as a source or collider plays alone, without what a script or physics does to the model in a game.
- Walls that are thinner than a cell count as one cell, and openings get narrower by as much.
- Pictures approximate how light bounces inside smoke. The path tracer does not draw these volumes yet.
- The floor in a picture gets as much light of the fire as gets past its soot and the solids, but evenly all around. A log there throws no shadow by the fire. It throws one by the sun.
- A baked film shows one side, lit by a sun to its left or right. Thick smoke with the sun behind the camera should get 1.5 times as much sunlight, and with the sun behind the smoke a quarter of it. That is 25 to 33 steps of 255 on average for the smoke of an explosion, and about 10 for a thin plume.
- A film that was baked with `hide` is never mirrored. When the sun of the game goes over to its other side, bake it again. It stands a tenth of the colliders' height before them, so from an oblique view the smoke is not quite where the window is.
- Without `detail`, the sunny side of smoke that hides everything within a cell or two is a third too dark, or more. How much light arrives is known once for each cell there. With it, 3 to 9 % are missing.
- `detail` needs smoke that is thick enough to hide what is behind it. On thin smoke it can hardly be seen.
- `standard` and `high` runs of large scenes take minutes. Begin with `draft`.

## Tests

`cargo test -p pe-fluid-studio --features worker,author` runs simulations on the graphics card and prints what it measures: the same digest twice, the swelling that the pressure leaves, smoke that stays all there, bricks that are given back, waves of two cells, how much of a blast's smoke turns to haze, a full memory, flow around a collider, flow around a model of a ball beside that around a ball, a shut room and one with a window, a burning model that stays empty inside, the pressure before a model that moves, flames without stripes, thousands of bricks, the end of a loop against its beginning, marks that drift as far as the wind, bumps that stay on the gas, edges that get narrower, sunlight in smoke against the depth that theory gives it, the light on the floor against that of the drawn fire, the light that a fire gives the ground past its soot, a sill and a wall, the rise of a plume against measured ones, and a film that shows the run it was made from. `tests/e2e/fluid_studio.py` goes through the commands with the real program. It builds a fire with `detail`, and once more with deeper creases, which must not simulate again. It lets smoke out of a hut by cutting a window into its model. It bakes a looping fire twice, compares the bytes, compares the step from the last picture to the first with those between, follows the lamp of a small explosion through a running game, and looks for anything of the studio in an exported one.
