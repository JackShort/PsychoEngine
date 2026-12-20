# Binding budget

WebGPU guarantees each shader stage 16 sampled textures, 16 samplers, 8 storage buffers, 4 storage textures and 12 uniform buffers of at most 65,536 bytes each. It also guarantees a render pipeline 16 vertex attribute locations. A browser may offer more, but the player asks for no more than these defaults, so every pass must fit them on every device. This page lists what each pass that shades light binds and where the headroom is.

`crates/player/tests/binding_budget.rs` links each pass's shader as the player does and lets naga list what every entry point reads. Run it with `-- --nocapture` to print the full table. The test fails if any entry point exceeds a portable limit, if a forward surface shader samples more than 12 textures with every material feature on, if transparent glass samples more than 14, or if any uniform binding is more than three quarters full.

```
cargo test --locked -p player --test binding_budget -- --nocapture
```

## Counts

Each row is one entry point with every optional feature linked: 1K and 2K material detail, virtual tiles and, for native probe updates, ray queries. Before is the merged base 990c039; after is this branch.

| Entry point | Sampled textures | Samplers | Storage buffers | Storage textures | Uniform buffers | Largest uniform |
|---|---|---|---|---|---|---|
| Forward `surface`, no tiles | 12 → 11 | 4 | 4 | 0 | 3 → 4 | 61,568 → 44,032 B |
| Forward `surface` and its model, relief and eye variants, tiles | 14 → 12 | 5 | 4 → 5 | 0 | 4 → 5 | 61,568 → 44,032 B |
| Forward `transparent`, tiles | 16 → 14 | 6 | 4 → 5 | 0 | 4 → 5 | 61,568 → 44,032 B |
| Coverage (tile feedback), tiles | 5 → 4 | 2 | 0 → 1 | 0 | 3 | 4,320 B |
| Probe update (web) | 6 → 5 | 3 | 7 | 1 | 2 → 3 | 61,568 → 44,032 B |
| Probe update (native, ray queries) | 6 → 5 | 3 | 8 | 1 | 2 → 3 | 61,568 → 44,032 B |
| Image formation `compose` | 10 → 9 | 3 | 5 | 0 | 2 → 3 | 61,568 → 44,032 B |
| Medium `inject_medium` | 5 → 4 | 2 | 3 | 1 | 2 → 3 | 61,568 → 44,032 B |
| Contact shadows `contact_half` | 2 | 1 | 0 | 1 | 1 | 4,320 B |
| Live diagnostic `live_shaded` | 10 → 9 | 4 | 4 | 0 | 4 → 5 | 61,568 → 44,032 B |

The vertex, coverage and depth-only entry points read at most 2 storage buffers and 4 textures, so none of these limits constrains them.

## What each binding holds

Every binding is in group 0 unless the table says otherwise. The forward surface shader with tiles reads everything in the table except the glass copies. The other lit passes read the subsets in the last column. Sizes are for the standard profile, with compact and mobile in brackets where they differ.

| Binding | Name | Kind | Holds | Size | Also read by |
|---|---|---|---|---|---|
| 0 | `f` | uniform | The frame: camera, sun, cascades, counts and settings | 4,320 B | every pass |
| 0, 1, 2 of group 1 | `scene_color`, `scene_depth`, `scene_filter` | texture, depth texture, sampler | The opaque scene that glass refracts | the internal target | transparent only |
| 3 | `oe_shadow_compare` | comparison sampler | Sun cascade filter. The same sampler object as 34 | | probes, live |
| 6 | `field` | storage | Irradiance probes | 64 B a probe | probes (with 7, the next field), live |
| 8 | `material_map` | 2D texture | Tiling noise for procedural materials, 256² RGBA8 with mips | 349,524 B | live |
| 9 | `tile_sampler` | sampler | Repeating trilinear filter. The same sampler object as 23 | | coverage, live |
| 10, 11 | `materials_rgb`, `materials_orm` | 2D arrays | Material colour and response layers (materials.rs) | per project | coverage (10), live |
| 12 | `surfaces` | uniform | Material table | 2,048 B | coverage, live |
| 13 | `nodes` | storage | Proxy hierarchy for traced shadows and rays | 48 B a node | probes, compose, medium, live |
| 22, 23 | `sky_image`, `sky_sampler` | 2D texture, sampler | Sky panorama with mips | per sky | probes, compose, live |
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

Native probe updates add the acceleration structure at 58 and its rows at 59. Image formation also reads the scene, motion, depth and contact targets, the integrated medium, the water records and the probes at 26, which give compose its 5 storage buffers and 9 textures.

## What changed

Every change keeps each value the shaders read. The fixtures read the same values before and after, but the branch costs 1 to 4 % of GPU frame time; the [results](#results) give both.

- **The near and far sun cascades share one texture.** They were two 2D depth textures of the same size and format, which cinema.rs always replaces together. They are now the two layers of one array at binding 39, or 8 in image formation, and the shaders choose a layer where they chose a texture. A comparison sample of an array layer filters exactly as one of a 2D texture. The cascade draws and plugin passes still see each layer as an image of its own, so the plugin inputs `oe_shadow_a` and `oe_shadow_b` are unchanged. This saves a texture in the forward, probe, image formation, medium and diagnostic passes. The distant array keeps its own texture, because a film can raise the near and far cascades to 4096 texels while the distant cascades stay at the profile's size.
- **A shadow view packs its tile into one word.** A view held a 16-byte atlas rectangle and a texel count. Tiles and the atlas edge are powers of two, and each tile's origin is a multiple of its own size. So the origin in 16-texel steps and the base-two logarithms of the two edges fit in 32 bits. The shader rebuilds the rectangle by multiplying by a power of two, which is exact: `shadows::View::rect` rebuilds it the same way, and a test checks it bit for bit against the old division. A view falls from 96 to 80 bytes, and the 512 views from 49,152 to 40,960.
- **The constant lamp tables have their own uniform.** The 9,216-byte area highlight table and the 128 bytes of profile gains were written once at the end of the book. They now sit in a uniform of their own at binding 46. The book holds only what frames upload: 44,032 bytes, 67 % of a binding. The tables take 14 %, which leaves room for more tables.
- **The virtual page table is a storage buffer.** The shader only loaded whole 32-bit entries from its R32Uint texture. A buffer that starts with the table's width holds the same entries, so the tile cache is now the only texture the tiles add. It costs a storage buffer in the forward and coverage passes, where 5 and 1 of 8 are now in use.

## Headroom left

- **Probe updates use all 8 storage buffers with ray queries.** A new storage buffer there needs another one to go first. The terrain heights (9) and the dirty cells (10) are both 32-bit arrays that only this pass reads, so one buffer could hold both. That needs a change to lighting.rs, the GI session's code.
- **The light profiles could leave the texture budget.** They are read by texel loads, so a storage buffer of packed RGBA8 texels with a 256-entry sRGB table would give the same values, provided the table matches the GPU's own sRGB decode. That would free a texture in every lit pass. It would also take a storage buffer from probe updates, which have none to spare.
- **Two sampler pairs are one object each.** Bindings 3 and 34 both hold the comparison filter, and 9 and 23 both hold the repeating filter. One binding each would free two sampler slots. With 6 of 16 in use at most, samplers are not short.
- **Merging sun cascades further needs one size.** The distant array could take the near and far layers only if a film rendered its distant cascades at the film's size. That would change film output.

## Vertex attribute locations

The materials session owns the vertex layout. This section only lists options for freeing locations; none of them is made here.

| Pipeline | Per vertex | Per instance | Locations |
|---|---|---|---|
| Models (`visual`, `visual_near`, `visual_far` and their forward, coverage and shadow programs) | 0–5: position, normal, colour, joints, UV, weights and tangent in one `Uint32x2`; 44 bytes | 6–15: current and previous affine rows, tint, glow, response, material references; 160 bytes | 16 of 16 |
| Scenery and figures | 0–5 | 6–10 | 11 of 16 |
| Far field | 0–2 | 2–4 | 5 of 16 |

Options for the model pipelines, from least to most change:

1. **Read the previous affine rows from a storage buffer by instance index.** This frees 3 locations (9–11) and keeps every value. The instance stream falls to 112 bytes, and the 48 bytes move to a buffer that the vertex stage reads only for motion. The vertex stage then binds 3 storage buffers (joints, deltas, previous rows) of its 8. Each vertex reads 48 bytes from storage instead of fetching them as attributes, which costs about the same on desktop GPUs. The instance upload writes two buffers instead of one.
2. **Pack tint and glow into one `Uint32x4` of half floats.** This frees 1 location for one unpack in the shader. Half floats round both colours to 11 bits, so rendered values change slightly.
3. **Fetch the whole instance from a storage buffer by instance index.** This frees all 10 instance locations, and the vertex layout keeps only its 6. It costs one storage binding in the vertex stage and a 160-byte storage read per vertex. Fixed-function instance fetch may be faster on some mobile tile-based GPUs. Values are unchanged. This gives the most room for the least shader code.
4. **Fetch the vertices too.** Indexed draws keep their vertex reuse, but the shader must unpack the 8- and 16-bit attributes itself. This frees the other 6 locations. `unpack4x8snorm` is specified like the fixed-function conversion, but each browser would need checking for identical results.

## Results

Before is the merged base 990c039 and after is this branch, on an Apple M3 Max in Chromium with Metal. The fixtures for shadows, local depth, local actors, light profiles, the detail sun cascade, illumination, lighting depth, shading, mesh tracing and virtual texturing pass in both profiles on both builds.

`cargo test --locked --workspace` passes: 1,402 tests, 8 ignored. The web player grows from 12,842,692 to 12,845,326 bytes and the native player from 23,471,616 to 23,488,160.

### Rendered values

Every reading the fixtures write is the same before and after, apart from timings and the byte counts below: 6,084 per profile in the shadows fixture, 1,718 in illumination, 1,578 in light profiles, 798 in the detail sun cascade, 595 in lighting depth, 345 in the shading fixture's material depth, 304 in local depth, 232 in mesh tracing and 60 in local actors. The frame graph now reports two layers for each sun cascade image.

Two fixtures take readings that move between runs of the same build, and both moved here:

- **The virtual floor.** `settle` stops once page fetches go quiet, so the capture can land a frame later, and auto exposure has then adapted one frame further. The branch's run stopped at feedback frame 107 against 106 before, which brightened its floor by 0.07 %. Drawn for a fixed 240 frames with every tile served first, the floor's linear pixels hash the same in both builds.
- **The shading proof.** Its captures follow dynamic resolution and frame pacing. Two base runs at the same resolution scale differ by more than base and branch do: the standard family's mean reads 0.883 and 0.973. Drawn for a fixed 90 frames at the scene camera, the scene's linear pixels hash the same in both builds and both profiles.

### Memory

The memory estimate falls by 8,192 bytes in every scene and both profiles: the book loses 17,536 bytes and the tables add 9,344. A level with virtual tiles adds 4 bytes for the page table's width. The sun cascades take the same 32 MiB standard and 8 MiB compact in one texture as they did in two.

### GPU time

Timings paced by the display were not usable on this machine. The GPU changes clock between page loads, and the forward pass read 0.9 ms in some loads and 2.2 ms in others of the same build. The table below was measured with the GPU kept busy, at six frames per display refresh. Each figure is the median of four loads per build, alternating builds at the scene's own camera. With the same build on both sides, this setup agrees to within 0.3 %.

| Scene | Profile | Memory estimate | GPU frame | Forward | Sun cascades | GI update |
|---|---|---|---|---|---|---|
| Sun detail | standard | 87,217,444 → 87,209,252 B | 1.122 → 1.165 ms (+3.9 %) | 0.605 → 0.640 ms | 0.225 → 0.225 ms | 0.107 → 0.110 ms |
| Sun detail | compact | 51,067,380 → 51,059,188 B | 0.825 → 0.855 ms (+3.6 %) | 0.406 → 0.422 ms | 0.083 → 0.083 ms | 0.037 → 0.037 ms |
| Local depth | standard | 94,434,976 → 94,426,784 B | 1.357 → 1.397 ms (+3.0 %) | 0.834 → 0.871 ms | 0.143 → 0.144 ms | 0.144 → 0.144 ms |
| Local depth | compact | 52,504,752 → 52,496,560 B | 1.065 → 1.059 ms (−0.6 %) | 0.589 → 0.604 ms | 0.095 → 0.094 ms | 0.057 → 0.057 ms |
| Lighting depth | standard | 88,803,464 → 88,795,272 B | 1.597 → 1.630 ms (+2.1 %) | 0.826 → 0.862 ms | 0.205 → 0.205 ms | 0.204 → 0.203 ms |
| Lighting depth | compact | 51,594,840 → 51,586,648 B | 1.280 → 1.307 ms (+2.1 %) | 0.524 → 0.558 ms | 0.086 → 0.087 ms | 0.067 → 0.068 ms |
| Light profiles | standard | 91,925,276 → 91,917,084 B | 1.416 → 1.465 ms (+3.4 %) | 0.907 → 0.933 ms | 0.228 → 0.228 ms | 0.178 → 0.179 ms |
| Light profiles | compact | 52,256,812 → 52,248,620 B | 1.071 → 1.104 ms (+3.1 %) | 0.646 → 0.665 ms | 0.092 → 0.093 ms | 0.065 → 0.065 ms |
| Shading | standard | 95,688,940 → 95,680,752 B | 4.643 → 4.497 ms (−3.1 %) | 2.114 → 2.107 ms | 0.153 → 0.152 ms | 0.248 → 0.246 ms |
| Shading | compact | 48,589,996 → 48,581,804 B | 2.005 → 2.030 ms (+1.2 %) | 0.769 → 0.778 ms | 0.103 → 0.103 ms | 0.045 → 0.045 ms |

The local depth compact and shading standard rows each include a load that ran at a lower clock; the others agree within about 1 %. Measured as throughput, frames submitted back to back until the GPU finishes, lighting depth standard took 2.045 ms a frame before and 2.10 ms after, 2.8 % more.

So the branch costs 1 to 4 % of GPU frame time in most of these scenes, and this round does not meet its rule that GPU time must not get worse. The sun cascade draws and the GI update are unchanged. The forward pass and the other full-screen passes take longer, including the temporal and transfer passes, which read nothing this round changed. Built one commit at a time and measured on the same content, the shared cascade texture accounts for about half of it, and the packed views with their lamp table for the rest. The cause is not found.

## Limits

- The test counts what each entry point statically reads. A pass that binds more than its shader reads, such as an override, is held to the same layout by wgpu's automatic layouts but not counted here.
- The test links the shaders as the browser does. Native probe updates with ray queries are counted, but other native-only paths are not.
- The frame graph reports two layers for each sun cascade image, because both now share one texture.
- Plugin passes are not counted. They declare their own bindings, and their lighting inputs are unchanged.
- The GPU timings come from one machine, an Apple M3 Max in Chromium with Metal, kept busy at six frames per refresh. Other sessions were compiling and testing on it during some runs.
