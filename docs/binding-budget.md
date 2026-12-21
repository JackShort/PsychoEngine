# Binding budget

WebGPU guarantees each shader stage 16 sampled textures, 16 samplers, 8 storage buffers, 4 storage textures and 12 uniform buffers of at most 65,536 bytes each. It also guarantees a render pipeline 16 vertex attribute locations. A browser may offer more, but the player asks for no more than these defaults, so every pass must fit them on every device. This page lists what each pass that shades light binds and where the headroom is.

`crates/player/tests/binding_budget.rs` links each pass's shader as the player does and lets naga list what every entry point reads. Run it with `-- --nocapture` to print the full table. The test fails if any entry point exceeds a portable limit, if a forward surface shader samples more than 13 textures with every material feature on (3 free after volumetric cloud shadows take one freed slot), if transparent glass samples more than 15, if any cloud compute pass uses storage buffers or more than 8 sampled textures, or if any uniform binding is more than three quarters full.

```
cargo test --locked -p player --test binding_budget -- --nocapture
```

## Counts

Each row is one entry point with every optional feature linked: 1K and 2K material detail, virtual tiles and, for native probe updates, ray queries. Before is the merged base 990c039; after is this branch.

| Entry point | Sampled textures | Samplers | Storage buffers | Storage textures | Uniform buffers | Largest uniform |
|---|---|---|---|---|---|---|
| Forward `surface`, no tiles | 12 | 4 | 4 | 0 | 4 | 44,032 B |
| Forward `surface` and its model, relief and eye variants, tiles | 13 | 5 | 5 | 0 | 5 | 44,032 B |
| Forward `vis_resolve` (Visibility Buffer resolve), tiles | 15 | 5 | 6 | 0 | 5 | 44,032 B |
| Forward `transparent`, tiles | 15 | 6 | 5 | 0 | 5 | 44,032 B |
| Coverage (tile feedback), tiles | 4 | 2 | 1 | 0 | 3 | 4,480 B |
| Model vertex (`visual`, `visual_depth`, `visual_near`, `visual_far`) | 0 | 0 | 3 | 0 | 1 | 4,480 B |
| Probe update (web) | 6 | 3 | 7 | 1 | 3 | 44,032 B |
| Probe update (native, ray queries) | 6 | 3 | 8 | 1 | 3 | 44,032 B |
| Image formation `compose` | 12 | 3 | 5 | 0 | 3 | 44,032 B |
| Medium `inject_medium` | 5 | 3 | 3 | 1 | 3 | 44,032 B |
| Contact shadows `contact_half` | 2 | 1 | 0 | 1 | 1 | 4,480 B |
| Live diagnostic `live_shaded` | 10 | 4 | 4 | 0 | 5 | 44,032 B |
| Clouds `cloud_bake_shape` / `detail` / `weather` | 0 | 0 | 0 | 1 | 1 | 16 B |
| Clouds `cloud_shadow_bake` | 3 | 1 | 0 | 1 | 1 | 4,480 B |
| Clouds `cloud_sky_bake` | 4 | 1 | 0 | 1 | 1 | 4,480 B |
| Clouds `cloud_trace` | 6 | 2 | 0 | 2 | 1 | 4,480 B |
| Clouds `cloud_resolve` | 5 | 1 | 0 | 2 | 1 | 4,480 B |
| Clouds `cloud_diagnostic` | 3 | 0 | 0 | 1 | 1 | 4,480 B |
| Cluster refinement `assess` / `rank_cut` / `allocate` / `test_depth` | 0–2 | 0 | 3–5 | 0 | 0–1 | 4,480 B |
| Cluster refinement `pack_cut` (HW compaction + SW queue) | 0 | 0 | 8 | 0 | 0 | 0 B |
| VisBuffer `vis_prepare_indirect` | 0 | 0 | 1 | 0 | 0 | 0 B |
| VisBuffer `vis_raster_depth` | 0 | 0 | 6 | 0 | 1 | 4,480 B |
| VisBuffer `vis_raster_payload` | 0 | 0 | 7 | 0 | 1 | 4,480 B |
| VisBuffer `vis_unpack` | 0 | 0 | 7 | 2 | 1 | 4,480 B |
| Skinned cluster bounds `pose_skinned_nodes` / `pose_skinned_floors` | 0 | 0 | 6 / 3 | 0 | 0 | 0 B |

The model vertex entry points bind 3 of 8 storage buffers (`model_joints`, `model_instances`, `model_deltas`) and 0 textures; coverage and depth-only fragment passes read at most 1 storage buffer and 4 textures, so none of these limits constrains them.

## What each binding holds

Every binding is in group 0 unless the table says otherwise. The forward surface shader with tiles reads everything in the table except the glass copies. The other lit passes read the subsets in the last column. Sizes are for the standard profile, with compact and mobile in brackets where they differ.

| Binding | Name | Kind | Holds | Size | Also read by |
|---|---|---|---|---|---|
| 0 | `f` | uniform | The frame: camera, sun, cascades, clouds, counts and settings | 4,448 B | every pass |
| 0, 1, 2 of group 1 | `scene_color`, `scene_depth`, `scene_filter` | texture, depth texture, sampler | The opaque scene that glass refracts | the internal target | transparent only |
| 3 | `oe_shadow_compare` | comparison sampler | Sun cascade filter. The same sampler object as 34 | | probes, live |
| 6 | `field` | storage | Irradiance probes | 64 B a probe | probes (with 7, the next field), live |
| 8 | `material_map` | 2D texture | Tiling noise for procedural materials, 256² RGBA8 with mips | 349,524 B | live |
| 9 | `tile_sampler` | sampler | Repeating trilinear filter. The same sampler object as 23 | | coverage, live |
| 10, 11 | `materials_rgb`, `materials_orm` | 2D arrays | Material colour and response layers (materials.rs) | per project | coverage (10), live |
| 12 | `surfaces` | uniform | Material table | 2,048 B | coverage, live |
| 13 | `nodes` | storage | Proxy hierarchy for traced shadows and rays | 48 B a node | probes, compose, medium, live |
| 14 | `model_joints` | storage | Current and previous model skinning matrices | 128 B a joint | model vertex stages, visbuffer raster/unpack, GPU skinned bounds |
| 15 | `model_instances` | storage | Per-instance model transforms (current + previous), tint, glow, response and material refs | 160 B an instance | model vertex stages (`visual`, `visual_depth`, `visual_near`, `visual_far`), `vis_resolve`, live |
| 22, 23 | `sky_image`, `sky_sampler` | 2D texture, sampler | Sky panorama / procedural LUT (or cloud-coupled sky dome when procedural clouds are active) | per sky (+64 KiB / 16 KiB cloud dome) | probes, compose, medium (23), live, clouds |
| 26 | `model_deltas` | storage | Blend-shape and deformation vertex displacements | per project | model vertex stages, live |
| 28, 29 | `lights`, `clusters` | storage | Lamp records and the cluster words that list them | 64 B a lamp, up to 256 | probes, compose, medium, live |
| 32 | `local_radiance` | 2D array | Reflection probe faces, six layers a box | 20² (10²) × 8 B a face | probes write it, live |
| 33, 34 | `local_depth`, `local_filter` | depth array, comparison sampler | The local shadow atlas | up to 4096² (2048², 1024²) × 4 B | probes, compose, medium, live, contact (34) |
| 35, 36 | `tile_1024`, `tile_2048` | 2D arrays | 1K and 2K material detail (detail.rs) | per project | coverage |
| 37 | `sun_distant` | depth array | Two wide sun cascades and the detail cascade | 3 × 2048² (1024², 768²) × 4 B | probes, live |
| 39 | `sun_pair` | depth array | Near and far sun cascades (sun_pair.rs) | 2 × 2048² (1024², 768²) × 4 B | probes, live; image formation reads it at 8 |
| 40 | `vt_pages` | storage | Virtual page table: its width, then its rows | 4 B an entry | coverage |
| 41, 42, 43 | `vt_cache`, `vt_table`, `vt_filter` | 2D array, uniform, sampler | Virtual tile cache, layer table and its anisotropic filter | 64 MiB budget, 2,560 B | coverage |
| 44 | `lamp_book` | uniform | Local shadow views: 192 rows of face entries, then 512 views of 80 bytes | 44,032 B | probes, compose, medium, live |
| 45 | `light_profiles` | 2D array | Spot light profiles, read by texel loads | 128² (64²) × 4 B a layer | probes, compose, medium, live |
| 46 | `lamp_tables` | uniform | The area highlight table and the profile gains, written once | 9,344 B | probes, compose, medium, live |
| 47 | `cloud_shadow_map` | 2D texture | Sun-aligned volumetric cloud shadow map (transmittance, base/top alt, optical depth); 1×1 white stand-in when dormant | 256² (128²) × 8 B | probes, compose, medium, live, reference |
| 48, 49 | `cloud_color`, `cloud_meta` | 2D textures | Half-res temporally resolved volumetric clouds (radiance + transmittance) and bilateral depth metadata; read via `textureLoad` | half-res × 8 B each | compose only |
| 50, 51 | `vis_gbuf0`, `vis_gbuf1` | 2D `rgba32uint` textures | Unpacked Visibility Buffer G-buffer (Reverse-Z depth bits, instance + analytic UV footprint, UV, octahedral normal, velocity, vertex color, tangent) | internal × 16 B each (lazy) | `vis_resolve` only |

Native probe updates add the acceleration structure at 58 and its rows at 59 (staying at 8/8 storage buffers; volumetric cloud shadows add zero storage buffers). Image formation also reads the scene, motion, depth and contact targets, the integrated medium, the water records, the probes at 26, `cloud_shadow_map` at 47 and the half-res cloud buffers at 48–49, which give `compose` its 5 storage buffers and 12 sampled textures (4 free). The standalone volumetric cloud compute passes (`shaders/clouds.wgsl`) bind at most 6 sampled textures, 2 samplers, 0 storage buffers and 2 storage textures.

## What changed

Every change keeps each value the shaders read. The fixtures read the same values before and after, and renders of a fixed frame match bit for bit. Two of the changes cost GPU time: about 2 % of a frame between them in the lighting depth scene. [GPU time](#gpu-time) says which two, how much each costs and what reverting each would give back.

- **The near and far sun cascades share one texture.** They were two 2D depth textures of the same size and format, which cinema.rs always replaces together. They are now the two layers of one array at binding 39, or 8 in image formation, and the shaders choose a layer where they chose a texture. A comparison sample of an array layer filters exactly as one of a 2D texture. The cascade draws and plugin passes still see each layer as an image of its own, so the plugin inputs `oe_shadow_a` and `oe_shadow_b` are unchanged. This saves a texture in the forward, probe, image formation, medium and diagnostic passes. It costs about 20 µs of GPU time a frame in the lighting depth scene, and the cost comes from sampling through the array view. The same two layers sampled as two 2D views cost nothing, but they take two bindings. The distant array keeps its own texture, because a film can raise the near and far cascades to 4096 texels while the distant cascades stay at the profile's size.
- **A shadow view packs its tile into one word.** A view held a 16-byte atlas rectangle and a texel count. Tiles and the atlas edge are powers of two, and each tile's origin is a multiple of its own size. So the origin in 16-texel steps and the base-two logarithms of the two edges fit in 32 bits. The shader rebuilds the rectangle by multiplying by a power of two, which is exact: `shadows::View::rect` rebuilds it the same way, and a test checks it bit for bit against the old division. A view falls from 96 to 80 bytes, and the 512 views from 49,152 to 40,960.
- **The constant lamp tables have their own uniform.** The 9,216-byte area highlight table and the 128 bytes of profile gains were written once at the end of the book. They now sit in a uniform of their own at binding 46. The book holds only what frames upload: 44,032 bytes, 67 % of a binding. The tables take 14 %, which leaves room for more tables. The extra binding costs about 12 µs a frame in the lighting depth scene.
- **The virtual page table is a storage buffer.** The shader only loaded whole 32-bit entries from its R32Uint texture. A buffer that starts with the table's width holds the same entries, so the tile cache is now the only texture the tiles add. It costs a storage buffer in the forward and coverage passes, where 5 and 1 of 8 are now in use.

## Headroom left

- **Probe updates use all 8 storage buffers with ray queries.** A new storage buffer there needs another one to go first. The terrain heights (9) and the dirty cells (10) are both 32-bit arrays that only this pass reads, so one buffer could hold both. That needs a change to lighting.rs, the GI session's code.
- **The light profiles could leave the texture budget.** They are read by texel loads, so a storage buffer of packed RGBA8 texels with a 256-entry sRGB table would give the same values, provided the table matches the GPU's own sRGB decode. That would free a texture in every lit pass. It would also take a storage buffer from probe updates, which have none to spare.
- **Two sampler pairs are one object each.** Bindings 3 and 34 both hold the comparison filter, and 9 and 23 both hold the repeating filter. One binding each would free two sampler slots. With 6 of 16 in use at most, samplers are not short.
- **Merging sun cascades further needs one size.** The distant array could take the near and far layers only if a film rendered its distant cascades at the film's size. That would change film output.

## Vertex attribute locations

Model per-instance payloads (160 bytes: current and previous affine rows, tint, glow, response, material refs) have been moved out of vertex attributes 6–15 into the `model_instances` storage buffer at `@group(0) @binding(15)` (Option 3 below).

| Pipeline | Per vertex | Per instance | Locations |
|---|---|---|---|
| Models depth & shadow (`visual_depth`, `visual_near`, `visual_far`) | 0–5: position, normal, colour, joints, UV, weights and tangent in one `Uint32x2`; 44 bytes | fetched from `@binding(15)` via `@builtin(instance_index)` | **6 of 16** (10 free) |
| Models forward & coverage (`visual`) | 0–5: same 44-byte `ModelVertex` | 6: portable 4-byte `u32` instance ID (`instance_ids`) indexing `@binding(15)`, keeping indirect cluster draws independent of `INDIRECT_FIRST_INSTANCE` | **7 of 16** (9 free) |
| Scenery and figures | 0–5 | 6–10 | 11 of 16 |
| Far field | 0–2 | 2–4 | 5 of 16 |

The `visual` entry point keeps a single 4-byte `u32` identity instance-ID stream at `@location(6)` (sliced per placement in `Cuts::draw`) so indirect cluster draws stay 100% portable without requiring WebGPU's optional `INDIRECT_FIRST_INSTANCE` feature and without duplicating pipelines. `visual_depth`, `visual_near`, and `visual_far` never run indirect cluster cuts and index `model_instances` directly via `@builtin(instance_index)` (6/16 locations). Every model vertex stage binds 3 of 8 storage buffers (`model_joints`, `model_instances`, `model_deltas`), and rendered values are bit-for-bit identical. `crates/player/tests/binding_budget.rs::vertex_attribute_locations_and_visbuffer_budgets_hold` enforces these counts via Naga.

## Visibility buffer & compute rasterizer budget

Small and sub-pixel clustered opaque model patches route through a portable lock-free Reverse-Z Visibility Buffer (`crates/player/src/visbuffer.rs`, `crates/player/src/shaders/vis_raster.wgsl`, and `main.wgsl::vis_resolve`):

- **Zero 64-bit atomics, zero spinlocks:** uses portable WGSL `atomic<u32>` only. Reverse-Z depths in `(0.0, 1.0]` preserve IEEE-754 order as unsigned `u32` integers under `atomicMax`.
- **Two-stage compute raster + unpack keeps every stage inside WebGPU limits:** `refinement.wgsl::pack_cut` packs indirect dispatch arguments, atomic count, and `SwCluster` entries into a single `SwQueue` buffer at `@binding(13)` (8/8 storage buffers). `vis_raster_depth` (6/8 storage), `vis_raster_payload` (7/8 storage), and `vis_unpack` (7/8 storage, 2/4 `rgba32uint` storage textures) run in separate compute passes for guaranteed cross-pass visibility on Metal, Vulkan, and DX12.
- **Two-texture G-buffer resolve:** `vis_unpack` writes unpacked depth, instance, UV, analytic footprint, octahedral normal, motion vector, vertex color, and analytic tangent into `vis_gbuf0` (@50) and `vis_gbuf1` (@51). `vis_resolve` runs inside `Pass::Forward` with `depth_compare: Greater`, `depth_write_enabled: true`, and `@builtin(frag_depth)`, binding 15/16 sampled textures, 6/8 storage buffers, 5/16 samplers, 5/12 uniforms, and 0 storage textures while sharing the full forward PBR, GI, shadow, decal, and virtual-texturing shader (`shade_vis_surface`) with zero `dpdx`/`dpdy` quad artifacts. Targets are lazily allocated only when `shading.visBuffer` is active on a scene with clustered models.

## Results

Before is the merged base 990c039 and after is this branch, on an Apple M3 Max in Chromium with Metal. The fixtures for shadows, local depth, local actors, light profiles, the detail sun cascade, illumination, lighting depth, shading, mesh tracing and virtual texturing pass in both profiles on both builds, and again on this branch after merging fd718dc, which changes no code.

`cargo test --locked --workspace` passes: 1,402 tests, 8 ignored. The web player grows from 12,842,692 to 12,845,326 bytes and the native player from 23,471,616 to 23,488,160.

### Rendered values

Every reading the fixtures write is the same before and after, apart from timings and the byte counts below: 6,084 per profile in the shadows fixture, 1,718 in illumination, 1,578 in light profiles, 798 in the detail sun cascade, 595 in lighting depth, 345 in the shading fixture's material depth, 304 in local depth, 232 in mesh tracing and 60 in local actors. The frame graph now reports two layers for each sun cascade image.

Two fixtures take readings that move between runs of the same build, and both moved here:

- **The virtual floor.** `settle` stops once page fetches go quiet, so the capture can land a frame later, and auto exposure has then adapted one frame further. The branch's run stopped at feedback frame 107 against 106 before, which brightened its floor by 0.07 %. Drawn for a fixed 240 frames with every tile served first, the floor's linear pixels hash the same in both builds. The browser route's streaming readings move between runs of one player in general: two runs of the identical branch player differ in 92 of its 864 readings, as many as base and branch do.
- **The shading proof.** Its captures follow dynamic resolution and frame pacing. Two base runs at the same resolution scale differ by more than base and branch do: the standard family's mean reads 0.883 and 0.973. Drawn for a fixed 90 frames at the scene camera, the scene's linear pixels hash the same in both builds and both profiles.

### Memory

The memory estimate falls by 8,192 bytes in every scene and both profiles: the book loses 17,536 bytes and the tables add 9,344. A level with virtual tiles adds 4 bytes for the page table's width. The sun cascades take the same 32 MiB standard and 8 MiB compact in one texture as they did in two.

### GPU time

**How it was measured.** On this machine Chromium runs WebGPU on Metal, which stamps the start of a render pass when its vertex stage begins. The full-screen passes draw one triangle from no inputs. Their vertex stages run almost at once, and their fragments then wait for the passes before them. So their timed spans overlap: in the lighting depth scene the forward, image formation, temporal and transfer passes span 4.4 ms between them in a 1.6 ms frame. A delay anywhere upstream lengthens every later span by the same amount. That is why the temporal and transfer passes first seemed slower although nothing they read changed: they and every other full-screen pass grew by the same 0.04 ms as the frame. The per-pass figures in `r.timings()` can be trusted for compute passes and for where each pass ends, but not for how long a render pass takes.

The figures here are frame periods instead: the time from one frame's first timestamp to the next frame's while the GPU is kept busy. The GPU gets six frames per display refresh and runs them back to back. A page load gives about 500 periods. Each figure is their 10th percentile, which contention from other work can only raise, and then the median over loads. Builds alternate within one browser session at the scene's own camera, at 960 × 540. Loads of one build in the lighting depth scene agree to within about 15 µs, and the same build measured twice agrees to within 5 µs.

**Which changes cost time.** Each row is base with part of a change made, or all four changes with part of one undone. All were measured in one session in the lighting depth scene, standard profile, six loads each:

| Build | GPU frame period | Against base |
|---|---|---|
| Base 990c039 | 1.943 ms | |
| Base, with the sun cascades as two layers of one texture but still sampled as two 2D views | 1.944 ms | +1 µs |
| Base and the shared cascade texture sampled as one array (5682f75) | 1.973 ms | +29 µs |
| All four changes | 1.988 ms | +45 µs |
| All four, with 96-byte views | 1.991 ms | +48 µs |
| All four, with the tables at the end of the book | 1.968 ms | +24 µs |
| All four, with both | 1.972 ms | +29 µs |

Allocating the cascades as one texture costs nothing measurable, and neither do packing the views or the page table buffer. Two sub-changes cost time: sampling the cascades through an array view, and giving the tables a binding of their own. Moving the tables to a storage buffer does not help: in another session it cost 42 µs where the uniform cost 31 µs. Why this GPU pays for either is not known.

**What each choice costs.** Each revert is one commit on top of all four changes. Neither changes a rendered value: fixed-frame renders of all five builds hash the same in every scene below, in the standard profile, and in the lighting depth scene, compact profile.

| Scene | Profile | Base | All four changes | Cascades as two textures | Tables in the book | Both |
|---|---|---|---|---|---|---|
| Lighting depth | standard | 1.948 ms | +39 µs (+2.0 %) | +18 µs | +27 µs | −4 µs |
| Sun detail | standard | 1.529 ms | +22 µs (+1.5 %) | +1 µs | −9 µs | −4 µs |
| Local depth | standard | 1.737 ms | +61 µs (+3.5 %) | +32 µs | +20 µs | −16 µs |
| Light profiles | standard | 1.767 ms | +17 µs (+1.0 %) | +34 µs | 0 µs | 0 µs |
| Lighting depth | compact | 1.590 ms | −4 µs | −49 µs | −27 µs | −17 µs |
| Sun detail | compact | 1.245 ms | −27 µs | −20 µs | −15 µs | −67 µs |

The lighting depth standard row has six loads of each build. The others have three, and loads of one build differ by up to 40 µs in the standard rows and up to 100 µs in the compact ones, so only larger differences mean anything there. Reverting both comes within that spread of base in every scene, and the compact frames show no cost at all.

What each revert gives back and takes:

| Choice | GPU time in lighting depth, standard | Headroom it gives up |
|---|---|---|
| Keep all four | +39 µs against base | none: forward surface shaders sample 12 of 16 textures, glass 14, and no uniform is more than three quarters full |
| Cascades as two textures | +18 µs | one sampled texture in the forward, probe, image formation, medium and diagnostic passes: surface shaders 13 of 16, glass 15 |
| Tables in the book | +27 µs | the book fills 53,376 bytes, 81 % of its binding; one uniform binding fewer in every pass that reads lamps |
| Both | −4 µs, the same as base | both of the above |

## Limits

- The test counts what each entry point statically reads. A pass that binds more than its shader reads, such as an override, is held to the same layout by wgpu's automatic layouts but not counted here.
- The test links the shaders as the browser does. Native probe updates with ray queries are counted, but other native-only paths are not.
- The frame graph reports two layers for each sun cascade image, because both now share one texture.
- Plugin passes are not counted. They declare their own bindings, and their lighting inputs are unchanged.
- The GPU timings come from one machine, an Apple M3 Max in Chromium with Metal, kept busy at six frames per refresh. Other sessions were compiling and testing on it during some runs.
- Why an array view and one more uniform binding cost time on this GPU is not known. A Metal frame capture of Chromium's GPU process might show it. Other GPUs may pay neither cost, or more.
