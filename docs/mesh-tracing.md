# Traced meshes for indirect light and reflections

On the standard profile the renderer traces rays against the triangles of a level's opaque rigid geometry, in a compute-friendly two-level hierarchy that runs on the WebGPU baseline (and through hardware ray queries on Windows and Linux where the adapter offers `EXPERIMENTAL_RAY_QUERY`). Three consumers use it: the irradiance probe update, whose rays stop at real surfaces and take their colour; glossy reflections, which find off-screen and hidden geometry where they used to fall back to the 18 × 18 box reflection probes or the sky; and lamp shadows that fall back to proxies, which see through hollow meshes. Static placements, static physics bodies, and moving rigid opaque props/bodies all share each model's resident BLAS triangle tree, updating moving placements via fast per-frame TLAS-only refit. Skinned and deforming meshes, foliage, blended and cut-out surfaces keep their box proxies, and the compact profile uses only box proxies.

## Only where it is wanted

The traced scene takes memory on the card and beside it, and time to build, so a renderer has it only if it opens with `traces`, which is on by default. A player opens without it when the graphics settings leave reflections on `low` or `medium`. Asking for `high` or `auto` reflections later opens the renderer anew, as another quality does. A renderer without the scene has no targets for the pass for glossy surfaces either, ignores `shading.meshTracing`, and its probe rays meet the box proxies of everything, as on the compact profile.

## Switch it off for one draw

```js
r.draw(game, JSON.stringify({eye, target, fov, shading: {meshTracing: false}}))
```

`shading: {glossyPass: false}` keeps the traced scene and only switches off the [pass for glossy surfaces](#a-pass-for-glossy-surfaces).

As with the other [lighting depth](lighting-depth.md) features, the member can only remove work: the compact profile cannot be asked to trace, and neither can a renderer that opened without the scene. `renderer.report().shading.meshTracing` holds:

| Field | Meaning |
| --- | --- |
| `requested` | The profile and the draw allow tracing. |
| `enabled` | The last draw traced meshes: tracing was requested and the level holds traced rows. |
| `probeVisits`, `reflectionReachM`, `reflectionRoughness`, `reflectionVisits`, `lampVisits` | The profile values in the settings table below. |
| `scene` | What the level holds: `instances`, `dynamicInstances`, `models`, `triangles`, `texturedTriangles`, `tlasRefits`, `rows`, `capacityRows`, `bytes`, `buildMs`, `cookedTrees` (model trees fitted from a plan in the package), `coveredScenery`, `refusedTriangles` and `rowBudget`. `unavailable` says why there is nothing to trace. |
| `glossyPass` | `enabled` by the profile and the draw, `fromRoughness`, whether the last frame has `drawn` it, the `targetBytes` it holds, and whether its rays are `rayQueries`. |
| `timing` | `indirectMs` of the indirect pass, which holds every probe and box reflection update, and `forwardMs` of the forward pass, which holds the traced reflections, with the frame they were measured on. Neither is the tracing alone: compare a draw with `meshTracing: false`. |

## Design

Three representations were considered for the WebGPU baseline.

**Mesh signed distance fields.** Each mesh gets a distance volume at cook time and a global field merges them near the camera. Cone and sphere tracing are cheap and give soft visibility. Against it: a wall thinner than a voxel disappears, which is the leak this work set out to remove; colour needs a separate surface cache, a second large system; per-mesh volumes need 3D textures, and the forward shader already sits near the portable limit of 16 sampled textures per stage; and a distance field cannot give a mirror reflection a sharp edge.

**A triangle hierarchy traced in compute.** Exact hits on the actual surfaces, a colour per triangle, and nothing but storage buffers. Each ray pays for a divergent walk of the tree. Memory grows with triangles, at about 1.8 rows of 48 bytes per triangle in the scenes measured below.

**A hybrid**, distance fields for long diffuse rays and triangles for short rays and mirrors, is the best quality for the cost at scale but needs both systems built, stored and kept in step.

The renderer uses the **triangle hierarchy**. It matches the existing box hierarchy closely enough to reuse its storage: the probe pass already binds seven of the eight storage buffers a WebGPU stage may use, and the traced rows share the 48-byte layout of the box rows, so they sit in the same buffer after the box rows and add no binding. Hollow and concave shapes, which the box proxies fill in, come out right, and reflections can show sharp outlines.

The hierarchy has two levels. Each model has one triangle tree in model space, built with a binned surface area heuristic (12 bins on each axis, at most 4 triangles per leaf). One instance tree in world space places the models. Both trees are stackless and depth first: each node holds the row after its subtree, so a ray that misses a node jumps ahead and a ray that enters it reads on. An instance leaf holds the inverse of its world matrix, its tint, emission, model and the source tag; a ray is moved into model space once per instance. Triangle rows hold one corner, two edges, the colour, emission and whether the triangle is single- or two-sided. A model whose welded triangles close a volume is single-sided, so a ray from inside it knows it is inside; open surfaces are two-sided. Each connected part of a mesh is judged on its own (`solids` in `crates/art/src/trace.rs`). A part that is open only at its foot counts as solid too, such as a wall without an underside on a floor: all its free edges lie at its lowest point, the opening is at most a quarter of its surface, and it is no more than about 1 m thick. A house without a floor is open at the foot as well, but it is a room and stays two-sided. A piece of [mesh terrain](terrain.md) is a sheet, but there is solid ground below it, so it counts as solid. Models of the same kind share a tree: every plain box shape of a level, whatever its size or colour, is one tree placed many times.

### Native ray queries

wgpu 31 exposes hardware ray queries as `Features::EXPERIMENTAL_RAY_QUERY`, native only and marked experimental. Its back ends turn it on for Vulkan, for Direct3D 12 at ray tracing tier 1.1 with shader model 6.5, and for Metal devices that support ray tracing. Where the adapter offers it, the desktop player requests it, except [on a Mac](#ray-queries-on-a-mac) (accepting wgpu's experimental-features token) and traces both the probe update pass (`probes.wgsl`) **and** the forward pass's glossy reflections and proxy lamp shadow rays (`main.wgsl`) through `crates/render/src/ray_query.rs` and `shaders/trace_native.wgsl`:

- Each traced model becomes one resident bottom-level structure (BLAS) of its triangles in model space, and active placements pack densely into the top-level structure (TLAS) so `hit.instance_index` indexes `traced_rows[0..active_count]` 1-to-1.
- A second buffer (`traced_rows`) holds one row per dense active placement slot with its tint and emission, followed by every model's triangle rows in geometry order. Each instance's custom data is the row of its model's first triangle, so a hit reads the same row the walk would.
- When moving rigid instances move, hide, show, or re-tint, `Scene::update_instances` updates only the TLAS and dense instance rows without rebuilding any static model BLAS (`blasBuilds` stays fixed while `tlasRefits` increments). When coarse diffuse textures enrich traced triangle albedos, `Scene::update_triangle_rows` updates only the packed triangle colour words in place with zero BLAS/TLAS rebuild.
- The linker renames the walk to `mesh_trace_walk` and adds a `mesh_trace` that takes the same arguments and keeps its rules. A shadow ray weighs each candidate and passes the back faces of closed models; any other ray takes the nearest hit, with the normal turned to face the ray and the triangle's colour times the placement's tint.
- Both the structures and the buffer are sized for the rows the level loaded with, so replacing models rebuilds them in place without new bindings. Acceleration-structure builds/refits submit cleanly ahead of `settle_ray_queries` before both probes and forward passes run.

The browser WebAssembly build and the compact profile stay strictly on the portable `trace_walk.wgsl` software walk. `PSYCHOENGINE_RAY_QUERY=off` keeps the walk everywhere, for comparison. `renderer.report().shading.meshTracing.rayQueries` reports `models`, `instances`, `triangles`, `bytes`, `blasBuilds`, `tlasRefits`, and `reason`; it is `null` on the walk. `device.rayQueries` says whether hardware ray queries are active, and `device.rayQueryPath.stages` lists which stages use them (`["probes", "reflections", "lampShadows"]`, `["probes"]` on Metal when asked for or if an adapter rejects fragment-stage ray queries while accepting compute, or `[]` on the walk).

### Ray queries on a Mac

On Metal the player passes ray queries over and takes the walk everywhere, because they cost memory and hardly any time is won:

- The probe update with ray queries takes 0.7 GB more memory for the whole program, in small scenes on an M3 Max with macOS 27. Since most probes [rest](bounce-light.md#rest-and-wake), it was 0.02 to 0.03 ms slower there, and 0.04 to 0.24 ms faster in a large game. See [the measurements](#measurements).
- For a fragment pipeline that holds a ray query the driver sets aside 1.4 to 1.5 GB, even for one triangle and whatever the size of the picture. The forward pass was also slower in every scene measured.

None of this memory appears in Metal's own count of the device's memory. `PSYCHOENGINE_RAY_QUERY=on` traces the probes in hardware on a Mac, and `forward` the forward pass as well, for comparison. Vulkan and Direct3D 12 trace both and have not been measured.

A device that cannot trace in hardware takes the walk for the session instead of failing. For example, wgpu can offer the feature on an adapter whose device request then fails.
- If the device request with ray queries fails, the player requests the device again without them, as `PSYCHOENGINE_RAY_QUERY=off` would.
- If the probe pipeline with ray queries fails to compile, the player builds the walk's pipeline on the same device. If only the forward fragment pipelines fail to compile with ray queries, probes keep hardware ray queries while forward falls back to the walk inside an error scope.
- If creating or building the acceleration structures fails, the player drops them and rebuilds both probe and forward pipelines and their bindings without ray queries before encoding the frame, so no unbuilt TLAS is ever bound.

The player catches these failures in error scopes, so none of them reaches `errors`. `device.rayQueryPath` in the report and in the desktop player's telemetry says which path is in use and why:

| `state` | `path` | When |
|---|---|---|
| `in use` | `ray queries` | The adapter offers ray queries and the probe rays use them. |
| `not offered` | `walk` | The adapter does not offer them. |
| `passed over` | `walk` | The adapter offers them, but the walk is the better choice there, as on a Mac. |
| `switched off` | `walk` | `PSYCHOENGINE_RAY_QUERY=off`. |
| `device creation failed` | `walk` | The request with ray queries failed. |
| `pipeline failed` | `walk` | The probe pipeline with ray queries failed. |
| `build failed` | `walk` | The acceleration structures failed. |

Each entry also has `offered`, whether the adapter offers ray queries, and a `reason` holding wgpu's error, the switch for `switched off`, or why they were `passed over`. For tests, `PSYCHOENGINE_RAY_QUERY=fail-device`, `fail-pipeline` or `fail-build` makes that step fail on purpose: the device request asks for a texture limit no adapter meets, the pipeline gets a type error, or the build reads past the end of its vertices.

### Ray queries on Windows

On Vulkan and Direct3D 12 the player uses ray queries for the probes and the forward pass. Measured on an RTX 4090 Laptop with Windows 11, that is the better default on both:

- The probe update is faster in every scene, by 0.03 to 0.25 ms a frame on Vulkan and by up to 0.12 ms on Direct3D 12.
- Where many surfaces reflect, a frame is 3.6 ms shorter on Vulkan and 1.6 ms on Direct3D 12 (the showcase).
- Where hardly any do, it is up to 0.25 ms longer, mainly because a shader that holds a ray query is slower even when it traces nothing. This costs 0 to 0.35 ms in the forward pass at 1440p, and in the glass of the showcase 0.5 ms on Vulkan and 0.9 ms on Direct3D 12.
- They take up to 45 MiB more of the card's memory, not the gigabytes they take on a Mac.
- On Direct3D 12 the first frame of the courtyard comes about 0.9 s later. On Vulkan it does not.

See [the measurements](#measurements).

## What is traced

The trees hold the resident coarse geometry of the level, gathered when it loads. The shape of each model's tree comes cooked in the package (see [cooked tree shapes](#cooked-tree-shapes)); the builder in `crates/art/src/trace.rs` builds any tree the package does not describe.

- **Model parts** whose entity is visible (or directly controller-driven so it may show at run time), with probe lighting on, no skin, no deformation and full opacity — including static placements, static physics bodies (`BodyKind::Static`), and moving rigid props/bodies (`Driver`, `Dynamic`, `Kinematic`). Within such a part, a piece is traced unless it is skinned, morphed, a hair tress, wind-swaying, blended, cut out or transmissive. A model with nodes is one tree in one placement while all its nodes are at rest, so a ray that crosses a house does not walk a tree for each beam. The planner compares every node with its rest pose in each frame. In the frame in which one leaves it, this tree steps aside. The pieces of all nodes that no clip of the model moves then share a second tree, and those of any other node have a tree and a placement of their own that follow it: the door of a house swings and its walls stay. A game can also pose a node by name that no clip moves. Then the second tree steps aside as well, for spare trees of one node each. Only a model with a controller has these. The tree of the whole model and the spare ones take what room the others leave in the budget. Without the first, the parts are placed one by one at all times. Without the spare ones, the pieces go back to their boxes while they are needed. Forty detailed cottages with shut doors cost 3.8 ms a frame more than with boxes, at 1920 × 1080 on a busy M2 Max. The same cottages without nodes cost as much, within 0.25 ms. With all forty doors in motion it is 5.3 ms. Twenty machines of 60 nodes each made no difference that could be told, at rest or in motion. `sectionMask` hides pieces the same way: a tree is traced while all its pieces show. Imported pieces initially take their vertex colour times their material colour and cooked texture average, and textured primitives/models also keep per-triangle UV/material metadata (`TriangleSurface`) so `SurfaceAlbedoCache` enriches individual traced triangles by sampling coarse diffuse/emissive maps (`MAT1`/`MLV1`, downsampled to at most 32 × 32 linear RGB) across each triangle's UV footprint as materials stream in, alongside a CPU `Mesh::update_surface_radiance` hook. Emission follows the part and presented state.
- **Scenery** from the base page, when every triangle of an entity is in a solid material class. Instanced and moving scenery stays out.

A piece drawn by a material program with `blend: "translucent"` neither stops bounced light nor returns any: it is not traced and has no box proxy, unless it glows. Its opacity is known only per pixel, and its vertices may carry masks rather than colours. A box proxy has the mean vertex colour of its piece, over the surface and in linear light, times the colours that a traced triangle also takes.

The box proxies of a traced piece stay in the box hierarchy, marked by a flag in the sign of their emission whenever the part's traced instance is active. Probe rays and lamp shadows skip covered proxies; if a moving rigid prop fades semi-transparent, hides, or masks out a traced section via `sectionMask`, its TLAS instance deactivates and its box proxies automatically unmask so proxy lighting takes over without stale occlusion. The compact profile still reads box proxies, and probe relocation reads them with the check described under indirect light.

A skinned piece has one box for each of its main bones, around the triangles that move with that bone, or one box around it all when the boxes run short. Such a box reaches well past the surface in it, and the hull of a large machine can fill one 8 m high and 16 m long. A probe in it therefore stays where it is, and its rays start on the outside of the box: they meet other boxes, the ground and the sky, as the [path-traced reference](#path-traced-reference) does. Rays from elsewhere still stop at the box, so the model shades and tints what is around it. A light that the model carries is left out for the probes in its own boxes, because its plates usually hide it from them. A negative red in the box's colour marks these boxes and says which belong together (`BoxProxy::envelope`).

| | Compact | Standard | Film |
| --- | --- | --- | --- |
| Traced rows | none | up to 1,572,864 for model parts and 262,144 for scenery | as standard |
| Triangles in one model | | 524,288 | 524,288 |
| Steps of one probe ray | | 4,096 | 8,192 |
| Reflection reach | | 48 m | 96 m |
| Reflection roughness | | full to 0.2, none from 0.42 | full to 0.22, none from 0.45 |
| Steps of one reflection ray | | 1,024 | 4,096 |
| Steps of one lamp shadow ray | | 128 | 512 |

A step is one node or one triangle test. A ray that runs out keeps its nearest hit so far. A model that does not fit keeps its box proxies whole, and the report counts its triangles in `refusedTriangles`. The buffer holds 81,920 box rows and the level's traced rows, at most 87.8 MiB. It is only as large as the level needs.

### Boxes that stand in for a model

Compact traces no triangles. Its rays, and those of Standard for what is not traced, meet boxes that the cooker lays around each piece of a model, 24 at most (`crates/art/src/visual/proxy.rs`):

- A grid of 16 cells along the longest side finds where the surface is, or one of 8 when the mesh fills more than 640 cells. Each cell shrinks to the surface in it. Triangles that face up or down, to one side or to the other have cells of their own, so a floor and the wall beside it do not become one block.
- Cells are then joined in pairs, always the two whose common box adds the least. That goes on until 24 are left, and after that only while a join costs next to nothing. A wall stays as thin as it is, and a door or a window stays open.
- [Mesh terrain](terrain.md) is solid for 1.5 m below its surface. A box may bury as little of the ground as possible and pays for what it covers that is no ground, so the mouth of a cave and a room under a hole stay open.
- Where a column of that ground is one surface, up to a grade of about 70 degrees, its boxes follow the slope. The sides stay upright and on the grid, so neighbours meet without a gap, and only the top and bottom slant (`slopes` of the piece, how far each box rises along x and z). Joins count how far the ground is off the plane through it instead of the steps. The top of a box lies one standard deviation above the middle of the ground there. At the highest point it would bury most of that ground, which then gets too little light. Ground that rises less than 10 cm over a box stays level. Rays read a slanted box like one of a turned model, by its planes.
- These boxes are marked as ground. A box has no inner side, so without the mark a probe below the ground counted as one in the dark. Rays that meet a marked box from below tell it that it is [buried](bounce-light.md#light-stays-behind-walls). The underside of a table or a roof stays what it is.
- Ground whose triangles are traced keeps one box a piece, since no ray would read the others. That leaves 273 boxes in highland on Standard and takes a frame of the processor from 2.4 to 1.4 ms.

The boxes used to come from a grid of 6 cells, 10.7 m each in a piece of ground of 64 m. A wall of 0.35 m became 1.3 m thick, and a room 8 m wide in the ground was solid. Bounce light against the [path-traced reference](#path-traced-reference) with the same boxes, Compact, 600 frames after a cut, as measured when the boxes changed:

| View | Before | Now |
| --- | --- | --- |
| Room with walls 0.35 m thick, sunk into plain ground | +49%, 55% | 0%, 11% |
| The same room in mesh terrain | −81%, 81% | +5%, 12% |
| Mesh terrain around it | −15%, 38% | +11%, 26% |
| Valley of mesh terrain | −19%, 41% | −11%, 38% |
| Meadow of mesh terrain | +5%, 33% | +26%, 33% |

The first number is the difference of the mean, the second the error per pixel, of which 9 to 12 percent is the reference's own noise. The meadow was brighter on average because dark patches were gone that hid a surplus on open ground, which has [since been mended](bounce-light.md#light-from-the-horizon). Highland, a square kilometre of ground, has 5,984 boxes instead of 2,554. Its light update on the graphics card takes 0.120 ms instead of 0.102. Cooking the boxes of its 256 pieces takes 0.9 s of an export of two minutes.

That was before the boxes of ground followed its slope and were marked as ground. On rolling hills of 384 m, made for a test, Compact's bounce light compares with the true surface like this, 400 frames after a cut (mean, error per pixel, 3 percent of it noise):

| View | Level boxes | Slanted | Slanted and marked | Standard |
| --- | --- | --- | --- | --- |
| Valley | −31%, 34% | −9%, 10% | −8%, 9% | −5%, 7% |
| Slope | −21%, 29% | −11%, 12% | −10%, 11% | −14%, 15% |
| Hilltop | −20%, 23% | −14%, 16% | −8%, 11% | −9%, 13% |
| Hillside | −30%, 32% | −6%, 8% | −5%, 6% | −1%, 6% |
| Farther away | −15%, 22% | −1%, 8% | +1%, 8% | −1%, 9% |
| High above the valley | | −8%, 14% | +2%, 12% | −2%, 13% |
| High above the slope | | −12%, 16% | −2%, 12% | −5%, 14% |

From high up, where the focus is far above the ground, only the wide probes reach it, and many of those are buried. Compare with the reference of Standard. That of Compact meets the same boxes, so it shows their steps too.

In highland, 600 frames after a cut:

| View | Level boxes | Slanted | Slanted and marked | The same, met up to 400 m away | Standard |
| --- | --- | --- | --- | --- | --- |
| Valley, from high up | −37%, 42% | −35%, 40% | +10%, 13% | −2%, 7% | +4%, 7% |
| Meadow | −2%, 12% | −1%, 11% | +5%, 7% | −3%, 6% | +2%, 5% |
| Ground around a sunken room | −4%, 15% | +4%, 13% | +8%, 12% | +1%, 10% | +6%, 12% |
| In that room | +3%, 7% | +6%, 9% | +6%, 9% | +4%, 8% | +3%, 7% |

Rays used to look for all boxes only up to 80 m away, so hills beyond that shone like the sky. Now they look for those of the ground up to 400 m. Each branch of the tree of boxes says whether it holds any, so a ray skips the others past 80 m. In a made-up world of hills, 800 m wide, a ray visits 11 percent more branches and boxes for that. In one without mesh terrain it visits as many as before.

The boxes are part of the cooked model. A game exported earlier plays as before and keeps its old boxes until it is exported again.

### Large models are coarser for rays

A model without [clusters](clustered-geometry.md) is resident as it is drawn, so a ground of 370,000 triangles would put as many into the traced scene, and a few of them leave no room for anything else. When the models of a project don't fit, or one has more triangles than a tree takes, the cooker (`crates/art/src/trace/cook/coarse.rs`) adds simplified triangles that only rays see:

- All models that rays can meet count, also those that start hidden and have a driver or a body of their own, since a level can show them later.
- They share one bound on how far the surface may move, the smallest of thirteen steps from 2 mm to 128 mm with which everything fits. No model moves by more than 0.4 percent of its size. The room left over goes to finer versions, smallest models first, and most small models end up as they are drawn.
- Open borders stay, so pieces that meet still meet. A piece that is closed as drawn counts as closed.
- A model that still has more than 524,288 triangles is thinned to 65,536 on a grid, also at load when its package was cooked before this.
- The triangles use the vertices of the drawn model and lie at the end of the base page (`Stream::traced`). They are not uploaded for drawing.

In a forest game the 61 models that rays can meet have 2.05 million triangles, 1.48 million of them in four grounds, one for each starting place. As drawn, the ground and the trees of one place filled the scene. The other places had no traced ground, so the shaded forest floor there was black. Now 29 models are coarser, the grounds by up to 32 mm, and everything fits in 73 MB of rows:

- In six views of the forest and its cabins, the picture is 46 to 62 dB (PSNR) from one that traces every model as it is drawn.
- Where no ground was traced before, the probe update takes 2.7 instead of 1.7 ms, on a busy M3 Max. In the place whose ground was traced, it takes 2.5 instead of 2.3 ms.
- Cooking takes 2 seconds longer, and the package grows by 14 MB, to 738 MB.

A ray that leaves a drawn surface starts 3 cm above it. With a bound of 32 mm, 0.2 to 0.4 percent of the drawn ground lies more than 3 cm under the traced one, so next to no ray meets the surface it left. At 64 mm it would be 6 percent.

A project that fits, as most do, keeps the drawn triangles, and its package doesn't change. The [reference](#path-traced-reference) traces the same rows, so it sees the coarser models too.

### Cooked tree shapes

When it compiles a package, the cooker (`crates/art/src/trace/cook.rs`) gathers the same triangles the player will trace, from the base page's coarse geometry, and plans one tree for each model and set of traced pieces, and one for the scenery. A plan records only the order of the triangles and the shape of the tree, in base64 in the scene manifest's `traced` member: 19.8 KB of text for the courtyard's 9 models and 5,100 triangles, 50.4 KB for the showcase's 25 models and 13,124 triangles. At load the player checks that a plan names each of its triangles once, then computes every node's bounds from the triangles. A plan that does not suit the triangles can only make the walk slower, never give a wrong hit. Where the package has no plan, or the plan does not fit, the player builds the tree as before, so packages cooked before plans existed still load. The instance tree is small and is still built at load.

Fitting is about ten times faster than building: 2 ms against 24 ms natively for a 60,000-triangle model. In the browser the courtyard's trees now take 0.7 to 0.9 ms at load instead of 4.7 ms, and the showcase's 1.0 to 1.2 ms instead of 7.4 ms. The cooker plans the model of every placement that rays can meet, moving ones too, without reading a shape's finish, so a glass shape gets a plan the player never uses: the showcase package holds 25 plans, and the player fits 22 trees, as many as it traces, leaving the plans of its three glass shapes unused.

### Streaming and moving placements

Traced rows are copies. The player writes them into the occluder buffer when the level loads or its models are replaced, from the coarse geometry that stays resident for the whole level; for a clustered model that is its hierarchy's root clusters, which come first in each piece's foundation, before its support spans and the coarser apex levels drawn at distance. No row points into the cluster page pool, so evicting or compacting pages cannot leave the traced trees reading stale data, and pages that stream in later do not change what is traced.

A skinned model is not traced, whether or not it keeps a cluster hierarchy: it has a rig, and its pieces carry a skin. Static physics bodies and moving rigid opaque placements (whether driven by a `Driver` or a `Dynamic`/`Kinematic` rigid body) **do** join the traced scene: they share each model's resident BLAS / triangle tree with any static copies of the same model and update only the top-level instance tree (`Mesh::refit_instances` + `ray_query::Scene::update_instances`) on frames where their transform, visibility, tint, or emission actually changes. Placements that only move keep their instance tree, whose boxes are fitted to them again. A new one is built once a placement shows or hides, or once the boxes have 30 percent more surface than at first. Unchanged frames perform zero TLAS upload; replacing models cleanly reinstalls both the software rows and hardware structures and re-applies cached coarse diffuse albedos without stale pointers.

## Indirect light

Each probe ray first walks the box hierarchy, skipping covered proxies, then the traced hierarchy, and keeps the nearer hit. Sixteen threads share each probe, each tracing every sixteenth of its rays, and the first sums them. With one thread a probe, every ray waited on its own chain of dependent node reads: in the courtyard the indirect pass took 0.8 ms with boxes alone and 2.6 ms traced. It now takes 0.2 to 0.26 ms with boxes and 0.6 to 0.66 ms traced. The box-only path gains as well. A traced hit takes the triangle's colour. Its bounce light comes from the visibility-weighted probe field at the hit, not from the nearest probe as box hits do: the nearest probe to a point inside a thin-walled room can stand outside it. With the nearest probe, the floor inside the fixture's sealed pipe read 0.0077; with the field it read 0.0023, and with [each axis tested alone](bounce-light.md#light-stays-behind-walls) 0.0015. A ray that meets the back of a closed surface returns no light and counts a fifth of its length in the probe's depth moments. A probe more than a quarter of whose rays end inside closed surfaces is marked invalid.

Every hit adds the probe field's light at its full value to the sun and lamps it receives, so later bounces keep their energy. With one bounce in both, the courtyard's room is within 1 percent of the reference; with every bounce, the later bounces add 80 percent to the first in the real-time field and 79 percent in the reference.

Probe relocation still moves a probe out of a proxy box, except out of a covered one: there it first casts one ray up through the traced meshes and moves the probe only if that ray leaves through a back face. The fixture pipe's proxy is a ring of eight boxes around a square channel; a probe inside one of those boxes, which is inside the pipe's hollow, stays where it is.

## Reflections

Surfaces of roughness 0.08 to 0.42 get their reflection from [a pass of their own](#a-pass-for-glossy-surfaces). The rest of this section holds for smoother surfaces, and for all where that pass does not run.

Opaque surfaces trace one ray along the reflected direction, spread by roughness and turned per pixel and with the temporal jitter. A hit replaces the box-projected reflection probes, lit with the sun and its shadow, lamps and the probe field. A ray that meets no model goes on [to the ground and the sky](#where-a-ray-meets-no-model). The weight fades with roughness and with the size of the reflection in the pixel: where the reflection's weight is under 4 percent in every channel nothing is traced, and it reaches full weight at 10 percent. This leaves out the head-on reflections of most dielectrics. An anisotropic lobe fades by its roughness along its stretch, so brushed metal takes its reflection from the probes ([materials](materials.md#anisotropy)). A clear coat traces its own ray, mirrored about the coat's normal without the base layer's anisotropy and weighted by the coat's Fresnel term times its weight. An eye's cornea does the same about the eyeball's smooth normal. Both reflect about 2 to 4 percent head-on, so like other dielectrics they reach the 4 percent threshold only toward grazing angles; their head-on catchlights come from lamps and the reflection probes. Glass reflects a little over 4 percent head-on, so a ray would start there and then replace a few thousandths of the probes. Glass therefore traces only where the ray replaces at least 2 percent of them, and the ray fades in up to 5 percent.

Where neither a ray nor a box probe covers the reflection, as on rough surfaces and on the compact profile, and no filtered sky dome is set, its light comes from the probe field. The field is read about the lobe's dominant direction, which leans from the mirror direction toward the normal as the lobe widens (Lagarde and de Rousiers 2014). The read uses the same taps and visibility weights as the diffuse read at the normal. The weight is the GGX lobe's directional albedo, `lobe_albedo` in `global.wgsl`. That function is a polynomial fit of the height-correlated Smith lobe that the reference integrates, within 7 percent at a reflectance of 0.04 and within 0.06 for metals. With a filtered dome, the dome's split-sum lookup supplies the weight, and the sky replaces the field where it is open.

### Where a ray meets no model

Models count within 48 m, and 96 m in films. Beyond that, and between them, a ray goes on in this order (`mirrored` and `open_light` in `trace.wgsl`):

1. **The ground** within 400 m, as the probes know it: heights a metre apart near the camera and 5 m apart around that, with the colours of its surfaces, paths and shores. It is lit like a model, so shadows show in the reflection. Grass and other plants don't.
2. **The box probes** that reach the surface. Their pictures also hold what rays don't meet.
3. **The sky** in the direction of the ray, with its clouds if they are part of the sky's light.

Plants, cloth, models past the reach and hills above the ray stand in no ray's way. So before a ray takes the sky, the shader compares the light that the probes find in its direction with what an open sky would give there. Under a tenth of that the light of the probes stays, as in a hall longer than the reach. From two fifths on the ray sees the sky.

The heights of the ground lie behind the lists of lamps in one buffer (`FLOOR_WORDS`), which every pass with lamps binds. A ray that ends on the ground no longer searches 48 m of models, so the pictures also got faster: on an M2 Max at 1080p, a lawn with polished balls went from 23.0 to 17.3 ms a frame, and a ball that fills the picture from 44.8 to 27.3 ms.

The compact profile casts no rays at models. There a smooth surface mirrors the sky and the ground in the sun or in the shade, but no models: they only stand in the way (`passes` in `trace.wgsl`). `packages/render/src/stands.blood` keeps a map of what stands on each of 128 by 128 square metres around the camera: its top and foot, the lowest floor and the highest roof. From 10 m on, squares of 4 m serve. Where the way to the ground or the sky crosses any of it, the light of the probes stays, as before. So a ball on a paved floor shows no lawn under it, and one in a hut sees the sky only through the opening. The map knows boxes, not shapes: an arch is as solid as a wall. Rigged characters, leaves and what moves are not on it. Eight rows are looked at in one frame, so that a new wall is there after 16. That takes 0.02 ms for 4,000 boxes on an M2 Max. On the same machine at 1080p, a ball that fills the picture went from 9.1 to 10.6 ms a frame, and a lawn with five balls stayed at 9 ms.

Compact in steps of 255 away from the path tracer, on the lower halves of polished balls of rising roughness on a lawn, before and after:

| Roughness | Before | After | Standard |
| --- | --- | --- | --- |
| .03 | 36 | 18 | 19 |
| .12 | 39 | 20 | 22 |
| .25 | 37 | 26 | 21 |
| .4 | 29 | 29 | 25 |

The screen-space reflection march in the composite runs as before. Where it misses, it used to blend toward a probe estimate; with traced reflections active it keeps the forward result, which already holds the traced hit.

### A pass for glossy surfaces

A ray per pixel along a narrowed cone is noisy on rough metal and makes its reflections too sharp. Where rays walk the traced scene in software, as in browsers, the forward pass of the standard profile therefore only notes the normal and roughness of such a pixel, and three compute steps at half resolution find its reflection (`glossy.rs`, `shaders/glossy.wgsl`):

1. **Trace.** Each half-resolution pixel draws one direction from the GGX lobe (visible normals, bounded so that few directions fall under the surface: Eto and Tokuyoshi 2023). The ray marches through the opaque scene on screen. Only where the screen has no sure answer does it go through the traced scene, and on to the ground and the sky.
2. **Share.** Each pixel averages 13 rays of its neighbours. A ray counts by what the pixel's own lobe would reflect from that hit, divided by the density the ray was drawn with, and only if it started on the same plane with a similar normal. Bright hits are pressed together first, so that a lamp found by one ray in many leaves no dot.
3. **Settle.** The result blends with the last frames, looked up where the surface was and where the reflected picture was; the closer of the two wins and is clipped to the neighbourhood.

A last draw puts the result in place of the sky and probe reflection that the forward pass wrote, at full resolution and before skin, glass and fog volumes. From roughness 0.3 the probes take over gradually, as before.

[Hands and what they hold](first-person.md) go through the pass a second time, after the rest of the picture, with the depth and the lens of their own pass. They use the same targets again, and keep their history where they cover the world. The march on screen is left out, since that depth holds nothing of the world, as is the ray per pixel that they had before. In a dark cabin on an M3 Max, hands and a rifle cost 3.3 ms of a frame rendered at 1280 × 720 instead of 5.5, and 5.8 instead of 7.6 at 2560 × 1440.

Every graphics card has the pass, so rough metal looks the same everywhere. One that traces the forward pass with ray queries traces this one with them too. These keep a ray per pixel: surfaces under roughness 0.08 (from there to 0.12 a growing share of 2 × 2 pixel blocks changes over, so that a roughness texture shows no edge), clear coats, glass, hair, skin, foliage and brushed metal; films, the compact profile, diagnostic views and pictures drawn into a texture; and any frame whose `gpuBudgetMiB` has no room for the targets, which take 10 bytes a pixel, 35 MiB at 1440p. The notes take 4 more bytes a pixel in the forward pass. A world with skin keeps them in the skin light instead, which only skin pixels use. With skin and virtual tiles together a sample has no room for the separated specular light that the pass replaces, so there the skin light holds that, and the notes have their 4 bytes (`Keep` in `glossy.rs`).

`glossy_tests.rs` compares a metal floor in front of a wall that is red on the left and blue on the right with the path-traced reference. Linear light beside the place where the wall changes, red on its left and blue on its right:

| Roughness | This pass | A ray per pixel | Reference |
| --- | --- | --- | --- |
| 0.1 | 0.787, 0.755 | 0.814, 0.785 | 0.789, 0.758 |
| 0.2 | 0.724, 0.698 | 0.806, 0.771 | 0.737, 0.694 |
| 0.3 | 0.693, 0.635 | 0.654, 0.590 | 0.710, 0.618 |

GPU time of a whole frame in Chromium 151 on Windows with an RTX 4090 Laptop at 2560 × 1440, standard profile, headless: a player built without the pass and one with it, medians of three alternating runs of 300 frames each (`scene-speed.mjs`). "Metal" gives the main floor a roughness of 0.3 and makes it metal.

| Scene | Forward | Compute steps of the pass | Frame | Core clock |
| --- | --- | --- | --- | --- |
| Showcase | 6.0 → 5.6 ms | 0.2 ms | 12.0 → 11.9 ms | 2,040 → 1,995 MHz |
| Showcase, metal | 6.5 → 4.3 ms | 0.8 ms | 12.3 → 11.2 ms | 2,040 → 1,965 MHz |
| Courtyard | 5.1 → 3.5 ms | 0.8 ms | 8.2 → 7.5 ms | 1,965 → 1,830 MHz |
| Courtyard, metal | 4.9 → 3.4 ms | 0.9 ms | 7.9 → 7.2 ms | 1,965 → 1,845 MHz |

The card ran at its power limit of about 135 W, so it lowers its clock when the pass runs, and the frame times contain that. The runs closest in clock, 1 to 4 percent apart, differ by 0.05, 1.3, 0.9 and 0.9 ms in the order of the table. In the showcase the gain is as small as the scatter between runs. An earlier measurement of the single steps gave the rays about two thirds of the compute time.

The desktop renderer with the software walk, measured before the third probe grid, gained 0.7 to 2.3 ms a frame, and with skin in the picture 0.8 to 2.1 ms. With ray queries in the forward pass and the walk in this one, the frame time stayed the same (−0.1 to +0.1 ms). Such cards therefore did without the pass until 24 December 2026, and rough metal reflected like a mirror there. `shading.meshTracing.glossyPass.timing` in the renderer report has the time of the three compute steps.

## Lamp shadows

A lamp with proxy shadows, the default `shadow: "proxy"`, and a mapped lamp's face that has no atlas view both trace static geometry and box proxies through `traced_proxy_visibility` in `trace_walk.wgsl`, linked with the native light sources. When triangle tracing is active for the lamp, it casts the bounded triangle shadow ray from the lamp toward the shaded point first (`lampVisits` steps: 128 on standard, 512 on film); a front-face hit immediately shadows the point without walking the box hierarchy, while back faces of closed models are passed so a lamp inside a closed housing still shines out of it. If no static triangle blocks the ray, a single loop walks the box proxy hierarchy (up to `proxyLampVisits` steps on interactive profiles: 256 on standard, 192 on compact, uncapped on film), skipping covered leaves and fully covered subtrees.

In crowded clusters of proxy-shadowed lights (more than two active proxy lights visible to the shaded surface in one 3D froxel cell), interactive Standard draws now run **two-reservoir weighted Reservoir Importance Sampling (RIS)** in `main.wgsl::lamp_light`: every active proxy light in the cell is weighted by its exact unshadowed contribution (`power × attenuation × NdotL`) using spatio-temporal blue-noise/PCG stratification, and at most two sampled candidates trace full triangle-BVH / hardware ray-query shadows with exact unbiased `1 / pdf` weighting (skipping floor-based culling on RIS picks so visibility stays unbiased). Unshadowed and shadow-mapped lights in the same cell evaluate deterministically, and diagnostic views (including `lampIrradiance`), offline film, compact, skin, and hair keep deterministic evaluation so reference comparisons stay exact. Forward shading, fog and the probe update all use this visibility. Lamps with shadow maps keep them; the maps already see the real triangles.

## Path-traced reference

`await renderer.referenceFrame(game, JSON.stringify({samples, bounces, reset}))` path traces the committed frame for ground truth. For pictures use the [path tracer](path-tracer.md). This is a diagnostic, like `diagnosticFrame`, not a way to draw: it needs a committed real-time frame at the game's tick and no film, and it returns numbers. Each call adds `samples` paths a pixel (default 16, at most 65,536); samples keep accumulating while the camera, sun, tick, size, lamp and box counts and `bounces` (default 12, at most 64) stay the same, and `reset` starts again. The result holds four `Float32Array`s of four floats a pixel, linear RGB and the standard error of the luminance, −1 where no surface is, and a JSON `report` with `samples`, `surfacePixels`, `msPerSample` and the scene counts:

| Estimate | Compare with the channel | What it is |
| --- | --- | --- |
| `probe` | `bounce` | Light arriving from every surface and the sky, without the sun and lamps directly, as cosine-weighted radiance (irradiance over π): what the probe field stands for. |
| `reflection` | `reflection` | Specular light reflected toward the eye, from the GGX lobe of the pixel's `reflectance` and `lobe` channels. The real-time channel holds what the box probes, sky and traced hits give it, before ambient occlusion. |
| `lamps` | `lampIrradiance` | Irradiance from lamps, with their shadows, before diffuse reflectance. |
| `color` | `color` | The whole radiance toward the eye. Compare under 36 a channel, where the forward diagnostic clamps it. |

The reference starts where the diagnostic raster replay of the frame starts (`diagnostics/raster.rs`): the replay draws the normal, base colour, reflectance, lobe and glow of the nearest surface, so primary visibility and materials match the real-time frame exactly. From each pixel the compute pass `shaders/reference.wgsl` follows paths through the same scene the probes trace: the floor and terrain heights, the box proxies that are not covered, rigid oriented leaves and the traced triangles, which it walks even when the draw switched tracing off. Secondary surfaces are Lambertian with the triangle's or box's colour and emission. At every vertex it samples the sun, with its cloud shadow, and one lamp chosen in proportion to its unshadowed power, and casts a shadow ray to it. Point and spot lamps use the real-time falloff and beam; rectangle, tube and sphere lamps are sampled over their area or solid angle. Rays that leave the scene take the sky. After the first bounce, Russian roulette ends paths in proportion to their throughput. The specular estimate samples visible GGX normals and weighs them with Schlick's Fresnel and the height-correlated Smith term; the diffuse uses the real-time diffuse colour, `base × (1 − 0.698 × metal)`. All sampling is unbiased, apart from the limits below.

What the reference does not model:

- Textures past the first surface: a traced hit has its triangle's colour, which is the vertex colour times the piece's average texture colour, as the probes see it. Mesh terrain keeps the weights of its materials in the vertex colours, so there it is their mean colours, mixed by those weights (`vertexLayers` of the piece).
- Objects that are not traced: skinned, moving and deforming models, foliage and anything else outside the traced set count as their box proxies, as the probes see them.
- Glass, transmission, translucency, water and cut-outs: every first surface is opaque, and the raster replay draws only the nearest surface.
- Clear coat, sheen, skin scattering, hair, anisotropy and relief at the first surface: it shades a single GGX lobe over a Lambertian base.
- Fog, the atmosphere between surfaces, clouds other than their shadow on the sun, and screen-space effects: bloom, exposure and tone mapping are left out of the numbers too.
- Lamps exactly: a lamp's window is taken at the distance from its centre, as the real-time renderer takes it; a tube is a line with its radius as a near limit; a lamp's glow is not a surface paths can hit. Shadow-mapped and proxy-shadowed lamps alike cast real shadow rays through the traced scene.
- Paths longer than `bounces`.

`tests/e2e/mesh-tracing.mjs` compares the reference with the real-time frame at every staged camera of each scene passed after the first folder, drawn traced and with box proxies, after 150 frames. Per estimate it reports, over the pixels with a surface that the `modelled` channel marks (lamp irradiance over every surface): `bias`, the summed real-time luminance over the reference's, less one; `error`, the summed absolute difference over the reference's luminance; `noise`, the reference's summed standard error over its luminance, which also sets a floor under `error`; and `within`, the share of pixels within a quarter of the reference, allowing two standard errors. The `modelled` channel leaves out the surfaces the reference does not shade as drawn: coats, glass, skin, hair, sheen, foliage, baked light and scaled reflections. Every estimate must converge to `noise` under 0.15. In every view the traced draw must stay within these limits of the reference: 5 percent for lamp irradiance, 15 percent for reflections and the whole frame, and 25 percent for probe light. In the courtyard the probe light limit is 7 percent, or 12 percent in `far_domain`. Each limit leaves a few points of margin over the measurements below.

Results on the same machine as the measurements below, at 960 × 540, standard profile, 1,024 paths a pixel, over the modelled pixels except for lamps, as bias / error in percent. A dash means no lamp lights the view:

| Scene | Camera | Probe light, traced | Probe light, boxes | Reflection, traced | Reflection, boxes | Lamps, traced | Lamps, boxes | Whole, traced | Reference noise: probe / reflection / whole |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Courtyard | `interior` | −1 / 10 | +6 / 12 | +6 / 21 | +20 / 35 | −1 / 3 | −1 / 3 | −1 / 6 | 6 / 5 / 2 |
| Courtyard | `courtyard` | +0 / 9 | −1 / 8 | −1 / 17 | −2 / 17 | −1 / 2 | −1 / 2 | −1 / 7 | 4 / 5 / 2 |
| Courtyard | `far_domain` | +8 / 10 | +9 / 11 | −7 / 21 | −6 / 25 | −1 / 2 | −2 / 3 | −2 / 6 | 3 / 3 / 1 |
| Courtyard | `contacts` | +2 / 10 | +3 / 10 | +1 / 28 | +1 / 28 | −1 / 1 | −1 / 1 | −3 / 10 | 4 / 5 / 1 |
| Showcase | `glass_ssr` | +14 / 25 | +47 / 50 | −3 / 23 | +46 / 115 | −1 / 2 | −2 / 3 | +4 / 16 | 11 / 4 / 2 |
| Showcase | `water_caustics` | +21 / 25 | +20 / 24 | +6 / 31 | +5 / 31 | — | — | +10 / 14 | 4 / 6 / 2 |
| Showcase | `volumetrics_clouds` | +7 / 14 | +6 / 14 | −10 / 24 | −11 / 25 | — | — | +11 / 22 | 4 / 6 / 3 |
| Showcase | `bokeh_dof` | −20 / 36 | −15 / 37 | −8 / 51 | +7 / 60 | +0 / 2 | +1 / 3 | −1 / 13 | 7 / 8 / 1 |
| Showcase | `motion_blur` | +11 / 14 | +10 / 14 | −8 / 39 | −7 / 40 | — | — | +2 / 26 | 3 / 6 / 2 |

Each view took 3 to 25 ms a sample, 3 to 25 seconds for 1,024 samples; rooms cost the most, since their paths live longest.

What the numbers say:

- **Lamp light and shadows** are within about 1 percent of the reference in every view that has lamps, with 1 to 3 percent error per pixel. With box proxies the bias reaches 2 percent. All of the courtyard's lamps have shadow maps, so there the comparison tests falloff, beams, area integration and the maps more than traced shadow rays.
- **Reflections** are within −10 to +6 percent overall in every view, with 17 to 51 percent error per pixel.
- **Probe light** is within −1 to +8 percent in the courtyard. In the showcase it ranges from −20 to +21 percent, and the section below explains why. With box proxies, the hollow and thin shapes in `glass_ssr` become solid boxes. Probe light there is 47 percent bright, and the reflection reads the same field and is 46 percent bright.
- **The whole frame** is within −3 to +11 percent.

### Reflections and probe light before and after

Before is the base this work started from (990c039); after is this branch. Both are measured against the same 2,048-path reference, traced, over the modelled pixels, as bias / error in percent:

| Scene | Camera | Reflection, before | Reflection, after | Probe light, before | Probe light, after | Whole, before | Whole, after |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Courtyard | `interior` | −18 / 29 | +6 / 20 | −15 / 17 | −1 / 9 | −6 / 8 | −1 / 6 |
| Courtyard | `courtyard` | −33 / 53 | −1 / 17 | −7 / 11 | +0 / 8 | −5 / 9 | −1 / 7 |
| Courtyard | `far_domain` | −5 / 33 | −7 / 21 | +5 / 9 | +8 / 10 | −3 / 5 | −2 / 5 |
| Courtyard | `contacts` | +22 / 67 | +1 / 28 | −7 / 13 | +2 / 10 | −4 / 11 | −3 / 10 |
| Showcase | `glass_ssr` | −18 / 29 | −3 / 22 | +9 / 22 | +14 / 24 | +1 / 15 | +4 / 16 |
| Showcase | `water_caustics` | +17 / 73 | +6 / 31 | +18 / 24 | +21 / 25 | +9 / 14 | +10 / 14 |
| Showcase | `volumetrics_clouds` | +51 / 86 | −10 / 24 | +0 / 13 | +7 / 14 | +11 / 20 | +11 / 21 |
| Showcase | `bokeh_dof` | +5 / 90 | −8 / 50 | −21 / 36 | −20 / 36 | +0 / 15 | −1 / 13 |
| Showcase | `motion_blur` | +56 / 93 | −8 / 39 | +9 / 14 | +11 / 14 | +7 / 24 | +2 / 26 |

**Reflections.** Before, the error came from four places. The modelled mask separates the last of them.

- **Weight.** Without a filtered dome, the reflection was weighted by Schlick's Fresnel at the view angle times one minus 0.72 × roughness. At grazing angles that is three to four times the GGX lobe's albedo, and facing the view it is about half. Most of the open views' excess came from this weight. The weight is now the lobe's albedo.
- **Light.** The reflected light was the probe field at the normal times 0.57, mixed toward the sky by the height of the mirror direction. These scenes set no sky, so that mix darkened the reflection by 16 to 49 percent. The light is now the field read along the lobe.
- **Ambient occlusion.** The compared channel is taken before the composite applies ambient occlusion. Applying the occlusion moves the comparison by about 1 percent, so it is not a cause.
- **What the reference does not model.** In `glass_ssr`, glass carries 45 percent of the colour, and the reference draws it opaque. The whole-frame comparison now leaves those pixels out.

What remains is sampling. Where the probe field alone supplies the reflection, a smooth surface reads a field that holds only first-order directions. Where traced hits or box probes cover more than half of the reflection in `glass_ssr`, it is within 2 percent of the reference, with 16 percent error per pixel. Where the probe field alone supplies it, it is 18 percent dark, with 46 percent error per pixel. Two small areas are also weak. In `bokeh_dof` the smooth gold ring reflects half the reference's light, and it carries 10 percent of that view's reflection. In `contacts`, dielectrics smoother than roughness 0.5 reflect twice the reference's light, and they carry 6 percent of that view's reflection.

**Probe light.** Probe rays used to add 0.78 of the probe field's light at each hit. Every bounce after the first therefore lost 22 percent of its energy. The loss matters most where later bounces carry most of the light, as in a closed room with bright walls. The traced probes read the visibility-weighted field and showed the full loss: the courtyard's room read 15 percent dark. Box hits read the nearest probe, which can stand on the bright side of a wall. That leak hid part of the loss, so the room read only 9 percent dark with box proxies, and it now reads 6 percent bright.

The reference and the real-time field can both be limited to one bounce: `bounces: 1` for the reference and `gi: 1` in the draw. That splits the first bounce from the later ones. Over every pixel with a surface:

| Scene | Camera | One bounce, traced | Every bounce, traced | Later bounces add: reference | Later bounces add: real time |
| --- | --- | --- | --- | --- | --- |
| Courtyard | `interior` | −1 | −1 | +79 | +80 |
| Courtyard | `courtyard` | +2 | +1 | +34 | +32 |
| Courtyard | `far_domain` | +9 | +8 | +12 | +11 |
| Courtyard | `contacts` | +5 | +3 | +40 | +38 |
| Showcase | `glass_ssr` | +14 | +14 | +20 | +20 |
| Showcase | `water_caustics` | +27 | +21 | +17 | +12 |
| Showcase | `volumetrics_clouds` | +2 | +7 | +27 | +33 |
| Showcase | `bokeh_dof` | −22 | −20 | +5 | +6 |
| Showcase | `motion_blur` | +9 | +11 | +6 | +7 |

The later bounces now add what they add in the reference, so the showcase's remaining spread is in the first bounce. Probe rays and the reference trace the same proxies and triangles, with the same colours. Two other changes were tried, and neither explains the spread:

- Tracing the sun's shadow at probe hits instead of reading the shadow map changed no view by more than half a point.
- Restoring the full directional term of the probes' first-order harmonics changed views by up to 2 points, in both directions.

What is left in the probe field itself is near-field resolution (1.22 m fine / 4.91 m coarse / 20.2 m wide [probe spacing](bounce-light.md)). To close that near-field gap on small emitters and thin walls on Standard and Film profiles without adding probe density, the renderer now adds a **short-range screen-space near-field final gather (SSGI)** pass (`ssgi_half` + slope-aware 3 × 3 depth-plane `ssgi_filter` in `screen.wgsl`, skipped at zero cost on Compact). It marches short cosine-weighted depth-buffer rays (2.8–7.5 m; 4 rays × 6 steps on Standard, 8 × 10 on Film) against the reprojected previous-frame HDR history (falling back to current opaque radiance on resets, disocclusions, or Film) with horizon, thickness, and backface rejection. Both passes filter `(coverage × mean_hit_rgb, coverage)` together and blend into the forward DDGI term via `ssgi_fade × (diffuse_tint × ssgi_rad − gi_fwd × ao × coverage)`, preserving zero bias in a uniform radiance furnace.

**The composite's screen-space reflections** now perform **clean separated specular replacement**. Opaque forward passes (`surface`, `model_surface`, `deep_surface`, `living_surface`, `hair_surface`, `coat_surface`, `vis_resolve`) pack each pixel's exact environment specular radiance (`ambient_spec × through`, HDR RGB998E6), forward DDGI diffuse (`gi × through`, HDR RGB998E6), GGX directional specular albedo (`spec_weight × through`), `diffuse_tint × through`, roughness, GI flag, and a 7-bit frame stamp into a flat 16-byte-per-pixel `array<vec4u>` storage buffer (`@group(1) @binding(3)` `indirect_out`, keeping opaque forward at 13/16 sampled textures and 0/4 storage textures; 16-byte dummy buffer on Compact). On a screen-space reflection hit, `screen.wgsl::compose_lit` subtracts the forward `env_spec` and adds `spec_weight × hit_rgb` weighted by hit confidence — preserving diffuse and direct highlights untouched and never double-adding over traced reflections. On an SSR miss, the forward traced/probe reflection stays intact (standalone `@group(0)`-only callers can still invoke `screen.wgsl::compose`). Hardware GPU timing and path-traced reference error deltas for separated specular SSR, SSGI, dynamic TLAS refit, and forward hardware ray queries have not yet been re-measured on hardware; the benchmark tables below are from the prior static-walk / probe-only baseline.

## Measurements

The fixture ran in Chrome 147 on an Apple M3 Max (40-core GPU) through WebGPU on Metal, at 960 × 540, standard profile. Each reading is a 5 × 5 pixel mean of resolved linear light, 90 frames after clearing the probes.

| Case | Traced | Box control |
| --- | --- | --- |
| Floor in the middle of an open pipe, luminance | 0.0087 | 0.0033 |
| Floor 2.8 m inside its open end | 0.0162 | 0.0087 |
| Floor in the middle of the same pipe sealed with 12 cm caps | 0.0023 | 0.0021 |
| Open ground beside the pipe | 0.414 | 0.422 |
| Red panel above the frame, reflected in a metal floor: red minus the larger of green and blue, inside its image | 2.02 | 0.146 |
| The same, 1 m outside its image, mean of both sides | 0.009 | 0.012 |
| At night, a lamp with proxy shadows on the axis 1 m outside one end of the pipe: a wall 2.4 m past the other end, lit through the edge of the hollow, mean of two spots | 0.053 | 0.0074 |
| The same wall on the axis | 0.055 | 0.051 |
| Ground beside a pipe with a lamp inside it | 0.011 | 0.0086 |
| Ground 2.5 m beyond that pipe's open end | 0.026 | 0.019 |

The box proxy of the pipe is a ring of eight boxes, a sixth of the pipe's width thick, around a square channel. The box control still leaves the pipe's inside almost black; why the open channel does not light it was not looked into. Traced, the inside is lit through the open ends and falls off away from them; sealed, it is as dark as the control. The traced reflection of the panel is about 14 times as strong as the box-probe estimate and stops at the panel's outline: the ratio of inside to outside is 221 against 12 for the control. The lamp outside the pipe throws a round patch of light on the wall; the box control throws the shape of the ring's square channel, so light that passes close to the pipe's wall is lost. A lamp inside the pipe lights the ground beside it no more than the control does, and lights the ground beyond the open end a little more, through the full width of the hollow. In the compact profile every reading is identical with and without `meshTracing`.

GPU time on the same machine at 1280 × 720, standard profile, from each scene's own camera, as traced − box control. Two runs are shown: the cost section of `tests/e2e/mesh-tracing.mjs` (median of 192 frames per variant, the variants alternating in six rounds) and ten alternating rounds of 30 frames. Chrome rounds timestamps to about 0.07 ms, and other work shared the GPU, so the box-only frame total itself moved by 0.4 ms between runs. The frame total is shorter than the sum of the passes because they overlap.

| Scene | Traced rows (bytes) | Fit at load | Indirect pass | Forward pass | Frame |
| --- | --- | --- | --- | --- | --- |
| [Courtyard benchmark](../tests/fixtures/bench-courtyard.psy), 45 instances, 5,100 triangles | 9,218 (442 KB) | 0.7–0.9 ms | 0.26 → 0.66 and 0.26 → 0.59 ms: **+0.33 to +0.39 ms** | 3.08 → 3.15 and 2.75 → 2.69 ms: **−0.07 to +0.07 ms** | 4.52 → 4.33 and 4.13 → 3.80 ms: **no increase measured** |
| [Showcase](../tests/fixtures/v030-showcase.psy), 107 instances, 8,556 triangles | 15,425 (740 KB) | 1.0–1.2 ms | 0.26 → 0.39 and 0.20 → 0.33 ms: **+0.13 ms** | 1.11 → 1.18 and 1.05 → 1.05 ms: **0 to +0.07 ms** | 4.26 → 4.13 and 3.67 → 4.00 ms: **−0.13 to +0.33 ms** |

The first version cost the courtyard +1.0 to +1.6 ms a frame: +1.5 to +1.8 ms in the indirect pass and +1.0 to +1.6 ms in the forward pass. Sharing each probe between sixteen threads took the indirect pass's traced share down to the figures above. The forward pass's share fell into the noise in the same change, though the forward pass gained work, the traced lamp shadows. Its old excess was most likely time spent overlapping the long probe pass. Before that change four other cuts were measured, each in three or more alternating rounds, and none moved a pass by more than the timestamp step: tracing only the fine probe level, lighting probe hits from the nearest probe instead of the probe field, skipping reflections whose weight is under 8 percent, and a quarter of the step limits. None was kept.

In the desktop player on the same machine, through Metal, at 1280 × 720 from each scene's opening camera, `tests/e2e/ray_queries.py` compares the probe update through native ray queries with the compute walk (`PSYCHOENGINE_RAY_QUERY=off`), alternating in four rounds. Pass times are medians of the frames each variant drew; the ranges include two earlier runs of the same comparison.

| Scene | Built | Indirect pass, walk → ray queries | Forward pass, walk → ray queries | Same image |
| --- | --- | --- | --- | --- |
| Courtyard | 9 models, 45 instances, 5,100 triangles; 553 KB of rows | 0.563 → 0.499 ms: **−0.06 to −0.10 ms**, 11 to 16 percent | 4.88 → 4.85 ms | 0.04 steps of 255 apart, two walk runs 0.003 |
| Showcase | 22 models, 107 instances, 8,556 triangles; 926 KB of rows | 0.310 → 0.301 ms: **−0.01 to −0.04 ms**, 3 to 12 percent | 4.76 → 4.71 ms | 0.01 steps apart, two walk runs 0.61 |

Those figures are from before the probes learned to rest. On 23 December the same comparison, on a Mac busy with other work, gave (medians of three alternating runs, with the range):

| Scene | Indirect pass, walk → ray queries | Memory of the whole program, walk → ray queries |
| --- | --- | --- |
| Courtyard | 0.26 (0.25 to 0.28) → 0.27 (0.27 to 0.28) ms | 1.33 (1.30 to 1.35) → 2.04 (2.03 to 2.04) GB |
| Courtyard, walking | 0.25 (0.25 to 0.25) → 0.28 (0.27 to 0.28) ms | 1.35 (1.33 to 1.35) → 2.03 (2.01 to 2.04) GB |
| Showcase | 0.21 (0.21 to 0.22) → 0.25 (0.24 to 0.25) ms | 1.26 (1.26 to 1.27) → 1.95 (1.94 to 1.96) GB |
| A forest game, two starting places | 0.52 → 0.48 ms and 0.77 → 0.53 ms | Between 6.0 and 8.9 GB from run to run either way, so no difference can be told |

The forward pass didn't differ beyond the noise, since it takes the walk either way. This is why a Mac now takes the walk for the probes too.

The figures of the first table are also from before the forward pass could trace in hardware. A later comparison on the same machine, at full scale on a high-density 1280 × 720 window with other work running, set that (`PSYCHOENGINE_RAY_QUERY=forward`) against the walk in the forward pass, two runs each in alternating order. Memory is the whole program's footprint in play.

| Scene | Forward pass, ray queries → walk | Memory, ray queries → walk |
| --- | --- | --- |
| Reflections fixture | 13.9 → 3.8 ms | 3.3 → 1.9 GB |
| Courtyard | 10.5 → 7.4 ms | 3.5 → 2.1 GB |
| Showcase | 14.9 → 9.4 ms | 3.4 → 2.0 GB |
| A forest game | 26.4 → 20.9 ms | 4.9 → 3.7 GB |

The two draw the same scene. Held to 30 frames a second, so that both had drawn equally many frames, captures of the reflections fixture and the showcase were 0.01 to 2.3 steps of 255 apart, and at most 0.4 percent of the pixels differed by more than 8 steps.

On Windows 11 with an RTX 4090 Laptop, the desktop renderer drew four scenes at 2560 × 1440 without a window. Both ways ran in one process and took turns every 96 frames for eight rounds, with an optimised build. The figures are medians of 32 frames, walk → ray queries, with the camera still, and in the large scene on Direct3D 12 with the camera moving, because the card saved power while it stood still.

| Scene, back end | Probes | Forward pass | Glossy pass, walk only | Glass | Frame | Clock and power |
| --- | --- | --- | --- | --- | --- | --- |
| Courtyard, Vulkan | 0.33 → 0.08 ms | 3.22 → 3.26 ms | 0.67 ms | none | 7.56 → 6.59 ms | 2160 → 2010 MHz, 134 → 135 W |
| Courtyard, Direct3D 12 | 0.19 → 0.08 ms | 2.96 → 3.38 ms | 0.70 ms | none | 6.87 → 6.65 ms | 2160 → 2175 MHz, 132 → 135 W |
| Showcase, Vulkan | 0.14 → 0.04 ms | 6.35 → 3.74 ms | 0.21 ms | 3.70 → 2.88 ms | 13.22 → 9.59 ms | 2205 → 2130 MHz, 134 → 134 W |
| Showcase, Direct3D 12 | 0.10 → 0.05 ms | 5.16 → 3.86 ms | 0.22 ms | 3.04 → 3.21 ms | 11.72 → 10.08 ms | 2160 → 2205 MHz, 134 → 134 W |
| Large scene, Vulkan | 0.21 → 0.04 ms | 2.02 → 2.32 ms | 0.04 ms | none | 5.38 → 5.32 ms | 2280 → 2265 MHz, 133 → 134 W |
| Large scene, Direct3D 12 | 0.16 → 0.04 ms | 2.15 → 2.21 ms | 0.04 ms | none | 5.36 → 5.27 ms | 2340 → 2340 MHz, 120 → 125 W |
| Lighting-depth fixture, Vulkan | 0.09 → 0.06 ms | 1.96 → 2.11 ms | 0.04 ms | 0.15 → 0.14 ms | 4.56 → 4.81 ms | 2085 → 2070 MHz, 133 → 132 W |
| Lighting-depth fixture, Direct3D 12 | 0.07 → 0.06 ms | 1.90 → 2.06 ms | 0.04 ms | 0.13 → 0.15 ms | 4.57 → 4.74 ms | 2205 → 2145 MHz, 136 → 134 W |

The large scene has 192 placements of 16 models with 79,616 triangles and hardly any reflections. One lamp of the fixture casts traced shadows. With every surface at roughness 1, so that only this lamp's rays are left in the forward pass, they take 0.1 ms or less either way.

Two things make the forward pass slower with ray queries in some rows:

- **It did work that the walk hands on.** At the time of these measurements, cards with ray queries had no pass for glossy surfaces. With the walk, glossy surfaces leave their reflection to the [pass for glossy surfaces](#a-pass-for-glossy-surfaces). Without that pass, the walk's forward pass takes 5.55 ms in the courtyard on Vulkan and 4.73 ms on Direct3D 12, against 3.15 and 3.36 ms with ray queries.
- **The ray query costs time before it traces.** With `shading.meshTracing: false` no ray is traced either way, and the forward pass still takes longer with the ray query in the shader. The table below has these times.

| Nothing traced, walk → ray queries | Vulkan | Direct3D 12 |
| --- | --- | --- |
| Courtyard, forward pass | 2.35 → 2.61 ms | 2.37 → 2.61 ms |
| Showcase, forward pass | 3.27 → 3.28 ms | 3.23 → 3.50 ms |
| Showcase, glass | 1.97 → 2.44 ms | 1.87 → 2.75 ms |
| Large scene, forward pass | 2.15 → 2.50 ms | 2.18 → 2.25 ms |
| Lighting-depth fixture, forward pass | 1.74 → 2.05 ms | 1.99 → 2.17 ms |

In runs of one variant a process, the renderer held 846 → 889 MiB of the card's memory in the courtyard on Vulkan and 990 → 998 MiB on Direct3D 12, 843 → 886 and 1,085 → 995 MiB in the showcase, and 1,115 → 1,160 and 1,244 → 1,252 MiB in the large scene. With the shaders cached, the first frame of the courtyard came after 2.3 to 2.4 s with the walk and 1.9 to 2.3 s with ray queries on Vulkan, and after 4.3 to 4.8 s and 5.4 to 5.6 s on Direct3D 12. In the other scenes it varied more between runs than between variants.

The hardware saves less than the traced share of the pass, which the browser measured at 0.33 to 0.39 ms in the courtyard: each probe ray still walks the box hierarchy in software first, and lights its hit with the sun's shadow, the lamps and the probe field, none of which the ray query replaces. The forward pass does not change, since its traced reflections and lamp shadows still walk. The ray-query row buffer takes 553 KB and 926 KB on top of the walk's rows, which stay in the occluder buffer for the forward pass; the acceleration structures' own memory is not reported. The compact profile, with nothing traced, builds an empty top-level structure and draws without errors.

These times are from before the probes learned to [rest](bounce-light.md#rest-and-wake). The indirect pass then traced 27,504 probe rays and 2,400 box reflection probe rays a frame on the standard profile, whichever representation was on. A still scene now takes about 1,900 probe rays; traced, each ray also walks the triangle hierarchy, and each that ends on a traced surface reads the probe field there. In the forward pass a traced reflection lights its hit with the sun and its shadow, every lamp and the probe field, and each lamp with proxy shadows casts one shadow ray. Switching traced lamp shadows off alone took about 0.07 ms off the indirect pass in the showcase and in the lighting-depth fixture, whose lamps have proxy shadows. In the forward pass the difference was within run-to-run noise. The courtyard's lamps all have shadow maps.

### Limits

- The package carries the shape of each model's tree, not its rows; the player gathers the triangles and fits the bounds at load, and builds the instance tree there.
- Skinned characters, morphed/deforming meshes, prototype instances, wind-swaying foliage, glass, cut-out and blended surfaces still keep their box proxies, so they light, reflect and shadow lamps as boxes.
- Per-triangle textured albedo enrichment samples coarse diffuse thumbnails (up to 32 × 32 linear RGB) at each triangle's UV footprint; sub-triangle high-frequency texture detail is averaged over the triangle.
- Scenery is traced only for entities whose every triangle is in a solid class, as one world-space model. Its row count is estimated before the build; if the estimate is short the scenery is not traced at all.
- Replacing models at run time traces the new set only if it fits in the rows the level loaded with. Otherwise `scene.unavailable` says so and probes use the box proxies until the level loads again. Editing a controller-less entity at run time does not rebuild the trees.
- Screen-space near-field SSGI only sees geometry present in the current depth buffer; off-screen emitters and occluded surfaces continue to come from the coarse DDGI probe field.
- A traced reflection takes one ray, or one for four pixels in the pass for glossy surfaces, and the traced hit is lit without its own specular response.
- Box hits and traced hits are separate walks on the software path, so a ray pays for both.
- Hardware ray queries are native desktop only (`EXPERIMENTAL_RAY_QUERY`); browsers keep the portable compute/fragment software walk. TLAS refit, 3D froxel RIS, and SSGI have not yet been timed on desktop/browser GPUs, nor ray queries on AMD and Intel cards or on Linux.

## Verification

```sh
cargo test --locked -p art trace
cargo test --locked -p render traced
cargo test --locked -p render glossy
cargo test --locked -p render quality
cargo test --locked -p render covered_proxies
cargo test --locked -p render shaders_share_the_probe_lanes
cargo test --locked -p render static_opaque_parts
cargo test --locked -p render --test wgsl
cargo test --locked -p render shapes_and_placements
cargo test --locked -p render ray_query_probe_shader
cargo test --locked -p render reference_shader
python3 scripts/author.py tests/fixtures/mesh-tracing.psy --out target/mesh-tracing
node tests/e2e/mesh-tracing.mjs target/mesh-tracing
```

The Rust checks build hierarchies and compare a CPU walk of the packed rows, written to match the shader, with a brute-force test of every triangle, for placed, scaled, rotated and mirrored models. They check that a cooked plan survives the manifest's text, fits only the triangles it describes and gives the same rows as a build, that a package cooked before plans existed still loads, and that the shaders' probe lanes and use bits match the Rust constants. They check the escape links of every subtree, the inside test of closed and open models, the packing of colour, emission and sides, the build time and size of a 60,000-triangle model, instance offsets after assembly, row budgets, which scenery is covered, which model parts are traced and that their proxies are flagged, that flagged proxies keep their emission, and the profile settings and overrides.

The [fixture](../tests/fixtures/mesh-tracing.psy) has five rows. A hollow pipe, 12 m long and 4 m across, lies on open ground in the sun: the traced draw must light the floor near its open end at least 1.5 times as brightly as the box control and the floor in its middle to at least 1.5 percent of the open ground, keep the open ground within 15 percent, and stay darker in the middle than near the open end. The same pipe sealed with caps must stay under 1.5 percent of the open ground inside and under half the open pipe's middle. Two more pipes stand at night with lamps whose shadows fall back to proxies. A lamp on the axis outside one end must light two spots on a wall beyond the other end, reached only through the edge of the hollow, at least 2.5 times as brightly as the box control. The wall on the axis must stay within a quarter of the control, the pipe's inside at least nine tenths of it, and the ground beside the lamp within 15 percent. A lamp inside the other pipe must light the ground beside it less than 1.5 times as brightly as the control, and the ground beyond its open end at least nine tenths as brightly. The model report must count 13 instances of 2 models and 2 cooked trees. A red emissive panel hangs above the frame over a mirror-smooth metal floor: its traced reflection must be at least 1.5 times the box-probe estimate and four times brighter inside its mirrored outline than 1 m outside it, with twice the contrast of the control, and floor away from the image must keep its light within 15 percent. The compact profile must draw every reading the same with and without `meshTracing` and report the trace unavailable. Pass more authored folders after the first to measure the traced and box draws of other scenes, as in the cost table above:

```sh
python3 scripts/author.py tests/fixtures/bench-courtyard.psy --out target/bench-courtyard
node tests/e2e/mesh-tracing.mjs target/mesh-tracing target/bench-courtyard
```

The same extra folders get the reference comparison described under [Path-traced reference](#path-traced-reference), at every camera the scene stages, with `REFERENCE_SAMPLES` paths a pixel (default 1,024), and the traced draw must stay within the limits given there. The courtyard's tighter probe limits apply to camera names the courtyard uses. Results go to `mesh-tracing.json` in the first folder, with screenshots in its `mesh-tracing-standard` and `mesh-tracing-compact` folders, and for each staged camera the tone-mapped reference and traced frame as `reference-<camera>-reference.png` and `reference-<camera>-traced.png` in the scene's folder.

The native comparison needs the desktop player beside the engine:

```sh
./scripts/build.sh && scripts/native.sh
python3 tests/e2e/ray_queries.py target/bench-courtyard target/v030-showcase
```

It exports each folder as a desktop game, plays it in a window from its opening camera with `PSYCHOENGINE_RAY_QUERY=on` and `off`, alternating in four rounds, and reads the pass timestamps the player keeps in `metrics.graphics.gpu`. Where the adapter offers ray queries, the hardware run must have built every placement and triangle the scene traces, report no errors, and draw the same image as the walk. Runs of either path settle in one of a few slightly different states, two runs of the walk in the courtyard differing by 2.4 steps of 255 on average or by 0.004, so the check pairs the closest captures, taken at the same tick: the closest hardware and walk captures must differ by less than twice the closest two walk captures plus half a step, with the share of pixels more than 8 steps apart under twice theirs plus 1 percent.

Then it plays each folder once more with each of `fail-device`, `fail-pipeline` and `fail-build`. Each run must report no errors, report `device.rayQueries` false with no structures built and `device.rayQueryPath.path` as `walk`, and draw within the same bounds of the closest walk capture. On an adapter that offers ray queries, each run must also report the failure's `state` and a `reason`. Results go to `target/ray-queries/ray-queries.json`.
