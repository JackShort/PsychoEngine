# Baked light

`scene.bake` lets the [path tracer](path-tracer.md) follow the light of a level once and stores what arrives at its fixed surfaces. The shipped game samples that and traces nothing. A game without a bake has no byte, binding or instruction of it.

```
scene.bake {base, texelsPerMeter: 12, samples: 256, background: true, requestKey}
job.wait {job}
scene.bakes {}                           which bakes still hold, and what changed
```

The light is an asset of the format `light`, one for each level. `texelsPerMeter`, `margin`, `maxTriangles` and `pageEdge` say how it is laid out, `samples`, `bounces`, `clamp`, `smooth`, `shared`, `probeSpacing`, `reflectionEdge` and `seed` how it is traced. A later bake keeps what it is not told. The answer has the parts, texels, bytes, noise and seconds, and under `left` every reason why a part keeps the live light.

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
| The room | 4.7 | 1.6 | 2.0 |
| Corner | 5.2 | 1.6 | 1.9 |
| Table | 6.5 | 1.4 | 1.6 |
| Grooves beside the red wall | 3.0 | 0.9 | 2.1 |
| Grooves far from the lamp | 6.0 | 2.1 | 2.2 |
| Grooves near the doorway | 5.5 | 1.8 | 1.9 |

One lean loses the colour in a groove where coloured light comes from one side and white light from another. Elsewhere the two are hard to tell apart. So `shared` is for large levels whose light has one colour, or where memory is short.

## Things that move

A bake also leaves probes in the air: points a metre apart (`probeSpacing`) that keep the light from all around them and how far they see. A character, a crate that falls or a pane of glass reads the eight around it, each weighed by whether it can see the place, so that no light comes through a wall. They take the place of the live probes for everything in the level without baked light of its own, and for the light that glossy rays find. The live probes still serve beyond the baked box and wherever none of the eight sees the place.

The box holds the baked parts and 2.2 m above them. In a level that would need more than 32,768 probes they stand further apart, and the answer says how far. `probeSpacing: 0` leaves them out.

How far a person of simple shapes is from the traced picture of the same person, in steps of 255, in the room that "What it costs" describes:

| Where the person stands | Live light | Baked light and probes |
| --- | --- | --- |
| In the sun behind the doorway | 8.7 | 6.4 |
| In a corner in shade | 20.6 | 11.5 |
| Beside the red wall | 11.7 | 10.6 |
| In the middle of the room | 10.1 | 7.5 |
| Outside | 4.7 | 4.3 |

The live columns of this page were measured before live probes improved, so live light is better today than they say. A grey ball in the same room, measured again since:

| Where the ball is | Live light | Baked light and probes |
| --- | --- | --- |
| In shade | 10.3 | 4.6 |
| Beside the red wall | 2.5 | 4.9 |
| In the middle of the room | 3.2 | 3.8 |
| In the sun beside a doorway | 6.0 | 7.1 |

So baked probes are worth their bytes where little light arrives, and for the time they save in each frame. In the sun, in the open and beside a lit wall, live probes are as good or better. A probe doesn't know of the shadow that a moving thing itself casts, hence the ball in the sun is too bright from below.

## Polished surfaces

A level can have [reflection volumes](environment.md#box-projected-local-reflections), boxes that polished surfaces look into. Live, each holds a picture of 18 texels a side (8 on phones, 64 at high quality) that the frame keeps up to date from a simplified scene. A bake traces one from the same point with 64 texels a side (`reflectionEdge`, 0 for none) and rougher copies of it, and the game shows that while the bake holds. The live pictures are then not traced at all.

A cube of 64 texels takes 130 KB in the graphics card. A bake holds up to 42 volumes and 32 MB; with more bytes than that all get smaller faces, with more volumes the live ones stay and the answer says why.

How far a plate of polished metal is from the traced picture, in steps of 255, with the walls baked in both cases:

| Roughness | Live volume | Baked volume | Live, with rays | Baked, with rays |
| --- | --- | --- | --- | --- |
| 0.05 | 7.5 | 2.9 | 3.5 | 2.3 |
| 0.2 | 14.1 | 7.5 | 2.8 | 2.8 |
| 0.32 | 29.7 | 19.3 | 4.1 | 3.8 |

Where the frame traces rays for glossy surfaces (`shading.meshTracing`, on by default except on phones) these replace either picture wherever they hit, so a bake gains little there. It is worth most on phones and where rays are off. One picture stands for the whole box, so a table in the middle of the room is mirrored at the wrong place, or not at all.

## When it is stale

A bake brings a digest of each thing that gave or met light, by name (`engine::baked_light::around`): every entity with a visual, prop, light or decal that stands still, lamps on what moves, the assets and materials they use, terrain, geometry budgets, plugin settings and the environment without exposure, grade, wind and reflection boxes. When in doubt a thing counts. Names, scripts, sounds and the interface don't.

Every build and preview compares. If anything differs, that level is built without its bake, exactly as if it had none, so no wrong light is ever shown. The build warns with `baked_light_old`, and `scene.bakes` names what changed. If the change is taken back, the bake holds again.

Within the bake each part has a digest of its geometry, charts and place in the world, and finds its corner in whatever atlas a build lays out.

Open: a new bake repeats all of a level. It will repeat only what a change has touched.

## What it costs

Measured in the room above, 19 fixed parts, 12 texels a metre, one atlas page of 276 × 860 that is 93% filled, on one Mac that other builds kept busy.

| | |
| --- | --- |
| Bake at 256 samples | 5 to 10 s, of which 3 s trace, about 1 s of processor time |
| Bake at 1024 samples | 15 to 49 s, of which 12 to 15 s trace |
| The asset in the project | 0.6 MB, 0.3 MB with `shared` |
| Added to an exported game | 3.8 MB, 1.9 MB with `shared`; 0.58 and 0.31 MB when compressed with gzip. The probes of the air add 0.28 MB and a reflection volume 0.13 MB |
| Player without a bake | no growth that can be measured. The web player is 22.9 MB with this code and 23.2 MB without it, probably because the compiler inlines other functions |
| Frame without a bake | unchanged: the median of five pairs is 0.07 ms more of 45 ms, which is noise |
| Frame with a bake | 6.8 ms less of 45 ms at 2560 × 1440, because the baked surfaces read no probes. With probes in the air and a reflection volume 5.7 ms less of 47 ms, the median of seven pairs of which none was slower |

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
