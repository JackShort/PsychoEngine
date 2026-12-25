# Baked light

`scene.bake` lets the [path tracer](path-tracer.md) follow the light of a level once and stores what arrives at its fixed surfaces. The shipped game samples that and traces nothing. A game without a bake has no byte, binding or instruction of it.

```
scene.bake {base, texelsPerMeter: 12, samples: 256, background: true, requestKey}
job.wait {job}
scene.bakes {}                           which bakes still hold, and what changed
```

The light is an asset of the format `light`, one for each level. `texelsPerMeter`, `margin`, `maxTriangles` and `pageEdge` say how it is laid out, `samples`, `bounces`, `clamp`, `smooth`, `shared`, `probeSpacing`, `reflectionEdge` and `seed` how it is traced. A later bake keeps what it is not told. The answer has the parts, texels, bytes, noise and seconds, and under `left` every reason why a part keeps the live light. `notTraced` names what the light never met, such as a triangle whose corner is not a finite number.

The tracing runs in the warm preview worker of the authoring player (`mode: "bake"`). It traces small parts first and leaves each in `.engine/light/` as soon as it is finished. A bake that was stopped, by `job.cancel` or with the machine, carries on there when the same settings are sent again.

This page also says how it works and why, and marks as "open" or "later" what is not built yet.

## What is baked and what stays live

| Light | Default | As a choice |
| --- | --- | --- |
| Bounced light, and the sky with its shadows | baked | |
| Light of glowing surfaces | baked | |
| The sun | live, with its live shadows | later: a mask of how far it reaches |
| Lamps | live | later: `baked` on a lamp, with all of its light |
| Mirror light | [baked](#polished-surfaces) in reflection volumes, live beside it | |

The sun and lamps stay live so that whatever moves still casts a shadow and still gets lit.

No light counts twice. Each texel gathers what comes in from the half space above it, except the light that arrives straight from the sun or a lamp, because the live renderer adds that. Light that the sun or a lamp gives by way of another surface is in. A surface with baked light does not read the live probes at all, so what the probes hold of the same light never reaches it. Ambient occlusion of the screen is not laid over it either: the bake has the real occlusion.

These get baked light: parts of a `Visual` that stand still, are opaque, and belong to an entity that neither has a `Driver` or a moving `Body` nor hangs from one. Everything else reads [probes in the air](#things-that-move), and the answer names it with the reason: moving, skinned or bending geometry, glass and blended surfaces, held items, cut-outs such as leaves, terrain and the older scenery `Prop`, a model that brings a lightmap of its own, models that ask for clusters, and parts with more triangles than the limit. Geometry that moves is left out of the traced scene too, so that no shadow stays behind when it leaves.

A bake is right for one sun. When the sun of the running game has moved or changed its strength, the renderer goes back to the live probes and says so, instead of showing the light of another hour.

## Where it is stored

Every baked part gets a rectangle of its own in an atlas of the level, because two chairs of one model stand in different light. The shape of the charts is shared: parts with the same geometry and nearly the same scale use one unwrapped copy of the mesh. The texture coordinates of that copy count in texels from the corner of its rectangle, and the row of a placement holds only page and corner, 32 bits in a word that is free today. So a placement costs nothing beyond its texels.

The second texture coordinate is a vertex buffer by itself, 4 bytes a vertex, that only a level with a bake has. Vertices are split where charts part, in the copy alone.

Baked parts are drawn at full detail as ordinary meshes, neither in clusters nor through the visibility buffer. That buffer has no second coordinate and its shading pass has no room for another texture (see [binding budget](binding-budget.md)). Hence the triangle limit. A model with `settings.clustered` ([clustered geometry](clustered-geometry.md)) keeps its clusters and its live light, and the bake says so under `left`.

All sixteen variables between the shader stages are in use, so the shader for baked parts carries the atlas coordinate beside the blend weight of vertex colours, in one location. A level without a bake compiles none of this.

The atlas is one array texture, so it costs one binding whatever it holds.

| Format | Bytes a texel and layer | Where |
| --- | --- | --- |
| `rgb9e5ufloat` | 4 | everywhere, can be filtered. The first choice |
| `bc6h-rgb-ufloat` | 1 | desktop; open |
| `rgba16float` | 8 | everywhere; only to measure the others against |
| `rgba8unorm` with a shared scale | 4 | not needed: every WebGPU device filters `rgb9e5ufloat` |

## Direction

Light in a texel is kept as `most · (1 − |r| + r·n)`, the irradiance over a normal `n`, where `r` leans to the side most light comes from. The numbers are fitted to the normals that a normal map can give, so the light along the surface's own normal stays exact. There are two ways to store them:

- **A lean for each colour**, the default: four layers, 16 bytes a texel.
- **One lean for all colours**, `shared: true`: two layers, 8 bytes a texel.

The mean difference from the traced picture, in steps of 255, for a room with a red wall, a doorway to the sky, a lamp and three grooved panels, 1024 samples, 640 × 360:

| Camera | Live light | A lean each | One lean |
| --- | --- | --- | --- |
| The room | 4.8 | 1.7 | 2.0 |
| Corner | 5.2 | 1.6 | 1.8 |
| Table, with a plate of polished metal | 7.6 | 2.2 | 2.5 |
| Grooves beside the red wall | 2.8 | 0.9 | 2.1 |
| Grooves far from the lamp | 6.9 | 2.2 | 2.2 |
| Grooves near the doorway | 4.4 | 1.7 | 1.8 |

One lean loses the colour in a groove where coloured light comes from one side and white light from another. Elsewhere the two are hard to tell apart. So `shared` is for large levels whose light has one colour, or where memory is short.

## Things that move

A bake also leaves probes in the air: points half a metre apart (`probeSpacing`) that keep the light from all around them and how far they see. A character, a crate that falls or a pane of glass reads the eight around it, each weighed by whether it can see the place, so that no light comes through a wall. They take the place of the live probes for everything in the level without baked light of its own, and for the light that glossy rays find. The live probes still serve beyond the baked box and wherever none of the eight sees the place.

The box holds the baked parts and 2.2 m above them. In a level that would need more than 32,768 probes they stand further apart, and the answer says how far. `probeSpacing: 0` leaves them out.

How far a person of simple shapes is from the traced picture of the same person, in steps of 255, in the room that "What it costs" describes:

| Where the person stands | Live light | Baked light and probes |
| --- | --- | --- |
| In the sun behind the doorway | 9.0 | 6.4 |
| In a corner in shade | 22.3 | 11.1 |
| Beside the red wall | 15.5 | 8.9 |
| In the middle of the room | 12.3 | 7.1 |
| Outside | 4.7 | 4.6 |

And a grey ball in a room of plain walls, one of them red, with sun through a doorway and no lamp:

| Where the ball is | Live light | Baked light and probes |
| --- | --- | --- |
| In shade | 10.3 | 2.8 |
| Beside the red wall | 2.5 | 2.5 |
| In the middle of the room | 3.2 | 3.7 |
| In the sun beside a doorway | 6.0 | 7.4 |

So baked probes are worth their bytes in shade, among lamps, and for the time they save in each frame. In the open and in the sun, live probes are as good or better. A baked probe doesn't know of the shadow that a moving thing itself casts. The underside of the ball in the sun is 23 steps of red too bright for that reason, where live light is 12: traced without its shadow, the ball is 8 steps brighter there than baked probes make it. The rest of the ball is up to 10 steps too dark either way, and why is not known. A person in a corner is too bright, perhaps because the person keeps light from the walls around them.

Probes a metre apart take an eighth of the bytes and 10 s less to bake. The person is then 6.0, 12.0, 10.5, 8.9 and 4.3 off, and the ball in shade 5.3 and beside the red wall 5.6.

## Polished surfaces

A level can have [reflection volumes](environment.md#box-projected-local-reflections), boxes that polished surfaces look into. Live, each holds a picture of 18 texels a side (8 on phones, 64 at high quality) that the frame keeps up to date from a simplified scene. A bake traces one from the same point with 64 texels a side (`reflectionEdge`, 0 for none) and rougher copies of it, and the game shows that while the bake holds. The live pictures are then not traced at all.

A cube of 64 texels takes 130 KB in the graphics card. A bake holds up to 42 volumes and 32 MB; with more bytes than that all get smaller faces, with more volumes the live ones stay and the answer says why.

How far a plate of polished metal is from the traced picture, in steps of 255, with the walls baked in both cases:

| Roughness | Live volume | Baked volume | Live, with rays | Baked, with rays |
| --- | --- | --- | --- | --- |
| 0.05 | 7.7 | 2.9 | 3.3 | 1.7 |
| 0.2 | 14.2 | 7.5 | 3.3 | 3.2 |
| 0.32 | 29.1 | 19.3 | 4.3 | 3.7 |

Where the frame traces rays for glossy surfaces (`shading.meshTracing`, on by default except on phones) these replace either picture wherever they hit, so a bake gains little there. It is worth most on phones and where rays are off. One picture stands for the whole box, so a table in the middle of the room is mirrored at the wrong place, or not at all.

## When it is stale

A bake brings a digest of each thing that gave or met light, by name (`engine::baked_light::around`): every entity with a visual, prop, light or decal that stands still, lamps on what moves, the assets and materials they use, terrain, geometry budgets, plugin settings and the environment without exposure, grade, wind and reflection boxes. When in doubt a thing counts. Names, scripts, sounds and the interface don't.

Every build and preview compares. If anything differs, that level is built without its bake, exactly as if it had none, so no wrong light is ever shown. The build warns with `baked_light_old`, and `scene.bakes` names what changed. If the change is taken back, the bake holds again.

Within the bake each part has a digest of its geometry, charts and place in the world, and finds its corner in whatever atlas a build lays out.

## Bake again after a change

A new bake with the same settings traces only what the change has touched. Every part with the same geometry, charts and place as before is a candidate. Of its texels one in nine is traced in the scene as it is now and compared with the light it has. Squares of 24 texels that agree within their noise keep their light bit for bit, and all of the others is traced, with one square more around them so that no edge shows. Reflection volumes are asked the same way, each as a whole. The probes of the air are always traced again. The answer says under `kept` how many parts were left alone and under `traced` how many texels were not.

This asks for the light itself rather than for what a change could reach. So it holds for every kind of change, be it a chair, a color, a lamp or the sky, and small errors don't add up over many bakes, because each compares with the truth. One texel in nine is too coarse for the shadow at the foot of a chair. So squares are traced without asking where something that takes baked light came, went or moved closer than one and a half times its own diagonal, up to 3 m, and so is a reflection volume that holds such a thing.

What it can miss is a change of less than 3% over a whole part, of a fifth over a square metre, or a stronger one in a spot smaller than that. `again: true` traces everything.

## The worst place

After a bake the level is looked at from where it opens and from up to eight places at eye height all around it, once as the game draws it and once traced. The answer has the worst of them under `worst`: the camera, how far off the worst square and the picture are in steps of 255, and one picture with the game, the traced picture and a map of the difference side by side. Repeat the view with `render.capture {camera}`, and with `pathTrace: true` for the truth.

The difference is that of the whole picture. It holds what a bake can't cure too, such as the softness of the sun's shadow. It took 25 s in the house below, and `compare: false` leaves it out.

## What it costs

Measured in the room above, 19 fixed parts, 12 texels a metre, one atlas page of 276 × 860 that is 93% filled, on one Mac that other builds kept busy.

| | |
| --- | --- |
| Bake at 256 samples | 5 to 10 s, of which 3 s trace, about 1 s of processor time |
| Bake at 1024 samples | 32 to 35 s, about a third of it for the probes of the air |
| Bake at 1024 samples after a stool moved | traces 43,000 of 220,000 texels, but takes 27 s instead of 33 s: those lie in the room, where paths are long, and the probes and the reflection volume that holds the stool are traced as a whole |
| Look for the worst place | 25 s or more for nine views |
| The asset in the project | 0.6 MB for the walls, 0.3 MB with `shared`; 1.3 MB with the probes and a reflection volume |
| Added to an exported game | 3.8 MB, 1.9 MB with `shared`; 0.58 and 0.31 MB when compressed with gzip. The probes of the air add 2.0 MB, never more than 2.1 MB in a level, and a reflection volume 0.13 MB |
| Player without a bake | 63 KB more in the web player, 28.32 instead of 28.26 MB, and 22 KB with gzip. That is main before and after the modeler, the path tracer, baked light and the gas studio came in together. None of the authoring tools are in it |
| Frame without a bake | unchanged: the median of five pairs is 0.07 ms more of 45 ms, which is noise |
| Frame with a bake | 4.9 ms less of 48 ms at 2560 × 1440, because the baked surfaces read no probes. With a reflection volume too 5.2 ms less. Both are the median of seven pairs, of which none was slower |

The frame times are those of the graphics card in the exported desktop player. The web player's frame time was not measured.

## Limits

- Detail smaller than a texel is lost. The thin dark line in a narrow gap becomes a soft dark edge as wide as a texel, and a dark streak of that width can stand in the corner between two walls. Raise `texelsPerMeter` where a camera comes close.
- With few samples large even walls show faint blotches. The filter takes most of the noise, and `samples` the rest.
- One sun and one state of the level. Doors stand as they stand at the first tick.
- The levels of a game are baked one at a time. A world that is streamed in cells cannot be baked yet.
- Glass is not baked. A pane takes its light from the probes of the air.
- A single rare path can bring more light than all others of its texel. What such paths bring is left out and counted as `dropped`, so a bake can be darker than the truth by that share.
- Things that move cast no soft contact shadow of the screen on baked light, because that light has its corners already. Their shadows from the sun and lamps are there.
- Reflections hold what stands still. A moving thing shows in a polished surface only where the frame traces rays or finds it on the screen.
