# Lighting depth

The player renderer adds depth cues on top of [forward lighting](forward-lighting.md): ambient occlusion traced from the depth buffer, light clusters, sun shadow cascades, refraction through glass and projected decals. Each one follows the graphics profile, can be switched off for a single draw and reports its settings and GPU timing.

## Switch a feature off for one draw

A draw request accepts an optional `shading` object. An omitted member keeps the profile default. A member can only remove work: a feature that the profile lacks cannot be forced on, and an unknown member rejects the request.

```js
r.draw(game, JSON.stringify({eye, target, fov, shading: {ambientOcclusion: false}}))
```

`renderer.report().shading` holds the settings that the last draw resolved, one object per feature. Where the device supports timestamp queries, each object carries a `timing` member measured on a completed earlier frame, with that frame's number. A missing measurement has an explanation instead.

| Member | Feature | Timed passes |
| --- | --- | --- |
| `ambientOcclusion` | Horizon ambient occlusion | `traceMs` (shared with the sun contact shadow), `filterMs` |
| `lightClusters` | Light clusters; `false` selects the earlier fixed grid | `forwardMs`, `indirectMs`, `composeMs` of the whole passes that evaluate lamps |
| `shadowCascades` | Distant sun cascades; `false` keeps the near and far pair | `sunShadows.timing.distant`, one depth pass per cascade drawn |
| `sunDetail` | [Detail sun cascade](sun-detail.md), finer than the near one, over the near part of the view; `false` shades from the near cascade | `sunShadows.detail.timing`, its depth pass |
| `softShadows` | Sun shadow edges that widen with distance from the caster; `false` selects the fixed comparison | none of its own: compare `forwardMs` with and without it |
| `refraction` | Bent, blurred and tinted view through glass, and the opaque scene reflected in smooth glass; `false` selects straight blending | `transparentMs` of the pass that draws every transparent surface |
| `decals` | Projected decals; `false` leaves every surface unpainted | none of its own: `forwardMs` of the pass that paints and shades every opaque surface |
| `meshTracing` | Probe rays, glossy reflections and proxy lamp shadows traced against static mesh triangles; `false` keeps the box proxies. See [traced meshes](mesh-tracing.md) | `indirectMs` and `forwardMs` of the passes that trace |
| `localShadowMaps` | [Local shadow atlas](local-shadows.md#shadow-atlas); `false` sends every mapped light to proxy visibility | `localShadows.timings`, one entry per depth stage |
| `localSoftShadows` | [Soft local shadows](local-shadows.md#soft-local-shadows) for lights with a source; `false` selects the fixed comparison | none of its own: compare `forwardMs` with and without it |
| `areaLights` | [Rectangle and tube lights](local-shadows.md#area-lights); `false` lights them as points at their centres | none of its own: compare `forwardMs` with and without it |
| `lightProfiles` | [Photometric and projected spot profiles](light-profiles.md); `false` gives each spot its plain cone | none of its own: compare `forwardMs` with and without it |
| `decalMaps` | Textured decals; `false` paints each with its flat colour | none of its own, as `decals` |

The sun settings report under `shading.sunShadows`. Clusters, soft shadows and decals share the timing of the passes that evaluate them. When glass is in view, transparent surfaces draw in a pass of their own, so `forwardMs` then leaves out the lamps, shadows and decals of blended surfaces, which count in `transparentMs`.

## Ambient occlusion

Ambient occlusion replaces the earlier depth comparison in three fixed directions, which darkened the whole pixel, direct light included, by up to 13.8 percent per direction. The new pass integrates the visible part of the hemisphere above each opaque surface from the depth buffer and applies the result to ambient light only.

The trace runs at half resolution in the `contactTrace` compute stage. For each texel it takes a few screen directions, rotated from texel to texel, and walks outward on both sides. The steps widen with distance and end at the screen footprint of a 1.1 m radius, or at the largest reach in the table below where that is shorter, so a surface close to the camera traces less than 1.1 m. Each side keeps the highest horizon it finds. A sample loses influence as it nears 1.1 m in world space, so a distant wall does not darken an open floor. The visible arc between the two horizons is weighted by the cosine to the surface normal, which comes from depth differences. A flat open surface returns exactly one.

The `contactFilter` stage then averages a 5 × 5 neighbourhood. It compares each neighbour with the depth plane of the centre texel, so a wall seen at a grazing angle filters as one surface while a silhouette stops the kernel. The composite upsamples the result with depth weights.

The rotation and the stride of the steps repeat every 3 × 3 texels, with nine different pairs. The filter weighs a row of texels 1, 2, 3, 2, 1, which is a box of three applied twice, so every average holds each pair with the same weight. Every row and every column of the nine covers the whole range of both, so that a strand only a few texels wide sees all of it. Before, the pattern was noise that did not repeat. Its weights differed from place to place, and layers of pale hair showed soft blotches of about eight pixels. The temporal resolve could not settle them, because it compares its history with the 3 × 3 pixels around.

Measured along straight pale hair on Compact, over 14 frames, as a root mean square of 255:

| | Uneven at rest | Uneven in a slow move | Flicker at rest | Flicker in a slow move |
| --- | --- | --- | --- | --- |
| Noise | 3.3 | 2.6 | 1.9 | 2.1 |
| Noise, twice the samples | 2.5 | 1.7 | 1.9 | 1.7 |
| Repeating pattern | 1.9 | 1.3 | 1.9 | 2.0 |
| No occlusion | 1.3 | 0.6 | 0.9 | 1.0 |

Twice the samples would have cost 1.2 to 3 percent of a Compact frame at 1920 × 1080. The pattern takes no more samples than the noise. Film frames have no filter and keep the noise.

`render.sweep` leaves the jitter out unless asked. To judge noise as it looks in play, pass `jitter: true`.

The forward pass stores, in the alpha of the opaque color target, the share of each pixel's light that came from indirect diffuse and ambient specular terms after aerial perspective. The composite scales the occlusion by that share. A crease in direct sun or lamp light therefore keeps its direct light, and emissive surfaces are unaffected. A blended surface, glass included, scales the stored share by the light it lets through, so occlusion darkens the opaque surface seen through it and not the blended surface's own light. Particles and water receive no occlusion.

| | Compact | Standard | Film |
| --- | --- | --- | --- |
| Directions × steps per side | 2 × 3 | 3 × 4 | 6 × 6 |
| Depth samples per texel | 12 | 24 | 72 |
| Largest screen reach | 12% of height | 18% of height | 20% of height |
| Resolution | half | half | full, inline |

Occlusion fades out between 80 and 112 m from the camera and where the radius covers fewer than two pixels. In live frames the pattern stands still. When it turned with the temporal jitter, whole strands of hair flickered in step. Film frames have no temporal history, so they trace more directions at full resolution inside the composite.

The pass also carries the existing short sun contact shadow in the same texture, so `traceMs` with occlusion off is the cost of that shadow alone. On an integrated Radeon 890M at 1280 × 720 the standard profile traced occlusion in about 0.45 ms and filtered it in about 0.07 ms. The compact profile traced it in about 0.29 ms at the same size.

### Limits

Occlusion sees only what the depth buffer holds. Geometry behind the camera, outside the frame or hidden behind a nearer surface casts none, so occlusion can change at screen edges and as an occluder leaves the view. Thin objects occlude like thick ones. Skinned and animated meshes take part through depth like any other opaque surface. Normals come from depth, so a normal map does not change the occlusion. Behind a blended surface the share shrinks by the surface's opacity rather than by its brightness, so a bright reflection on glass over an occluded crease still loses a little light.

## Light clusters

A level may place any number of local lights. One picture shows up to 1,024 of them. When more shine, the renderer picks those that look largest from the camera (distance against radius), dims the last of them so none goes out at once, and keeps eight rows for a film. A light keeps its row while it shows, so its shadow maps stay. `cellLights.sharedWithoutRoom` in the frame report counts the lights that wait. A light that a glowing mesh names (`emissive`) must be among the first 255 and always shows.

On a compact city map set `graphics.extendedLightGrid` to `"on"` to cover 2,048 m and keep separate light lists for different heights. The equivalent shading override is `extendedLightGrid: true`. It leaves geometry and shadow settings alone. On compact, `"auto"` and `"off"` use the original two levels of vertical columns. Standard and film draws already use three levels with height slices. Setting `lightClusters: false` always selects the fixed grid.

| Light grid | Widths in metres | Most cells per level (X × Y × Z) | Lights per cell |
| --- | --- | --- | --- |
| Fixed | 128 | 16 × 1 × 16 | 8 |
| Compact | 128, 512 | 16 × 1 × 16 | 16 |
| Extended compact | 128, 512, 2,048 | 32 × 4 × 32 | 64 |
| Standard or film | 128, 512, 2,048 | 64 × 4 × 64 | 255 |

A shaded point reads the finest level containing it. Each level follows the camera focus in steps of 8, 32 or 128 m horizontally. In a 3D grid the four height slices on each level are 4, 16 or 64 m tall respectively. For dense scenes the renderer can double a level's horizontal cell size until it reaches 16 cells across. Surface lighting, probe updates, local reflections and lamp scattering in air share the lists. A lamp can light a visible surface from off screen.

A lamp wholly within a finer level can skip the coarser ones. Lamps beyond the last level share its edge cells. In a full cell the live renderer favors lights with higher power divided by squared distance to the cell center. If distant lights disappear, inspect the overflow report while moving the focus. A larger grid takes longer to build but may shorten the light list for a pixel.

Where more than two lights reach a point, interactive standard draws shade those with proxy shadows (`lamp_next` in `light.wgsl`) first as if nothing were in their way. Then the strongest at that point trace their shadows against the triangles, one after another, and the light that does not arrive is taken back. Once the lights that are left send less than 20 percent of the light the point surely has, nobody looks for their shadows. Between 20 and 40 percent a shadow fades in, so no edge shows where the tracing ends. Nothing is drawn by lot, so the picture holds still without any help from temporal antialiasing. Up to eight such lights at a point have shadows from triangles, and weaker ones have those of the boxes. Diagnostic views (`lampIrradiance`), offline film, compact, skin and hair look for the shadow of each light as they come to it.

`shading.lightClusters` gives levels, `heightSlices`, `heightSliceSizesM`, `cellSizesM`, the number of list entries, the largest cell and `overflow`. During overflow, `partialLightSlots` and `omittedLightSlots` list zero-based light indices that lost some or all of their cells. `lightOverflow` and the plugin light statuses now describe these cells. The 3D froxel cluster buffer takes 1,216 KiB of GPU memory and the light buffer 64 KiB.

Clusters add no pass. Their cost is the extra lamps that each pixel evaluates inside the forward, indirect and composite passes. To measure it, draw the same frame with `shading: {lightClusters: false}`, which restores the earlier 2D fixed grid: one level, eight lights per cell and the first 64 lights. Compare `forwardMs` in `shading.lightClusters.timing`, or the forward pass in the public trace.

Prior 2D-column baseline measurements on an integrated Radeon 890M at 1280 × 720 in the standard profile: the level lookup itself added no measurable forward time where both paths held the same single lamp (2.38 ms either way); twelve lamps over one spot took 3.41 ms against 2.97 ms for eight; a street lit by light 113 took 1.70 ms against 1.52 ms. The same figures for cells stacked in height have not been measured.

### Limits

Vertical stratification covers 4 bands per level (16 m at level 0, 64 m at level 1, 256 m at level 2); lamps stacked further apart vertically fall into the coarser levels or saturate at the outer Y slices. Mesh emitters name their lamp in eight bits: a light that drives an emissive mesh must be among the first 255. [Render plugins](../PLUGINS.md) link against the core `@group(0)` lighting bindings. Film shots and diagnostic camera light overrides sent through the engine remain limited to 64 lights, and each staged level to 64.

## Separated specular SSR & screen-space near-field GI (SSGI)

Opaque forward passes pack separated environment specular radiance (`ambient_spec × through`), forward DDGI diffuse (`gi × through`), GGX specular albedo (`spec_weight × through`), and `diffuse_tint × through` into a colour attachment of [64 bits a pixel](binding-budget.md#indirect-mrt-separated-ssr--ssgi-and-presentation-compute-passes). Compact has none. In `screen.wgsl::compose_lit` (`@group(1)` bindings 0–1; standalone `@group(0)`-only callers keep `screen.wgsl::compose`):

- **Separated specular SSR**: on a depth-buffer reflection hit, `compose_lit` subtracts the forward `env_spec` and adds `spec_weight × hit_rgb` weighted by hit confidence, replacing traced/probe specular cleanly without darkening diffuse or double-adding over traced reflections.
- **Short-range SSGI**: on Standard and Film profiles (`!compact` and GI enabled), two half-resolution compute passes (`ssgi_half` and slope-aware 3 × 3 depth-plane `ssgi_filter`) march short cosine-weighted depth rays (2.8–7.5 m; 4 × 6 on Standard, 8 × 10 on Film) against reprojected previous-frame HDR history (or current opaque radiance on resets/disocclusion/Film) with horizon/thickness/backface rejection and blend into DDGI via an energy-preserving uniform-furnace formula. In play, each frame's rays count for 8 percent and the rest is the filtered result of the last frame, wherever that showed the same place. Until 24 December every frame stood alone, which left bright specks on the walls beside a lit doorway. On the Compact profile, both SSGI compute dispatches are skipped completely (1 × 1 dummy targets, zero GPU cost). `renderer.report().shading.screenSpaceGi` reports enablement, half-resolution dimensions, and memory bytes. GPU pass timings for SSGI and separated specular SSR have not yet been measured on hardware.

## Sun shadow cascades

The sun had two shadow maps: a near one sized to the view and a far one 148 m wide, so nothing farther than 74 m from the camera focus received a sun shadow. Two wider cascades now follow them, as layers of one depth array at the same resolution.

| Cascade | Width | Texel, standard | Texel, compact | Drawn |
| --- | --- | --- | --- | --- |
| Near | 18 to 56 m, from the view | 0.9 to 2.7 cm | 1.8 to 5.5 cm | movers every frame, the rest when the [view changes](#near-and-far-views) |
| Far | 148 m | 7 cm | 14 cm | the same, and plants in the wind at least every third frame |
| Distant 1 | 384 m | 19 cm | 38 cm | at most every second frame; every third in the compact profile |
| Distant 2 | 1,024 m | 50 cm | none | at most every fourth frame |

Standard maps are 2,048 texels square and compact maps 1,024. The compact profile stops at the 384 m cascade by default. For a city view, set `graphics.outerSunCascade` to `"on"` to add the 1,024 m cascade at the current profile’s resolution. The corresponding shading override is `outerSunCascade: true`. The map covers 512 m from the focus along either axis and uses the existing distant depth array. Moving casters cost an extra draw into this layer. Choose `"off"` to stop at 384 m on larger profiles, or `"auto"` for the profile default. Low shadows or `shadowCascades: false` disable both distant maps. Film frames keep every cascade on every frame.

A model whose levels [share their vertices](../plugins/modeler/src/guide.md) casts into each of these maps from the level that still looks the same at that map's own texels, whatever the camera shows. Its shadow then costs what the map can hold, also for a figure close to the camera. Nothing has to be set for it. It holds for the detail cascade and for [the maps of lamps](local-shadows.md) too.

For a dense scene, set `graphics.distantCasterLod` to `"on"` to choose simpler authored meshes for opaque casters on the 384 m and 1,024 m maps. Each map uses the model diameter in shadow texels with the same detail thresholds and geometry setting as the view. Two texels count as one pixel, because the narrowest filter of these maps already spreads an edge over more than that. It can save work even for nearby objects when an entire vehicle spans only a few shadow texels. Check the silhouettes where the layers meet. The renderer keeps the camera range when a simpler section is missing or costs more. Cluster cuts, wind, vertex effects, simulated cloth and cutout geometry keep their own paths. Local light maps, close sunlight and offline frames are unchanged. The default `"auto"` and `"off"` follow camera detail. Inspect `graphics.shading.distantCasterLod.enabled` and the per-layer caster counts to compare runs.

A shaded point uses the finest cascade that contains it and blends into the next one across the outer 12 percent of each cascade, so the change in texel size does not show as a line. With distant cascades on, a cascade contains the sphere of half its width around its centre rather than its whole square. A low sun stretches the square's footprint far along the ground, past the casters that the cascade drew. The last cascade fades to open sun across its border, so shadows reach 512 m from the focus in the standard profile and 192 m in the compact one. With `shadowCascades: false` the pair keeps its squares and ends at the far cascade's edge, as before. Indirect probe updates read the same cascades with a single comparison.

A distant cascade keeps the light view it was last drawn with, and each one snaps to its own texel grid, so a skipped frame shades with a consistent map. On its turn it takes a new view only when the focus has moved by more than 1/128 of its width, 3 m or 8 m, or the sun has turned by more than one texel at half its width, 0.056 degrees in the standard profile. Until then its static depth is reused, and only casters that move are drawn over it. A sun that jumps by more than four such texels, a new page and a camera cut do not wait for the turn. A caster that moves inside a distant cascade can lag its shadow by up to three frames there.

In play, plants cast from their windless shape into the distant cascades, so a steady wind does not outdate their depth. The near and far cascades, up to 74 m from the focus, still sway. Films draw every cascade with wind and with the exact sun of each exposure.

### Near and far views

The clock of a day cycle turns the sun a little in every tick. The near, far and detail cascades keep their light view meanwhile, so their static depth is drawn once and only what moves is drawn over it in each frame. A cascade takes a new view when

- the sun has turned by 0.056 degrees, one texel at half the width of a standard map. That is every 14th frame of a day of 24 minutes at 60 frames a second. Compact maps have the same limit, half of one of their texels, because their edges are hard;
- the focus has moved by more than 1/128 of the width, 14 cm for the smallest near cascade and 1.2 m for the far one;
- or the near cascade's width has changed by 1/32.

A slow sun moves one of them per frame. The others wait up to half as long again, so the redraws don't fall together. A sun that jumps, or that turns by more than one and a half times the limit in every tick, changes all of them at once, and so do a cut, a restore and a streamed world that moves its origin.

A new view keeps the texel grid in place at the focus and turns it around that point. Otherwise the grid would hang on the world's origin and slide under every edge as the sun turns. Shading uses the sun's exact direction, which is at most one and a half times the limit, 0.08 degrees, away from that of the map.

Still casters that only change their detail level keep the depth they were drawn with for up to 8 frames, because a walking camera refines some model in most frames. In the far cascade, plants that only sway are drawn in every third frame if nothing else moves there. In between they move by a small part of its texel. A caster that moves is drawn in every frame, also while it is out of the camera's sight.

Films hold nothing. Every exposure draws every cascade for its own sun.

A yard of 420 finely modelled pylons, 200 fences, 160 swaying trees and two walkers was measured on an M2 Max under the sun of a 24 minute day, camera standing. All values are milliseconds of graphics time.

| | Near, before | Near, now | Far, before | Far, now |
| --- | --- | --- | --- | --- |
| Standard, 1280 × 720 | 0.25 | 0.09 | 1.77 | 0.61 |
| Standard, 2560 × 1440 | 0.27 | 0.10 | 3.88 | 1.03 |
| Compact, 1280 × 720 | 0.15 | 0.07 | 1.19 | 0.35 |

The frame in which a cascade takes a new view still pays for the whole cascade. The copies of static depth that this needs come out of the [shadow pool](graphics-memory.md) and are the first to go when it is full. A creeping sun now uses as many as a still one: up to 48 MiB more than before in the standard profile and 12 MiB more in the compact one. Without a copy a cascade is drawn whole whenever something in it moves.

Casters were collected within about 140 m of the eye. Each distant cascade now collects its own list: every caster within the cascade's half diagonal of the focus, which leaves a margin past the sphere for a tall caster outside it. With distant cascades on, the near and far pair also takes casters by distance from the focus, so a camera far from its focus leaves no unshadowed ring around it.

The two layers take 32 MiB in the standard profile and 8 MiB in the compact one. A third layer of the same array holds the [detail cascade](sun-detail.md), an 8 m square over the near part of the view. On an integrated Radeon 890M the courtyard scene drew one distant layer in 0.15 ms. At the standard refresh rates that averages to about 0.11 ms per frame. Reading four cascades instead of two took the forward pass from 3.00 ms to 3.06 ms at 1280 × 720.

## Soft sun shadows

The fixed comparison filter gave every shadow edge the same width, about one map texel. The standard and film profiles now search the map around each shaded point for blockers. The mean blocker distance sets the radius of the comparison disk: 3.5 cm per metre between caster and receiver, at least about one texel and at most 45 cm. A shadow is therefore sharp where a post meets the ground and soft at the far end.

| | Compact | Standard | Film |
| --- | --- | --- | --- |
| Filter | rotated four-tap comparison, or the soft filter with `softShadows: true` | blocker search and variable disk | blocker search and variable disk |
| Blocker taps | 0, or 6 | 8 | 16 |
| Comparison taps | 4, or 8 | 12 | 24 |

Each tap follows the plane of the receiving surface, so a wide disk on a slope does not shadow the slope itself. The tap pattern rotates per pixel. Live frames also turn it with the temporal jitter so that the temporal resolve averages more taps. With `jitter: false` it is fixed. A search that finds no blocker, or only blockers, skips the comparison taps. The search reaches 0.5 m, or 24 texels of a map of 2048 where that is less, so a cascade with coarse texels cannot produce a penumbra wider than its search.

Soft filtering has no pass of its own. It runs inside the forward pass for every sunlit opaque or transparent pixel. On an integrated Radeon 890M at 1280 × 720 it raised the courtyard forward pass from 3.06 ms to 3.83 ms.

### Limits

The penumbra follows the mean blocker distance, so where a near and a distant caster overlap the edge takes a width between the two. The fin in the test fixture measured 7.5 cm at its base and 27 cm at 4.6 m. [Render plugins](../PLUGINS.md) read the near and far shadow pair via the core `@group(0)` bindings. Rigged actors of the earlier cast system keep their own caster range around the eye. Local lights have a [soft filter](local-shadows.md#soft-local-shadows) of their own.

## Shadows of glass

A pane of the `glass` [family](materials.md#setting-a-layer) shades what is behind it by the light that it keeps, for the sun and for lamps with a shadow map. Their light also takes its colour.

### Coloured light behind glass

The sun and a lamp with `shadow: "map"` light what stands behind tinted glass in the colour of the glass, so a stained window lays its picture on the floor. This covers all surfaces, skin and hair, and the beam in fog and mist. What stands before the pane keeps the colour of the light. Several panes one behind the other multiply. The sun, and a lamp with a [`source`](local-shadows.md#light-sources) of some size, blur the picture with the distance from the glass, by the same disk as the edge of a shadow.

There is nothing to switch on. The colour of a piece is that of its view through the glass: its `color`, texture and vertex colours, by the layer `weight`, and deeper at a slant. A [material of your own](custom-materials.md#light-that-passes) can set the share of each colour in its code. A piece that casts no shadow, with `castsShadow: false` or as clear glass, leaves the light as it is.

Each face of a lamp that such glass stands before gets a second tile in the [shadow atlas](local-shadows.md#shadow-atlas), as large as its own. It holds the share of red, green and blue that passes, each in 64 steps by its root, and the distance of the nearest pane in 2,048 steps of the lamp's range. It is drawn again when a pane before the face changes or moves, and kept otherwise. Without tinted glass before a mapped lamp there is no tile, no pass and no image for it.

The sun has the colours in the view of its [near cascade](#sun-shadow-cascades), in a third layer of the same size, with one step in two less for red and blue and 8,192 steps of the map's depth for the distance. The layer is there once tinted glass has stood in that view. It is drawn when the view or a pane in it moves. Beyond the near cascade such glass casts the grey shadow described below, and the border fades from one to the other.

These still have no colour:

- Lamps without a shadow map, and the shadow maps that [render plugins](../PLUGINS.md) read.
- Light that a pane reflects or scatters, and light that comes to it from other surfaces.
- What stands between two panes before one lamp takes the colour of both.
- Code with a pattern that moves by `p.seconds` alone keeps the picture that it had when its tile was drawn. Move it with a parameter.

### In shadow maps

Clear glass, smooth or frosted, casts no shadow and is left out of the shadow maps. So is any glass that lets at least four fifths of the light through, which includes a faint tint. A deeper tint, or a lower layer `weight`, casts a deeper shadow.

A shadow map holds one depth per texel, so where the sun's light takes no colour, beyond its near cascade, tinted glass is drawn into a share of the texels. That shadow is grey, also behind coloured glass, and has the same depth from every direction. They are spread evenly over each block of 4 × 4, and the soft filter turns them into an even shade. The four fixed taps of the compact profile would show them as a grid. There, glass that casts less than half a shadow casts none, and any other casts a full one.

Shadows used to follow the angle between a pane and the sun, for lamps too, and random texels made them. A closed car with a seat behind clear panes showed the difference. The first two rows give the light on the seat, compared with panes that cast no shadow. The last two give how far a pixel of the panes stands out from its neighbours on average, for panes with a layer weight of 0.65:

| | Before | Now |
| --- | ---: | ---: |
| Clear panes, low sun | 92% | 100% |
| Clear panes, mapped lamp at night | 38% | 100% |
| Panes of weight 0.65, low sun, car at rest | 0.9% | 0.4% |
| Panes of weight 0.65, low sun, car driving | 1.2% | 0.7% |

Lamps without a shadow map see glass as a box that takes away the light the glass keeps, 13% for clear glass and more for a tint. So does bounce light. `castsShadow: false` still takes any pane out of the shadow maps. Where the shadow of such glass is grey, a faint grain can remain in it.

## Refraction

Glass showed the scene straight behind it, whatever its shape or index of refraction. A surface of the `glass` [family](materials.md#setting-a-layer) now bends the view by its `ior`, blurs it by its layer roughness, tints it by its colour and reflects the opaque scene around it.

When glass is in view, the forward pass ends after the sky. The renderer copies the opaque color target into `refractionScene` and draws every transparent surface in a second pass, the `refraction` stage, which reads that copy and the scene depth. A frame without visible glass makes no copy, and keeps the single pass unless a custom material [fades near the scene](custom-materials.md#soft-edges-near-the-scene).

For each glass pixel that faces the eye, the shader refracts the view ray into the surface and follows it for the thickness of the piece. The point it reaches, projected back to the frame, is where it reads the scene. The thickness is measured when the model loads, by rays from the faces of the piece to its other side, and is at most 0.75 m. The four panes of a lantern are therefore as thick as one pane, and a hollow bottle is as thick as its wall, even though each is a single piece. Each body of a piece has one thickness, that behind its largest faces. A piece that the scene turns into glass with an override uses the thinnest extent of its bounds:

* Behind a flat face the piece is a sheet that deep. A window seen head on is unchanged and shifts the view by a few millimetres at a slant.
* Behind a curved face the piece is a solid that wide, crossed fully at its middle and not at all at its rim, so a ball or a bottle acts as a lens.

Vertex normals are stored in eight bits, which is too coarse to size a solid from. Their change across a pixel only tells a flat face from a round one.

The blend keeps the scene straight behind, scaled by what the glass lets through in its darkest channel. The shader adds the scene along the bent ray, less that share of the straight one. Blended surfaces farther back therefore stay visible through the glass, unbent. Panes behind each other multiply their tint. Where a tint is strong, the brighter channels come out up to about a third too bright through two panes. A tap that lands on a surface in front of the glass is replaced by the straight view, so a post in front of a glass ball does not appear inside it. The far side of a solid adds its reflections but hides next to nothing, because the near side already replaces what is behind it. Near the frame border the bent ray returns to the straight one.

Both broad sides of a thin pane get the same light, because the normal of the far side is turned to the eye. So the near side draws what the two add up to, and the far side is dropped before it is lit. From the place of a pixel on the pane, the shader works out where the view ray leaves the glass. Where it enters or leaves through the narrow rim, both faces draw as before.

The player finds these panes itself when the level loads (`packages/render/src/glass_measure.blood`), so a project has nothing to set. A pane is a closed mesh with two equal, parallel rectangles across one of its axes. It is at most 5 cm deep, at least 12 times as wide as that, and has at most 12 percent of its surface in its rim. A unit box that the scene stretches into a window counts. Where a piece has several [bodies](#from-back-to-front), each can be a pane. Everything else still draws both of its sides:

* a single sheet, a bent, round or arched pane, a thick block, and a pane that stands askew in its own axes
* glass with a texture, changing vertex colours, a second layer, a custom material or a skin, and glass that a simulation or a morph bends
* a piece whose detail page has loaded, and a view model
* a pane within a few centimetres of an eye, where the near plane could cut its near side away

On an RTX 4090 Laptop GPU at 2560 × 1440, a pane 3 cm deep that nearly fills the frame takes 2.8 ms instead of 5.5 ms in Chrome, and 2.3 ms instead of 6 ms in the compact profile. In the native player it takes 2.7 ms instead of 4.9 ms with ray queries, and 2.6 ms instead of 4.5 ms with rays in software.

Coloured glass absorbs the scene it shows. Its colour, times the base colour of its texture if it has one, is raised to a power that sets how much light passes: 0.43 × the path length at full layer weight, down to 0.18 × the path length at weight 0. The path length is how far the bent ray travels through the piece relative to its thickness, at most 3. Head on through a flat piece it is 1, so a red pane at full weight keeps `color^0.43`. A slanted view through a flat piece travels farther and absorbs more. The rim of a curved piece is thinner and absorbs less.

Where glass is too smooth to blur the scene, the red and blue channels bend with an index lower and higher than `ior` by 0.024 × weight × (1 − roughness). Sharp glass therefore splits colours slightly where it bends the view most, and a flat pane seen head on does not.

Glass whose layer roughness is under 0.35 and that lies within 64 m also reflects the opaque scene. The shader marches along the reflected ray through the scene depth, 12 steps in the standard profile, 6 in compact and 24 in film, and refines the first crossing in 3 halving steps. Closer than 4 m the steps shrink with the distance to the glass, so a lantern in the hand is searched as finely as a window across the room. The hit, weighted by the Fresnel term, replaces up to 78 percent of the lit surface. It fades out with roughness from 0.08 to 0.35, with distance from 44 to 64 m and toward the frame border. A ray that turns back toward the camera or leaves the frame finds nothing, and the glass keeps its probe and sky reflections. Debug views draw glass without refraction, tint or these reflections.

Polished glass at full layer weight scatters no light, whatever its colour: it shows what it lets through and what it reflects. Rough glass is hazy as well. Light that meets a rough face from within, too flat to leave, comes back out in front, spread in every direction. Each face throws `0.22 × x² / (x² + 0.28)` of the light back as matte light in the colour of the glass and holds the same share of the view back, with x = roughness² / cos of the angle to the eye. Head on that is 1 percent at roughness 0.35, 4 at 0.5, 13 at 0.8 and 17 at 1. The formula is fitted to rays traced through a pane with two rough faces. A lower weight lets that share of the surface catch light as paint does.

What a lower weight holds back and the matte light it catches count once for a closed piece, at the side that faces the eye. The other side only reflects. Each side of polished glass takes away what it reflects and nothing else, so a clear pane lets 92 percent through. Both sides used to catch light and hold it back, and each took another 5.5 percent. A white pane in a room, seen head on, in steps of 255 for green:

| Pane | Behind it | Before | Now | Path tracer |
| --- | --- | --- | --- | --- |
| Weight 1, polished | pale wall | 136 | 143 | 152 |
| Weight 1, polished | dark wall | 51 | 53 | 37 |
| Weight 0.65, polished | pale wall | 142 | 139 | 136 |
| Weight 0.65, polished | dark wall | 122 | 99 | 88 |
| Weight 1, roughness 0.35 | pale wall | 141 | 149 | 152 |
| Weight 1, roughness 0.35 | dark wall | 80 | 65 | 62 |
| Weight 1, roughness 0.5 | pale wall | 141 | 155 | 141 |
| Weight 1, roughness 0.5 | dark wall | 74 | 74 | 73 |
| Weight 1, roughness 0.8 | pale wall | 125 | 152 | 153 |
| Weight 1, roughness 0.8 | dark wall | 68 | 111 | 129 |

Glass that glows itself looks as before. For shadows and bounce light clear glass keeps 13 percent, about what a pane holds back from light that comes from everywhere (about 15 percent).

Layer roughness spreads the ray. Of the rays that cross a pane with two rough faces, half stay within a slope of `0.835 × a / (1 + 0.85 × a²)`, with a = roughness², and the rest go much wider. Two bells come within 1.2 percent of that: one with 65 percent of the light and a width of 0.65 of that slope, and one with the rest and a width of 1.8. The blur grows with the distance from the glass to the scene behind it, and half of the light stays within a quarter of the frame height at most. When any visible glass is rough, the copy gets half-size levels down to a few texels, each from a ring of eight reads that comes close to a bell. Their alpha holds the mean depth, so the width of the blur follows what lies as far around as it reaches and leaves no outlines. Each bell is a ring of taps on the level whose texels close the gaps between them. More taps on a finer level are rounder: even the faint rim around a lamp is then within 10 to 15 percent of a circle. The rings stand still, because glass keeps next to no history and would show a changing pattern as grain. A tap that lands on a surface in front of the glass doesn't count, but such a surface can still bleed into the coarse levels around it.

The [composite](#separated-specular-ssr--screen-space-near-field-gi-ssgi) adds the finest shade, bounced light and mirror images of the surface that a pixel shows. Glass that blurs its background hides all of that, because it would stay sharp and draw the outline of what the glass blurs. So the shade in corners is missing behind frosted glass. The air counts up to the mean distance of the blurred scene.

| | Compact | Standard | Film |
| --- | --- | --- | --- |
| Scene taps per pixel of rough glass; smooth glass takes 1 | 8 | 8 | 16 |

The copy and its levels take 9.4 MiB at 1280 × 720. Neither the copy nor the level passes carry a timestamp, so compare whole GPU frame times for the full cost. The figures below are the median difference between adjacent 14-frame blocks with and without `refraction: false`, on an integrated Radeon 890M at 1280 × 720:

| View | Standard | Compact |
| --- | --- | --- |
| The fixture's four glass pieces, head on | +0.46 ms on a 4.2 ms frame | +0.34 ms on 3.4 ms |
| The same pieces at a slant, where smooth glass reflects the scene | +0.42 ms on 4.4 ms | +0.36 ms on 3.6 ms |
| A pane filling the frame, head on | +0.31 ms | +0.20 ms |

Most of the frame with the full-screen pane is the shading of the glass itself, which costs the same with refraction off. A view without glass costs nothing.

### From back to front

Glass draws from back to front. The panes of a lantern, or all windows of a house, are often one piece, so the player splits the mesh of a glass piece into its bodies when the level loads (`packages/render/src/glass_measure.blood`). A body is what hangs together by shared points, along with anything inside its bounds, such as the inner wall of a bottle. The bodies are sorted by their middles, among each other and with all other glass. A body that draws both of its sides draws the faces that look away from the eye first and the others over them. In a small lantern whose four panes are one piece, the light of the glass was 1 to 8 percent off before, and is now within 0.2 percent of a lantern with four pieces.

For a model with a page of its own in a cell of a [streamed world](streaming.md), the cook puts the triangles of each body in one run (`bodies::arrange`). Such a page comes and goes, and has no room for a second list of them.

These draw in the order of the mesh:

* a piece of more than 32 bodies or 20,000 triangles
* a piece whose bodies are less than about 24 pixels wide, since each body is a draw of its own
* a piece of several bodies with a custom material, a skin, a morph or a loaded detail page

### Limits

Only the opaque scene is refracted. Another transparent surface, a particle or water seen through glass keeps its straight position. A thin flat pane does not show the offset of a real pane's two faces at its edges. A thin pane that draws one side for both shows the highlight of a lamp once, not twice side by side. Where several faces of one body look toward the eye, as on a ring or a bent tube, the order of the mesh decides which covers the other. The thickness comes from bounds, so a piece that is thin along no axis of its own, such as a pane modelled on a diagonal, refracts as a thicker one. Geometry outside the frame cannot be refracted into it or reflected in it. Frosted glass blurs by the mean distance of what lies around a place, so something that touches the glass looks as blurred as if it stood farther back. Clouds are drawn into the finished picture and stay sharp behind it. Absorption applies only to the opaque scene: a blended surface farther back keeps its colour. With `refraction: false`, glass neither tints nor reflects the scene.

## Decals

A `Decal` component turns its entity into a box that paints the surfaces inside it. Its colour replaces the base colour of lit opaque and blended surfaces before any light reaches them, so a decal is lit, shadowed and occluded like the surface it covers.

```sh
pe --session "$SID" scene.patch --base "$REV" --key tag-1 --ops '[
  {"op":"create","id":"tag","at":[0,0.05,4],"components":{"Decal":
    {"size":[2,1,2],"color":"#c02010","shape":"disc","edge":0.3,"roughness":0.2}}}]'
```

`REV` is the current revision, the `revision` that `session.attach` or the last edit returned.

| Field | Range | Default | Meaning |
| --- | --- | --- | --- |
| `size` | 0.001 to 64 m per axis | required | Width, depth along the projection, and length of the box, before the transform's scale |
| `color` | sRGB hex triplet | required | Base colour painted inside the footprint |
| `opacity` | 0 to 1 | 1 | Share of the surface colour that the decal replaces |
| `shape` | `box` or `disc` | `box` | `disc` fills the ellipse inside the footprint and leaves its corners |
| `oneSided` | boolean | `false` | Paints only surfaces facing the brush's local +Y when enabled |
| `pooled` | boolean | `false` | Combines all wet footprints on the receiver in one film above ordinary paint |
| `edge` | 0 to 1 | 0.1 | Fraction of the footprint, from the rim inward, over which the decal fades |
| `roughness` | 0 to 1 | surface's own, or the texture's | Replaces the roughness under the decal by the same coverage |
| `texture` | surface asset ID | none | Paints the surface's colour times `color`, with its opacity, normal, roughness and metalness |
| `metallic` | 0 to 1 | surface's own, or the texture's | Replaces the metalness under the decal by the same coverage |
| `normal` | 0 to 2 | 1 | Strength of the texture's normal map |
| `emission` | 0 to 128 | 0 | Light the decal gives off, as a multiple of its colour, or of the colour of `emissive` |
| `emissive` | surface asset ID | none | A second surface whose colour, times `color`, is the light the decal gives off |

With `pooled` the renderer combines coverage, tint, normal and material at
each pixel, independent of the order in which impacts arrive. Overlap fills
gaps between the edges. A thin film retains more of the receiving surface's
texture than a deep one. The simulation controls the footprint, roughness and
drying time. Leave `pooled` off for ordinary, ordered layers such as signage.

The box projects along local −Y. On a wall, rotate the brush so its +Y points along the wall's outward normal. By default both faces can receive paint. With `oneSided: true`, the reverse face receives no colour, glow, normal or material change. The decal fades over the outer tenth of its depth at each end of that axis, and on surfaces that run along the axis, where a footprint would smear into a streak. A surface takes the full decal where its normal is within 63° of the axis and none past 81°. A flat decal takes the metalness of a covered surface away by the same share. One with `metallic` or a texture replaces it. Baked lightmap light on a covered model takes the same change of colour. Glass and the glowing meshes of lamps are unchanged, and decals do not reach the sky, water or particles. Set [`receivesDecals`](models.md) to `false` on a Visual that should ignore all decals.

**Textured decals.** `texture` names a surface asset, imported as a PNG or a map archive with `settings.kind:"surface"`. The texture spans the box: its top edge toward the box's −Z and its left toward −X, before the entity's rotation. So `u` of the texture grows along +X and `v` along +Z. On a wall whose outward normal is +Z of the world, `rotation:[0.7071068,0,0,0.7071068]` (90° about X) stands the texture upright. Its opacity multiplies the decal's, its normal map bends the covered surface's normal in the box's own frame, scaled by `normal`, and its roughness and metalness replace the surface's unless `roughness` or `metallic` is set. `emissive` adds light from a second surface, times `color` and `emission`; without it, `emission` makes the decal's own colour glow. The mip level comes from how the box's coordinates change across the pixel, worked out from the surface's position, not from a difference between neighbouring pixels, so the level holds right up to the decal's edge and where the box crosses a corner. A decal whose surface is missing paints its flat colour, and `missingSurfaces` names it.

```sh
pe --session "$SID" scene.patch --base "$REV" --key sign-1 --ops '[
  {"op":"create","id":"sign","at":[0,0.04,4],"components":{"Decal":
    {"size":[1.6,1,1.6],"color":"#ffffff","texture":"hazard-sign","emissive":"hazard-glow","emission":4}}}]'
```

Decals follow their entities. A running game moves, hides and fades a decal with the presented pose of its entity, parents included, and its `opacity` multiplies the entity's own. Where decals overlap, a later one in scene order paints over an earlier one.

**Runtime attached, bone-tracked, and skinned decals.** Gameplay scripts can spawn and update up to 2,048 deterministic runtime decals via `decals: { spawn, set, remove, clear }`. Marks that stay for good go in [`stain`](#lasting-paint). When `attach` names an entity, three optional flags control surface-locked projection:

- `bone`: names an animated rig bone or socket (`1–128` bytes) on `attach` so the decal follows that bone's interpolated world transform.
- `targetOnly`: restricts projection strictly to fragments belonging to the attached entity (zero spillover onto adjacent floors, walls, props, or colliding characters).
- `localSpace`: projects in the attached mesh's undeformed bind/local vertex space (while culling against the actor's or bone's live world position) so scorch marks, cuts, and impacts deform cleanly across animated skinned joints. Implies `targetOnly`.

Use `oneSided` on a scene `Decal` or a `spawn` or `set` item passed to `pe.Frame.decals`. For a skinned impact with `localSpace`, supply the brush position and rotation in the mesh's bind pose. This example paints the upward-facing side of a sleeve at a known bind-pose position.

```json
{"spawn":[{"id":"ink","attach":"sleeve","localSpace":true,"oneSided":true,"translation":[0.2,1.3,0],"size":[0.08,0.03,0.08],"shape":"disc","color":"#523229"}]}
```

Send `{"set":{"ink":{"oneSided":false}}}` to restore two-sided projection. Omitting the field in a patch keeps its current value. The flag tests facing, so keep the box shallow when several layers face the same way. Use `targetOnly` or `localSpace` to keep marks off other actors.

When an outfit changes its skin weights but keeps its original bind coordinates, pass a `remount` list in the same decal batch. For example, `{"remount":[{"attach":"coat","oldBone":"leftThigh","bone":"pelvis"}]}` redirects the lookup for live local marks on that actor and bone. The batch resolves each original mount once, after spawn and set. The projector in mesh coordinates, paint order, birth time and fade stay unchanged. An expired mark stays gone. Each source pair must be unique within the batch.

A frame draws up to 4096 decals: the scene's, of which the nearest to the camera focus stay when there are more, and the ones that a running game spawned. The scene's come first and the spawned ones get the rows that are left. When there are too many, those in view stay before those out of view, and the larger ones before the smaller. A scene with 4096 visible decals of its own leaves none.

A running game keeps 2048 spawned decals, and the oldest make room for new ones. `game.budgets.world.decals` in the project changes that number, for example `"budgets":{"world":{"decals":8192}}`. A higher number costs memory and time on the processor for each decal, but the limit of a frame stays. One batch may change 4096 decals, or as many as the game keeps if that is more. Validation reports `decal.bounds` for a field out of range.

Decals are found in two nested 64 × 64 grids of 4 m and 16 m columns around the camera focus. Each column lists the decals whose footprint, seen from above, reaches it, in scene order and then by age. The wider level saturates to its edge columns, so a decal more than 512 m from the focus is still found beside it. All lists share one pool of 65,536 entries, so a crowded spot takes what it needs: one column can list 4095 decals, or 32 in the compact profile, where that bounds the loop. When a column or the pool is full, the scene's decals stay and the oldest spawned ones leave the list first. The grid and decal rows, 24 words each, follow the [light clusters](#light-clusters) in the same storage buffer, with two words per material slot after them that tell the forward program where a material's [relief map](materials.md#relief-maps) is. Together they take 688 KiB of GPU memory. Only the part in use is written, and only when a decal moves or fades, the grid moves a column, a draw switches decals or their maps on or off, or the material table changes.

`renderer.report().shading.decals` gives the count of decals in the scene, how many are `active` this frame and how many of those are `textured`, `cellLimit`, `cellSizesM`, the `largestCell`, `assignments`, the entries in use of the `poolLimit`, `overflow`, the entries left out because a column or the pool was full, and `missingSurfaces`. `shading.decalMaps` says whether textures are used and lists the channels a texture supplies.

Decals add no pass. Each shaded pixel looks up its column and tests every decal listed there, so the cost is inside the forward pass and grows with the decals that share a column. To measure it, draw the same frame with `shading: {decals: false}` and compare `forwardMs` in `shading.decals.timing`. On an integrated Radeon 890M at 1280 × 720, the fixture's decal view, with at most three decals in a cell, took 0.08 to 0.11 ms longer in a forward pass of 1.8 to 2.1 ms, in either profile. A floor under sixteen overlapping decals took 0.6 to 0.9 ms longer in the standard profile on a 2.6 ms forward pass, and eight of them 0.3 ms longer in the compact profile on 2.1 ms. The figures are medians of paired differences between alternating blocks of frames, since this GPU lowers its clock under CPU load and then every figure grows about 2.5 times. A textured decal costs a little more than a flat one: on an Apple M3 Max at 1280 × 720, the fixture's sign, over about an eighth of the frame, took 0.11 ms longer than the same decal with `decalMaps: false` in the standard profile and 0.07 ms longer in the compact profile, medians of twelve paired blocks of 48 frames, against a forward pass of 2.2 to 2.6 ms. Textured decals are on in every profile; the Mobile profile draws them as Compact does. `tests/e2e/material-depth-timing.mjs --shots decals --paired` repeats the measurement.

#### Lasting paint

Blood, soot, tracks and other marks that no rule changes or takes away again go in the `stain` list of the same batch. The game keeps them in a log, which costs a tick nothing. The renderer paints each one once into squares of the plane it lies on, so a picture costs the same with fifty stains or fifty thousand, and stains that overlap join into one film with one clean edge: more paint in a spot makes it thicker, darker, smoother and better at hiding what is below. The project sets graphics memory aside first, and without that a batch with `stain` is refused:

```json
"budgets": {"world": {"stainMiB": 48}}
```

```json
{"stain":[{"translation":[2.1,0,4.3],"size":[0.3,0.06,0.24],"texture":"splat","color":"#5c080b","opacity":0.95,"roughness":0.4}]}
```

A stain takes `translation`, `rotation`, `size`, `color`, `opacity`, `shape`, `edge`, `roughness` and `texture`. It paints what faces its local +Y, on everything there that takes decals, and stays in place for good. `clear` wipes all of them. Anything that fades, moves with an actor or is changed later is a `spawn`. Of a texture only the color and the alpha count. The film makes its own relief.

Each square has 128 texels a side and takes 66 KiB. Texels are 4 mm up to 14 m from the eye, 16 mm up to 56 m and 64 mm up to 224 m. Squares go to the nearest paint first, and what has no fine square shows the next larger texels, so a small budget softens the far paint and drops none. A picture paints only the parts of the squares that got new stains, in up to 256 squares, and no more in all than 24 whole squares hold. It takes up at most 4096 stains. Both go nearest first, so a level that opens with many of them fills in over the first pictures.

### Limits

A decal's texture is one surface stretched across its box: there is no tiling, atlas region or animation. Its normal map bends the normal under it but does not shift the texture as a height map would. A decal covers whatever faces along its axis inside its box, so a deep box over a table paints both the top and the floor beneath it. Keep the depth small. The grid has no height, so stacked decals on different floors share a column, and a pixel under one floor tests them all. Light probes do not see decals: a red decal does not tint the light that bounces off its surface, and a glowing one lights nothing around it.

## Verification

```sh
./scripts/with-env venom test --release packages/render/src/painter_parity_tests.blood
./scripts/with-env venom test --release packages/render/src/lamp_grid_tests.blood
./scripts/with-env venom test --release packages/render/src/cascades_tests.blood
./scripts/with-env venom test --release packages/render/src/decal_rows_tests.blood
./scripts/with-env venom test --release packages/render/src/render_tests.blood
python3 scripts/author.py tests/fixtures/lighting-depth.venom --out target/lighting-depth
node tests/e2e/lighting-depth.mjs target/lighting-depth
```

The Venom tests cover per-draw overrides, the lists of lamps, the cascades, decal rows and cell lists, and the shaders. The browser fixture draws each feature against a control with that feature switched off, in both profiles, and compares linear light. For occlusion it requires a darker wall crease and box base, an unchanged open floor and wall, and less darkening at a box base that a lamp lights directly. A crease seen through a half-opaque glass pane must lose less than 70 percent of what the same bare crease loses. For clusters it looks at light 113 on a 950 m street, 1 km from the origin, which the fixed grid cannot hold, and at twelve lamps over one spot, of which the fixed grid keeps eight. For sun shadows each draw sets a sun, since the fixture has none. Two towers stand 150 m and 360 m from the focus: both must cast a shadow with distant cascades, neither without them, and only the nearer one in the compact profile. The edge of a fin's shadow is measured in metres at its base and near its tip. It must stay under 10 cm everywhere with the fixed comparison, and with soft shadows stay under 10 cm at the base and exceed both 12 cm and 2.5 times the base at the tip. For refraction, bright bars stand behind a glass ball, a flat pane, a rough pane and a red pane. The ball must change the bars behind it and the pane must not. The rough pane must cut their contrast by at least 40 percent, and the red pane must keep less than 75 percent of their light. Pixels outside glass must not change by more than 0.5 percent, and a bright post in front of the ball must not appear in the glass beside it. For decals the fixture reads base colour and roughness through the diagnostic views, so light does not enter the result. A box decal must replace the floor colour inside its footprint, and a disc must fade over its soft edge and leave the corners of its footprint. A half-opaque decal must mix with the floor and with the top of a crate inside its box, and none may paint a wall or crate side that runs along its axis. A decal turned toward the wall must paint the wall and end at its box. Surfaces outside every decal must not change by more than 0.5 percent, and a decal with a roughness must change the roughness under it and nothing else. A fifth, textured decal on the floor paints a striped sign from the surface asset `decal-sign`, with a green ring of light from `decal-glow`; both come from `tests/fixtures/lighting-depth.assets`, written by `tests/fixtures/material_depth_assets.py`. It is drawn three ways: textured, with `decalMaps: false` and with `decals: false`. Its dark border must keep its own colour right up to the decal's edge, where a mip level taken from neighbouring pixels can go wrong, its clear corners must leave the floor unchanged, and its stripes must keep their full contrast. Metalness and roughness must follow the texture's, its normal map must bend the floor's normal, and the ring must glow where the rest of the decal does not. With its maps off it must paint its flat white across the box. It writes `lighting-depth.json` to the output directory and screenshots of each feature to its `lighting-depth-standard` and `lighting-depth-compact` folders. Use a fresh output directory on each run.
