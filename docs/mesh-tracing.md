# Traced meshes for indirect light and reflections

On the standard profile the renderer traces rays against the triangles of a level's static opaque geometry, in a compute-friendly hierarchy that runs on the WebGPU baseline. Two consumers use it: the irradiance probe update, whose rays now stop at real surfaces and take their colour, and glossy reflections, which find off-screen and hidden static geometry where they used to fall back to the 18 × 18 box reflection probes or the sky. Skinned, moving and deforming meshes, foliage, blended and cut-out surfaces keep the box proxies, and the compact profile uses only box proxies.

## Switch it off for one draw

```js
r.draw(game, JSON.stringify({eye, target, fov, shading: {meshTracing: false}}))
```

As with the other [lighting depth](lighting-depth.md) features, the member can only remove work: the compact profile cannot be asked to trace. `renderer.report().shading.meshTracing` holds:

| Field | Meaning |
| --- | --- |
| `requested` | The profile and the draw allow tracing. |
| `enabled` | The last draw traced meshes: tracing was requested and the level holds traced rows. |
| `probeVisits`, `reflectionReachM`, `reflectionRoughness`, `reflectionVisits` | The profile values in the settings table below. |
| `scene` | What the level holds: `instances`, `models`, `triangles`, `rows`, `capacityRows`, `bytes`, `buildMs`, `coveredScenery`, `refusedTriangles` and `rowBudget`. `unavailable` says why there is nothing to trace. |
| `timing` | `indirectMs` of the indirect pass, which holds every probe and box reflection update, and `forwardMs` of the forward pass, which holds the traced reflections, with the frame they were measured on. Neither is the tracing alone: compare a draw with `meshTracing: false`. |

## Design

Three representations were considered for the WebGPU baseline.

**Mesh signed distance fields**, as in Lumen's software path. Each mesh gets a distance volume at cook time and a global field merges them near the camera. Cone and sphere tracing are cheap and give soft visibility. Against it: a wall thinner than a voxel disappears, which is the leak this work set out to remove; colour needs a separate surface cache, a second large system; per-mesh volumes need 3D textures, and the forward shader already sits near the portable limit of 16 sampled textures per stage; and a distance field cannot give a mirror reflection a sharp edge.

**A triangle hierarchy traced in compute.** Exact hits on the actual surfaces, a colour per triangle, and nothing but storage buffers. Each ray pays for a divergent walk of the tree. Memory grows with triangles, at about 1.8 rows of 48 bytes per triangle in the scenes measured below.

**A hybrid**, distance fields for long diffuse rays and triangles for short rays and mirrors, is the best quality for the cost at scale but needs both systems built, stored and kept in step.

The renderer uses the **triangle hierarchy**. It matches the existing box hierarchy closely enough to reuse its storage: the probe pass already binds seven of the eight storage buffers a WebGPU stage may use, and the traced rows share the 48-byte layout of the box rows, so they sit in the same buffer after the box rows and add no binding. Hollow and concave shapes, which the box proxies fill in, come out right, and reflections can show sharp outlines.

The hierarchy has two levels. Each model has one triangle tree in model space, built with a binned surface area heuristic (12 bins on each axis, at most 4 triangles per leaf). One instance tree in world space places the models. Both trees are stackless and depth first: each node holds the row after its subtree, so a ray that misses a node jumps ahead and a ray that enters it reads on. An instance leaf holds the inverse of its world matrix, its tint, emission, model and the source tag; a ray is moved into model space once per instance. Triangle rows hold one corner, two edges, the colour, emission and whether the triangle is single- or two-sided. A model whose welded triangles close a volume is single-sided, so a ray from inside it knows it is inside; open surfaces are two-sided. Models of the same kind share a tree: every plain box shape of a level, whatever its size or colour, is one tree placed many times.

### Native ray queries

wgpu 31 exposes hardware ray queries as `Features::EXPERIMENTAL_RAY_QUERY`, native only and marked experimental. Its back ends turn it on for Vulkan, for Direct3D 12 at ray tracing tier 1.1 with shader model 6.5, and for Metal devices that support ray tracing. A native build could build one bottom-level structure per model from the same triangles and one top-level structure from the same placements, and replace `mesh_trace` with `rayQueryProceed`. The WGSL would need a separate variant, since the web build cannot declare `acceleration_structure` or `ray_query`. This is not done; the compute path runs on every target.

## What is traced

The hierarchy is built when a level loads, from the resident coarse geometry, by the builder in `crates/art/src/trace.rs`. It is not yet stored in the cooked package.

- **Model parts** whose entity has no controller and is visible, with probe lighting on, no rig, no deformation and full opacity. Within such a part, a piece is traced unless it is skinned, morphed, attached to a node, a hair tress, blended, cut out or transmissive. Imported pieces take their vertex colour times their material colour and the average of their colour map, tinted by the part; shapes take the part's colour. Emission follows the part.
- **Scenery** from the base page, when every triangle of an entity is in a solid material class. Instanced and moving scenery stays out.

The box proxies of a traced piece stay in the box hierarchy, marked by a flag in the sign of their emission. Probe rays skip them. Lamp shadows that fall back to proxies and the compact profile still read them, and probe relocation reads them with the check described under indirect light.

| | Compact | Standard | Film |
| --- | --- | --- | --- |
| Traced rows | none | up to 196,608 for model parts and 65,536 for scenery | as standard |
| Triangles in one model | | 65,536 | 65,536 |
| Steps of one probe ray | | 4,096 | 8,192 |
| Reflection reach | | 48 m | 96 m |
| Reflection roughness | | full to 0.2, none from 0.42 | full to 0.22, none from 0.45 |
| Steps of one reflection ray | | 1,024 | 4,096 |

A step is one node or one triangle test. A ray that runs out keeps its nearest hit so far. A model that does not fit keeps its box proxies whole, and the report counts its triangles in `refusedTriangles`. The buffer holds 8,192 box rows and the level's traced rows, at most 12.4 MiB.

## Indirect light

Each probe ray first walks the box hierarchy, skipping covered proxies, then the traced hierarchy, and keeps the nearer hit. A traced hit takes the triangle's colour. Its bounce light comes from the visibility-weighted probe field at the hit, not from the nearest probe as box hits do: the nearest probe to a point inside a thin-walled room can stand outside it. With the nearest probe, the floor inside the fixture's sealed pipe read 0.0077; with the field it reads 0.0023, the same as the box control. A ray that meets the back of a closed surface returns no light and counts a fifth of its length in the probe's depth moments. A probe more than a quarter of whose rays end inside closed surfaces is marked invalid.

Probe relocation still moves a probe out of a proxy box, except out of a covered one: there it first casts one ray up through the traced meshes and moves the probe only if that ray leaves through a back face. The box proxy of a pipe is one solid box, but the probes inside the pipe stay where they are.

## Reflections

Opaque surfaces trace one ray along the reflected direction, spread by roughness and turned per pixel and with the temporal jitter. A hit replaces the box-projected reflection probes, lit with the sun and its shadow, lamps and the probe field; a miss keeps the box probes and the sky. The weight fades with roughness, over the last quarter of the reach, and with the size of the reflection in the pixel: where the reflection's weight is under 4 percent in every channel nothing is traced, and it reaches full weight at 10 percent. This leaves out the head-on reflections of most dielectrics. Clear coats trace their own ray.

The screen-space reflection march in the composite runs as before. Where it misses, it used to blend toward a probe estimate; with traced reflections active it keeps the forward result, which already holds the traced hit.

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

The box proxy of the pipe is a solid box, so the box control leaves its inside almost black. Traced, the inside is lit through the open ends and falls off away from them; sealed, it is as dark as the control. The traced reflection of the panel is about 14 times as strong as the box-probe estimate and stops at the panel's outline: the ratio of inside to outside is 221 against 12 for the control. In the compact profile every reading is identical with and without `meshTracing`.

GPU time on the same machine at 1280 × 720, standard profile, from each scene's own camera: the median of 192 frames per variant, the two variants alternating in six rounds of 40 frames. Two runs are shown as traced − box control. Chrome rounds timestamps to about 0.07 ms, and the GPU clock moves between runs, so the box-only times themselves differed by up to 0.5 ms from one run to the next. The frame total is shorter than the sum of the passes because they overlap.

| Scene | Traced rows (bytes) | Build | Indirect pass | Forward pass | Frame |
| --- | --- | --- | --- | --- | --- |
| [Courtyard benchmark](../tests/fixtures/bench-courtyard.psy), 45 instances, 5,100 triangles | 9,218 (442 KB) | 4.7 ms | 0.85 → 2.62 and 1.05 → 2.56 ms: **+1.5 to +1.8 ms** | 2.42 → 4.06 and 2.88 → 3.87 ms: **+1.0 to +1.6 ms** | 3.47 → 5.11 and 4.00 → 4.98 ms: **+1.0 to +1.6 ms** |
| [Showcase](../tests/fixtures/v030-showcase.psy), 107 instances, 8,556 triangles | 15,425 (740 KB) | 7.4 ms | 0.59 → 1.05 and 0.66 → 1.18 ms: **+0.5 ms** | 1.25 → 1.64 and 1.31 → 1.90 ms: **+0.4 to +0.6 ms** | 3.41 → 3.60 and 3.60 → 4.06 ms: **+0.2 to +0.5 ms** |

Build is the time to build the trees at load in WebAssembly. The box-only buffer is 384 KiB; traced rows add their bytes to it. The indirect pass traces 27,504 probe rays and 2,400 box reflection probe rays a frame on the standard profile, whichever representation is on; traced, each ray also walks the triangle hierarchy, and each that ends on a traced surface reads the probe field there. In the forward pass a traced reflection lights its hit with the sun and its shadow, every lamp and the probe field. The courtyard has chrome, brass and clear-coated spheres and many lamps. These numbers were not broken down further.

### Limits

- The hierarchy is built at load from the coarse geometry; it is not cooked into the package. Each load pays the build time above.
- Only static opaque geometry is traced. Skinned characters, moving or driven objects, prototype instances, foliage, glass, cut-out and blended surfaces keep their box proxies, so they light and reflect as boxes. A hollow moving object still fills in.
- Colour is per vertex times the piece's average texture colour. A texture's pattern does not appear in bounce light or traced reflections.
- Scenery is traced only for entities whose every triangle is in a solid class, as one world-space model. Its row count is estimated before the build; if the estimate is short the scenery is not traced at all.
- Replacing models at run time traces the new set only if it fits in the rows the level loaded with. Otherwise `scene.unavailable` says so and probes use the box proxies until the level loads again. Editing a controller-less entity at run time does not rebuild the trees.
- Lamp shadows that fall back to proxies still use the box proxies, so a lamp inside a hollow mesh is shadowed by its filled box.
- The probe grid is coarse. Light still bleeds through thin walls from the interpolation in shading near a wall: in the sealed pipe the inside of the wall reads 2.4 percent of the open ground traced and 2.7 percent in the box control.
- A reflection takes one ray. Rough reflections up to roughness 0.42 are noisy without temporal accumulation, and the traced hit is lit without its own specular response.
- Box hits and traced hits are separate walks, so a ray pays for both.

## Verification

```sh
cargo test --locked -p art trace
cargo test --locked -p player traced
cargo test --locked -p player quality
cargo test --locked -p player covered_proxies
cargo test --locked -p player static_opaque_parts
cargo test --locked -p player --test wgsl
python3 scripts/author.py tests/fixtures/mesh-tracing.psy --out target/mesh-tracing
node tests/mesh-tracing.mjs target/mesh-tracing
```

The Rust checks build hierarchies and compare a CPU walk of the packed rows, written to match the shader, with a brute-force test of every triangle, for placed, scaled, rotated and mirrored models. They check the escape links of every subtree, the inside test of closed and open models, the packing of colour, emission and sides, the build time and size of a 60,000-triangle model, instance offsets after assembly, row budgets, which scenery is covered, which model parts are traced and that their proxies are flagged, that flagged proxies keep their emission, and the profile settings and overrides.

The [fixture](../tests/fixtures/mesh-tracing.psy) has three rows. A hollow pipe, 12 m long and 4 m across, lies on open ground in the sun: the traced draw must light the floor in its middle at least twice as brightly as the box control, keep the open ground within 15 percent, and stay darker in the middle than near the open end. The same pipe sealed with caps must stay within a quarter of the box control inside, under 3 percent of the open ground and under half the open pipe's middle. A red emissive panel hangs above the frame over a mirror-smooth metal floor: its traced reflection must be at least 1.5 times the box-probe estimate and four times brighter inside its mirrored outline than 1 m outside it, with twice the contrast of the control, and floor away from the image must keep its light within 15 percent. The compact profile must draw every reading the same with and without `meshTracing` and report the trace unavailable. Pass more authored folders after the first to measure the traced and box draws of other scenes, as in the cost table above:

```sh
python3 scripts/author.py tests/fixtures/bench-courtyard.psy --out target/bench-courtyard
node tests/mesh-tracing.mjs target/mesh-tracing target/bench-courtyard
```

Results go to `mesh-tracing.json` in the first folder, with screenshots in its `mesh-tracing-standard` and `mesh-tracing-compact` folders.
