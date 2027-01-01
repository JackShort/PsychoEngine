# Binding budget

WebGPU guarantees each shader stage 16 sampled textures, 16 samplers, 8 storage buffers, 4 storage textures and 12 uniform buffers of at most 65,536 bytes each. It also guarantees a render pipeline 16 vertex attribute locations. A browser may offer more, but the player asks for no more than these defaults, so every pass must fit them on every device. This page lists what each pass that shades light binds and where the headroom is.

Keep these budgets when you add a binding. No entry point may exceed a portable limit. The budget is also broken if a forward surface shader samples more than 13 textures with every material feature on (3 free after volumetric cloud shadows take one freed slot; 14 with live RTT `@52`/`@53` linked), if transparent glass or `vis_resolve` samples more than 15 (16 with live RTT linked), if `compose_lit` exceeds 14 sampled textures, if `ssgi_half` uses storage buffers or more than 5 sampled textures, if any cloud compute pass uses storage buffers or more than 8 sampled textures, or if any uniform binding is more than three quarters full.

`packages/render/src/render_tests.blood` links each pass's shader as the player does. It checks the entry points and that every binding has its group. It does not count the bindings.

```sh
./scripts/with-env venom test --release packages/render/src/render_tests.blood
```

## Counts

Each row is one entry point with every optional feature linked: 1K and 2K material detail, virtual tiles, native ray queries (`+rays`), and live RenderTarget atlases (`+rtt`).

| Entry point | Sampled textures | Samplers | Storage buffers | Storage textures | Uniform buffers | Largest uniform |
|---|---|---|---|---|---|---|
| Forward `surface`, no tiles | 12 | 4 | 4 | 0 | 4 | 44,032 B |
| Forward `surface` and its model, relief and eye variants, tiles | 13 | 5 | 5 | 0 | 5 | 44,032 B |
| Forward `surface` (variants), tiles + native ray queries (`+rays`) | 13 | 5 | 6 | 0 | 5 | 44,032 B |
| Forward `surface` (variants), tiles + live RTT (`@52`/`@53`) | 14 | 6 | 5 (6 `+rays`) | 0 | 5 | 44,032 B |
| Forward `model_surface`, `coat_surface`, `deep_surface`, `living_surface`, `hair_surface`: as `surface`, and the rows of the pieces (`@15`) and their layers (`@26`) | +0 | +0 | +2 | 0 | +0 | 44,032 B |
| The same with tiles + live RTT, in a level with [baked light](baked-light.md) (`@62`, `@63`) | 15 | 6 | 8 (9 `+rays`, native only) | 0 | 5 | 44,032 B |
| Forward `vis_resolve` (Visibility Buffer resolve), tiles | 15 (16 `+rtt`) | 5 (6 `+rtt`) | 6 (7 `+rays`) | 0 | 5 | 44,032 B |
| Forward `custom_resolve` (thin G-buffer custom-material resolve) | 9 | 3 | 4 (5 `+rays`) | 0 | 3 | 44,032 B |
| Custom G-buffer `custom_gbuf_surface` (`2 × Rgba32Uint` MRT, 32 B/sample) | 3 (6 `+detail+tiles`) | 1 (2 `+tiles`) | 1 (2 `+tiles`, 3 `+params`) | 0 | 2–3 | 8,560 B |
| Streamed ground `shade`, own bindings in group 1 | 4 (6 under lamps) | 3 (4) | 1 (4) | 0 | 2 (4) | 11,632 B (44,032 B) |
| Pictures of distant models `shade_stand` | 7 (9 under lamps) | 4 (5) | 1 (4) | 0 | 3 (5) | 11,632 B (44,032 B) |
| Forward `transparent`, tiles | 15 (16 `+rtt`) | 6 (7 `+rtt`) | 5 (6 `+rays`) | 0 | 5 | 44,032 B |
| Coverage / cutout / ID (`coverage`, `cutout`, `id_coverage`, `diagnostic_sight`), tiles | 4 | 2 | 1 | 0 | 3 | 8,560 B |
| Depth of models with holes (`hole_coverage`) | 3 | 2 | 2 | 0 | 2 | 8,560 B |
| Model vertex (`visual`, `visual_lane`, `visual_holes`, `visual_depth`, `visual_near`, `visual_far`) | 0 | 0 | 4 | 0 | 1 | 8,560 B |
| Model vertex `visual_lit` and `visual_lane_lit`, only in a level with baked light (`@61`) | 0 | 0 | 5 | 0 | 1 | 8,560 B |
| Probe update (web) | 6 | 3 | 6 | 1 | 3 | 44,032 B |
| Probe update (native, ray queries) | 6 | 3 | 7 | 1 | 3 | 44,032 B |
| Glossy reflections `glossy_trace` | 10 | 3 | 4 | 2 | 3 | 44,032 B |
| Glossy reflections `glossy_filter` / `glossy_settle` / `glossy_apply` | 4 / 6 / 4 | 0 / 1 / 0 | 0 | 1 / 1 / 0 | 1 | 11,440 B |
| Image formation `compose` | 12 | 3 | 5 | 0 | 3 | 44,032 B |
| Image formation `compose_lit` (separated SSR + SSGI) | 15 | 3 | 5 | 0 | 3 | 44,032 B |
| Screen-space GI `ssgi_half` / `ssgi_filter` | 6 / 2 | 1 / 0 | 0 | 1 | 1 | 8,560 B |
| Temporal super-resolution `temporal` (TSR) | 3 | 1 | 1 | 0 | 1 | 8,560 B |
| Medium `inject_medium` / `integrate_medium` | 5 / 1 | 3 / 0 | 3 / 0 | 1 | 3 / 1 | 44,032 B / 8,560 B |
| Contact shadows `contact_half` / `contact_filter` | 3 / 1 | 1 / 0 | 0 | 1 | 1 / 0 | 8,560 B / 0 B |
| Display transfer `present` | 5 | 1 | 1 | 0 | 1 | 8,560 B |
| Live diagnostic `live_shaded` | 10 | 4 | 4 | 0 | 5 | 44,032 B |
| Clouds `cloud_bake_shape` / `detail` / `weather` | 0 | 0 | 0 | 1 | 1 | 16 B |
| Clouds `cloud_shadow_bake` | 3 | 1 | 0 | 1 | 1 | 8,560 B |
| Clouds `cloud_sky_bake` | 4 | 1 | 0 | 1 | 1 | 8,560 B |
| Clouds `cloud_trace` | 6 | 2 | 0 | 2 | 1 | 8,560 B |
| Clouds `cloud_resolve` | 5 | 1 | 0 | 2 | 1 | 8,560 B |
| Clouds `cloud_diagnostic` | 3 | 0 | 0 | 1 | 1 | 8,560 B |
| Particle compute `emission/emit_particles` (analytic) | 0 | 0 | 6 | 0 | 1 | 8,560 B |
| Particle compute `emission/simulate_particles` (stateful GPU sim) | 1 | 0 | 8 | 0 | 2 | 8,560 B |
| Particle compute `emission/simulate_sub_particles` (sub-emitters) | 0 | 0 | 6 | 0 | 2 | 8,560 B |
| Particles draw `particles/particle` (Vertex) / `particles/dust` (Fragment) | 1 / 3 | 1 / 1 | 1 / 0 | 0 | 1 / 1 | 8,560 B |
| Particle layer `particles/particle_layer` (Vertex) / `particles/dust_layer` (Fragment, 2 attachments) | 1 / 4 | 1 / 1 | 1 / 0 | 0 | 1 / 1 | 8,560 B |
| Particle overlay `screen/particle_overlay` (Fragment, 2 attachments) | 5 | 1 | 0 | 0 | 1 | 8,560 B |
| Particles draw with a `sceneLight` emitter in the scene | 3 / 3 | 2 / 1 | 4 / 0 | 0 | 3 / 1 | 44,032 B / 8,560 B |
| Particle order `particle_order/rank` / `merge_far` / `merge_near` / `write_order` (only with a `sheet` emitter, 16 KB workgroup memory) | 0 | 0 | 4 / 2 / 2 / 4 | 0 | 1 / 1 / 0 / 0 | 8,560 B |
| Particles draw with a `sheet` emitter, on top of either of the above | +0 / +2, +4 with 1K or 2K maps | 0 | +1 / +1 | 0 | +1 / +1 | 8,560 B |
| Liquid pieces `liquid_shape/shape` (only with a `liquid` emitter) | 0 | 0 | 8 | 0 | 1 | 8,560 B |
| Liquid draws `liquid_body` `strand_seat`, `drop_seat` (Vertex) / `strand_front`, `drop_front` / `strand_body`, `drop_body` (Fragment) | 0 / 1 / 2 | 0 | 2 / 2 / 2 | 0 | 1 / 1 / 1 | 8,560 B |
| Liquid light `liquid_surface/wet` (Fragment) | 11 | 3 | 6 | 0 | 3 | 44,032 B |
| XPBD cloth & hair `sim_xpbd` (`xpbd_predict`, `cloth_air`, `predict_cloth`, `solve_distance`, `solve_bend`, `collide_and_finalize`, `solve_hair_chains`) | 0 | 0 | 1–3 | 0 | 1 | 80 B |
| XPBD small cloths `sim_xpbd` (`xpbd_small_cloths`, 256 invocations per workgroup) | 0 | 0 | 7 | 0 | 0 | 0 B |
| Cluster refinement `assess` / `rank_cut` / `allocate` / `test_depth` | 0–2 | 0 | 3–5 | 0 | 0–1 | 8,560 B |
| Cluster refinement `pack_cut` (HW compaction + SW queue) | 0 | 0 | 8 | 0 | 0 | 0 B |
| Finer triangles `name_refined` (core) | 0 | 0 | 3 | 0 | 0 | 0 B |
| Displacement `plan` / `pick_split` / `pick_dice` / `place` | 0 | 0 | 4 / 2 / 1 / 2 | 0 | 1 | 144 B |
| Displacement `gather` / `measure` | 0 | 0 | 6 | 0 | 2 | 32,256 B |
| Displacement `split` / `count` | 0 | 0 | 4 | 0 | 1 | 144 B |
| Displacement `dice` | 3 | 1 | 7 | 0 | 2 | 32,256 B |
| VisBuffer `vis_raster_depth` | 0 | 0 | 6 | 0 | 1 | 8,560 B |
| VisBuffer `vis_raster_payload` | 0 | 0 | 7 | 0 | 1 | 8,560 B |
| VisBuffer `vis_unpack` | 0 | 0 | 7 | 2 | 1 | 8,560 B |
| Skinned cluster bounds `pose_skinned_nodes` / `pose_skinned_floors` | 0 | 0 | 6 / 3 | 0 | 0 | 0 B |

The model vertex entry points bind 4 of 8 storage buffers (`model_joints`, `model_instances`, `model_deltas`, `model_words`) and 0 textures; coverage and depth-only fragment passes read at most 1 storage buffer and 4 textures (and zero RTT bindings); and standalone presentation physics/particle compute passes (`emission`, `particles`, `sim_xpbd`) sit in separate passes with zero impact on forward surface limits.

The shaders of a custom Master with parameters bind one more storage buffer, the parameter table (`@16`), in the vertex stage, the forward surface and the mask, whichever of them reads it. The forward surface of models then uses all 8 in a level with baked light and native ray queries.

A level with [baked light](baked-light.md) adds one storage buffer, the probes of the air (`@63`), to `transparent`, `custom_resolve` and `vis_resolve` too. `vis_resolve` then binds 7, and with native ray queries all 8.

## What each binding holds

Every binding is in group 0 unless the table says otherwise. The forward surface shader with tiles reads everything in the table except the glass copies, the `compose_lit` / `ssgi` targets, and the compute-only particle/XPBD buffers. The other lit passes read the subsets in the last column. Sizes are for the standard profile, with compact and mobile in brackets where they differ.

| Binding | Name | Kind | Holds | Size | Also read by |
|---|---|---|---|---|---|
| 0 | `f` | uniform | The frame: camera, sun, cascades, clouds, 64 reflection boxes, counts and settings | 8,560 B | every pass |
| 0, 1, 2 of group 1 (forward) | `scene_color`, `scene_depth`, `scene_filter` | texture, depth texture, sampler | The opaque scene that glass refracts | the internal target | transparent only |
| 0, 1, 2 of group 1 (image) | `indirect_gbuf`, `ssgi_map`, `veil_map` | `rgba16uint` texture, 2D textures | 64-bit packed forward indirect metadata MRT (separated env specular, DDGI diffuse, weights), filtered half-res SSGI, and the distance and share of what transparent surfaces hide | internal × 8 B, half-res × 8 B, internal × 4 B with a transparent surface in view | `compose_lit` only (`ssgi_half` reads `indirect_gbuf` at `@52`) |
| 3 | `oe_shadow_compare` | comparison sampler | Sun cascade filter. The same sampler object as 34 | | probes, live |
| 6 | `field` | storage | Irradiance probes | 64 B a probe | probes (with 7, the updated records), live |
| 8 | `material_map` | 2D texture | Tiling noise for procedural materials, 256² RGBA8 with mips | 349,524 B | live |
| 9 | `tile_sampler` | sampler | Repeating trilinear filter. The same sampler object as 23 | | coverage, live |
| 10, 11 | `materials_rgb`, `materials_orm` | 2D arrays | Material colour and response layers (`texture_store.blood`) | per project | coverage (10), live |
| 12 | `surfaces` | uniform | Material table | 2,048 B | coverage, live |
| 13 | `nodes` | storage | Proxy hierarchy for traced shadows, rays and stateful particle BVH collision | 48 B a node | probes, compose, medium, live, `emission/simulate_*`, `particles/particle` with `sceneLight` |
| 14 | `model_joints` | storage | Current and previous model skinning matrices | 128 B a joint | model vertex stages, visbuffer raster/unpack, GPU skinned bounds |
| 15 | `model_instances` | storage | Per-instance model transforms (current + previous), tint, glow, response, Substrate coat/sheen/blendMask and material refs | 176 B an instance | model vertex stages (`visual`, `visual_depth`, `visual_near`, `visual_far`), `vis_resolve`, live |
| 16 | `oe_mat_params` | storage | Packed custom Master Material named parameter table. Grows with what a frame shows | 16 B a row, from 32 KiB | programmable custom Masters only (`custom_gbuf_surface`, custom vertex/mask/forward); 0 in base `main.wgsl` |
| 22, 23 | `sky_image`, `sky_sampler` | 2D texture, sampler | Sky panorama / procedural LUT (or cloud-coupled sky dome when procedural clouds are active) | per sky (+64 KiB / 16 KiB cloud dome) | probes, compose, medium (23), live, clouds, `particles/particle` |
| 26 | `model_deltas` | storage | Blend-shape, deformation and Substrate slab payloads | per project | model vertex stages, live |
| 28, 29 | `lights`, `clusters` | storage | Lamp records and the 3D froxel cluster words that list them, followed by decals, shadow views, the heights of the ground and [lasting paint](lighting-depth.md#lasting-paint) | 64 B a lamp, up to 256 | probes, compose, medium, live, `particles/particle` with `sceneLight` |
| 32 | `local_radiance` | Cube array (`storage 2D array` in probes) | Hardware reflection probe cubemap array, up to 64 probes (42 on 256-layer devices), six layers a box. While [baked light](baked-light.md) holds, the cubes of the bake with their rougher levels | 18² (8²) × 8 B a face | probes write it as 2D array, live |
| 33, 34 | `local_depth`, `local_filter` | depth array, comparison sampler | The local shadow atlas, with tiles for the colours of [tinted glass](lighting-depth.md#coloured-light-behind-glass) before a lamp (`lamp_panes.blood`) | up to 4096² (2048², 1024²) × 4 B | probes, compose, medium, live, contact (34), `particles/particle` with `sceneLight` |
| 35, 36 | `tile_1024`, `tile_2048` | 2D arrays | 1K and 2K material detail (`texture_store.blood`) | per project | coverage |
| 37 | `sun_distant` | depth array | Two wide sun cascades and the detail cascade | 3 × 2048² (1024², 768²) × 4 B | probes, live |
| 39 | `sun_pair` | depth array | Near and far sun cascades (`sun_shadow.blood`), and a third layer with the colours of [tinted glass](lighting-depth.md#coloured-light-behind-glass) in the near one while there is any (`sun_panes.blood`) | 2 × 2048² (1024², 768²) × 4 B | probes, live; image formation reads it at 8 |
| 40 | `vt_pages` | storage | Virtual page table: its width, then its rows | 4 B an entry | coverage |
| 41, 42, 43 | `vt_cache`, `vt_table`, `vt_filter` | 2D array, uniform, sampler | Virtual tile cache, layer table and its anisotropic filter | 64 MiB budget, 2,560 B | coverage |
| 44 | `lamp_book` | uniform | Local shadow views: 192 rows of face entries, then 512 views of 80 bytes | 44,032 B | probes, compose, medium, live, `particles/particle` with `sceneLight` |
| 45 | `light_profiles` | 2D array | Spot light profiles, read by texel loads | 128² (64²) × 4 B a layer | probes, compose, medium, live, `particles/particle` with `sceneLight` |
| 46 | `lamp_tables` | uniform | The area highlight table and the profile gains, written once | 9,344 B | probes, compose, medium, live, `particles/particle` with `sceneLight` |
| 47 | `cloud_shadow_map` | 2D texture | Sun-aligned volumetric cloud shadow map (transmittance, base/top alt, optical depth); 1×1 white stand-in when dormant | 256² (128²) × 8 B | probes, compose, medium, live, reference |
| 48, 49 | `cloud_color`, `cloud_meta` | 2D textures | Half-res temporally resolved volumetric clouds (radiance + transmittance) and bilateral depth metadata; read via `textureLoad` | half-res × 8 B each | compose, `compose_lit` |
| 50, 51 | `vis_gbuf0`, `vis_gbuf1` | 2D `rgba32uint` textures | Unpacked Visibility Buffer G-buffer (`vis_resolve`) or Phase 3 custom-material thin G-buffer (`custom_resolve`; 32 B/sample, lazy, 0 new binding slots) | internal × 16 B each (lazy) | `vis_resolve`, `custom_resolve` |
| 52, 53 | `rtt_targets`, `rtt_sampler` | 2D array, sampler | Live RenderTarget camera atlas (optical scopes, monitors, mirrors), linked dynamically only when RTT views are active | per project (lazy) | forward shaded passes (`+rtt`) only; 0 non-forward passes |
| 54, 55 | `land`, `land_maps` | storage, 2D array | A landscape’s heights and holes with its settings, and its maps of normals, paths, sand and painted weights | 4 B a corner; up to 2,048² (1,024²) × 4 B × 2 with mips | the ground’s own entry points (`land_*`) only |
| 58, 59 | `traced_scene`, `traced_rows` | acceleration structure, storage | Native hardware ray-query TLAS and triangle-row lookup table (`trace_native.wgsl`, native desktop only) | per scene (dynamic refit) | `probes+rays` (7/8 storage), `forward+tiles+rays` (6/8, `vis_resolve` 7/8, `custom_resolve` 5/8) |
| 60 | `model_words` | storage | The [packed vertices](packed-geometry.md) of all models | about 12 to 20 B a vertex | model vertex stages, visbuffer raster and unpack, pictures of distant models |
| 61, 62 | `baked_uv`, `baked_atlas` | storage, 2D array | Where each vertex of a lit part lies in the atlas of [baked light](baked-light.md), and the atlas | 4 B a vertex; 4 B × 4 layers (2 with `shared`) a texel | `visual_lit` (61) and the surface programs of a level with a bake (62) only |
| 63 | `baked_probes` | storage | The probes that a bake left through the air of its level, for what moves in it | 64 B a probe, up to 32,768 | the surface programs, `vis_resolve` and `custom_resolve` of a level with a bake only |

Native probe updates and native forward shaders add the hardware ray-query acceleration structure at `@58` and its row table at `@59` (`probes+rays` uses 7/8 storage buffers; `forward+tiles+rays` uses 6/8 on surface/transparent, 5/8 on `custom_resolve`, and 7/8 on `vis_resolve`; volumetric cloud shadows add zero storage buffers).

### Indirect MRT, separated SSR & SSGI, and presentation compute passes

- **`Rgba16Uint` indirect metadata MRT (`indirect.gbuf`):** Forward passes pack separated environment specular, DDGI indirect diffuse, specular weight, diffuse tint, and validity bits into one 64-bit `Rgba16Uint` (8 B/sample) attachment alongside HDR color (8 B) and motion vectors (8 B), admitted whenever total color attachments stay within WebGPU's portable 32-byte-per-sample budget without disabling TBDR Early-Z/HSR. `ssgi_half` traces half-res near-field GI reading `ssgi_gbuf` at `@52` and what the filter made of the last frame at `@50` (6 sampled textures, 1 sampler, 0 storage buffers, 1 storage texture `ssgi_out` at `@51`), `ssgi_filter` bilaterally filters it (2 sampled, 1 storage texture), and `compose_lit` binds `indirect_gbuf` (`@group(1) @binding(0)`) `ssgi_map` (`@group(1) @binding(1)`) and `veil_map` (`@group(1) @binding(2)`) on top of `compose`'s 12 sampled textures (15/16 sampled textures, 3/16 samplers, 5/8 storage buffers, 0 storage textures, 3/12 uniforms).
- **Live RenderTarget atlas (`@52`/`@53`):** Linked dynamically only when a scene enables live `RenderTarget` views, taking opaque forward from 13 to 14/16 sampled textures (5 to 6 samplers) and `transparent` / `vis_resolve` from 15 to 16/16 sampled textures (6 to 7 and 5 to 6 samplers), while non-forward passes (`coverage`, `cutout`, `sky`, vertex stages) bind zero RTT slots.
- **GPU particles (`emission.wgsl` + `particles.wgsl`) & XPBD cloth / hair grooms (`sim_xpbd.wgsl`):** Stateless `emit_particles` binds 5/8 storage buffers and 0 textures; opt-in stateful `simulate_particles` binds 7/8 storage buffers (`sprites`, `stats`, `sim_emitters`, `state_in`, `state_out`, `scene_nodes`, `hydro_records`), 1 depth texture (`depth_map` @8), and 2 uniforms (`f` 8,560 B, `sim_params` 48 B); `simulate_sub_particles` binds 6/8 storage buffers and 0 textures; the shared billboard/ribbon/spark draw pass (`particles.wgsl`) binds 1 storage buffer + 1 sampled texture in vertex and 3 sampled textures in fragment, the veil of transparent surfaces among them (a scene with a `sceneLight` emitter links `particle_lamps.wgsl` into it, and the vertex stage then binds 4 storage buffers, 3 sampled textures and 3 uniforms); and the standalone XPBD cloth / Verlet hair-strand compute kernels (`sim_xpbd.wgsl`) bind 1–3/8 storage buffers, 0 textures, and one 80 B uniform (`params`), or 7/8 storage buffers and no uniform for all small cloths at once (`xpbd_small_cloths`). Binding 7 stores the overflow contact lists for panels that exceed local capacity. A later dispatch reuses that buffer for contacts between garments.
- **Liquid emitters (`liquid_shape.wgsl`, `liquid_body.wgsl`, `liquid_surface.wgsl`):** Their own group 1 beside the frame group that render plugins use. `shape` is the exception. It binds the particle states, the table of liquids, the batches to look at, and the strands, drops, draw counts and light that it writes (7 storage), so its group 0 holds the frame and the probes alone (8/8 storage). The layout of the shared frame group counts as 4 storage buffers in every stage that sees it, used or not. `wet` reads the nearest depth, which light it stands in, two sums and the picture behind (5 textures) on top of what the lighting reads, and writes color, motion and depth (16 B/sample). A scene without a `liquid` emitter links none of them.
- **Volumetric clouds (`plugins/atmosphere/shaders/clouds.wgsl`):** Standalone compute passes bind at most 6 sampled textures, 2 samplers, 0 storage buffers, and 2 storage textures.

## What changed

Every change keeps each value the shaders read. The fixtures read the same values before and after, and renders of a fixed frame match bit for bit. Two of the changes cost GPU time: about 2 % of a frame between them in the lighting depth scene. [GPU time](#gpu-time) says which two, how much each costs and what reverting each would give back.

- **The near and far sun cascades share one texture.** They were two 2D depth textures of the same size and format, which a film always replaces together. They are now the two layers of one array at binding 39, or 8 in image formation, and the shaders choose a layer where they chose a texture. A comparison sample of an array layer filters exactly as one of a 2D texture. The cascade draws and plugin passes still see each layer as an image of its own, so the plugin inputs `oe_shadow_a` and `oe_shadow_b` are unchanged. This saves a texture in the forward, probe, image formation, medium and diagnostic passes. It costs about 20 µs of GPU time a frame in the lighting depth scene, and the cost comes from sampling through the array view. The same two layers sampled as two 2D views cost nothing, but they take two bindings. The distant array keeps its own texture, because a film can raise the near and far cascades to 4096 texels while the distant cascades stay at the profile's size.
- **The colours of tinted glass need no binding.** Every pass that reads a shadow map has to know what the glass before it does to the light. They lie in the bits of a depth instead: another tile of the lamps' atlas, and a third layer of the sun's pair. 29 bits hold the share of each colour and the distance of the glass, and `textureLoad` with `bitcast` reads them back. Only `deferred_gi_ibl` reads two textures more than before, the maps of the sun at 37 and 39.
- **A shadow view packs its tile into one word.** A view held a 16-byte atlas rectangle and a texel count. Tiles and the atlas edge are powers of two, and each tile's origin is a multiple of its own size. So the origin in 16-texel steps and the base-two logarithms of the two edges fit in 32 bits. The shader rebuilds the rectangle by multiplying by a power of two, which is exact: `shadows::View::rect` rebuilds it the same way, and a test checks it bit for bit against the old division. A view falls from 96 to 80 bytes, and the 512 views from 49,152 to 40,960.
- **The constant lamp tables have their own uniform.** The 9,216-byte area highlight table and the 128 bytes of profile gains were written once at the end of the book. They now sit in a uniform of their own at binding 46. The book holds only what frames upload: 44,032 bytes, 67 % of a binding. The tables take 14 %, which leaves room for more tables. The extra binding costs about 12 µs a frame in the lighting depth scene.
- **The ground heights lie behind the light list.** They had a storage buffer that only the probe update bound. Now the lists of lamps, decals and shadow views share theirs (29) with them, so every pass with lamps can meet the ground: [reflections](mesh-tracing.md#where-a-ray-meets-no-model) do. The probe update binds one buffer less.
- **The virtual page table is a storage buffer.** The shader only loaded whole 32-bit entries from its R32Uint texture. A buffer that starts with the table's width holds the same entries, so the tile cache is now the only texture the tiles add. It costs a storage buffer in the forward and coverage passes, where 5 and 1 of 8 are now in use.

## Headroom left

- **Probe updates use 7 of 8 storage buffers with ray queries.** The list of probes to update (10) is a 32-bit array that only this pass reads. It could move behind the light list (29), as the ground heights did.
- **The light profiles could leave the texture budget.** They are read by texel loads, so a storage buffer of packed RGBA8 texels with a 256-entry sRGB table would give the same values, provided the table matches the GPU's own sRGB decode. That would free a texture in every lit pass. It would also take the last storage buffer that probe updates have to spare.
- **Two sampler pairs are one object each.** Bindings 3 and 34 both hold the comparison filter, and 9 and 23 both hold the repeating filter. One binding each would free two sampler slots. With 6 of 16 in use at most, samplers are not short.
- **Merging sun cascades further needs one size.** The distant array could take the near and far layers only if a film rendered its distant cascades at the film's size. That would change film output.

## Variables between the stages

WebGPU guarantees 16 locations between the vertex and the fragment stage. The forward shader uses all 16 since decals can stick to a part. The variant with [baked light](baked-light.md) therefore carries the place in the atlas beside `blend_v`, at a location that held a single number.

## Vertex attribute locations

Model per-instance payloads (176 bytes: current and previous affine rows, tint, glow, response, Substrate coat/sheen/blendMask, and material refs) have been moved out of vertex attributes 6–15 into the `model_instances` storage buffer at `@group(0) @binding(15)`.

| Pipeline | Per vertex | Per instance | Locations |
|---|---|---|---|
| Models depth (`visual_depth`) | read from `@binding(60)` via `@builtin(vertex_index)` | fetched from `@binding(15)` via `@builtin(instance_index)` | **0 of 16** |
| Models forward & coverage (`visual`), the sun's cascades (`visual_near`, `visual_far`) | read from `@binding(60)` | 6: portable 4-byte `u32` instance ID (`instance_ids`) indexing `@binding(15)`, keeping indirect cluster draws independent of `INDIRECT_FIRST_INSTANCE` | **1 of 16** (15 free) |
| Scenery and figures | 0–5 | 6–10 | 11 of 16 |
| Far field | 0–2 | 2–4 | 5 of 16 |

The `visual`, `visual_near` and `visual_far` entry points keep a single 4-byte `u32` identity instance-ID stream at `@location(6)` (sliced per placement in `Cuts::draw` and `Cuts::draw_casters`) so indirect cluster draws stay 100% portable without requiring WebGPU's optional `INDIRECT_FIRST_INSTANCE` feature and without duplicating pipelines. `visual_depth` never runs indirect cluster cuts and indexes `model_instances` directly via `@builtin(instance_index)`. Every model vertex stage binds 4 of 8 storage buffers (`model_joints`, `model_instances`, `model_deltas`, `model_words`).

## Visibility buffer & compute rasterizer budget

Small and sub-pixel clustered opaque model patches route through a portable lock-free Reverse-Z Visibility Buffer (`packages/render/src/visbuffer.blood`, `packages/render/shaders/vis_raster.wgsl`, and `main.wgsl::vis_resolve`):

- **Zero 64-bit atomics, zero spinlocks:** uses portable WGSL `atomic<u32>` only. Reverse-Z depths in `(0.0, 1.0]` preserve IEEE-754 order as unsigned `u32` integers under `atomicMax`.
- **Two-stage compute raster + unpack keeps every stage inside WebGPU limits:** `refinement.wgsl::pack_cut` packs indirect dispatch arguments, atomic count, and `SwCluster` entries into a single `SwQueue` buffer at `@binding(13)` (8/8 storage buffers). `vis_raster_depth` (6/8 storage), `vis_raster_payload` (7/8 storage), and `vis_unpack` (7/8 storage, 2/4 `rgba32uint` storage textures) run in separate compute passes for guaranteed cross-pass visibility on Metal, Vulkan, and DX12.
- **Two-texture G-buffer resolve:** `vis_unpack` writes unpacked depth, instance, UV, analytic footprint, octahedral normal, motion vector, vertex color, and analytic tangent into `vis_gbuf0` (@50) and `vis_gbuf1` (@51). `vis_resolve` runs inside `Pass::Forward` with `depth_compare: Greater`, `depth_write_enabled: true`, and `@builtin(frag_depth)`, binding 15/16 sampled textures (16/16 with RTT `@52`/`@53`), 6/8 storage buffers (7/8 with native ray queries `@58`/`@59`), 5/16 samplers (6/16 with RTT), 5/12 uniforms, and 0 storage textures while sharing the full forward PBR, GI, shadow, decal, and virtual-texturing shader (`shade_vis_surface`) with zero `dpdx`/`dpdy` quad artifacts. Targets are lazily allocated only when `shading.visBuffer` is active on a scene with clustered models.

## Decoupled custom-material thin G-buffer budget

Opaque and masked programmable custom Master Materials (`BlendMode::Opaque | Masked`, `Program::Plain`) split material evaluation from lighting via a core-WebGPU thin G-buffer (`custom_gbuf.wgsl::custom_gbuf_surface`, and `custom_gbuf_holes` for masked ones) and a single shared lighting resolve (`main.wgsl::custom_resolve`):

- **Material pass (`custom_gbuf_surface`, lighting-free):** Compiles only `custom_gbuf.wgsl` (~758 lines, invariant to lighting/ray-query/RTT/signal toggles) and writes **2 × `Rgba32Uint` = 32 B/sample** MRT (within WebGPU's baseline `max_color_attachment_bytes_per_sample = 32`, lazily allocated at 0 B VRAM when unused). Binds **1 storage buffer** (`clusters` @29; **2** with `vt_pages` @40), **3 sampled textures** (`material_map` @8, `materials_rgb` @10, `materials_orm` @11; **6** with `tile_1024`/`tile_2048`/`vt_cache`), **1 sampler** (`tile_sampler` @9; **2** with `vt_filter` @43), **2–4 uniforms** (`f` @0, `surfaces` @12, optional `oe_mat_params` @16, optional `vt_table` @42), and **0 storage textures**.
- **Unified lighting resolve (`custom_resolve`):** Compiled once per lighting environment and run inside `Pass::Forward` immediately before `vis_resolve`, reusing `@binding(50)`/`@binding(51)` (`0` new binding slots, keeping `vis_resolve + rays` strictly at `<= 7/8` storage buffers). Binds **4 storage buffers** (**5** with `+rays`), **9 sampled textures**, **3 samplers**, **3 uniforms** (`44,032 B` max), and **0 storage textures**, shading all opaque/masked custom Masters through `shade_lit_surface(...)` with zero material-texture or RTT bindings. See [Custom programmable materials](custom-materials.md).
- **Masked materials test their mask in this pass too (`custom_gbuf_holes`).** The pass draws where the depth equals that of the depth pass. A hole that lies exactly on another surface passes that comparison, so without the test the material would show in its own holes there.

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

- The counts are what each entry point statically reads. A pass that binds more than its shader reads, such as an override, is held to the same layout by wgpu's automatic layouts but not counted here.
- They cover the shaders as the browser links them, plus native ray-query variants for both probe updates (`probes+rays`) and forward passes (`forward+tiles+rays`), and the live RTT variant (`forward+tiles+rtt`). Other native-only paths are not counted separately.
- The frame graph reports two layers for each sun cascade image, because both now share one texture.
- Plugin passes are not counted. They declare their own bindings, and their lighting inputs are unchanged.
- The GPU timings come from one machine, an Apple M3 Max in Chromium with Metal, kept busy at six frames per refresh. Other sessions were compiling and testing on it during some runs.
- Why an array view and one more uniform binding cost time on this GPU is not known. A Metal frame capture of Chromium's GPU process might show it. Other GPUs may pay neither cost, or more.
