Smoke, fire, explosions and steam from a recipe, simulated and drawn on the graphics card. A recipe is a short program that says where gas comes from and what acts on it. `fluid.build` runs it and returns pictures, `fluid.inspect` looks closer.

Metres, seconds, Y up, front is -Z. Heat is in kelvin above the air.

```js
fluid({ cell: 0.04, seconds: 4 })
source("smoke", sphere(0.2).at(0, 0.3, 0), { smoke: 1, heat: 250, velocity: [0, 1.5, 0] })
turbulence({ strength: 2, scale: 0.4 })
wind([0.4, 0, 0])
```

A Venom recipe can use functions, loops and type checking. Save it as a `.venom` file inside the project and pass `path`, or pass the program directly as `source`. Expressions such as the example above work in either field too.

```venom
pub fn run(_state: str, input: str) -> Result<str, str> {
    let s = Studio.new(input)
    let size = s.number("size", 0.2)
    s.fluid(cell: 0.02, seconds: 3.0, warm: 1.0)
    s.ground()
    s.source("fire", cone(size, size * 0.6, 0.12).at([0.0, 0.07, 0.0]),
        fuel: 0.6, heat: 1200.0, rough: 0.7)
    s.turbulence(strength: 3.0, scale: 0.25, speed: 2.0)
    s.finish()
}
```

`Studio.new(input)` takes the supplied overrides. Declare a parameter with `s.number("size", 0.2)`, `s.text("soil", "#8f8373")`, `s.flag("hot", false)` or `s.param` for JSON. Use `s.log("message")` to record a message. The last expression is `s.finish()`. A script has no access to files or programs.

Use the functions in `fluid api` as methods of `s`, with named options and floating-point numbers. Shape constructors are free functions. Pass a vector to `.at` or `.turn` and a list of `key(time, position)` to `.path`. A model takes either a uniform `scale` or a three-axis `stretch`. For repeatable variation, create `let r = random(8.0)` and call `r.next()` or `r.pick(0.1, 0.4)`.


1. Start with `quality: "draft"`. It answers in seconds and shows whether the shape and the speed are right.
2. Look at the strip of moments first. Change one thing at a time with `params`.
3. Go to `standard` when the draft moves well. Smaller cells give finer curls, not another motion.
4. Read `notices`. They say when the memory was full, steps were too long or a loop does not close.

Topics: `fluid api` has every function, `fluid smoke`, `fluid fire`, `fluid explosions` and `fluid loops` have a recipe to start from with what to change, `fluid models` lets models burn or stand in the way, `fluid games` puts the result into a game, `fluid checks` explains the numbers.

The simulation is for authoring. No game holds it, only what is made from it.

## api

`fluid({ cell, seconds, fps, warm, seed, memory, air })` sets the whole. `cell` is the edge of a cell in metres (0.02): a source needs four or more across it to have a shape. `fps` 24. `warm` runs that many seconds before the first picture, so that smoke stands already. `memory` is the most the simulation may take on the card, in MiB (4096). `air` in kelvin (293).

**Shapes**: `sphere(radius)`, `box(x, y, z)`, `capsule(radius, height)`, `ring(radius, thick)`, `cone(radius, top, height)`, each with its middle at the origin and standing up. Chain `.at(x, y, z)`, `.turn(x, y, z)` in degrees, and `.path([[seconds, [x, y, z]], …])` to move it that far from there. `model("id", { … })` is a model of the project, see `fluid models`.

**Sources**: `source("name", shape, { … })` works all the time, or from `start` to `stop`. `burst("name", shape, { … })` works for 0.12 s, or `seconds`.
- `smoke`, `fuel`: how thick, 1 is dense. `heat`: kelvin above the air. With `add: true` it is that much more each second instead.
- `velocity: [x, y, z]`, `spread`: speed out from the middle. `pressure`: how much the gas swells, in 1/s.
- `rough` 0 to 1 breaks up the shape (0.3), `grain` is the size of its lumps, `flicker` how often they change each second.

**Things**: `collider("name", shape)` stands in the way, also while it moves. `ground(y)` is a floor without an end.

**Forces**: `wind([x, y, z])` is how fast the air moves. `push({ at, axis, strength, radius })` blows along the axis, `vortex` turns about it, `attract` pulls the gas to `at` (less than 0 pushes away), `drag` slows down. `strength` in m/s². `shock({ at, start, speed, radius, strength })` runs outward once, `speed` in m/s, and throws the gas along that it meets.

**Gas**: `gas({ lift, weight, fade, clear, cool, swirl, drag })`. `lift` 1 is what hot air has. `weight` pulls smoke down. `fade` and `cool` are shares lost each second. `clear` is an amount of smoke lost each second (0, about 0.01 for a blast): the thin haze goes first and thick smoke keeps a sharp edge. `swirl` (1) gives strength back to small whirls. More of it mixes in more air, so gas rises slower and wider, and above 3 it scrubs the edge of old smoke soft.
`turbulence({ strength, scale, speed })` stirs in whirls of the size `scale`. `breakup({ … })` frays edges at a small scale. Four cells is the smallest that either can have. With `settle` they calm down: the strength falls to a third in that many seconds.
`detail({ size, depth, rough, crisp, licks, cracks })` gives thick smoke and fire round bumps and creases finer than a cell, which drift with the gas. `size` is the width of the largest ones in metres (ten cells), `depth` how deep the creases go as a share of that (0.5, up to 2), `rough` how much the finer ones count (0.5, up to 1), `crisp` how sharply the gas ends (0.5; 0 leaves the three or four cells over which it fades, 1 half a cell). Flames get no bumps: `licks` (0.5, up to 1) draws them out into upright streaks with torn tips. `cracks` (0, up to 1) cools the creases of burning smoke, so that a fireball shows bright cells of uneven shape between dark gaps, and scattered embers while it goes out. It takes a tenth more time to simulate, a second for each picture, and changes nothing about the motion. A new value only draws again.

**Burning**: fuel burns once it is as hot as `ignition`. `burning({ rate, ignition, heat, soot, expand, flame, glow, smother })`: share burned each second (6), heat of a unit of fuel (1700 K), smoke it leaves (0.2), how much it swells (1), seconds that a flame glows on (0.25), how fast it cools (2500 K/s at 2000 K), and how much fuel in the middle waits for air (0.7).

**Look**: `look({ smoke: "#d8d8d8", density, glow, warmer, stage, exposure })` changes pictures only. `density` 12 lets half the light through 6 cm of smoke 1. `stage` is `day`, `dusk` or `night`.

**Loops**: `repeat({ seconds, blend })`. **Values**: `params({ name: value })` at the top, `random(seed)` returns a function.

## smoke

```js
const p = params({ thickness: 1, wind: 0.6 })
fluid({ cell: 0.04, seconds: 5, warm: 1 })
source("smoke", cone(0.16, 0.16, 0.2).at(0, 0.1, 0), { smoke: p.thickness, heat: 180, velocity: [0, 1.6, 0] })
wind([p.wind, 0, 0])
turbulence({ strength: 1.5, scale: 0.5 })
breakup({ strength: 4, scale: 0.16 })
gas({ fade: 0.1 })
look({ smoke: "#c9c7c4", density: 40 })
```

- Rises too fast: less `heat`. Hangs like a balloon: more, or a smaller source.
- Like fog, without light and shade on it: raise `density`. Thin smoke has no shape.
- Soft like cotton wool: raise `density` until you no longer see through it, then add `detail({ size: 0.3, depth: 0.7 })`, with a `size` of a third of the billows.
- Crumpled like clay: less `breakup` and `turbulence`, more `swirl` (2 to 3). Round heads come from the whirls of the gas itself, small ones on them from `detail({ rough: 0.65, crisp: 0.6 })`.
- A smooth column: more `turbulence`, at about the width of the column.
- Steam is white, thin and gone soon: `look({ smoke: "#f7f7f7", density: 6 })` and `gas({ fade: 1.2 })`.
- Dust is heavy: no heat and `gas({ weight: 0.3 })`.

## fire

```js
const p = params({ size: 0.2 })
fluid({ cell: 0.02, seconds: 3, warm: 1 })
ground()
source("fire", cone(p.size, p.size * 0.7, 0.08).at(0, 0.06, 0), { fuel: 0.5, heat: 1300, velocity: [0, 0.3, 0], rough: 1, grain: 0.09, flicker: 4 })
burning({ rate: 5, heat: 2000, soot: 0.08, expand: 0.6 })
gas({ lift: 0.6, cool: 0.8, fade: 0.3 })
turbulence({ strength: 2, scale: 0.25, speed: 2 })
breakup({ strength: 5, scale: 0.08, speed: 4 })
```

- Flames too long: less `fuel`, a shorter `flame` or less `lift`. Too short: more, or a lower `rate`.
- Too white: `look({ warmer: -200 })` or less `heat` in `burning`. Too red: the other way.
- Sooty like burning oil: `burning({ soot: 1 })`.

## explosions

```js
fluid({ cell: 0.06, seconds: 2.5 })
ground()
burst("blast", sphere(0.6).at(0, 0.5, 0), { fuel: 4, heat: 1600, smoke: 0.3, spread: 9, rough: 1, grain: 0.35, seconds: 0.1 })
burning({ rate: 5, soot: 1.2, expand: 6, heat: 2600 })
gas({ cool: 0.35, clear: 0.01 })
turbulence({ strength: 6, scale: 0.7, settle: 0.5 })
breakup({ strength: 25, scale: 0.24, speed: 4, settle: 0.5 })
look({ smoke: "#6b625b", density: 100, stage: "day" })
detail({ size: 0.8, depth: 0.8, rough: 0.8 })
shock({ at: [0, 0.3, 0], start: 0.15, speed: 20, radius: 6, strength: 700 })
```

- `fuel` is how much there is to burn, `rate` how suddenly. A bit of gas ends up 1 + `expand` × `fuel` times as large, and thinner by as much.
- A round ball without lumps: more `rough` and a `grain` of a third of the source.
- `density` and `detail` belong together. Smoke that lets light through hides its bumps, whatever their depth. The smoke of a blast grows thinner as it swells, so give a blast ten times as large a tenth of the density.
- No fire to be seen: less `soot`, less `smoke` in the burst, or less `cool`. Bright cells between dark cracks come from `detail` with `cracks` of about 0.7 over hot gas and a strong `breakup` with a `settle` of about 1, which leaves the smoke after it round. Cells like popcorn: a `size` of a twelfth of the ball and more `cracks`. Like crumpled foil: less of both `cracks` and `rough`. Outlines like ink: less of both.
- Thrown earth: 200 to 350 thin sources with a `.path()` that slows down, in bundles, so that few of a bundle reach its end and it runs to a point. `heat` near 0, `gas({ weight: 0.15 })`, little `breakup` (it curls the streaks into beads) and a `crisp` below 0.2. More `weight` lets the dust slump into a ring.
- Smoke that goes thin before the end: no `clear` and no `fade`.
- Old smoke that turns to fog instead of billows: a shorter `settle`, less `swirl` (1 to 2), more `clear`, then smaller cells.
- Debris that trails smoke: small sources with a `.path()`.

## loops

```js
fluid({ cell: 0.03, fps: 24 })
ground()
source("fire", sphere(0.15).at(0, 0.16, 0), { fuel: 1, heat: 1200 })
turbulence({ strength: 3, scale: 0.2, speed: 2 })
repeat({ seconds: 2, blend: 0.8 })
```

`repeat` runs as long as `seconds` and `blend` together before it begins, if `warm` is left out, records, and leads the last `blend` seconds back to where the piece began, so that the end meets the beginning without a cut. A tall plume takes longer to come to rest, and `notices` then says which `warm` to give. Patterns of turbulence and flicker come round in the same time. `seam` in the answer compares the last frame with the first, beside two frames that follow each other: it should be smaller. A burst cannot loop, as it happens once.

## models

A model of the project, built with `model.build` or imported, can give off gas and stand in its way.

```js
fluid({ cell: 0.02, seconds: 3, warm: 1 })
ground()
collider("logs", model("logs"))
source("fire", model("logs", { layer: 0.05 }), { fuel: 0.5, heat: 1300, velocity: [0, 0.3, 0], rough: 1, grain: 0.09 })
burning({ rate: 5, heat: 2000, soot: 0.02, expand: 0.6 })
gas({ lift: 0.6, cool: 1, fade: 1.5 })
turbulence({ strength: 2, scale: 0.25, speed: 2 })
```

`model("id", { parts, scale, layer, clip, pace, once, hollow })` is a shape about the model's own origin. `.at`, `.turn` and `.path` work as for the others.
- `parts: ["roof"]` takes only the parts, nodes or materials with these names. So a roof burns and the walls do not, while the whole house is the collider.
- `scale` is a number or `[x, y, z]`.
- A source gives off gas from its surface, up to `layer` metres away from it (two cells at the least). `spread` blows straight away from the surface. Add a collider with the same model, or the gas also fills its inside.
- `clip: "name"` moves it as the clip does, `pace` times as fast, over and over or `once`. The gas is pushed along by each part of the surface.
- Smoke out of a window: the house as a collider, and a `source` with `sphere` or `box` inside the room.
  Bake it with `hide: true` and a `view` toward the window. The film then leaves out what the house hides, stands before the wall, and fits views from about that side. Set the game's sun first: the film is lit from the side where that stands.
- A wall is never thinner than one cell, so none of them leaks. An opening needs three cells or more, or little gets through. `notices` says when a wall is thinner than a cell, or when a surface is open. An open surface is a skin with air on both sides, a closed one is solid. `hollow: true` makes a skin of a closed one.
- `channels: ["slice"]` and the pictures show what the simulator sees of the model, in steps of a cell. In the game the model itself stands there, and the film of the gas goes with it. The film is a flat picture through the emitter, so it lies partly behind the model.

## games

Both films and volumes accept optional `license` and `author` strings. Each field keeps the previous asset’s value when omitted on a rebake. New assets default to `MIT` and `this project`. Set the terms and attribution explicitly when these defaults do not apply. Use nonblank text without control characters, up to 4096 UTF-8 bytes for the license and 256 for the author.

Use `fluid.bake` with `volumeEdge` to record an animated 3D clip for a `Gas` component. The recipe origin sits at the entity position. The camera can move through the smoke, and solid walls cut the plume at their actual depth.

    fluid.build  id: "stack" recipe: "chimney"
    fluid.bake   id: "stack" entity: "column" position: [2, 0, -3] volumeEdge: 32 frames: 48

- Choose 24, 32 or 48 voxels on each side, including a clear one-voxel rim. Start with 32 and reserve 48 for close shots. Each frame costs `4 × volumeEdge³` bytes in memory. Instances share the texture. A clip can use up to 32 MiB unpacked and 24 MiB packed.
- For a fireball, `heatRange: [600, 1725]` maps temperatures in kelvin above ambient from ember to white. Omit it to use the fire curve from the recipe. On a complete one-shot, `holdFrom: 2` holds solver pose 2 for earlier samples and preserves the full simulation clock. A loop closes at the end of its period.
- Use `Gas.density` to scale smoke extinction and `Gas.fire` to scale radiance. Set `turbulence: 0` to disable finer motion. The `speed` multiplier, `offset` in seconds, and `actorClock: true` for actor time control playback. The `fade` pair sets fade-in and fade-out times for a one-shot.
- The scene sun, lights and atmosphere illuminate the gas. Place a separate light if a fire should light its surroundings. The options `size`, `view`, `light` and `hide` apply only to films.

Use separate asset names to bake a film and volume from one simulation. The defaults are `<id>-film` and `<id>-volume`. Films work well for many small distant fires. To check a switch between them, hold the time, camera, exposure and simulation fixed and compare the first flash, dark smoke, nearby walls and the view from inside. Avoid displaying both copies at full strength.

Without `volumeEdge`, `fluid.bake` films a simulated fluid and gives the game a sheet of pictures and an emitter that plays them on a particle. The scene lights the smoke, and the fire glows by itself.

    fluid.build  id: "campfire" source: …
    fluid.bake   id: "campfire" entity: "camp" position: [2, 0, -3]

- With `entity` the effect is in the scene. `position` is where the recipe's origin goes. Without `entity`, put `emitter` from the answer on an entity at `place`, which counts from the recipe's origin.
- A fire or a plume that stays needs `repeat` in its recipe. An explosion plays once when its emitter enters the scene. To set it off later, author it with `rate: 0` and set the rate above 0 from the game's script. Set it to 0 and up again for the next one.
- A film lights nothing around it, so with `entity` a lamp `ENTITY-light` comes along. It gives the ground what the fire gives it past its own soot, smoke and the solids in it. The lamp of an explosion follows it with the behavior `film-light`, and starts again whenever the emitter's rate goes from 0 to more. `light` in the answer has the lamp, its `place` and, for an explosion, its `keys` over time. `light: false` leaves it out. If a lamp of yours already stands at that place, none is added and `light.stands` names yours.
- **How bright**: `fire` in the emitter is the brightness of the hottest flames, where 1 is white at exposure 1. The lamp comes from the same light, so the two fit each other. A campfire then has 4 to 10 lumens and the fire of a forge 1. That suits the night, and is lost beside lamps with hundreds of lumens. Raise both together with `look({ glow })` in the recipe: `glow: 10` makes flames and lamp 10 times as strong, and lets a campfire light its stones at dusk. Take the lumens you want there over `light.lumens` of a first bake. A stronger lamp by hand lights the walls and leaves the flames dark.
- `look({ exposure })` with 1 over `glow` keeps the pictures of the studio as they were. Baking with `entity` again sets a lamp back that you changed.
- The first picture in the answer has two rows: the film as stored, and what was drawn.
- `sharpFrom` is the distance in metres where a pixel of the film is as large as one of the screen. Nearer than that it is soft.
- `maxBytes` is what the film may take in the download. A sheet that is too large is halved until it fits. Fewer `frames` with the same `size` give each more pixels: 32 are often enough for smoke, a fast fire wants 64. `ease: 1.5` to 2 gives the start of an explosion more of them than its end.
- `blending` compares pictures blended from their neighbors with the real ones, in steps of 255: `faded` without and `moved` with the motion between them, which the film gets where it helps.
- `look({ smoke })` also decides how deep the shadows are: light bounces about in pale smoke and fills them. The emitter's `color` only tints. For soot bake dark smoke.
- A film is a picture. It turns with the camera, so do not look at it from straight above, fly through it or let two walls cut it. Bake a `view` from above for a game that looks down.
- Its side can be mirrored, as the sun decides which side is bright. Text, wind and anything that has to lean one way does not suit a film.
- After a change to the recipe, bake again.

`pe guide particles` and `pe describe component.Emitter` have the fields of the emitter. `fluid.export` writes the sheet as a PNG with a description for other programs, and more PNGs with the light of its fire and the motion between its pictures if the film has them.

## checks

- `divergence` is what the pressure left over, in 1/s: gas that appears or goes without a reason. `share` is the worst step beside what it had to take out. Below 0.02 nobody sees it.
- `digest` is the same each time for the same recipe on the same machine. Another graphics card rounds differently.
- `limited` means that the memory was full. The frames before that moment are whole, and there are none after it. Nothing is ever left out of a frame.
- `fluid.inspect` with `what: "numbers"` lists smoke, heat, speed and bricks of every frame.
- `channels: ["slice"]` shows the cells and the bricks. Curls smaller than three cells are noise, so use smaller cells or a larger scale, and `detail` for what is finer.
