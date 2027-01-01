# Shadows and shapes of local lights

Use `Light.shadow` to select a visibility method in a scene edit or project program. Omitting the field selects `"proxy"`, the same occlusion hierarchy used by indirect lighting. Choose `"map"` when a source casts a recognizable silhouette, especially from an animated character, an opening or alpha-tested foliage. Use `"none"` for an unshadowed fill. `Light.source` gives the light a size and shape. A size softens mapped shadows with distance from the caster, and a rectangle or tube also lights as an area light.

```sh
pe --session "$SID" scene.patch --base "$REV" --key window-1 --ops '[
  {"op":"create","id":"window","at":[2,3,1],"components":{
    "Driver":{},
    "Light":{
      "shadow":"map","color":"#ffdeb4","lumens":390,"radius":7,
      "source":{"kind":"sphere","radius":0.05},
      "spot":{"direction":[-2,-3,-1],"inner":21,"outer":35}
    }}}]'
```

`REV` is the current revision, the `revision` that `session.attach` or the last edit returned.

The [complete project](../tests/fixtures/shadows.venom) uses a small game script, a moving caster and both kinds of light. A spot uses one perspective view. A point light uses up to six. The direct surface and participating medium shaders compare receiver depth to the same cached depth images. Diffuse bounce and reflection-probe transport retain the proxy hierarchy. The selection and the source are part of project data and its build identity. They stay out of script observations and driven state hashes.

## Light sources

| `source` | Members and ranges | Diffuse light | Highlight | Soft shadow disk |
| --- | --- | --- | --- | --- |
| omitted | none | point | point | none: the fixed comparison |
| `{kind: "sphere", radius}` | 0.001–2 m | point | widened by the ball | the radius |
| `{kind: "rect", width, height}` | 0.01–20 m each | exact for the panel, one-sided | the lobe integrated over the panel | a disk of the panel's area |
| `{kind: "tube", length, radius}` | 0.01–20 m long, radius 0–1 m, default 0 | exact for the line | the lobe integrated over a ribbon that subtends the line | half the length plus the radius |

A rectangle faces along the entity's local −Z, with its width along local X and its height along local Y. Only its front lights anything. Its lit side carries the flux of a point light of the same lumens, so straight below it the floor receives about four times what a point gives there, and nothing behind it. A tube lies along local X and sends the light of a point of the same lumens evenly from its length. The light's `radius` must exceed the source's reach (a sphere's radius, half a rectangle's diagonal, or half a tube's length plus its radius), and a rectangle or tube cannot also be a `spot`. Validation reports a `light.source` issue. In an edit, `source: null` removes the source. Interpolation blends two sources of the same kind and steps between kinds.

A spot can also take its distribution from an IES file or project an image: see [light profiles](light-profiles.md).

Every lamp, area lights included, is found through the same [light clusters](lighting-depth.md#light-clusters) and shades in the same walk, so area shapes reach plain surfaces, skin, hair, clear coats and glass alike. A mapped rectangle draws the five faces in front of it and skips the one behind its back.

## Shadow atlas

Every mapped face is a square tile of one depth atlas. A face's tile follows its projected coverage. The wanted size is about the light's radius in screen pixels at its distance, times the profile's detail, rounded to a power of two between the smallest and largest tile. When the wanted tiles exceed three quarters of the atlas, the least important large ones shrink first. The importance is the earlier score: source power, coverage, orientation and the previous selection. A tile keeps its size while it is within one level of its wish, so a moving camera does not reshuffle the atlas. A tile two levels too large is exchanged for a smaller one. A tile two levels too small grows into free space, then into the space of parked faces, and last into its own place, so a lone face can take the whole atlas. Right after the atlas grows, a tile one level too small grows as well.

| Profile | Atlas edge at most | Tiles | Detail | Static views drawn per frame | Faces with moving casters per frame | Plugin layers | Memory at most |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Standard | 4096 | 64–1024 | 1.0 | 4 | 24 | 12 × 256 × 256 | 131 MiB |
| Compact | 2048 | 64–512 | 0.6 | 2 | 8 | 6 × 128 × 128 | 32.4 MiB |
| Mobile | 1024 | 32–256 | 0.4 | 1 | 4 | 6 × 128 × 128 | 8.4 MiB |

The memory limit is the atlas at its largest edge, an equal static cache and every plugin layer, all 32-bit depth. Up to 2,048 views are used in a frame, for the first 1,024 lamps. The earlier array held 12 views of 256 texels (6 of 128 in the compact profile) and sent the rest to the proxy hierarchy.

The limits on views and compositions keep live play smooth. A [film](cinema.md) has none: every exposure draws all the faces that have changed, so a lamp beside a swaying plant never falls back to the coarser proxy shadow.

### Atlas size

The atlas follows what the view needs. Each frame sums the texels its requested faces want and asks for the smallest power-of-two edge they fill to at most three quarters, at least the largest tile and at most the profile's edge. A lone face may fill the whole atlas, so a single spot takes an atlas of its own tile's edge. A larger edge is taken at the start of the next frame. A smaller one waits until the held tiles have fitted it for 120 frames (`shrinkFrames`), so a camera turning between rooms does not reallocate on every turn. A project starts with one largest tile's atlas.

A resize happens at the start of a frame, before any view binds the atlas. The renderer creates the new atlas, and a new static cache if there is one, copies every tile that fits to its new place with a depth blit, and rebuilds its bind groups. Views drawn later in a multi-view frame rebuild theirs when they see the change. Requested faces move first, largest tiles first, so the quadtree packs. A tile one level larger than its face wants halves as it moves and keeps the nearest depth of each 2 × 2 texels. A face whose tile does not fit is drawn again. After a grow, tiles that pressure had shrunk take their wanted size. `wantedAtlas`, `wantedTexels`, `shrinkAtlas`, `pendingAtlas`, `shrinkFrames` and `resizes` report it.

A [film](cinema.md) takes the largest atlas that its lamps can fill before its first exposure and keeps it. Every exposure hands out the tiles anew. Otherwise the first frame of a film would have other shadow maps than the same frame after others.

In the [local depth fixture](../tests/fixtures/local-depth.venom), 144 point-light faces seen from afar want 64-texel tiles, 589,824 texels in all, and take a 1024 atlas (4 MiB) in both profiles. Moving the camera close to eight of the lights grows the standard profile's atlas to 4096 (64 MiB) and the compact profile's to 2048 (16 MiB), each on the second frame. Every close face held a tile from the 19th and 20th frame. Back at the far view, both returned to 1024 after 121 and 122 frames, with all 144 faces carried over and cached and none falling back to proxies. Before this change, the atlas was sized once at load, and these faces kept a 4096 atlas in the standard profile and a 2048 atlas in the compact one whatever the view. The [shadow fixture](../tests/fixtures/shadows.venom) has 13 faces and keeps a 2048 atlas (16 MiB) in the standard profile and a 1024 atlas (4 MiB) in the compact one.

A face that lies outside the camera's view is culled and draws nothing. A face that is no longer requested is parked: it keeps its tile and depth, so it returns without being drawn again, until its space is needed. Allocation falls back to a smaller tile, then evicts the parked face seen longest ago, then takes the tile of the least important request. A face without a tile uses proxy visibility.

### Static and moving casters

Reuse requires the same projection and the same caster data within the face's range. Changing a light's colour alone leaves its depth valid, and so does a move of the [frame origin](streaming.md#floating-frame) of a streamed world. Moving a caster redraws only the faces it reaches. When more of them change than a frame may draw, the others keep the depth they have, state `held`, and take turns. No face loses its shadow to a change around its lamp: a shadow a few frames late is hard to see, and one that turns into the coarser proxy shadow and back is not. Only a face with nothing to show uses proxy visibility until it is drawn: one that is new, or whose lamp has moved.

Every caster that a mapped light reaches is drawn, however far the camera is. A model whose [levels share their vertices](lighting-depth.md#sun-shadow-cascades) casts from the simplest one that still looks the same in the texels of the sharpest face that reaches it, whatever the camera shows. [Clustered models](clustered-geometry.md#shadows) cast from the same detail that the camera draws, so light falls through a broken wall where the wall is broken. When that detail changes, a face keeps its depth until its turn: faces that need a draw for any other reason go first, those with nothing to show before those around which a caster changed, and those with the oldest detail follow with what is left of `updateBudget`. While the camera moves, a face waits until the camera has moved, turned or zoomed far enough for its shadow to show it, or for 60 frames. Faces that [sway in the wind](#casters-that-sway-in-the-wind) come before those that wait for detail, until these have waited 60 frames. `refreshed` counts the faces drawn again for new detail in this frame and `waiting` those whose turn is still to come. `clusters` and `cutTurn` of an assignment tell whether clustered models reach the face and which detail it was drawn with.

### Casters that sway in the wind

Wind outdates depth without making it wrong: a few frames later a leaf is a little farther along. A model that sways outdates the faces it reaches in every frame, and wind on terrain cards outdates every face. When more faces sway than a frame may draw, the others keep their older depth and take turns. Their state is `held`. Their shadows are whole, thin posts beside the plants included, and only move in larger steps.

Faces that have nothing to show are drawn first. The draws that are left go to the swaying faces, first to the one whose shadow may step farthest on screen: the longer its wait and the nearer its lamp, the sooner. All faces of one lamp take equal turns. A face that has waited 8 frames goes before all others, however far away it is. While other changes take every draw of a frame, as when a lamp itself moves, the plants' shadows stand still. Everything else that changes a model, such as its place, pose, detail level, bend volumes and moving materials, still counts as a changed caster.

Films hold no depth. Where the wind sways a model or terrain cards, an exposure shows only the faces that it drew itself, as many as live play draws in a frame, and proxy visibility for the others. No exposure depends on what the ones before it drew.

A room of 12 × 12 m with point lights, a bed of 90 plants (8,100 triangles, `amplitude` 0.14 m, wind 1) and six posts shows the difference. It was measured in the standard profile at 960 × 540, with four faces drawn in every frame: the waits over 600 frames, the light over 48 frames in a row. Every light reaches the plants with all six faces.

| | Two lights, before | Two lights | Three lights, before | Three lights |
| --- | ---: | ---: | ---: | ---: |
| Faces with their own depth | 4 of 12 | 12 of 12 | 4 of 18 | 18 of 18 |
| Longest wait of a face | never drawn | 3 frames | never drawn | 4 frames, 6 at the far light |
| Direct light off by more than 0.05, of 518,400 pixels | 29,097 | 243 | 33,382 | 480 |
| Mean error of the direct light | 8.3% | 0.29% | 8.9% | 0.39% |
| Largest step of 99% of the shadow points of a face | | 2.0 px | | 3.7 px |
| Largest step of any point | | 8.1 px | | 16.0 px |

The errors compare with the same frame after every face was drawn again. The steps are those of leaf points cast onto the room by calculation, between two turns of a face. With every face drawn in every frame they would be at most 0.7 px and 2.9 px. The largest belong to leaf tips whose shadows fall on a wall at a grazing angle.

### Casters that move

A character or a door that moves changes in every frame, and would have each face it reaches drawn again, room and all. So a caster that has changed three times within about 15 frames is drawn apart from then on. The first time such a caster reaches a requested face, the renderer allocates a second atlas of the same size for everything else. Static depth is drawn into it once. When a moving caster changes, its faces restore their static depth into the main atlas and draw only the moving casters over it. While all of them rest, nothing is drawn.

A face does that once the casters around it have got half a pixel farther on screen since its last picture, however many frames that takes. A lamp beside the camera follows in every frame. One in the distance takes a new picture every few frames, and nobody sees the difference. A caster that changes without moving, as one that disappears, counts as half a pixel after 8 frames. When more faces are due than `compositionBudget`, those with the largest step go first and the others stay `held`. Unreal spreads its distant lights over frames in the same way.

The pieces of a [broken model](../plugins/destruction/BREAKABLE.md) count as moving from the first moment, so a collapse does not draw the still buildings around it again and again.

A caster stays apart until the level is loaded again, because taking it back would outdate every face it reaches at once.

This is for models with a skeleton, blend shapes, simulated cloth or a material that moves vertices, and for everything that a script, driver or body can move. What the wind sways has [turns of its own](#casters-that-sway-in-the-wind). A change of detail level or a single jump doesn't count as moving. Films draw all casters together, so that no exposure depends on earlier ones. A project in which nothing moves allocates no second atlas. `staticCache`, `staticBytes`, `composed` and `compositionBudget` report it.

Two scenes were compared at 960×540 with a picture in which every face was drawn afresh, over 24 frames of walking. The count is of pixels whose light was off by more than 0.05. Before, each figure outdated the faces it reached, and those beyond the budget fell back to proxies.

| Scene and profile | Exact faces before | Now | Wrong pixels before | Now |
|---|---:|---:|---:|---:|
| Three boxes walking under three lamps, standard | 9 of 18 | 18 of 18 | 2,256 | 0 |
| 24 skinned figures of 15,000 triangles under four lamps, standard | 8 of 24 | 24 of 24 | 2,209 | 0 |
| The same crowd, compact | 6 of 24 | 12 of 24 | 2,660 | 427 |

Once everybody rests, the pictures are identical to the ones before. In the crowd on the standard profile, drawing the figures over 20 faces took 0.7 ms of the M2 Max's graphics card at 1280×720, and the whole frame was no slower. On the compact profile it took 0.3 to 0.6 ms for 8 faces.

### Tiles for tinted glass

A face whose light goes through [tinted glass](lighting-depth.md#coloured-light-behind-glass) has a second tile of the same size, and its view stands right after that of the face. Depth cannot multiply the colours of several panes, so the panes before a face are first drawn into an image with colours, which is as large as the tiles of that frame need, and then packed into the bits of a depth. Shaders read them without one more texture.

The panes of a face are drawn together when one of them changes or moves, whatever the other casters do, and kept until then. Up to `emptyBudget` faces get theirs in one frame, those without any first. A face shows its map only with the colours of its panes, so until then, or where the atlas lacks the room, it stays with its proxy. The image goes once no pane has changed for 240 frames.

Without such glass before a mapped light there is no second tile, no image and no pass. In [`renderer.localShadows`](#inspect-the-result), `glassViews` counts the tiles of this frame, `glassDrawn` those that it drew, and `glassTexels` gives the size for each assignment.

### Plugin layers

[Render plugins](../PLUGINS.md) can read local shadow maps via the core `@group(0)` bindings: twelve matrices, four-bit layer slots for the first 64 lamps and a depth array of fixed layers. Each frame in which a face changes, the renderer copies the most important valid faces into those layers, nearest texel. It copies only while a plugin reads local lights. A plugin therefore sees at most 256 texels per face in the standard profile and 128 in the compact one, and the hard comparison. The plugin lighting check reads them in the browser: its mapped lights fill all 12 layers at 256 texels in the standard profile and all 6 at 128 in the compact one.

## Soft local shadows

A mapped light with a source casts shadows that are sharp where the caster meets the receiver and widen with distance from the caster. The filter searches the light's view around each shaded point for blockers. It reaches twice the source's radius at the receiver, which covers a blocker a third of the way from the source, and at most an eighth of the view, or 16 texels of a small tile. The mean blocker distance `b` and the receiver distance `d` set the penumbra radius `radius × (d − b) / b`, and comparison taps cover a disk of that radius. A disk wider than 16 texels takes up to twice the taps in the table.

- Each tap compares against the depth where its ray meets the plane of the receiving surface, so a wide disk on a slope does not shadow the slope itself.
- A surface counts as a blocker only inside the cone from the shaded point to the source. The floor before a wall is nearer to the lamp than the wall, but shades nothing there. If the search finds blockers only a little outside the cone, they set the width of the disk, and the comparison still keeps to the cone.
- The search taps lie closer together in the middle, because only the inner ones are inside the cone where the blocker is near the receiver.
- If the search finds nothing, four taps around the point itself look for a small blocker between the others. It shades as much as its size does, not as a hard shadow.
- A tap past the edge of a cube face reads the next face. Where the whole disk lies in the face, the taps skip the steps for that, which changes nothing in the picture.

The pattern rotates per pixel, and live frames turn it with the temporal jitter.

Hair takes the width of the disk from here, and measures how deep it lies behind the first surface instead of comparing: see [hair](materials.md#hair). It takes 4 blocker taps and 8 to measure, or 12 and more like other surfaces where the soft edge is wider than two centimetres. The compact and mobile profiles compare four times, as for other surfaces.

| | Compact and mobile | Standard | Film |
| --- | --- | --- | --- |
| With a source | rotated four-tap comparison; 6 blocker taps, 8 comparison taps with `localSoftShadows: true` | 8 blocker taps, 12 comparison taps | 16 blocker taps, 24 comparison taps |
| Without a source, or `localSoftShadows: false` | rotated four-tap comparison | rotated four-tap comparison | rotated four-tap comparison |

The penumbra fixture places a spot with a 12 cm sphere source 4 m up, beside a fin 2.5 m tall. Across the fin's shadow edge the light rises from 10 to 90 percent over these widths in the standard profile. The reference casts rays from each floor point to the source past the fin.

| Distance from the fin | Edge where it meets the fin's side | Soft | Fixed comparison | Ray-cast reference |
| --- | --- | ---: | ---: | ---: |
| 0.3 m | 0.56 m up | 3.3 cm | 2.9 cm | 3.3 cm |
| 1.2 m | 1.5 m up | 11.4 cm | 3.2 cm | 11.9 cm |
| 2.4 m | 2.2 m up | 22.1 cm | 3.8 cm | 23.2 cm |

The key spot's tile was 1024 texels. The widths are measured with the camera 1.3 m away, as the mean of 21 lines side by side with a point every 2.5 mm. Each point is divided by its light without shadows: the lamp shines about 15 percent brighter at one end of a line than at the other, which alone makes an edge look up to 1 cm narrower. The check in the browser looks from 7 m away, where a pixel covers 9 mm and it takes the mean of 3 × 3 of them in steps of 7.5 mm, falloff included. It can miss an edge that is a seventh too narrow, which a test of the renderer measures instead.

## Area lights

Diffuse light from a rectangle is the exact irradiance of its polygon, clipped to the receiver's horizon. Light from a tube is the exact line integral of its axis.

Highlights integrate the engine's own specular lobe over the source as a linearly transformed cosine (Heitz et al. 2016). A table of 24 × 24 cells, roughness against view angle, holds the transform, the lobe's reflectance, the part of it that Schlick's Fresnel term weights, and the reflectance under the lobe's clamp. The table in [`area_lobes.blood`](../packages/render/src/area_lobes.blood) was fitted to `specular()` in `main.wgsl`, capped peak included. A change of that function needs a new fit, and the repository has no tool for it.

The table is stored as half floats in the lamp tables, a uniform at binding 46 that is written once and also holds the light profile gains. It adds no texture. The tables take 9,344 bytes and the shadow view book 44,032, each under three quarters of a uniform binding's 65,536 bytes: see [binding budget](binding-budget.md).

A rectangle integrates over its panel. A tube integrates over a ribbon along its axis turned to face the receiver. The ribbon widens toward its ends so that it subtends what the isotropic line of the tube's diffuse light does. The result is divided by the diffuse light of the same corners and multiplied by the light's radiance, so its shadow, window and power carry over. The Fresnel factor is Schlick's at the half vector of the direction from which the lobe meets the source. As the source covers more of the lobe, it moves to the table's mean over the lobe. A fixed mean gave the rough floor 22 percent too much highlight, because at a grazing view most of the mean comes from the lobe's far tail. A metal's result is bounded by the clamped reflectance. On an anisotropic surface the source is squeezed across the reflected ray by the lobe's stretch, which keeps the lobe's energy.

A sphere keeps the representative point, because a polygon would show its corners in a mirror. Its highlight moves to the ball's point nearest the reflected ray, with the lobe normalized for the ball's angular size, after Karis (2013).

The area fixture hangs a 1.6 m × 0.2 m rectangle 1.16 m above a smooth floor (roughness 0.08) and a rough one (0.6), and a 1.6 m tube above another rough floor. The control draws each as a point at its centre with the same intensity.

| Diffuse, area over point, at the floor | Measured | Quadrature |
| --- | ---: | ---: |
| Rectangle, straight below | 3.092 | 3.093 |
| Rectangle, 0.6 m along | 3.512 | 3.520 |
| Rectangle, 1.2 m along, past its end | 3.54 | 3.61 |
| Rectangle, 0.4 m across | 2.996 | 2.997 |
| Tube, straight below | 0.823 | 0.823 |
| Tube, 1.2 m along | 1.164 | 1.164 |

The remaining 2 percent past the rectangle's end comes from the Fresnel weight of the diffuse term, which follows the light's mean direction. Highlights were read in the specular view. A highlight's region is the pixels of at least half its peak joined to the peak.

| Highlight, 960 × 540 | Region, area | Region, point | Energy, area over point | Quadrature of the engine's lobe | Representative point, before |
| --- | ---: | ---: | ---: | ---: | ---: |
| Rectangle, smooth floor | 324 × 101 px | 70 × 118 px | 2.26 | 2.38 | 1.05 |
| Rectangle, rough floor | 374 × 145 px | 202 × 178 px | 2.48 | 2.40 | 2.75 |
| Tube, rough floor | 369 × 181 px | 202 × 178 px | 1.02 | 0.99 | 1.18 |

The compact profile measured the same energies within 0.1 percent. On the smooth floor the rectangle's mirror image is 321 pixels wide, and the highlight spans 324. The representative point drew it 396 pixels wide with 44 percent of its energy, because its normalization assumes a lobe whose peak rises as roughness falls, and the capped lobe's peak does not.

The [shading fixture](../tests/fixtures/shading.venom)'s brushed sphere compares each lamp's highlight energy with anisotropy on and off. The squeezed transform keeps 0.89 of it for a tube along either axis and 0.88 for a rectangle, against 0.51, 0.73 and 0.46 with the representative point. A point lamp keeps 1.00.

## Switch a feature off for one draw

Draw requests accept these members of [`shading`](lighting-depth.md#switch-a-feature-off-for-one-draw). Each can only remove work.

| Member | Effect of `false` | Report |
| --- | --- | --- |
| `localShadowMaps` | Every mapped light uses proxy visibility. Tiles are kept for the next draw. | `shading.localShadowMaps` |
| `localSoftShadows` | Lights with a source keep the fixed comparison. | `shading.localSoftShadows`: blocker and comparison taps |
| `areaLights` | Rectangles and tubes light as points at their centres. Spheres keep a point highlight. | `shading.areaLights` |

## Inspect the result

Open a [development session](live.md) and query `renderer.localShadows`.

* `atlas`, `largestTile`, `smallestTile`, `capacity`, `updateBudget` and `compositionBudget` give the profile's settings and the current edge. `wantedAtlas`, `wantedTexels`, `shrinkAtlas`, `pendingAtlas`, `shrinkFrames` and `resizes` give the [atlas size](#atlas-size) the view asks for, the edge a resize will take next and the delay before a shrink.
* `requests`, `views`, `cached`, `held`, `updated`, `refreshed`, `waiting`, `composed`, `fallback`, `parked`, `culled` and `evicted` count this frame's faces. `held` counts those whose depth is behind their casters, and `waiting` those of them whose turn is due and still to come. The report of a running desktop game has the same figures under `graphics.lampShadows`.
* `fallback` counts all requested faces using proxy shadows. Its subset `waitingForDepth` counts faces with a tile awaiting usable depth. Only the difference measures faces without room in the atlas. Raising the atlas limit alone will not speed up depth updates.
* `bytes`, `depthBytes`, `staticBytes`, `pluginBytes`, `bookBytes`, `budgetBytes`, `usedTexels` and `freeTexels` give the memory.
* Each entry of `assignments` names its light, face, tile and texels, the wanted texels, range, world-space texel size at one metre, score, age, whether moving casters reach it, `clusters` and `cutTurn` (see [Static and moving casters](#static-and-moving-casters)), and its state: `cached`, `held`, `updated`, `composed`, `proxy` or `parked`. `ageFrames` counts the frames since it was last drawn, and `swayFrames` those its depth is behind the wind. Faces 0 through 5 look along +X, −X, +Y, −Y, +Z and −Z. A cone uses 0 along its own axis.
* `timings` holds one entry per stage measured in the latest resolved batch: `static`, `composition` or `plugin`, with its frame number. A missing measurement has an explanation.

`renderer.report().shading.lightClusters` and `renderer.report().localLights` summarize local-light shadow traversal cost:

* `localLights` lists each active entity `Light` with its resolved `shadow` mode (`"proxy"`, `"map"` or `"none"`). Active local lights are sampled authoritatively from the live project entities (`world.json`) rather than the static `scenery.json` `lights` array, so removing or editing entity `Light` components takes effect immediately without stale scenery entries.
* `shading.lightClusters.proxyLampVisits` gives the per-ray proxy BVH visit cap for lamp shadow rays (`256` standard, `192` compact, `0` / uncapped film). `shading.meshTracing.lampVisits` gives the triangle BVH visit cap (`128` standard, `512` film).
* `shading.lightClusters.shadowModes` counts active lights by path: `unshadowed`, `proxyTraced`, `meshTraced`, `proxyOnlyBudgeted` (proxy lights whose shadows on skin, on hair and in fog come from the boxes alone, because more than two active proxy lights overlap in their cluster cell; standard surfaces trace [the strongest at each point](lighting-depth.md#light-clusters) against the triangles), `mapped` and `mappedFallback`.
* `maxTracedLightsPerCell`, `tracedAssignments` and `cellsWithOverlappingTraced` measure how many proxy/mesh-traced lights overlap inside light-cluster cells.
* `shadowAdvice` reports `status` (`"ok"` or `"warn"`), the observed counts, `guidance` thresholds (`overlapThreshold`, `denseProxyNodes`, `denseMeshRows`, `maxMeshLightsPerCell`), and an actionable `advice` string when overlapping proxy-traced lights walk a dense proxy or mesh BVH, recommending `shadow: "none"` on small decorative/fill lights or `shadow: "map"` on key casters.

## Costs

Measured on an Apple M3 Max in Chromium 151 (Metal) at 960 × 540. Forward times are medians of six alternating blocks of 64 frames per variant, with the median of the paired differences. This GPU changes its clock under load, and the same frame's forward pass varied by up to 0.4 ms between blocks, so smaller differences are not resolved.

| | Standard | Compact |
| --- | --- | --- |
| Soft shadows, penumbra view, against the fixed comparison | +0.14 ms on a 2.7 ms forward pass | not measured: off unless asked for |
| Area lights, three in view, against points | +0.17 to +0.45 ms on 2.6 to 2.8 ms over two runs | +0.30 to +0.69 ms on 1.0 to 2.6 ms |
| 24 mapped lights, against proxy visibility | not resolved: 2.10 against 1.83 ms, paired +0.27 ms | not resolved: 1.44 against 1.46 ms |
| One batch of static depth, while the atlas fills | 0.10 to 0.35 ms for four 64-texel faces | 0.15 ms for two |

The clock keeps one local shadow measurement per 32 frames, so the batch times rest on one to three samples. Those measurements drew every shadow caster of the scene into each face. A face now draws only the instances that reach into its view. A frame that reuses every face draws no local shadow pass at all.

| Memory, `bytes` | Standard | Compact | Earlier layers |
| --- | ---: | ---: | ---: |
| Shadow fixture, 13 faces | 19.2 MiB (2048 atlas, 3 MiB plugin layers) | 4.5 MiB (1024 atlas) | 3 MiB, 384 KiB |
| Local depth fixture, 144 faces seen from afar | 7.2 MiB (1024 atlas) | 4.5 MiB (1024 atlas) | 3 MiB, 384 KiB |
| Local depth fixture, close to eight lights | 64 MiB of depth (4096 atlas) | 16 MiB of depth (2048 atlas) | 3 MiB, 384 KiB |

The local depth fixture took 67.2 MiB and 16.5 MiB in every view when the atlas was sized at load. The plugin layers are allocated whether or not an extension reads them. Each total also counts the 61,440-byte book and the per-view uniforms.

## Verification

```sh
./scripts/with-env venom test --release packages/render/src/lamp_plan_tests.blood
./scripts/with-env venom test --release packages/render/src/lamp_light_tests.blood
./scripts/with-env venom test --release packages/render/src/render_tests.blood
./scripts/with-env venom test --release packages/world/src/light_specs_tests.blood
python3 scripts/author.py tests/fixtures/shadows.venom --out target/shadow-study --browser
node tests/plugins/shadows.mjs target/shadow-study
python3 scripts/author.py tests/fixtures/local-depth.venom --out target/local-depth --browser
node tests/e2e/local-depth.mjs target/local-depth
```

The Venom tests cover the allocator's splits and merges, coverage sizing and culling, growing and shrinking the atlas with tiles carried over, reuse, turns among swaying faces, changed casters and moving casters over held depth, films, moving casters over the static cache, spot, override and parking cases, rectangle faces, plugin layers, the rows of the lamps, the fields of a light and the shaders. The shadow fixture measures linear light at the centre of a panel. Its moving mesh has `gi: false`, so the transport hierarchy cannot supply its silhouette. It checks reuse after a colour change, updates after moves, and that all 13 faces hold tiles larger than the earlier layers.

The [local depth fixture](../tests/fixtures/local-depth.venom) runs in both profiles against controls with one feature switched off. Twenty-four mapped point lights each stand beside a post with `gi: false`. Every post must cast its own shadow with maps and none without them, every face must hold a tile, and the atlas must fill at its update budget. It moves the camera close to eight of the lights and back, and requires the atlas to grow by the second frame and every close face to hold a tile once it settles. Back at the far view the atlas must return to the far view's size within four frames after its delay, with no face falling back to proxies around the shrink and every post still shadowed. The penumbra and area rows are described above. They require a soft edge within 35 percent of the ray-cast reference plus the fixed comparison's width, diffuse light within 5 percent of quadrature, and highlight energy within 10 percent of quadrature on all three floors. It writes `local-depth.json` and screenshots to `local-depth-standard` and `local-depth-compact` in the output directory. Use a fresh output directory on each run.

## Rotated supports and thin panels

The default proxy path first tests axis-aligned bounds. For an opaque rigid piece at least 90 cm long with a longest dimension at least twice its shortest, the renderer can perform a second test against the six transformed faces of its local box. The normals account for reflection, nonuniform scale and shear. This keeps an inclined support from casting a large rectangle through empty space. Mapped lights falling back to proxies, shared plugin lighting, irradiance rays, probe relocation and reflections use the same representation.

The proxy hierarchy evaluates 12 spatial bins over leaf centroids along each axis before partitioning, favoring splits with less projected surface area and falling back to the median for small or degenerate groups. It separates covered proxy leaves (those replaced by traced static triangles) from uncovered leaves so traced rays can skip fully covered subtrees in one jump. Rays skip a whole group on a miss. A ray reaching a rotated leaf first tests its world bounds, then clips against the transformed planes. From frame to frame, each box keeps its place in the hierarchy. Only the groups above boxes that moved get new bounds, and only those rows go to the graphics card, so boxes at rest cost next to nothing. The hierarchy is cut anew when boxes come or go, when more than a quarter of them moved at once, or when the groups have grown by a tenth. Then a group whose set of boxes is the same as before is copied. Each model of 8 boxes or more has a hierarchy of its own, unless its boxes are far apart. A cut fits those of the models that moved and only divides the models among themselves, so a crowd that walks is cheap: 1.0 to 1.2 ms for 500 characters of 70 boxes each, instead of 7.7 ms or more, on a busy M2 Max. Each of these own hierarchies is cut anew in every 32nd cut, since limbs turn away from each other. Rays read about 3 percent more rows than in one cut from scratch. A film builds the whole hierarchy for every picture, because a picture may not depend on the ones before it. The same occluder data feeds indirect probes and the core `@group(0)` lighting helpers used by [render plugins](../PLUGINS.md).

Each qualifying leaf may use one spare 48-byte row in the existing 196,608-row hierarchy allocation. Ordinary nodes take priority. Compare `geometry.visuals.orientedCandidates` with `lighting.orientedLeaves` and `lighting.orientedFallbacks`. Under pressure, the remaining leaves still provide their original world bounds. Skinned, masked, blended and deformed shapes continue through the existing proxy paths. Individual boxes approximate the original surface. Choose a depth map when the silhouette inside a box is important.

```sh
python3 scripts/author.py tests/fixtures/beam.venom --out target/tilted-support
```

The fixture compares an inclined beam with a clear light path, a distant control, a real obstruction and a return to the first pose. It samples the direct term in both graphics profiles.

## Limits

* The atlas shrinks only after the held tiles have fitted a smaller edge for 120 frames, so a camera that leaves a crowded view keeps the larger allocation for two seconds at 60 frames per second. During a resize the old and new atlases, and the old and new static caches, exist together until the copy finishes. A shrink that drops a tile redraws its face within the update budget.
* A scene with many mapped lights fills over several frames at the update budget, and faces wait on proxies until drawn. A film draws them all at once. The fixture's 144 faces took 36 frames in the standard profile and 72 in the compact one.
* An angled bias and bilinear depth comparison reduce acne. Fine contacts can detach, sub-texel details can be lost and point-light face seams can be visible. Small tiles make the fixed comparison and the soft filter coarser.
* The penumbra follows the mean blocker distance, so where a near and a distant caster overlap the edge takes a width between the two. The search stops at an eighth of the light's view, so a source that is large for its distance gives a narrower penumbra than its size implies. A rectangle or tube casts a round penumbra of one radius: a 1.6 m tube softens its shadows by 0.8 m in every direction, not only along its axis.
* A transformed cosine follows the lobe's shape only approximately. Against quadrature of panels at roughness 0.3, 0.5 and 0.8 and views up to 60 degrees from the normal, a dielectric's highlight is within 9 percent in most cases and 15 percent low at roughness 0.8 and 60 degrees. A metal's at roughness 0.3 is within 25 percent, since the cosine does not follow the clamp at the lobe's peak. The table's 24 cells per side are interpolated. A sphere's highlight still uses the representative point.
* The lobe of `specular()` caps its peak below roughness 0.27, so at the smallest roughness a highlight is a plateau carrying about 37 percent of the energy of the GGX lobe it approximates. The anisotropic lobe has no such cap. Area highlights follow the capped lobe, as point highlights do, and on an anisotropic surface take the isotropic table's energy, so on a surface smoother than 0.27, turning anisotropy on brightens a point lamp's highlight up to about 2.7 times and an area lamp's not at all. A change to `specular()` needs the table fitted again.
* The participating medium and the plugin interface treat rectangles and tubes as points at their centres. Plugins read the hard comparison at the earlier resolution.
* Spot lights have no photometric (IES) or projected-texture profile, only the cone's smooth falloff, and the sun's cascades near the camera keep their resolution. Both remain from the original plan for this work.
* The priority system has no guarantee of eventual assignment for every requested view. The shadow mesh follows the normal caster distance and material rules. Camera experiments that replace the light list or inject extra proxy geometry bypass cached visibility for that frame.
