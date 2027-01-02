# Path-traced pictures

A slow renderer for stills and film. It follows light through the scene you built, with its own triangles, textures, materials and lamps, until the picture is clean. Players never see it: the [real-time renderer](graphics.md) stays the default everywhere, and a path-traced picture is something you ask for. It draws in the native authoring player alone. Build that once for the machine you work on:

```sh
./scripts/with-env ./scripts/native.sh
```

This writes the player that ships with games to `target/native/`, and the authoring player with the path tracer to `target/native/authoring/`. Without it `pathTrace` stops with an error that names this command. It never shows another renderer's picture as a traced one: the `model.*` commands then give their quick pictures and say why. `PSYCHOENGINE_PLAYER_BIN` names a player kept elsewhere.

## Take one

Add `pathTrace` to the commands that already take pictures.

```sh
pe --session "$SID" render.capture --camera camera --tick 60 --resolution '[1280,720]' --path-trace true --key traced-1
```

`true` takes the defaults. An object sets them. In a program it is `render.capture({camera:"camera",tick:60,pathTrace:{samples:1024}})`.

```sh
pe --session "$SID" render.capture --camera camera --tick 60 --resolution '[1280,720]' --path-trace '{"samples":1024,"noise":0.02,"timeLimit":120,"denoise":true}' --key traced-2
```

| Command | What `pathTrace` does |
| --- | --- |
| `render.capture` | Path traces each view of a saved scene. |
| `runtime.capture` | Path traces the running game as it stands at its last whole tick. The game neither waits nor changes: its recording is replayed in another player. |
| `model.inspect`, `model.build` | `look: "traced"` path traces a model made from a recipe on the stage of `look: "game"`. `trace` holds the settings. There 256 samples and `denoise` are the default, with at most 30 seconds a picture unless `background:true` makes it a job. |
| `film.preview`, `film.plan`, `film.direct` | Path traces each frame. `samples` is for the whole frame, shared by the moments of its shutter. |

Stills come from the preview worker, so `backend:"browser"` does not go with `pathTrace`. A film's frames, with their other `passes`, come from a player of their own. Its sound, subject masks and interface layer still come from the browser, which starts only when a film asks for one of them.

| Setting | Default | Meaning |
| --- | --- | --- |
| `samples` | 256 | Paths a pixel, at most 65,536. |
| `bounces` | 8 | Times light may scatter between the surface you see and a lamp, 0 to 64. Going through glass does not count, up to 24 times a path. |
| `timeLimit` | none | Seconds of tracing after which the picture is finished with the samples it has. |
| `noise` | none | Stop when the picture's relative noise is below this. 0.01 is clean to the eye, 0.05 is a draft. |
| `clamp` | off | The most light one sample may bring by a bounce. It removes stray bright dots and also some real light, so the report always says whether it was on. |
| `seed` | 0 | Another number gives another pattern of noise. |
| `showLamps` | false | Whether the camera sees the shapes of area lamps. Mirrors and glass always do. |
| `denoise` | false | Take out the noise that is left. Needs 8 samples, in film for each moment. |
| `points` | none | Up to 128 places in a still, `[u,v]` from 0 to 1, whose light the report gives as numbers: linear, before exposure, the mean of 5 by 5 pixels, with its standard error. |

The same settings, scene and device give the same samples, to the bit, and without `denoise` the same picture. On Vulkan the noise filter gave one of two results on an RTX 4090 Laptop, which differ in the last digit of a float. At most 2 of 1.8 million pixel values were then off by 1 of 255. On Direct3D 12 all 160 passes of the filter gave the same result. `timeLimit` is another exception: how many samples fit depends on the machine. Another graphics backend rounds differently, so a few paths go elsewhere. With 400 balls of glass under 200 lamps, 8 to 512 samples and no `denoise`, up to 3% of the pixel values differed between Vulkan and Direct3D 12 on one card, most of them by 1 of 255, single bright dots by more. Another `seed` changed the picture 14 to 34 times as much.

Each picture has a report in the command's `pathTrace` result:

- `samples`, `noise`, `traceMs`, and `done`: `samples`, `noise` or `time`, whichever ended it.
- `clamp`: the limit, or `null`. `denoised`: whether the noise filter ran, and `denoiseMs` how long it took. `noise` and `points` always tell the samples' own light, before the filter.
- `setupMs`, `captureMs`, `hierarchyMs` and `traceMs`: where the time went. `setup` splits the first by step when shaders had to be made.
- `notTraced`: each feature of this frame that the picture leaves out or stands in for, and what it shows instead. An empty list means everything in the frame was drawn. Read it before you trust a picture.

Work goes to the GPU in pieces of about 50 ms, so the machine stays usable. With `background:true` a long still is a job: `job.status` tells how far it is and `job.cancel` stops it. A film keeps each finished frame. After a stop, `film.resume` goes on with the first unfinished one, which starts again from nothing. When the graphics card gives out during a film, a fresh player checks the take again and draws the same frame. After the third failure in a row the film stops, and `film.resume` goes on from there. `playerRestarts` in the manifest's `profile` counts them. The plan names the player by its SHA-256, so a film cannot go on with another one unnoticed.

A device that cannot hold the scene or the picture says so, with the bytes it needs and the bytes it allows. A picture needs 16 bytes a pixel, 32 more with `denoise`, and 48 more for the parts of its light or 16 for other passes. That is 398 MB at 3840 by 2160, in one buffer.

## Passes

A still or a film can give what the light and the surfaces are made of, beside the picture:

```sh
pe --session "$SID" render.capture --camera camera --tick 60 --path-trace '{"samples":512}' --passes '["direct","indirect","emission","normals","depth"]' --key traced-3
```

| Pass | What it holds |
| --- | --- |
| `color` | The picture's light before the noise filter and before anything is laid over it. Stills only. |
| `direct` | Light of the sun and of lamps that met one surface on its way, the one in view. |
| `indirect` | All other light that a surface in view sends on. The sky and glowing surfaces count here, as in the real-time `indirect`. |
| `emission` | What reaches the camera without a surface between: glow, sky, lamps that are shown, lit air. |
| `albedo`, `roughness`, `metallic`, `ao` | The material, with its maps. |
| `normals`, `geomNormals`, `tangents`, `bitangents`, `tangentSign`, `uv`, `backfaces`, `position`, `matcap` | The surface, as [the real-time passes](visual-diagnostics.md) of the same names. A still also draws `uvChecker`. |
| `depth`, `ids`, `materialIds` | Metres along the camera's axis, and the numbers of objects and materials. |

`direct`, `indirect` and `emission` add up to `color`, pixel by pixel, also with `clamp`. They are the mean of all samples over the pixel, the lens and the shutter, and the noise filter never touches them. Without `denoise` they add up to the picture.

Every other pass is **one ray through the middle of the pixel**, without lens and shutter, so no value is a mixture of two surfaces and an edge is hard. It shows the first solid surface, a pane of glass too. It looks through water and mist, and through cut-outs that cover less than half. A pixel that meets nothing is zero in all four numbers.

A still returns pictures in `captures` and full floats in `buffers`, which `view.buffer` reads and `render.export` writes. A film writes one OpenEXR file for each pass and frame below `passes`. There `normal`, `objectId` and `materialId` are the names of `normals`, `ids` and `materialIds`, and both are understood. Data has 32 bits a channel, light 16. `motion` is drawn by the real-time renderer. `specular` and `atmosphere` have no traced counterpart, so a traced film refuses them.

## Noise

Four times the samples halve the noise, in smooth light a little better. Ask for `noise` when you want a look and not a count.

`denoise` compares two halves of the samples and averages places that look alike in both, on surfaces that face the same way (non-local means). It works on light apart from surface colour, so textures stay sharp. It looks at one picture only. A film frame is filtered at each moment of its shutter before the moments are added, so movement blurs as it should and nothing trails behind it. Light from smoke, fire and mist is kept apart from the colour of the surface behind it. What it cannot do is invent detail: with few samples, faint shadows, fine reflections and mist lose some of theirs.

Measured against 4,096 samples, as relative error over the whole picture:

| Scene | 32 samples | filtered | 128 samples | filtered |
| --- | --- | --- | --- | --- |
| Room with one panel lamp | 0.077 | 0.020 | 0.038 | 0.011 |
| Bricks and a patterned ball | 0.214 | 0.050 | 0.116 | 0.030 |
| Ball of glass | 0.038 | 0.021 | 0.021 | 0.012 |
| Station with eleven lamps and mist | 0.284 | 0.139 | 0.145 | 0.085 |

## From request to request

The authoring player can also hold a path trace and go on with it when it is asked to, so that a picture can be looked at while it gets cleaner. These are requests to the preview worker (`psychoengine-player --preview-worker <folder>`), one JSON object a line with the request as its `op`. The worker holds one trace at a time.

| Request | What it does |
| --- | --- |
| `path.start` | Takes `project`, `resolution` and the settings above as `options`, and gets the scene ready. It traces nothing yet. A trace that was still held ends. Without `options` it is a quick look: 16 samples with `temporalDenoise`. |
| `path.step` | Traces `samples` more of each pixel, 4 when it does not say, until `samples`, `noise` or `timeLimit` of the start is reached. |
| `path.pixels` | Traces nothing and gives the report again. |
| `path.show` | Writes the picture as it stands to `outputPng`. |
| `path.pass` | Writes one `pass` to `path_<pass>.bin` in `outDir`: `color`, `direct`, `indirect` or `emission`, four 32-bit floats a pixel, packed with zlib. It need not be asked for at the start. |
| `path.stop` | Ends the trace and frees its memory on the card. |

`path.start`, `path.step` and `path.pixels` answer with the report: `samples` so far and those `wanted`, `noise`, `points`, `traceMs`, `denoised`, `notTraced`, the settings, and `done`, which stays `null` until the trace has ended. It does not matter how the samples are split into steps, or what else the worker draws between them: the light is the same to the bit as that of a picture traced at once.

`denoise` runs once, when the trace is done. `temporalDenoise` smooths the picture after each step instead, from the first sample on. It always works on all the samples so far. A pixel takes on the light of its neighbours by as much as noise explains how they differ, so real detail stays, and the picture comes closer to the traced one with each step. In a room lit by one small panel the picture was off by 12.2 of 255 after 4 samples, 7.3 after 16, 5.6 after 64 and 4.9 after 256. Without a filter it was off by 79 after 16 and 24 after 256, with `denoise` by 11.3 and 4.9. In the brighter scenes measured `denoise` was the more exact one: 1.4 against 2.3 after 16 samples. Neither filter touches what `path.pass`, `noise` and `points` tell.

## What it draws

- **Shapes.** Every triangle of the frame as the real-time renderer poses it: skinning, morphs, streamed animation, wind and bends run the same vertex code. Models are cut from their full-detail clusters where the camera needs them. What is outside the view still casts shadows and shows in mirrors.
- **Streamed worlds.** The ground near and far, the boxes and block shapes of distant cells, and the plants on live cells are traced from the buffers that the real-time renderer draws. Hills shade each other and the ground takes real shadows, where the real-time picture works with stored horizon angles.
- **Materials.** Base colour, normal, relief, roughness, metal, occlusion, layers, decals, wear and wetness from the same function as the real-time surface, at every hit of every path. A project's own `gpu` materials ([graphics](graphics.md)) run there too, so an animated or patterned material looks the same in a mirror as in front of the camera. Decals that a game sticks to an actor, to one of its bones or into its own space sit where the real-time picture has them.
- **Metal.** A material whose shading says `conductor` scatters nothing, as in the game. Another metal keeps the 30 percent of matte light that the real-time renderer gives it.
- **Lobes.** GGX reflection with the energy that rough metal loses between its facets, anisotropy, clear coat, sheen, cloth, corneas, hair, and light through thin leaves.
- **Cut-outs.** Masks, leaf cards and blended surfaces, for shadows too.
- **Glass.** Closed models refract at each face, absorb by the distance travelled and reflect totally inside. Thin sheets tint and do not bend. Glass that is only part clear scatters and glows about as in the game. What the glass holds back counts once for each pane, for the view and for shadows alike: 28 percent opaque lets 72 percent through, less what the faces reflect. A pane may be one sheet, a closed slab, or two faces whose edges a frame has swallowed. Its two faces belong together when the far one lies behind the near one within a quarter of the pane's size. The game counts each face it draws.
- **What casts no shadow.** An object or a lamp that casts none in the game casts none here, and neither does a material with `castsShadow: false`. Only glass is treated otherwise: many scenes mark it that way because a shadow map used to turn its colour into grey, but a traced ray goes through it and takes its colour. Glass therefore keeps its coloured shadow in spite of the material's mark, while in the game it then has none. To take it away too, set `castsShadow: false` on the object.
- **Skin.** Light spreads under the surface by the skin's own three widths.
- **Light.** The sun with its disc, the sky, glowing surfaces, and every lamp: points and spots with the real-time falloff, beam and profile, rectangles, tubes and spheres as shapes with soft shadows.
- **Air.** Placed fog volumes scatter light more than once. Even fog, its shafts of sun and the glow around lamps match the real-time air, each lamp with its own `scattering`.
- **Smoke, fire and liquids.** The [detailed](../plugins/fluids/DETAIL.md) smoke and fire of the fluids plugin scatter light more than once, shade what is behind them, and show in mirrors and through glass. Its detailed water and mud refract at their surface, lose light by the distance travelled in them, and carry their foam and loose drops. Where a fire has a radiator, that lamp lights the matte surfaces round it and the flames themselves show only to the eye and in sharp reflections, so no light counts twice. Another plugin can [give its own volumes](#volumes-of-a-plugin).
- **After the light.** Exposure, grade, bloom, installed post passes and the interface are the real-time renderer's own, laid on the traced picture. Screen-space occlusion, reflections and temporal smoothing are not used.
- **Film.** Depth of field through a round lens and motion blur over the shutter are traced, not filtered.

## What it does not draw

`notTraced` names these when a frame has them:

- Volumetric clouds: their shadows are kept and the sky shows their low-resolution image.
- Water, particles, rain, snow, ground marks, what plugins draw except detailed fluids, and the first-person viewmodel: the real-time renderer lays them over the picture, so they have no reflection and no traced light.
- Distant trees of a streamed world that the real-time renderer draws as [pictures](streaming.md#distant-models) stand as models here, the nearest first, up to six million triangles. `notTraced` counts the ones past that. They are missing.
- A model with more than 16,384 triangles is drawn no finer than the picture can show: no surface moves by more than a quarter of a pixel. Skins, glass and materials that move vertices keep all their triangles. A scene that is still too large for the card gets coarser until it fits, and `notTraced` says by how many pixels edges may be off. A card that binds 4 GB at once takes 35.8 million triangles. If not even the coarsest version fits, the trace fails and names both numbers.
- The fluids plugin draws all its regions together. While a region without detail shows, or more than eight with it, the detailed ones too stay with the real-time renderer.
- A screen derivative in a project's material whose type cannot be read from its code is taken as zero. The material is named.
- Triangles with a corner that is not a finite number, with their count. No ray meets them, so what they belong to has a hole and casts less shadow. This is a fault in a model, a material that moves vertices or the engine, not a limit.

These hold in every picture:

- Under a solid surface that casts no shadow, a large lamp close by gives a few percent too little light.
- Light does not focus through glass onto other things. A shadow ray crosses it straight and tinted, so a glass casts a coloured shadow without the bright lines inside it.
- Glowing surfaces light the scene, but only paths that happen to meet them find that light. A small bright one makes much noise: put a lamp beside it.
- Baked light maps are ignored: the paths find that light themselves, so a map painted by hand to add light has no effect.
- Extra light that the real-time picture adds in screen space, such as lightning in fog or streaks around the sun, is missing.
- A camera feed on a screen shows its real-time picture.

## Compared with the real-time picture

Framing, exposure and tone come from the same frame, so the two can be laid side by side. Matte surfaces in direct light agree within a percent or two. These differ, and the traced picture is the right one:

- Light that arrives by bounces, where the real-time probes are coarse.
- Detailed smoke in the sun. The real-time picture stands in for repeated scattering with a gain on the sunlight, which makes a pale plume about a third brighter than its paths.
- Detailed liquids. The real-time picture adds the colour of the liquid by depth alone. Here it comes from scattering inside, so shallow water is clearer, and mud is a little darker because its surface holds some light back.
- Shadows of area lamps, which soften with distance here and are often harder in the real-time picture.
- Highlights of lamps seen at a shallow angle. The real-time lobe darkens them there and caps very bright ones.

Automatic exposure reads the traced picture.

`renderer.referenceFrame` in [traced meshes](mesh-tracing.md#path-traced-reference) is a separate tool. It returns numbers for tests, not pictures, and it is unchanged.

## How it works

The frame is drawn as usual once. While its draws are encoded, `path_capture.wgsl` runs the renderer's vertex functions in compute and keeps each triangle's corners in world space, and `plugins/path-tracer/src/path_tracer_scene.blood` builds one hierarchy over all of them with a binned surface area heuristic. `path_trace.wgsl` then runs one sample a pixel per dispatch. At each hit it asks one lamp, chosen by its unshadowed power, and the sun. In air it asks one lamp for each stretch of a ray, at a place drawn by the angle the lamp sees it under. Then it picks a direction from the surface's lobes. Light found both ways is weighed by the balance heuristic. Sample points come from a scrambled Sobol sequence. Rays carry a width, so textures keep the mip that the distance calls for. Paths end by Russian roulette in proportion to what they still carry.

`path_surface.wgsl` is the only file that knows materials. The path loop asks it two things: how much passes straight through a triangle, and how a surface answers light. It relies on these parts of the renderer:

- `VisualPlanner.extract` in `packages/render/src/visual_planner.blood`, which hands over the committed draws.
- `visual`, `scenery` and `character`, the vertex functions of `main.wgsl`, and their `Varying`. `plugins/path-tracer/src/path_tracer_pace.blood` turns them into plain functions by replacing exact lines, and stops with an error if a line has changed.
- `eval_surface_material` and `SurfaceState`, `coating`, `model_alpha` and `card_alpha` in `main.wgsl`.

A project's material runs in compute, where a shader has no screen derivatives. `plugins/path-tracer/src/path_tracer_slopes.blood` gives them: a material that asks for one runs at the hit and at a point one pixel beside it along each axis, and the differences answer.

It does not use the diagnostic replay or any G-buffer.

### Volumes of a plugin

A render plugin with smoke, fire or fog of its own gives the path tracer a `PathTracedPlugin`, which `plugins/path-tracer/src/path_tracer_volumes.blood` declares. It holds WGSL and the buffers, textures and samplers that this reads. The authoring player in `targets/author-worker` collects it. That host asks the fluids plugin, so another plugin needs its own lines there. The WGSL names its inputs `@group(2) @binding(0)` and up, in their order, and holds three functions that begin with the plugin's id:

```wgsl
// How many volumes there are.
fn fluids_count()->u32
// The next stretch of the ray that holds something, not before `start`: where
// it begins and ends, and the most that a metre of it takes from any colour. `most` is 0 when
// nothing is left before `range`. `step` is above 0 where something glows: how many metres
// apart to read it, about two cells of a grid.
fn fluids_next(k:u32,o:vec3f,d:vec3f,start:f32,range:f32)->TracedSpan
// Extinction a metre at a point, the share of it that scatters, what each
// colour loses besides, and light given off a metre.
// `straight` is false where a lamp of the plugin stands for its fire.
fn fluids_at(k:u32,p:vec3f,straight:bool)->TracedPoint
```

- `most` must hold everywhere in its stretch, for extinction and absorption together. Too low a bound gives wrong light without a warning. Too high a bound only costs time.
- Glow counts only in a stretch with a `step`. There the glow and the absorption are read once in every step along the whole stretch, so a thin flame has little noise. Give what a flame's soot swallows as absorption and only what scatters as extinction, or the soot ends paths by chance and the flame gets grainy. The mean is right at any step.
- A stretch can be a whole box, or one brick of a sparse grid whose table holds a bound for each brick. Volumes may overlap.
- Everything else the WGSL declares is renamed, so it cannot meet a name of the renderer.
- The surfaces of a liquid or another clear solid go into `meshes`: closed triangles in world space with an index of refraction, a roughness and the share that foam covers. `TraceTriangleGpu` in `plugins/fluids/src/render.blood` says how. What light loses inside belongs to a volume of the same plugin.
- What the plugin returns takes the place of all it draws in that frame. `left_out` names what is still missing, for `notTraced`. A plugin that returns nothing is drawn over the picture and named there.

**Bindings.** The path tracer reads up to 8 storage buffers, 10 textures and 4 samplers of its own with every extra of a project in use. Eight storage buffers are what every device grants, so a plugin's come on top of that. The authoring player asks its device for all it has. Where that is not enough for a plugin's buffers, the plugin is drawn over the picture and named in `notTraced`. Put everything into one storage buffer: the fluids plugin needs one, with two textures and one sampler. Surfaces take none, because they join the triangles of the scene.

`plugins/fluids/src/trace.blood` is an example. Before each picture it finds the bound of every brick on the graphics card.

## What it costs a game

Nothing. No game has it: not the web player, not the native player that ships, and not what `pe build --custom` makes. It is the plugin `plugins/path-tracer`, and only the authoring player in `targets/author-worker` links it. Leaving it out takes 208 KB from the smallest web player, 67 KB compressed.

Three checks hold that. `scripts/wasm.sh`, `scripts/native.sh` and `pe build --custom --compile` each search the finished file for a line of the path tracer's shader and fail if it is there, and `export.native` refuses to pack an authoring player. They hold it for every tool of the authoring player: a tool puts the line `// pe-authoring-only: NAME` into its shaders, and the checks look for that too.

The tests of the plugin put the path tracer together from the renderer's own `main.wgsl`, so a change there that no longer fits fails them:

```sh
./scripts/with-env venom test --release plugins/path-tracer/src/path_tracer_tests.blood
```

## Time

Tracing at 960 by 540 with 8 bounces, on an Apple M2 Max that other work shared:

| Scene | Triangles | Samples | Tracing | First shader |
| --- | --- | --- | --- | --- |
| Seven balls of different materials on a shelf | 90,000 | 256 | 13 s | 15 s |
| Station with eleven lamps and mist | 80,000 | 512 | 55 s | 11 s |
| Court with trees and a street | 340,000 | 256 | 58 s | 9 s |
| Valley with a character, trees and mist | 1,840,000 | 256 | 109 s | the same shader |

The filter adds 0.1 s, and 2.4 s at 4K. In a film it runs for each moment of the shutter. Film frames of a small room with a moving ball, eight moments and depth of field, whole time and the player's peak memory:

| Frame | Samples | `denoise` | Time | Memory |
| --- | --- | --- | --- | --- |
| 480 by 270 | 64 | no | 1.7 s | 0.3 GB |
| 2560 by 1440 | 64 | yes | 21 s | 0.9 GB |
| 3840 by 2160 | 64 | yes | 47 s | 1.6 GB |

The first picture of a project waits for its shader, which holds every material of the project. The system keeps compiled shaders, so later starts do not. The preview worker keeps them too while it stays open. On Windows with Direct3D 12 and an RTX 4090 Laptop GPU, the first start with a new material took 11 s for this and the next one 0.2 s.

## Checks

```sh
python3 tests/e2e/path_tracer.py
python3 tests/e2e/path_tracer.py --only room noise
python3 tests/e2e/path_tracer_film.py
python3 tests/e2e/surface_views.py
python3 tests/e2e/path_tracer_world.py
python3 tests/e2e/path_tracer_smoke.py
```

The first holds pictures against answers known without them: a room of one brightness in which nothing may show, the falloff of a lamp, the edge of a panel's shadow, the light through a pane, metal and part-clear glass beside the real-time picture, which things cast a shadow and what colour glass gives it, what a ball of glass and a mirror show, a skinned pose, and the controls. Bounced light in a coloured room is held against `tests/fixtures/path_tracer_reference.mjs`, a small solver that shares no code with the engine: eleven spots agree within 3 percent, most within 1. The second line runs that and the fall of the noise in under a minute. The third checks film: repeatable frames, moving things, stopping and going on, and a player that ends in the middle of a frame. `surface_views.py` reads every pass of a mesh with a fault of each kind, from both renderers. `path_tracer_world.py` holds a streamed world against the real-time picture. The light of its ground agrees within 4 percent on open meadows, in five bands from the horizon to the foot of the picture, and within 10 percent between trees. `path_tracer_smoke.py` does the same for detailed smoke and looks for the light of a campfire and the surface of water. The path tracer's own tests hold an even box of smoke, one of uneven fire, a slab and a thin rod of one liquid and the shade of smoke against their exact answers, and those of the fluids plugin check its bounds and that its liquids are closed and hold their volume.

## Papers

- Veach 1997, Robust Monte Carlo Methods for Light Transport Simulation: multiple importance sampling and Russian roulette.
- Möller and Trumbore 1997, Fast, Minimum Storage Ray/Triangle Intersection. Wald 2007, On Fast Construction of SAH-based Bounding Volume Hierarchies.
- Heitz 2018, Sampling the GGX Distribution of Visible Normals. Turquin 2019, Practical Multiple Scattering Compensation for Microfacet Models.
- Burley 2020, Practical Hash-based Owen Scrambling.
- Hanika 2021, Hacking the Shadow Terminator.
- Christensen and Burley 2015, Approximate Reflectance Profiles for Efficient Subsurface Scattering. King, Kulla, Conty and Fajardo 2013, BSSRDF Importance Sampling.
- Rousselle, Knaus and Zwicker 2012, Adaptive Rendering with Non-local Means Filtering.
- Kulla and Fajardo 2012, Importance Sampling Techniques for Path Tracing in Participating Media.
- Woodcock, Murphy, Hemmings and Longworth 1965, Techniques used in the GEM code. Novák, Selle and Jarosz 2014, Residual Ratio Tracking for Estimating Attenuation in Participating Media.
