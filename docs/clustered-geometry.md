# Clustered geometry

A large model can draw several resolutions at once. A foreground wall may need leaf triangles at its nearest corner, an intermediate mesh farther away and no geometry behind an occluder. The browser chooses these regions every frame. Each site has a resident parent even when the network stalls. The model may stand still, move with the simulation, such as a door, a vehicle or debris, or bend with a skin and its clips. Detail pages live in a fixed budget per profile and leave it least recently needed first. Geometry choices belong to presentation and never enter the game state, collision scene or replay.

## Author a model

Use the [model importer](models.md) through `asset.import` or a licensed `fab.import` with `kind:"model"`. Set `settings.visual:true` for conversion of smaller glTF files. These optional import settings control the scene cooker.

```json
{
  "visual":true,
  "triangles":80000,
  "clustered":{"leafTriangles":192,"pixelError":1.25,"pageKiB":144}
}
```

* Clusters are off unless asked. `true` or an object builds a hierarchy at cook time, whatever the model's size. With no `clustered` key, or `false`, the model keeps conventional levels. Scenery prototypes follow the same switch. [When to turn clusters on](#when-to-turn-clusters-on) gives the measured guidance, and `geometry.visuals.clusterAdvice` in `renderer.report()` says for each conventional model whether clusters would likely pay.
* `leafTriangles` ranges from 64 to 512 and controls the partition target. `pageKiB` ranges from 32 to 2,048 and controls the packing target for model data. A sibling set is atomic and may exceed the target. Scenery prototypes share the original named page.
* `pixelError` ranges from 0.05 to 64. The default is 1.25 at Standard. Compact multiplies this value by 1.65. This controls the projected simplification estimate, without promising an exact pixel difference on textured or perforated surfaces.
* [`nearSupportKiB`](near-support.md) requests an extra 0 to 32 KiB of source faces per asset to reduce gaps on close approaches. It defaults to zero. The scene budget may reduce the allocation.
* A placement whose transform the simulation drives keeps the hierarchy. This covers a `Driver`, a body that is not static and any child of either. See [Moving placements](#moving-placements).
* A skinned model and a model playing clips keep the hierarchy. See [Skinned models](#skinned-models). When a model asks, a bound deformation on any placement (`animated`), a blend shape (`deformed`), a [material program](custom-materials.md) that moves vertices (`displaced`), or a translucent surface or transmissive material (`transparent`) keeps the entire shared model on its ordinary path. Every other opaque or masked material program shades the clusters like the built-in materials do. The same applies to irreducible meshes and hierarchies beyond the scene budget. An invalid `clustered` object fails the build. Inspect `refinement.conventional` for the reason keyed by model slot. Repeated copies share the source buffers and pages, with independent cuts per instance, whether they move or not.
* A clustered model takes no [baked light](baked-light.md). It keeps the live light, and `scene.bake` lists it under `left`.
* An alpha-tested surface keeps its covered area at every level. See [Cutout coverage](#cutout-coverage).
* Input triangle limits still apply. Leaf triangles recover the imported fine mesh after any preparation and reduction. A conventional `threshold` controls whole-model transitions where a hierarchy is absent.

### Change a prepared model

Use `models.refinement` on an existing `model` or `prototype`. This keeps the packed mesh, textures, dependency records and source grants intact. A rebuild chooses the new page layout. The prepared digest comes from `asset.inspect`. The download digest in a provenance record identifies another file.

This `script.run` body reads the current revision, previews the change and stages it on the same base. Supply a prepared model ID in `ctx.input.id`. The optional `contourSupport` setting keeps extra source faces around outlines in coarse pages. Measure startup bytes, page handoff and coverage on representative cameras before retaining it. See the [interrupted-stream experiment](g10-interrupt.md#remaining-contour-differences).

```js
const id = ctx.input.id
const base = ctx.revision
const original = await call("asset.inspect", {revision:base, id, verify:true})
const change = {
  base, id, digest:original.asset.digest, mode:"on",
  settings:{contourSupport:true, pageKiB:144}
}
const preview = await call("models.refinement", {
  ...change, dryRun:true, requestKey:ctx.task+"/preview"
})
if (!preview.details.changed) return {revision:base, details:preview.details}
return await call("models.refinement", {...change, requestKey:ctx.task+"/apply"})
```

`mode:"on"` asks for clusters and replaces the whole `clustered` setting. Omitted settings use defaults. `mode:"off"` records `clustered:false`. `mode:"auto"` removes the setting, which keeps conventional levels just as `off` does. Omit `settings` in both cases. To recover a previous override, inspect `details.previous` in the response. A missing value is represented by `null`. A mismatched asset digest, invalid field or stale base fails without changing the asset. The receipt includes the verified byte hash, resolved settings and users. Whether an asked-for model keeps its hierarchy still depends on its placements in the next build.

## Inspect the draw

For a model that stays on the conventional path, [measured LOD advice](model-lod-advice.md) can improve the whole-model startup stream. Its measurements do not describe cluster parents or cuts.

Use the same public tools through CLI, MCP or Psychoscript. In this `script.run` body supply a sealed build, an entity and a camera with an eye and target in world metres. A fixed camera and a zero error target make a useful worst-case streaming test.

```js
const common = {
  build:ctx.input.build, entity:ctx.input.entity, camera:ctx.input.camera,
  width:800, height:500
}
const route = await call("geometry.residency", {...common, requestKey:"static-route"})
const fine = await call("view.diagnose", {
  ...common, camera:{...common.camera,clusterError:0},
  passes:["color","wireframe","ids","depth","cost"], requestKey:"leaf-view"
})
const pages = await call("view.records", {evidence:fine.evidence, table:"pages", limit:100})
const delayPages = pages.rows.filter(p=>p.id!==0 && p.nodes>0).map(p=>p.id)
const base = await call("view.diagnose", {
  ...common, camera:{...common.camera,clusterError:0}, delayPages,
  passes:["color","wireframe","ids","depth","cost"], requestKey:"parent-view"
})
const fallback = await call("view.records", {
  evidence:base.evidence, table:"clusters", tag:base.subject.low, query:"fallback"
})
return {route, before:base.refinement, after:fine.refinement, fallback}
```

Choose a subject whose projected interior exceeds the five-pixel coverage margin. In larger scenes page the records to obtain all detail IDs. Pass a build without `entity` to `geometry.residency` for the existing Four Banners route. It also checks the roster, paired rigs, proxies and simulation. Supplying an entity runs the general static-scene route.

`delayPages` withholds positive page IDs for the inspection. The foundation remains available. `camera.clusterError` overrides both quality profiles in pixels. At zero, every intersecting branch requests its children until it meets a missing page or leaf. In isolated diagnostics `camera.clusterDepth` defaults to false so another object cannot hide the subject before its isolated draw. Set true for the normal occlusion path.

| Observation | How to use it |
|---|---|
| `view.records` table `pages` | Page ID and digest, bytes, residency, participating nodes, selected nodes, substitutions and the request state `missing`, `prefetch` or `none`. |
| Table `clusters` | Entity tag, instance, slot, piece, bounds, parent, level, pages, source range and packed destination. Selected nodes report `parent` within budget, `fallback` while waiting or `leaf` at the finest level. A refined parent opens its children. A closed branch reports `descendant`. Rejected nodes report `frustum`, `occluded` or `inactive`. `indices` describes ordinary geometry, `supportFirst` and `supportIndices` locate optional source faces and `drawnIndices` counts the actual submission. When a placement draws only its floor, `floor` is `apex` or `roots` on each of its rows, and its first node carries the floor's indices. |
| Table `bounds` | Posed bounds and submitted triangles from the selected spans, including parent substitutions. |
| `renderer.geometry` | `visuals.refinement` and `prototypeRefinement` are asynchronous summaries. Compare the observed frame and feedback frame. Inspect latest and peak counts, error, page misses, selected triangles, failed transfers and allocation. The published worker emits the corresponding `game-passes` performance marks. |
| `await renderer.clusterSnapshot(offset,limit)` | Parse the JSON for an exact readback of the last frame, with 4,096 node rows by default and 8,192 maximum per call. Check `omitted` before assuming all rows were returned. Validation walks the complete buffers on every read. This observation waits for GPU work and belongs outside frame timing. |

The residency route holds detail, installs a partial set and then delivers the remaining pages in reverse order. It checks the protected region against both parent and mixed cuts, reads GPU commands and tests the same camera with depth rejection on and off. It requires exact subject identity, material and depth records, bounds axial half-float variation elsewhere to one adjacent value, and records raw colour differences separately. A stable proxy digest and simulation digest are part of the verdict.

## How streaming works

1. The cooker partitions by material and triangle-centroid extent. It welds duplicate corners with identical attributes, locks exposed edges across child boundaries and simplifies with normals and UVs. See [What simplifies](#what-simplifies). It splits a set of triangles where the fewest edges cross, because the points on a border cannot move. Bounds enclose descendants. Parent errors accumulate in object units. The roots of a small model are in the foundation, and those of a large one [stream](#what-stays-in-memory). All direct children of a node share one verified page. Children of another node can arrive first.
2. The CPU submits placement matrices and coarse visibility. WebGPU transforms each node bound, intersects the frustum and projects the accumulated error using focal length, nearest depth, obliqueness and a scale bound that includes shear. The previous detailed choice persists to 80% of the target. Prefetch begins at 62%. A camera cut removes that history.
3. The GPU opens a node when the children are wanted and available. Otherwise it keeps the node or rejects its whole branch. A depth prepass supplies current-frame maximum depths in 8 × 8 and 64 × 64 tiles. The occlusion test considers all touched tiles, expands the footprint and skips ambiguous near-plane cases. A strict front-depth comparison keeps a candidate from rejecting itself. The cut runs twice in a frame: once for the prepass, and again without what that depth hides. The second run keeps each placement's apex level or floor from the first. Otherwise a placement that is partly hidden could change its detail in between, and its colours would fail against its own depth and leave it black. Indirect light uses the foundation, whatever the visible cut is. Shadow maps have a cut of their own, see [Shadows](#shadows).
4. One allocation pass shares the domain's output budget between placements, nearest first, and gives a placement that does not fit its floor. See [Shared output](#shared-output). A deterministic prefix pass then packs selected index spans in tree order. Indexed indirect commands use the placement's own instance-buffer offset and a zero first instance. Counts and decisions are written in the same submission. Diagnostic replay follows the actual destination order. The audit rejects missing or double-covered branches, selected nonresident pages, gaps, overlaps and discrepancies between commands and reductions.
5. A ring of asynchronous GPU readbacks prioritizes missing pages by projected error, then conventional detail and prefetch. The worker limits concurrent fetches. The player verifies page bytes, ownership and ranges before upload. Vertex and index uploads precede publication of the address table. A failed page leaves its parent drawable. Independent static and animated geometry retains its usual residency logic.

### Shadows

The sun's cascades and the [shadow maps of lamps](local-shadows.md#static-and-moving-casters) draw a cut made with the same rule as the camera's, so a wall does not stand in the shadow of a coarser copy of itself. The GPU makes it before the shadow passes, on the frames that redraw a map with clustered casters. One cut serves every shadow map of the frame.

- In the camera's view a caster gets the detail that the camera would draw there, judged with the camera's previous choice. Out of view it may be four times coarser on screen, because only its shadow shows.
- The cut has its own output: twice the camera's, and a floor for every placement beside it, but never more than all whole cuts together. Casters in view are served first. The others take what is left, or draw their floor.
- Every caster in reach of a map counts to `demand` and keeps its pages, also in a frame that draws none of its maps. Only those of maps that are drawn take room in the output.
- Casters ask for pages too. A page that the camera misses always comes first. When the page pool or the output is full, casters out of view get coarser (`unseenScale`) and the camera's `errorScale` stays as it is.
- The maps keep their depth while nothing changes. A new camera position, a page that arrives or a change in either scale redraws the cascades once the view rests, and at most every eight frames while it keeps changing. Lamps follow a few faces at a time. A camera that only differs by rounding rests.
- Models with vertex displacement, see-through models and prototypes cast from their usual levels.

`visuals.refinement.casters` reports the last cut: `turn`, `drawn`, `triangles`, `unseenScale`, `crowd`, `missingError` and `demand`. `shading.sunShadows.casterCut` gives its time on the GPU.

Hierarchy depth is bounded at 12. Each domain admits up to 1,048,576 placed nodes, 16,384 placed groups and an output of 16,777,216 indices, and more in a [project that is not for browsers alone](graphics-memory.md#build-ceilings). The output holds the profile's cut budget or every floor plus the largest placement, whichever is larger, and never more than the whole terminal cut. Model pages live in a pool bounded by the profile budget. Prototype pages reserve an upper bound. Compare `residentPageBytes`, `geometryBufferBytes`, `cutBufferBytes` and `residency` when budgeting. See [Bounded residency](#bounded-residency) and [Limits](#limits).

### Protecting opaque surfaces during a stall

The cooker renders small perspective masks of both meshes from 44 bearings around the object. Each missing interior pixel votes for its nearest triangle in the fine mesh. Sampling uses a 128 × 128 grid for ordinary geometry. Overlapping scatter placements can turn part of a silhouette into an interior edge, so these use 160 × 160 and also record lower-priority exterior votes.

Only the pilot uses perspective masks. A spatial hierarchy with a pilot miss also gets a denser survey of the actual geometry available at different residency levels. The cooker starts with all terminal triangles. It adds distinct intermediate triangles from the same hierarchy, keeping one owner per candidate. This covers a handoff where an intermediate cut spans an opening that the final cut does not. If the extra candidates would overflow the 16-bit source index, the survey reverts to terminal triangles alone.

The cooker slices both the ordinary roots and the candidate surfaces with up to 2,048 stacks of 128 parallel planes. Each stack supplies 48 orthographic views, rotating through half a turn. Opposite views cover the same lines. Directions concentrate near the horizon, where separate surfaces can overlap. No game cameras or screen captures enter this process.

A connected curve in a section projects to one continuous interval. The cooker finds its endpoints on the convex hull of that curve. A separating axis keeps disjoint hulls apart. Hulls with a confirmed overlap project to overlapping intervals at every angle, so the cooker can combine them. A bounded sweep on the wider axis avoids comparing every pair in a row. The hull only accelerates this calculation. When the ordinary root misses, the cooker checks the actual cut segments in 64-bit words at 4,096 samples per row. Each ray proposes all triangles it crossed as alternatives. Every submission copies a triangle from a real cut of its own branch with its original winding, UVs, materials and vertex attributes. The cooker neither generates caps nor stretches outlines.

Most rays require two neighboring rows of candidate coverage on either side and a matching horizontal margin. About one in eight uses a narrower margin, including one in 128 that samples to the outside edge. A horizontal gap of up to twelve columns, three eighths of a row, may count as closed when assessing neighboring samples. The sample itself always requires a hit on an actual triangle. A subpixel gap cannot cast a vote on empty geometry.

The cooker counts votes at the outer edge, one-row margin and two-row margin with relative weights of 1, 4 and 128. Each distinct group of alternatives that survived the two-row test gets a one-time bonus. A ray through exactly two sides of a sharp fold can disappear even after a small change in bearing. At the one-row margin the cooker gives those groups a smaller bonus. It identifies a fold using the shared edge positions, including duplicates across UV seams, and an opening angle below 90 degrees.

A mixed-level hierarchy can also have repeated sharp corners, such as multiple copies of the same stonework. The cooker looks for a two-row pair on a separate corner with the same shape. Both proposed faces must already appear in two-row observations here. They must share a welded vertex absent from the parent. A match adds one small preference, 1/32 of the direct two-row bonus. It never adds a triangle outside the source set. See the [repeated-corner measurements](#repeated-sharp-corners).

Greedy selection counts a ray once, whichever triangle wins it first. A bounded preference for faces larger than the mean favors candidates that can survive nearby views. A subsequent pass exchanges one face at a time, including an exact credit for shared rays. An exchange must improve the original coverage score without the size preference, must fit the same branch and byte rules, and can prefer reuse of already packed vertices. The final order improves vertex-cache reuse separately in each span.

The result is an optional set of extra indices in the foundation. A conventional near draw includes those indices only when the requested page is absent. The GPU appends the corresponding root's own source faces only on a `fallback` decision. In ordinary cuts and complete detail views these faces cost zero submitted triangles. The audit reads both spans in submission order and checks each indirect command. Its domain-level `supportIndices` counts only the active extra indices. Static lighting proxies remain independent of this selection.

Each pass for conventional scenery, prototype hierarchies or model hierarchies admits 48 meshes, 180 million geometric candidate tests and 256 KiB of raw additional vertex and index data. Conventional and pilot views count triangle and pixel pairs. Section views charge each plane crossing, component pair tested, projected interval and source segment checked against a word. A separate pass budget of 64 million comparisons bounds matching of repeated corners and the exchange search together. Corner matching uses at most 262,144 comparisons per object and skips vertex fans larger than 64. A quota failure discards all optional corner preferences for that object.

| Kind | Maximum raw addition | Triangle allowance |
|---|---:|---|
| Conventional | 48 KiB | Minimum of one third of the fine mesh, twice the ordinary draw and the difference between levels |
| Hierarchy with terminal candidates | 96 KiB | 25% of the ordinary root triangles |
| Hierarchy with additional intermediate candidates | 110 KiB | 32% of the ordinary root triangles |
| Same hierarchy with predicted corner pairs | 116 KiB | One third of the ordinary root triangles |

Ordinary levels must always fit their immediate children. A fallback occupies its own branch until the requested page arrives. Each root including its witnesses must fit the output already reserved for that root's terminal triangles. The cooker also caps the entire fallback at 125% of the immediate child draw. The allocation stays valid when other roots refine independently. Match a new cook with the updated web client. Older clients may reject a root spanning more indices than its immediate children. Existing bundles continue to work.

Large offline jobs split their views and quotas into three fixed sequences. At most two additional host threads process them. The same sequences run serially when no workers are available. The cooker discards incomplete projections. Each worker admits 131,072 segments per mesh per stack and 131,072 hits per view. Separate limits bound component intersection work and visits to segments before horizontal rejection. The worker maps share a ceiling of 1,966,080 face references. If a map fills, earlier complete votes remain available. No coverage sampling runs in the player.

This pass improves held close views. It cannot restore all shading, interiors, inter-object occlusion or texture alpha. A coarse triangle spanning a tent opening may still show through the recovered canvas. Intermediate hierarchy levels keep their ordinary bounded simplification. Keep genuine openings and inspect multiple bearings before accepting a particular substitute.

## Bounded residency

Model hierarchy pages live in a pool with a fixed budget per profile: 1024 MiB at Ultra, 512 MiB at High, 128 MiB at Standard, 48 MiB at Compact and 24 MiB at Mobile. It is one of three separate [graphics memory pools](graphics-memory.md), and a small card lowers it. `renderer.report().tier.geometryBudget` gives the active value. The foundation, conventional detail levels and prototype hierarchy pages keep a fixed region of their own and never leave it. [What stays in memory](#what-stays-in-memory) says how little of a large model that is. When every hierarchy page of a build fits the budget, the pool is exactly their total and nothing is evicted unless a diagnostic lowers the ceiling. Otherwise each of the vertex and triangle pools holds the budget plus the largest page.

1. The pack pass marks every page that a node of the current cut drew from or opened. A selected node whose children were prefetched also marks its children's page. The readback ring folds these marks into a last-needed frame per page.
2. A page may leave only after it has been resident for 8 observed cut frames and no cut has marked it for 8 more. The foundation is never a candidate.
3. When a requested page does not fit, the player evicts the least recently needed candidates first, then the earliest installed, until the page fits. Pages of roots and whole levels go after all others, because they stand in for finer ones. If it would also have to evict a protected page, it evicts nothing and defers the request. The parent keeps drawing. A missing page is not fetched while there is no room for it. Room is counted for vertices, triangles and bytes, and whichever runs out first decides. A page that is only handy to have, such as a whole level that is not due, takes room that is free and never that of another page.
4. If the free space is large enough but scattered, the player closes gaps until the page fits. It picks the stretch of neighbouring pages that opens the run with the fewest elements to move and slides those together. The rest of the pool stays. Where more than four times the page's own size would have to slide, further pages that no view needs leave instead. A page therefore costs about the same however large the pool is. The pages slide through scratch buffers, because WebGPU cannot copy within one buffer. A page's triangles name the [vertex groups](packed-geometry.md) they use in one word per 256 triangles, and only those words are written anew. The moves are submitted before the new page is written, and the new addresses are published before the next cut.
5. On the desktop the pool follows the system's memory budget [while the game plays](graphics-memory.md#the-cards-share). Pages slide in the same way, a few per frame, and new buffers take a copy.
6. An evicted page's address is cleared before the next submission, so no later cut can select it. `renderer.released()` returns the evicted IDs once. The browser worker and the desktop host then forget them and request them again when a cut misses them.

The cut audit in `clusterSnapshot` checks residency on every read. A selected or substituted span must lie inside its page's committed allocation, and no two resident pages may share triangle storage. An evicted page counts as nonresident, so a cut that selects it fails. Geometry choices stay out of the simulation, collision and static proxies.

`renderer.geometry.residency` and `visuals.residency` report `budget`, the ceiling `limit`, `poolBytes` with its parts `poolVertexBytes` and `poolTriangleBytes`, `residentBytes`, `peakResidentBytes`, `residentPages`, `evictablePages`, `protectedPages`, `evictions`, `returns`, `deferred`, `evictedPages`, `lastEvicted`, the largest free runs `largestFreeVertexBytes` and `largestFreeTriangleBytes`, `compactions`, `movedBytes`, `resizing`, `resizes`, `hold` and `observedFrame`. `visuals.refinement.neededPages` counts the pages the last observed cut marked. A diagnostic may lower the ceiling with `await renderer.geometryBudget(bytes)` and restore it with `renderer.geometryBudget()`. Lowering it evicts candidates at once.

The relief route's eviction phase first lowers the ceiling to 60% of the resident bytes, so the pages that the full view never opens leave. It then lowers the ceiling to 60% of what remains. At Standard, 70 pages held 1,441,480 bytes. The 32 pages outside the full view left, and the remaining 38 held 859,064 bytes, so the ceiling became 515,438. For 8 more frames on the full cut nothing else left, and every frame drew all 201,648 indices without a substitution. Looking away for 24 frames evicted 14 more pages and left 514,556 bytes. On return under the low ceiling there was room for only one page, and coarser clusters drew for the rest. At Compact the pages that had stayed were all in use and filled the ceiling, so nothing was asked for. The phase then raises the ceiling by a tenth of all pages, and 6 more pages returned on both profiles. Last, the ceiling was restored and the missing pages loaded, those of whole levels as well. The cut then drew all 201,648 indices again with no substitution or miss. Every frame passed the audit and kept both digests.

### What stays in memory

The foundation holds what every model can fall back on, so it has to be small. A model whose roots and [whole levels](#the-apex) come to at most 4,096 triangles keeps all of them there. A larger one keeps only the coarsest, and its roots and finer levels become pages like the rest:

- A rigid model also keeps the finest level that is off by at most 1% of its diagonal. Reflections, traced light and the camera's collision use the mesh in the foundation.
- A skinned or broken model keeps as many of its coarsest levels as 4,096 triangles hold, and at least one.

Until a page is there, a placement draws the next finer thing that is loaded. If nothing finer is, it draws the finest of the coarser levels. So a picture that is already sharp stays sharp while a coarser level loads. The same view can therefore draw more triangles while the page of a level is missing. With the same pages loaded it draws the same clusters, whatever was in view before, apart from the [hysteresis](#shared-output). The level or roots due next are asked for at 70% of the pixel target. Those that are not due are asked for as well, but only while free room is left, and nothing leaves for them. `visuals.refinement.latest` counts these stand-ins in `apexDraws`.

A model that [can break](../plugins/destruction/BREAKABLE.md) has a second mesh made of pieces, which is not drawn until the first hit. While the whole model is in view, the player asks for the level those pieces would need at that distance, again only into free room.

In a city of 541 breakable buildings and 82 different models of pieces, the foundation went from 27.0 to 8.3 million vertices and from 893 to 251 MB. The pool holds the rest as the views need it.

The foundation is several files. `scenery/foundation.mesh` has the fixed scenery and the small models. Each model of which 256 KiB or more stay loaded has a file of its own, `scenery/foundation-{digest}.mesh`, and page 0 in `scenery.json` lists them with their models and places. So a change to one large model leaves the files of all others as they are, and a player that is running takes only the new one. The browser asks for all of them side by side, since the manifest already names them. The players put them together, and the result is the same to the bit as from one file. A large model begins on a border of 1,024 vertices, the size of a group of [packed vertices](packed-geometry.md), and fills up its last group. That costs it 9 KB on average.

### Captures

The native preview worker fills the pool when it opens a scene. If pages are left over, it draws each view until the view asks for no more, and only then starts the warmup, as it does for [texture tiles](virtual-texturing.md). The result's `geometryPages` gives the extra `frames`, the `pages` loaded, `residentPages`, `missingPages`, `errorScale` and `settled`. An `errorScale` above 1 means that the view needed more than the pool holds and settled on coarser clusters. The field is absent when the pool holds the whole scene. With `backend: "browser"` a view gets its pages in the same way, but the result has no such field.

A still with a warmup also draws on after it, for up to 120 frames, until the level of detail and the shadow maps that follow it have been the same for 8 frames. Otherwise the picture could show clusters at one `errorScale` with shadows from another. With a warmup of 8 frames or more it waits for the [bounce light](bounce-light.md#stills) too. The later frames of a clip don't wait.

## Shared output

Each domain packs its whole cut into one output buffer that every placement shares. There are two domains, visible models and scenery prototypes. The profile sets the budget: 2,097,152 indices at Standard, 1,048,576 at Compact and 524,288 at Mobile. `renderer.report().tier.cutIndices` gives the active value. The buffer holds that budget, or every placement's floor plus the largest placement's whole cut if that is larger. It never holds more than the domain's whole terminal cut. Before this change, each placement reserved its own terminal triangles, which took 27.0 MB for the 63 crowd copies.

1. The rank pass writes one grant per placement. A grant holds the indices its cut wants, its floor and a distance bucket, which is a third of an octave of the placement's nearest reach.
2. A placement draws the coarsest apex level whose projected error is under the pixel target in place of its whole cut, unless what is left of the cut in view is smaller. While that cut still lacks pages, its size says nothing, because coarse parents stand in for the missing parts. If the level is loaded, the placement draws it and asks for those pages only into free room. It switches to a coarser level below 80% of the target and keeps a level up to 100%, the same hysteresis that nodes use. A placement's floor, the least it can draw, is its coarsest apex level, or its roots when it has none.
3. One workgroup allocates. It sums the wanted indices per bucket, nearest first, and keeps every bucket whose cuts fit beside the floors of the rest. In the bucket at the edge, it keeps placements in order while room remains. Every other placement draws its floor for that frame, counted in `shedDraws`. The prepass draws hidden placements as well, so `demand` is what the first run asks for. That includes placements that wanted a finer apex level. A prefix scan then places every grant.
4. Without an explicit `camera.clusterError`, the error target adapts. While the latest readback asks for more than the limit, the error scale grows by a quarter each observed frame, up to 16. Once demand falls below 75% of the limit, the scale shrinks by a tenth each observed frame, down to 1. The scale also grows while the pages in use and asked for [exceed the page pool](graphics-memory.md#when-geometry-does-not-fit), one step per eight observed frames. The fuller of its two halves counts. A ceiling set with `geometryBudget` does not do this. A picture that notes its triangles (see [Groups of a level in sight](#groups-of-a-level-in-sight)) also grows the scale while more than two triangles in sight stand in each of its pixels, but only up to 2. A town from high above holds many small shapes that no error of a pixel removes, and drawing five of their triangles per pixel shows nothing more than two.

`visuals.refinement.latest` reports `demand`, `shedDraws`, `apexDraws` and `servedBuckets`, which is 32 when nothing was shed. The summary reports `indexCapacity`, `outputLimit`, `wholeCut`, `floors`, `apexes`, `errorScale` and `skinned`. `await renderer.cutBudget(indices)` lowers each domain's limit for a test, and `renderer.cutBudget()` restores it.

The relief route's output phase lowers the limit to the floors plus the largest cut, 58,062 indices at Standard. At a zero error target, the near view wanted 203,517 indices. Five placements drew their floor and the cut drew 34,722 indices. Without an explicit target, demand started at 76,914 and the scale rose to 2.44 in four observed frames, after which nothing was shed and the cut drew 46,092 indices. Restoring the budget brought the scale back to 1 in ten frames, and the cut drew the same 79,272 indices as before the test. Every frame passed the audit and kept both digests.

### What simplifies

Buildings, vehicles and props are mostly boxes: thousands of separate pieces whose faces share corners but not normals or paint. These rules let them simplify as far as a smooth surface does:

* **Hard edges and paint give way at a price.** Edges first collapse along each smooth surface alone. If that misses the target, edges may collapse across a hard edge or a change of vertex colour, and the turn in shading (0.03 units for a unit change of normal) and the change in paint (0.1 units for black to white) count toward the error.
* **Texture seams hold.** Where the UV, a skin weight or a scenery vertex's material differs, the two sides never merge. A pattern that restarts on every face of a box therefore keeps every box. Let it run on around corners, or derive it in the material from `p.position`.
* **A loose piece goes once its size is within the error.** Its size is its second largest side, or the way to the nearest larger piece if that is farther. A board on a wall goes once its width is too small to see. A piece on its own stays, and so do the equal slabs that make up a floor. Cutouts keep every piece.
* **The pieces of a broken model simplify one by one.** Where each triangle follows a single joint, every joint's part is a solid of its own. Pieces that touch do not hold each other's corners in place.
* **Hidden faces still count.** Two solid blocks that touch keep the faces between them, and those hold the blocks in place. Drop such faces before import. Give every closed piece outward normals too: one with some faces turned inward reads as torn at every edge.

An 80,436-triangle row of war-damaged houses, 1,163 loose pieces of hard-edged boxes, kept 97.7% of its triangles at any error before these rules. With its inward faces turned and its hidden faces dropped, which left 70,288, it now keeps 16.6% at 0.33 m, 9.7% at 0.5 m and 3.6% at 1 m.

### The apex

The cooker also simplifies each group as a whole, locking only the group's outer border. No border between patches binds there, so at the same error a level holds far fewer triangles than the patches together. Each level starts from the source, so its error is its own and does not add up. Each may lose half as much again as the one before, from a quarter of the source down to 64 triangles, or a third of the conventional coarse level if that is less. It ends earlier once the error is a tenth of the model's size, past which nobody can tell what the model is. A level is kept when it saves at least a quarter of the last kept one, up to eight. Triangles that no view from outside can see, such as those inside closed walls, are left out of a level. A level only shows when the camera stands outside the placement's box, by at least its error on screen, so a camera inside a building does not miss them. The coarsest levels sit in the foundation after the support spans, so they are always resident. In a large model the finer ones have [a page each](#what-stays-in-memory). Each is no more exact than the one before. Scenery prototypes keep their roots as the floor. A cutout's levels must also keep its covered area against the source. See [Cutout coverage](#cutout-coverage).

When the levels still started from the roots, the relief's first piece had 1,992 root triangles with an error of 0.118 object units and levels of 996 triangles at 0.176 and 498 at 0.31. At the relief route's coarsest setting, the roots in view held 9,264 triangles. Six placements drew their coarsest level instead and the view drew 3,086 triangles.

### Groups of a level in sight

A large level is one long run of triangles, and most of them face away or lie behind something: from high above a town, about one in five wins a pixel. On cards with indirect compute the level is therefore drawn in groups of about 128 triangles.

- The cooker orders the triangles of a level so that neighbours follow each other, apart by the way they face and by whether their back can ever show (`Apex.closed`). A run of triangles belongs to one joint, so a broken wall moves its groups as they are.
- In the second run of the cut, after the depth prepass, a group is drawn when its box is in the view, not behind what the prepass drew, and not turned away. Only groups whose back never shows are dropped for facing away, because the renderer draws both sides of a triangle.
- The first run also counts, per 64 groups, how many it held back. Runs of 64 with none are skipped by the second run, and those with nothing to draw by the copy.
- Triangles with several joints are always drawn. A level that comes apart into tiny groups, more than one for every four triangles, is drawn whole. In the wind and in an orthographic view nothing is dropped for facing away.

The groups are found when a level arrives and take 32 bytes each. Shadow maps draw levels whole.

### Copies in live cells

In a [streamed world](streaming.md#models-in-cells) the tables of nodes, placements and the shared output hold the copies that stand now, not every copy the world could place. A copy borrows its rows when its cell goes live and hands them back when the cell leaves. The next copy of the same model takes them over as they are. The limits above therefore count the live cells and the shared scene, and models in other regions cost no table space.

- The tables have a quarter more room than the live cells need. They grow before they are full: the player makes larger buffers beside the old ones, fills them over a few frames and changes over between two frames. They shrink when less than half was used for ten seconds at 60 frames per second. A walk back and forth across a border of cells changes nothing.
- At most about 2 MiB of new rows are written in one frame. After a jump to another place, copies past that draw their coarsest mesh for a few frames, the farthest longest. Captures and the opening frame wait for all of them.
- When the limits or the graphics card leave no room for every copy, the nearest ones keep their clusters and the others draw their coarsest mesh. No copy goes missing. The player asks the card again after 600 frames.

`visuals.refinement.room` reports the room as placements, nodes and output indices, `moves` how often it changed and `moving` whether a change is on its way.

## Whole pieces behind others

Most models of a scene are not clustered, and the renderer finds out on the graphics card which of their pieces stand behind others (`crates/render/src/behind.rs`). Nothing has to be authored for it: no occluder meshes, no rooms and no portals. A live frame goes through these steps:

1. Every opaque piece in the view is tested against the 8 × 8 and 64 × 64 pixel depth tiles of the last frame. Those that pass draw their depth.
2. New tiles are made of that depth, and the pieces that did not pass are tested against them. Those that came into sight draw their depth as well.
3. The forward pass shades what passed either test.

The second test is made with the depth of the same frame. So no piece is missing for a frame when the camera turns a corner or a door opens, and the picture is the one that drawing everything gives. Pieces are tested by the boxes that the frustum test uses, which hold wind, cloth, bends and vertex programs.

The depth has to be kept between two passes, which costs time too. A view therefore starts to leave pieces out once that spares 800,000 triangles, and stops under 500,000. Until then it counts every 16th frame. Films, stills, several views at once, headsets, pictures drawn into a texture and diagnostic views draw everything. So does `camera.clusterDepth: false`, which helps to compare. `renderer.report().geometry.visuals.behind` has whether the view is `active`, the hidden `pieces` and `triangles`, how many pieces were `late`, and in `lastDepth` the triangles that the last frame's depth hid. The other counts, such as `opaqueTriangles`, still hold what was submitted.

GPU time of a whole frame of a dense forest in a browser on an M3 Max, output 2560 × 1440, rendered at 1280 × 720, in turns with and without:

| Place | Triangles in view | Hidden | Frame |
| --- | --- | --- | --- |
| In a log cabin with one window | 6.7 million | 4.4 million | 29.7 → 23.5 ms |
| Behind the cabin | 6.9 million | 3.2 million | 24.9 → 20.4 ms |
| Among the trees | 5.9 million | 1.4 million | 22.7 → 21.1 ms |
| Among the trees, over a clearing | 5.7 million | 1.3 million | 21.6 → 20.7 ms |

In the cabin at full resolution it is 51.8 → 44.6 ms. Preparing the lists and the longer way through the draws takes up to 0.3 ms of the thread that draws.

On Windows with an NVIDIA RTX 4090 Laptop GPU, whole frames at 1920 × 1080 of a wall with rows of finely modeled balls behind it, in turns with and without. The laptop held the card at 780 MHz or less, a third of its full clock, and changed it between the runs, so compare only within a line:

| Backend | Hidden | Frame |
| --- | --- | --- |
| Vulkan | 1.38 million | 7.9 → 6.9 ms |
| Vulkan | 4.61 million | 12.6 → 8.1 ms |
| Direct3D 12 | 1.38 million | 12.1 → 10.6 ms |
| Direct3D 12 | 4.61 million | 9.7 → 6.6 ms |

## Moving placements

A placement that the simulation moves keeps the shared hierarchy. This covers a `Driver`, a kinematic or dynamic body and any child of either: doors, vehicles and debris. Each copy has its own cut. The cooker output is identical to the static cook of the same model. Moving copies need no new page data, only the placement matrix.

Every frame submits the current and previous placement rows. The cut uses the current matrix for bounds, projected error and frustum tests. Occlusion uses the depth prepass of the same frame, so a moved occluder or a moved subject never tests against stale depth. The forward pass writes motion vectors from the previous row in the same way for clustered and conventional draws. Neither the cut nor the pose enters the simulation.

The relief fixture adds a driven copy that slides and turns every tick. The browser check rebuilds each of its pixels' surface points from device depth, carries the point back through the pose change reported by `motion_sample` and compares the expected screen motion with the motion vector channel. On the measured run, 1,299 mover pixels moving 3.54 pixels on average had a median error of 0.0014 pixels and a 90th percentile of 0.0028 pixels. Still pixels stayed below 0.0027 pixels. Turning current-frame depth rejection on changed none of the mover's 1,299 ID, material and depth records. A fine and a coarse cut on the same tick left the simulation digest and proxy digest unchanged.

## Skinned models

A skinned model keeps its hierarchy, and so does a model that plays clips. For every node, the cooker records the joints that weight its vertices and each joint's bind-pose box around those vertices. Each node's boxes are merged with every descendant's, so a parent bounds its children. The simplifier locks the vertices of any edge where the dominant joint changes, so the weights there survive every level and siblings bend alike.

Each frame the GPU poses those node boxes and root floor bounds directly from the uploaded `model_joints` buffer (`vis_raster.wgsl::pose_skinned_nodes` and `pose_skinned_floors`) ahead of `assess`, uploading only a 16-byte per-placement metadata row (`joint_base`, `first_node`, `roots`, `node_count`) instead of re-posing every node on the CPU. Linear blend skinning puts each posed vertex inside the convex hull of its joints' transforms of it, so the box around every joint's transformed box is conservative. The posed boxes drive the frustum test, occlusion against current depth and the floor's box. Projected error grows with the largest stretch among the node's joints (`matrix_stretch`, matching CPU `stretch`). Morph targets and bound deformations stay conventional. The pose never enters the simulation.

## Visibility buffer & compute software rasterizer

Small and sub-pixel opaque clustered model patches (`Program::Plain`, non-masked, without morphs or bound deformations) bypass hardware 2 × 2 quad overshading by routing through a portable, lock-free Reverse-Z compute Visibility Buffer (`crates/render/src/visbuffer.rs`, `crates/render/src/shaders/vis_raster.wgsl`, and `main.wgsl::vis_resolve`):

1. **Classification (`refinement.wgsl::assess` & `rank_cut`):** Each visible cluster estimates its conservative projected screen diameter `ext_px` and average triangle edge `tri_px = ext_px / sqrt(tris)`. Eligible non-fallback (`parent`/`leaf`) clusters with `ext_px <= 64 px`, `tri_px <= 4 px`, and `tris <= 512` receive the `SW_RASTER` flag. Foliage and cutout clusters with `tri_px <= 6 px` also record `FOLIAGE_DENSE` telemetry (matched at cook time by `art::refinement::builder::ClusterDensity`). `rank_cut` excludes SW clusters from hardware `compacted` counts while preserving apex/shed fallback semantics; `pack_cut` appends SW clusters to `SwQueue` (`@binding(13)`), keeping `pack_cut` at 8/8 storage buffers.
2. **Lock-free 2-pass Reverse-Z compute rasterizer (`vis_raster.wgsl`):** Uses portable `atomic<u32>` only (no 64-bit atomics, no spinlocks):
   - `vis_raster_depth` runs up to 512 workgroups of 64 lanes, dispatched directly. Each workgroup steps through the queued clusters in strides, and an empty queue ends at once. It reads the [packed vertices](packed-geometry.md) directly from `Visuals::vertices`, applies rigid/skinned `deform_mat` + `f.clip`, normalizes double-sided winding (`cull_mode: None`), applies the watertight top-left fill rule on pixel centers, and executes `atomicMax` on `bitcast<u32>(z)` (Reverse-Z: near = 1.0, far = 0.0, strictly order-preserving for positive IEEE-754 floats).
   - `vis_raster_payload` runs in a separate compute pass for guaranteed cross-pass storage visibility on Metal/Vulkan/DX12, re-evaluates identical depth bits, and atomically writes `atomicMax(&vis_payload[p], ((cluster_idx + 1) << 10) | (tri_id & 1023))` on exact depth match for deterministic coplanar tie-breaking.
3. **Analytic G-buffer unpack & forward resolve (`vis_unpack` + `main.wgsl::vis_resolve`):** `vis_unpack` decodes the winning `(cluster_idx, tri_id)`, computes perspective-correct barycentrics and exact analytic screen-space derivatives `db/dx`, `db/dy` (eliminating 2 × 2 quad derivative artifacts across sub-pixel triangles), octahedral world normal, analytic tangent frame, vertex color, and exact previous-frame motion vectors into `vis_gbuf0` + `vis_gbuf1` (`Rgba32Uint`). Inside `Pass::Forward`, right after hardware opaque models and before far-field cells and `sky`, `vis_resolve` composites SW pixels via Reverse-Z `Greater` depth test + `@builtin(frag_depth)` through the shared forward PBR/GI/shadow/decal/virtual-texture shading path (`shade_vis_surface`), writing color, motion, depth, and any active plugin/tile-feedback signals.
4. **Controls & telemetry:** Enabled by default on Standard (`shading.visBuffer: true`, disabled on Compact and cleanly disableable via `shading: { visBuffer: false }`). Targets allocate lazily on first active frame (zero bytes when dormant or disabled) and stay off for ID diagnostic passes (`debug` 4/12) and live inspector views. `renderer.report().shading.visBuffer`, and `metrics.graphics.visBuffer` in a [desktop inspection](native-player.md), report `enabled`, `supported`, a `reason` when it is not, `drawn`, `swClusters`, `swTriangles`, `hwClusters`, `foliageDenseClusters`, `bufferBytes`, `targets`, and unpack GPU `timing`. `clusterSnapshot` verifies both hardware `compacted` grants and software `swClusters`/`swIndices` counts while reporting `"raster": "software" | "hardware"` and `"foliageDense"` per node.

The relief fixture adds a skinned tube whose clip bends its upper half a right angle toward the camera, out through the blocker. At rest, those upper nodes sit behind the blocker, where current depth would reject them. With current-depth rejection on, all 6,454 tube pixels kept their ID, material and depth, and 3 nodes still behind the blocker were rejected. The finest cut drew 9,216 triangles from 72 nodes and covered 6,461 pixels. The coarsest drew the tube's 668-triangle apex level, posed from the same joints, and covered 6,174. Compact gave the same counts. A fine and a coarse cut on the same tick left the simulation digest and proxy digest unchanged.

## Cutout coverage

An alpha-tested surface passes the test on a fixed share of its texture. The cooker has no texture data for models, so it keeps that share by keeping the area the surface spans. Each simplification step must keep the world-space area within 1.5% and the texture area within 0.5% of what its children cover. Otherwise it backs off toward the input, and if it still cannot, the branch stops there. The apex is held to the same bound against the roots. Every pass tests coverage at the material's cutoff, including the visibility prepass, so a clear texel never hides what is behind it.

The relief fixture adds a rippled 15,360-triangle sheet with an alpha cutoff of 0.5. Round holes clear about 30% of its texture. The check counts the sheet's ID pixels at the finest cut, the default cut and the coarsest level, from 3.4 m and from 11 m.

| View | Finest | Default | Coarsest |
|---|---:|---:|---:|
| 3.4 m, triangles | 15,360 | 15,360 | 446 |
| 3.4 m, covered pixels | 66,659 | 66,659 | 66,696 |
| 11 m, triangles | 15,360 | 5,120 | 446 |
| 11 m, covered pixels | 6,556 | 6,556 | 6,549 |

The coarsest level is the sheet's last apex level. Covered pixels changed by at most 0.11% across levels, and the check allows 3%. At Compact the default cut drew 5,120 triangles near and 1,790 far, covering 66,654 and 6,558 pixels.

## When to turn clusters on

Clusters are off unless a model's settings ask for them. A cut costs GPU time every frame, whatever it draws. The visibility pass ranks, allocates and packs it, and the depth cut draws the previous cut's depth, builds a pyramid and selects again. The cut saves the triangles that the conventional path draws near the camera and into the shadow maps. Whether that saving beats the cost depends on the cameras and on how large the model appears. The cooker sees neither, so it never decides for a model. The numbers below are guidance for the author, and they come from one Mac.

**Turn it on** for models of about 65,536 source triangles or more, in levels that place a few hundred thousand of their triangles, about 262,144 across all placements of such models, where the camera comes near them. Dense architecture, rock faces and a detailed prop the player walks around are typical. The saving grew with the triangles the conventional path drew near the camera. One 327,680-triangle sheet gained 0.30 to 0.69 ms near. With 64 copies, a street view fell from 12.19 to 3.21 ms.

**Leave it off** in these cases:

* **Small or distant props.** Below 65,536 triangles the result was mixed, from a small gain to a small loss. Copies of 5,120 triangles broke even. A crowd of 63 copies of a 30,720-triangle relief, most at a third of its size, lost up to 0.2 ms.
* **Light scenes.** Four 81,920-triangle sheets, 327,680 triangles placed, came out about even.
* **Views mostly from afar.** The far shot was slower clustered in every scene, by 0.06 to 0.52 ms. Every copy then draws its apex floor, and the cut passes still run.
* **Where download size matters.** The hierarchy made the scenery files 1.1 to 1.9 times larger and the package up to 24% larger. The 327,680-triangle sheet shipped 650 files against 65. Pages stream as the cut asks for them, so startup loads only the foundation.

**What it costs.** The cut's fixed GPU time in the crowd was 0.13 to 0.20 ms of visibility and 0.20 to 0.33 ms of depth cut. With 21 million placed triangles these rose to 0.39 and 0.79 ms at most. The cut buffers took 4 to 20 MiB, and the renderer's memory estimate grew by 4 to 26 MiB in these scenes. CPU time was negligible: on the desktop player, cut selection took 0.006 to 0.007 ms per frame for 64 placements. The choice is made at cook time, so Standard, Compact and Mobile share it. Compact and Mobile change the pixel target and the output budget, not the choice.

All of this ran on one GPU: this Mac's Apple GPU, which discards hidden fragments before shading them. The browser was Chromium 147 at 960 × 540, and the desktop player agreed on the direction in the largest scene. A GPU that shades hidden fragments, a phone or another resolution can move both thresholds. Measure representative cameras before keeping a choice.

### Ask or leave as is

`clustered:true` or an object builds a hierarchy. `false` records conventional levels, and no key also keeps them. [`models.refinement`](#change-a-prepared-model) sets the same choice on a prepared model or a static prototype. If an asked-for model cannot keep a hierarchy, `refinement.conventional` gives the reason by model slot: `animated`, `deformed`, `displaced`, `transparent`, `unplaced`, a budget or `no reducible cluster`. A conventional model that did not ask reports `not requested`, and one set to `false` reports `disabled`.

Earlier builds tried a hierarchy unasked. They tried every placed model of at least 2,048 source triangles without blend shapes, bound deformations or translucent surfaces, and every placed scenery prototype of that size. They kept conventional levels when the foundation needed more than half the source indices, or when a coarse budget left a single level. An existing project that relied on this now cooks conventional levels until its models ask. Four Banners' `arcade` and `oldwall` prototypes ask explicitly.

### Read the advice

`renderer.report().geometry.visuals.clusterAdvice`, and the `advice` field of `clusterSnapshot`, apply this guidance to the cooked scene. Neither decides anything. `guidance` gives both thresholds and where they were measured. `denseTriangles` adds up the source triangles across all placements of the scene's models of at least 65,536 triangles that are clustered or could be. Each entry of `models` gives the model slot, `source`, `placements`, `sourceTriangles`, `clustered`, `asked` and `reason`:

* `asked for`: the model is clustered because its settings asked.
* `not requested` or `disabled`: the author left the model conventional. `likelyPays` says whether the guidance suggests clusters would pay here, and `advice` says why. Two examples are `81920 source triangles and 655360 across the placements of the scene's dense models: likely to pay where these copies are seen near the camera` and `30720 source triangles, below about 65536: clusters seldom pay at this size`.
* Any other reason: the model asked, but the cooker could not keep a hierarchy.

Built-in shapes are not listed.

The build says the same without a player. When a model or prototype asked for clusters and could not have them, in any level, the result of `build.create` and `export.native` has a warning `models_not_clustered`. Its `models` list every such asset with the `reason`, the `scenes` it happened in and a `hint`. `clustered:"auto"` leaves the choice to the cooker, so it only counts when the scene ran into a limit. The page limit is the usual one with `game.budgets.target` set to `"web"`: such a scene has 1,024 pages, any other 1,048,576.

### A triangle-limited scene

`tests/e2e/dense_geometry.py` generates a sheet of two upright 4 m panels, rippled in depth, with a checker texture and two materials. `--density` sets its triangles. It places copies in a grid 9 m apart across and 6 m apart in depth. It cooks the scene with explicit clusters, then rebuilds the same revision through `models.refinement` with `mode:"off"`, so both builds hold the same source triangles. `tests/e2e/cluster-measure.mjs --shots dense` holds five cameras at 960 × 540. `street` stands 2 m up and looks down the grid, `aerial` looks down from 32 m, `edge` looks across the grid from one side, `far` stands 150 m back and `away` faces out of the grid, where only shadows are drawn.

Chromium 147 ran on this Mac's Apple GPU through Metal. When the display paces frames, the GPU idles between them and lowers its clock. Other sessions' tests on the same GPU then moved totals by two to four times between runs. `--burst 3` draws three frames per display refresh, which keeps the GPU busy. Each shot reads 240 frames of GPU timestamps after the cut settles. Each configuration ran until both builds had two runs free of other sessions' GPU tests, up to four runs, alternating which build went first. The tables give the median of those runs. The free runs of most configurations agreed within one 0.066 ms timestamp quantum. The widest spread between free runs was 0.33 ms, where something the check could not see was already using the GPU. The GPU could not be reserved, because other sessions ran GPU tests through most of the measurement. Rows marked † had at most one free run per build in two attempts. They give the median of all eight runs, which contended runs raised in single shots only.

GPU time per frame at Standard, clustered / conventional, in milliseconds:

| Model triangles | Copies | Placed triangles | street | aerial | edge | far | away |
|---:|---:|---:|---:|---:|---:|---:|---:|
| 5,120 | 64 | 327,680 | 1.77 / 1.70 | 2.88 / 2.95 | 2.03 / 1.97 | 1.90 / 1.84 | 1.38 / 1.38 |
| 20,480 | 64 | 1,310,720 | 2.23 / 2.56 | 3.08 / 3.41 | 2.23 / 2.69 | 1.90 / 1.84 | 1.38 / 1.57 |
| 20,480 | 256 | 5,242,880 | 2.69 / 3.01 | 4.06 / 4.19 | 2.69 / 3.21 | 2.42 / 2.29 | 1.57 / 1.77 |
| 39,872 | 32 | 1,275,904 | 2.36 / 2.56 | 2.62 / 3.21 | 2.16 / 2.82 | 1.77 / 1.57 | 1.44 / 1.57 |
| 81,920 | 4 | 327,680 | 2.29 / 2.49 | 2.10 / 2.23 | 1.90 / 2.23 | 1.57 / 1.38 | 1.38 / 1.38 |
| 81,920 | 8 † | 655,360 | 2.29 / 2.69 | 2.10 / 2.69 | 1.83 / 2.06 | 1.57 / 1.41 | 1.31 / 1.41 |
| 81,920 | 16 | 1,310,720 | 2.42 / 3.15 | 2.36 / 3.28 | 1.90 / 2.49 | 1.70 / 1.57 | 1.38 / 1.57 |
| 81,920 | 64 | 5,242,880 | 2.75 / 4.92 | 3.41 / 5.05 | 2.75 / 4.00 | 2.10 / 1.84 | 1.44 / 2.56 |
| 327,680 | 1 † | 327,680 | 2.42 / 2.95 | 2.13 / 2.82 | 1.83 / 2.13 | 1.51 / 1.38 | 1.38 / 1.38 |
| 327,680 | 2 | 655,360 | 2.75 / 3.34 | 2.36 / 3.15 | 1.84 / 2.56 | 1.64 / 1.38 | 1.44 / 1.51 |
| 327,680 | 4 | 1,310,720 | 2.69 / 3.87 | 2.23 / 3.41 | 2.10 / 3.34 | 1.57 / 1.38 | 1.38 / 1.57 |
| 327,680 | 9 | 2,949,120 | 2.95 / 4.72 | 2.29 / 4.98 | 2.03 / 4.06 | 1.64 / 1.44 | 1.38 / 2.03 |
| 327,680 | 16 | 5,242,880 | 2.82 / 5.83 | 2.56 / 6.75 | 2.10 / 5.24 | 1.70 / 1.51 | 1.38 / 2.69 |
| 327,680 | 64 | 20,971,520 | 3.21 / 12.19 | 3.67 / 10.75 | 3.01 / 8.98 | 2.36 / 1.84 | 1.64 / 6.75 |

In the largest scene the clustered build drew 168,602 triangles in the street shot, against 12,138,554, and took about a quarter of the GPU time. The forward pass took 1.57 against 6.09 ms, and the two sun cascades 0.59 against 4.26 ms. When this was measured, clustered models cast shadows from their roots, while conventional copies near the camera cast from their fine level, so part of that saving was coarser shadow geometry. Sun shadows now follow the camera's detail, see [Sun shadows](#shadows), and these figures have not been measured again. The `away` shot draws nothing but those shadows: 1.64 against 6.75 ms.

The saving grows with the triangles that the conventional path draws near the camera, not with the placed total alone. One 327,680-triangle sheet gained 0.30 to 0.69 ms near and lost 0.13 ms far. Four 81,920-triangle sheets, with the same placed total, gained 0.13 to 0.33 ms near and lost 0.19 ms far, which is about even. Eight gained 0.23 to 0.59 ms near and lost 0.16 ms far. Below 65,536 triangles the result depended on how large the copies appear. Large sheets of 39,872 triangles gained 0.2 to 0.66 ms near and lost 0.2 ms far, and sheets of 20,480 triangles gained 0.13 to 0.52 ms. Copies of 5,120 triangles broke even. The crowd's 63 copies of the 30,720-triangle relief, most at a third of its size, lost up to 0.2 ms (see [overhead](#overhead-at-small-scale)). The far shot was slower clustered in every scene, by 0.06 to 0.52 ms. Every copy then draws its apex floor, 3,152 triangles for the largest sheet against its 2,399-triangle conventional coarse level, and the cut passes still run.

The renderer's memory estimate and the package grew with the hierarchy:

| Model triangles | Copies | Memory, MiB | Cut buffers, MiB | Scenery files, MB | Package, MB |
|---:|---:|---:|---:|---:|---:|
| 5,120 | 64 | 88.4 / 84.4 | 4.0 | 0.41 / 0.36 | 22.71 / 22.65 |
| 20,480 | 64 | 94.3 / 84.9 | 8.9 | 1.70 / 1.01 | 24.00 / 23.31 |
| 39,872 | 32 | 94.9 / 85.4 | 8.7 | 2.76 / 1.84 | 25.07 / 24.13 |
| 81,920 | 4 | 93.0 / 86.7 | 4.0 | 6.82 / 3.59 | 29.13 / 25.88 |
| 81,920 | 64 | 100.8 / 86.7 | 11.7 | 6.82 / 3.59 | 29.14 / 25.89 |
| 327,680 | 1 | 104.3 / 94.2 | 3.9 | 22.44 / 13.88 | 44.84 / 36.16 |
| 327,680 | 64 | 120.1 / 94.3 | 19.7 | 22.44 / 13.88 | 44.86 / 36.17 |

The clustered sheet of 327,680 triangles shipped as 294 pages and 650 files against 65. Pages stream as the cut asks for them, so startup loads the foundation, not the whole package.

At Compact the largest scene took 2.36 / 7.47 ms street, 2.29 / 4.72 aerial, 2.03 / 4.78 edge, 1.64 / 1.25 far and 1.31 / 3.60 away, with memory estimates of 80.3 / 59.1 MiB. The crowd took 1.51 / 1.51 ms near, 1.44 / 1.44 close, 1.31 / 1.51 far and 1.57 / 1.57 wide, at 58.5 / 50.0 MiB. Mobile has not been measured on a phone.

The vertex tangents, a third sun cascade and one more forward texture arrived after these runs. The deciding scenes were then cooked again and measured with one run per build free of other sessions' GPU tests. The largest scene kept its direction. At Standard it took 4.06 / 16.65 ms street, 5.31 / 15.01 aerial, 4.46 / 12.06 edge, 3.60 / 2.75 far and 2.49 / 8.59 away, at 121.2 / 94.9 MiB. At Compact it took 2.56 / 11.08, 3.34 / 6.75, 3.01 / 7.01, 2.62 / 2.10 and 2.03 / 5.70 ms. With the Mobile tier's budgets on this Mac it took 3.15 / 8.52, 3.01 / 2.62, 2.75 / 4.72, 2.42 / 2.03 and 1.70 / 5.70 ms, at 64.2 / 42.5 MiB. The crowd at the Mobile tier took 2.75 / 1.57 ms near and 1.84 / 2.56 wide, at 39.4 / 32.8 MiB. Single runs of the smaller scenes came out up to 2.9 ms slower than the earlier runs, for both builds alike. That comes from load the check could not see or from the added passes, so these runs do not refine the thresholds.

The CPU work of cut selection is small. On the desktop player, `prepare` took 0.006 to 0.007 ms per frame for 64 placements, and the whole renderer update took 0.12 to 0.14 ms clustered against 0.12 to 0.18 ms conventional. The browser's clock reads in 0.1 ms steps here, and read zero for `prepare` and 0.1 to 0.2 ms for the update in both builds.

### In the desktop player

`tests/e2e/dense_desktop.py` exports both builds as native players and scripts the same five cameras in a 960 × 540 window, which draws 1920 × 1080 on this display. It reads the player's `Statistics` events, which carry GPU pass timings, submitted triangles, the memory estimate and CPU times. The display paces these frames, so GPU times include the idle clock and vary more between runs. Two runs of the largest scene, alternating:

| Shot | Clustered GPU, two runs | Conventional GPU, two runs | Clustered triangles | Conventional triangles |
|---|---:|---:|---:|---:|
| street | 9.79, 10.41 ms | 20.53, 20.58 ms | 503,916 | 14,090,240 |
| aerial | 10.35, 9.85 ms | 30.09, 30.45 ms | 649,302 | 20,971,520 |
| edge | 10.49, 7.59 ms | 20.67, 20.71 ms | 458,556 | 20,807,680 |
| far | 9.33, 5.47 ms | 6.42, 10.20 ms | 403,456 | 153,536 |
| away | 6.24, 5.63 ms | 8.09, 10.07 ms | 0 | 0 |

The memory estimate was 232.0 against 206.2 MiB at that resolution. The clustered build took half to a third of the GPU time in the near shots, the same direction as in the browser. At 64 copies of 20,480 triangles, the paced desktop timings moved by up to 3.3 times between runs, from 6.3 to 20.9 ms for the same conventional shot, and did not separate the two builds. The desktop player has no burst mode, so these small-scale numbers are not reported as a result.

### Overhead at small scale

The cut's fixed cost was in three places:

1. **The pack pass** gave each node record a workgroup of 64 lanes, and only the first lane worked. Every node also updated the shared counters with global atomics. Each lane now settles one node, so one workgroup covers 64 records, and the counters add up in workgroup memory and flush once per workgroup. The output, residency marks and counters are unchanged.
2. **The occlusion pass** tested every node against the pyramid. It now tests only nodes in view that the frustum cut selected or kept. Nodes below a closed node stay culled, so the cut is the same. This change did not measure above one timestamp quantum.
3. **Placements out of view** had every node visited in every pass of both runs. The CPU now lists the blocks of 64 nodes that belong to placements taking part in the frame, plus those that took part in the last one, whose choices the GPU still has to clear. The list lies behind the last row of the choices buffer, and assessment, the depth test, joint boxes, judging and packing all dispatch by it (`cut_walk.rs`). `a_cut_that_skips_what_is_out_of_view_chooses_as_one_that_visits_all` draws two cuts side by side, one with the list and one without. A placement of many nodes has its nodes judged in a pass of 64 lanes each before `rank` adds them up, and packing loops over the ranges that a block really copies instead of over all 64 places.

In a city of 785,000 node records, 83% of them out of view, the two runs went from 4.0 and 4.6 ms to 3.0 ms a frame on an M3 Max. Those are Metal System Trace times from alternating runs of the native player, with passes that overlap counted by their share.

Burst timings, before and after, against the same scene without the depth cut (`camera.clusterDepth:false`) and the conventional build:

| Scene and shot | Before | After | No depth cut | Conventional |
|---|---:|---:|---:|---:|
| 21M placed, street | 4.33 | 3.15 | 2.88 | 12.06 |
| 21M placed, aerial | 4.92 | 3.67 | 3.15 | 10.62 |
| 21M placed, edge | 4.19 | 3.01 | 2.42 | 8.91 |
| 21M placed, far | 3.67 | 2.36 | 2.16 | 1.84 |
| 21M placed, away | 2.82 | 1.64 | 1.57 | 6.75 |
| Crowd, near | 2.16 | 2.10 | 2.03 | 1.90 |
| Crowd, close | 1.77 | 1.70 | 1.64 | 1.77 |
| Crowd, far | 1.77 | 1.64 | 1.51 | 1.44 |
| Crowd, wide | 2.23 | 2.10 | 2.03 | 1.97 |

The 21M rows had one run free of other sessions out of four. All four runs of the current build agreed within 0.13 ms, those of the earlier build within 0.46 ms, and no run of one overlapped a run of the other. In the large scene the visibility interval fell from 0.98–1.18 ms to 0.20–0.39 ms, and the depth cut from 0.92–1.18 to 0.26–0.79 ms. In the crowd, the visibility interval fell from 0.26–0.33 to 0.13–0.20 ms, and the depth cut from 0.26–0.39 to 0.20–0.33 ms.

What remains, at crowd scale, is 0.13 to 0.20 ms of visibility and 0.20 to 0.33 ms of depth cut. Draw submission costs the same in both builds: one indirect draw per placement and material in view, none for a placement out of view, and an `indirect` interval of 0.13 to 0.26 ms either way. The output index writes are part of the pack pass. Residency costs CPU time inside `prepare`, and no compaction ran during these measurements.

Turning the depth cut off was faster in both scenes: by 0.07 to 0.13 ms in the crowd and 0.26 to 0.59 ms at 21M placed. That held even behind the crowd's occluder, where the depth cut drew 10,790 triangles against 279,334. This GPU discards hidden fragments before shading them, so a hidden triangle costs little. The depth cut stays on, because it also keeps hidden clusters out of the shared output budget, and it is the path tested on real occluders. It has not been measured on a GPU that shades hidden fragments.

## Reproduce

Run from the engine directory with a current release host and web client. Select new output directories after each rebuild.

```sh
cargo test --locked -p art --features cook
cargo test --locked -p render
cargo test --locked -p engine diagnostics
python3 tests/e2e/clustered_geometry.py --out target/relief-check --agent --conventional
python3 tests/e2e/clustered_geometry.py --out target/relief-check --compact
node tests/e2e/cluster-stream.mjs target/relief-check
node tests/e2e/cluster-measure.mjs target/relief-check
python3 tests/e2e/clustered_geometry.py --out target/crowd-check --crowd 60 --prepare --conventional
node tests/e2e/cluster-measure.mjs target/crowd-check
node tests/e2e/cluster-measure.mjs target/crowd-check --compact
python3 tests/e2e/dense_geometry.py --out target/dense-check
node tests/e2e/cluster-measure.mjs target/dense-check --shots dense --burst 3 --repeat 4 --clean 2
node tests/e2e/cluster-measure.mjs target/dense-check --shots dense --burst 3 --repeat 4 --clean 2 --compact
node tests/e2e/cluster-measure.mjs target/dense-check --shots dense --burst 3 --repeat 4 --clean 2 --mobile
./scripts/native.sh
python3 tests/e2e/dense_desktop.py --out target/dense-check --repeat 2
```

The first case generates and imports a textured two-material relief, repeats it with nonuniform scale, adds a driven copy that slides and turns every tick and places an occluder. It also adds a skinned tube playing a bending clip and an alpha-tested sheet. `--conventional` also builds the same revision with conventional levels for `cluster-measure.mjs`, and `--crowd` adds driven rows for a heavier measurement. The residency route then lowers the ceiling and checks that the full cut keeps its pages, that looking away evicts down to the ceiling and releases the evicted IDs, that returning requests them again as soon as there is room, and that restoring the budget recovers the full cut. Its output phase lowers the shared output, checks that the farthest placements draw their floor, that the error scale widens until nothing is shed and that restoring the limit brings back the same cut. The motion phase checks the mover's cut, per-pixel motion vectors and occlusion. The skinned phase checks the bent tube against current depth and at every level. The cutout phase counts the sheet's covered pixels at every level. Each phase checks that its geometry choice leaves both digests alone. The Four Banners case needs authorized local sources. It operates on a private project copy. The browser fixture also sends corrupt page bytes, reads the same view twice and checks a mixed cut before and after installation. The separate worker check exercises the unmodified published player over localhost at 20 Mbps with 50 ms RTT and an extra 1.2 s delay on the first two hierarchy requests. It requires a visible parent substitution, convergence to zero visible misses and no duplicate or invalid requests.

### Measured examples

Chromium 147 on Apple Metal ran both profiles. These examples describe the named builds and views. They are independent of an interactive frame-rate qualification.

| Check | Relief `2f13b89697010c2ecf1f` | Four Banners `004198d17774656dad08` |
|---|---:|---:|
| Diagnostic subject | ridge | arch |
| Posed triangles at zero target, held → loaded | 3,842 → 30,720 | 2,388 → 10,478 |
| Protected pixels covered at five pixels from the edge | 125,488 / 125,488 | 66,106 / 66,106 |
| Different silhouette pixels in that view | 0 | 755 |
| Maximum outstanding page misses in the scripted route | 8 | 1 |
| Standard route peak renderer allocation | 62,611,248 B | 180,275,004 B |
| Compact route peak renderer allocation | 31,132,768 B | 81,497,324 B |
| Hierarchy files delivered by the published worker | 28 | 1 |

On the Standard relief view, enabling current-frame depth rejection reduced submitted clustered triangles across both placements from 41,690 to 32,439. All 91,978 frontmost subject pixels retained their ID, material and depth. Forty out of 768,000 albedo components differed by more than 1/255. Repeating the same depth setting changed none. The arch view had no changed depth, IDs, materials or albedo components in either profile.

### Clustered and conventional on one scene

`tests/e2e/cluster-measure.mjs` loads every page of a clustered build and of a conventional rebuild of the same revision. It holds four cameras at 960 × 540 while the simulation runs, and reads 240 frames of GPU timestamps, submitted triangles and the renderer's memory estimate. The crowd scene adds 60 driven copies of the relief at a third of its size in rows behind the occluder, for 63 placements in all. Chromium 147 on Apple Metal ran it twice at Standard and once at Compact, with the shared output and apex levels. The timestamps are quantized to 0.066 ms. Both Standard runs drew the same triangles.

| Shot | Clustered triangles | Conventional triangles | Clustered GPU p50, two runs | Conventional GPU p50, two runs |
|---|---:|---:|---:|---:|
| Near, the relief fills the view | 62,467 | 359,077 | 3.60, 4.33 ms | 4.19, 4.06 ms |
| Close, behind the occluder | 10,790 | 613,364 | 3.87, 3.74 ms | 3.67, 4.00 ms |
| Far, 67.5 m back | 51,184 | 100,974 | 3.74, 3.74 ms | 3.21, 3.41 ms |
| Wide, over the rows | 139,582 | 159,218 | 4.19, 3.80 ms | 3.67, 4.06 ms |

Before apex levels, every placement drew at least its roots, about 2,480 triangles per copy against the 1,600-triangle coarse level of the conventional path. The far shot then drew 156,668 triangles and the wide shot 192,518. The far copies now draw their first apex level, and both shots draw fewer triangles than the conventional path.

The clustered build drew 6 to 57 times fewer triangles near and behind the occluder, half as many far and 12% fewer wide. GPU time did not follow (the steadier burst timings in [When to turn clusters on](#when-to-turn-clusters-on) agree): the clustered build was faster in 3 of the 8 paired measurements and slower far in both runs. The depth prepass, pyramid and cut passes take 0.39 ms in the visibility interval, against 0.07 ms on the conventional path. At this scale this GPU is not limited by triangles. Both builds' totals ran about 1 ms above the previous measurement on the same machine and moved by up to 20% between runs, so read the direction of each comparison, not its size.

The memory estimate was 102.5 MB against 89.2 MB, down from 117.3 MB before the shared output. The cut buffers take 12.2 MB, down from 27.0 MB when every placement reserved its terminal triangles. The page pool held 2.0 MB. At Compact the clustered build drew 35,087 against 242,589 triangles near, 48,336 against 100,974 far and 80,737 against 159,218 wide. Its GPU totals were 3.47 against 3.60 ms near and 3.60 against 3.74 ms far, and its memory estimate was 61.3 MB against 52.4 MB, with 8.0 MB of cut buffers.

### Opaque coverage follow-up

Run these checks against an unpacked app directory containing the web client, scene and page files. `--reference` reuses the cameras from a prior run. Use `--single --only=subjectName --captures` to save matching lit parent and resident views. Omit `--paired` to test the entire scene transitioning from cold to resident in one step.

The private Four Banners comparison recooked scenery from the local source copy for build `2014ad3cfd95b0eacb7c`. Both scenes used one updated WebGPU client. The test took ID masks at tick zero, 512 × 320, with fixed cameras and wind and no jitter. It installed one page between paired observations so an unrelated tree with the same ID could not change simultaneously. Each sample is a resident pixel more than five pixels inside the silhouette, measured with Chebyshev distance. The two profiles have different scatter placements.

| Views | Protected pixels | Missing before | Missing after |
|---|---:|---:|---:|
| Standard, 18 opaque subjects × 5 bearings | 2,378,964 | 9,773 | 0 |
| Compact, 18 opaque subjects × 5 bearings | 2,338,081 | 9,824 | 0 |
| Additional Standard wall stress set, 72 grazing bearings | 912,192 | 481 | 51 |

Across the 90 Standard views, excess pixels outside the resident silhouette stayed at 2,016. Compact excess changed from 1,827 to 1,836. Including the outer margin, 6,566 Standard and 6,283 Compact pixels remained uncovered. The 51 stress misses occurred on 27 of 72 views and 28 of those pixels were more than nine pixels inside. This is a sampled result with residual gaps. The separate [motion sweep](motion-sweep.md#streaming-coverage) reports the full-scene matches including foliage.

The foundation grew by 235,488 bytes, or 100,360 bytes with gzip level 6. The stalled approach submitted 12,141 clustered triangles including 853 source faces, versus 11,288 ordinary coarse and 36,396 leaf triangles in that view. The overview, coarse and fully loaded cuts used zero extra faces. Distant primitive counts stayed unchanged in all 18 subjects. Both quality profiles passed the residency, corrupt-page, replay, coverage and depth checks. This measures draw counts and storage independently of a frame-rate benchmark.

Two batches of four optimized in-memory runs on the prepared inputs produced the same foundation digest. Median times were 1.69 and 1.16 seconds under varying system load. This includes scenery generation and page encoding and excludes import, host startup and packaging. The optimized build and the development build used for captures had identical index and cluster bytes. The generated vertex data differed by one byte in a permanent foundation object and 78 bytes on the canopy page. These measurements establish repeatability within a build profile.

The final command saves both lit states for visual inspection. It also compares the linear HDR output after four fixed frames. For each pixel occupied by the resident subject, the test clamps negative channels to zero, applies `x / (1 + x)` and records the largest absolute RGB channel difference between parent and resident. The recovered pavilion sides reduced the mean difference by 70%. A coarse diagonal flap remained visible near the opening. The wall's average improved slightly while two more pixels crossed the 0.05 threshold.

| Single Standard view | Resident pixels | Mean difference before → after | Pixels above 0.05 before → after |
|---|---:|---:|---:|
| Pavilion | 13,945 | 0.02162 → 0.00640 | 2,535 → 785 |
| Mill | 15,949 | 0.01368 → 0.00813 | 1,544 → 1,051 |
| Cottage | 23,124 | 0.01706 → 0.01175 | 1,339 → 891 |
| Old wall | 20,500 | 0.00170 → 0.00165 | 119 → 121 |

### Covering gaps between overlapping surfaces

The previous comparison used the nearest triangle through an opening. Several surfaces can overlap at one angle and separate as the camera moves. The revised hierarchy pass keeps all intersected triangles as alternatives for each sampled ray. A weighted set cover selects original source faces. A covered ray stops contributing its main vote. Smaller votes for successive depth pairs help cover the same region when the visible layers separate. Ties favor vertices already in the foundation, then larger source triangles and stable source order.

The paired measurements compare the earlier 853-face wall fallback with the revised one on the same privately staged Four Banners scene, WebGPU client and cameras. The two regular checks and the two grazing sweeps passed the strict five-pixel interior test. The additional orbit deliberately varies distance and elevation. Each of its remaining misses was a single pixel in a separate view.

| Profile and views | Protected pixels | Missing before → after | More than nine pixels inside after |
|---|---:|---:|---:|
| Standard, 90 regular | 2,378,964 | 0 → 0 | 0 |
| Compact, 90 regular | 2,338,081 | 0 → 0 | 0 |
| Standard, 72 grazing | 912,192 | 51 → 0 | 0 |
| Compact, 72 grazing | 911,662 | 51 → 0 | 0 |
| Standard, 160 varying distance | 1,529,080 | 77 → 3 | 2 |
| Compact, 160 varying distance | 1,518,043 | 52 → 2 | 1 |

With the wall fully refined, both profiles have the same 4,392 exterior pixels across the variable-distance orbit before and after. At its ordinary error target Compact retains intermediate levels in some views. Against that mixed cut, exterior pixels increased from 4,528 to 5,813 on the orbit and from 1,836 to 1,853 across all 90 regular views. Standard exterior counts stayed at 4,392 and 2,016 respectively. A separate software raster check found 77 interior misses in 39,832,894 protected wall samples over 4,032 camera positions. Its floating-point raster coordinates can differ from hardware. None of these checks establishes coverage for every angle. The [motion sweep](motion-sweep.md#streaming-coverage) still reports separate foliage and overlapping-prop differences.

The foundation gained 51,772 bytes relative to the previous fallback, or 24,694 bytes with gzip level 6. All detail pages were byte-identical. The wall retains 7,818 ordinary triangles and adds 1,954 original faces while a requested page is missing. Each root packs those faces in original leaf order, saving 1,340 compressed bytes compared with vote order. In the arch residency check the stalled approach grew from 12,141 to 13,242 clustered triangles, with 11,288 ordinary and 36,396 fully refined triangles in both builds. Both profiles passed all 14 residency checks and the motion and replay checks. These counts do not measure frame time or certify a new export.

The isolated wall image uses the renderer's shaded surface diagnostic before temporal processing. In a matched pair on a newer diagnostic client the mean bounded HDR difference over 20,500 resident pixels fell from 0.00874 to 0.00806. Pixels above 0.05 fell from 614 to 563. Context images include intervening scenery, so compare each kind of capture with its own baseline.

### Earlier rotating section coverage

The matched section study compares the preceding 3,584-view cooker with rotating sections on the same private scenery. After the 44-view pilot, the wall used 86,573 complete orthographic views. The cooker receives model geometry only. Each hardware comparison reused the earlier perspective cameras on the same Chromium 147 WebGPU client at 512 × 320, with tick, jitter, wind and shader IDs fixed. The outer difference counts every pixel belonging to exactly one of the two silhouettes, including the margin.

| Profile and views | Protected pixels | Interior misses before → after | Total differing pixels before → after |
|---|---:|---:|---:|
| Standard, 90 regular | 2,378,964 | 0 → 0 | 8,309 → 7,942 |
| Compact, 90 regular | 2,338,081 | 0 → 0 | 7,880 → 7,569 |
| Standard, 72 grazing | 912,192 | 0 → 0 | 12,986 → 8,242 |
| Compact, 72 grazing | 911,662 | 0 → 0 | 12,619 → 8,559 |
| Standard, 160 varying distance | 1,529,080 | 3 → 0 | 20,911 → 12,932 |
| Compact, 160 varying distance | 1,518,043 | 2 → 0 | 18,438 → 14,269 |

All 644 matched views passed the strict five-pixel interior check. A further 160 Compact views with leaf geometry requested gave the same counts as Standard. At the normal Compact error target, closer agreement with the full source can put a fallback pixel outside an intermediate level. On the variable-distance orbit, these exterior pixels rose from 5,813 to 7,718 while uncovered pixels fell from 12,625 to 6,551. Against the fully refined silhouette the exterior count held at 4,392.

The ordinary wall still has 7,818 triangles and adds 1,954 original faces while waiting. The study matched each added triangle and all its vertex attributes to the source leaves. The 23,600 leaf triangles and all five detail pages were byte-identical across cooks. Raw wall support grew from 95,864 to 96,600 bytes, inside the 98,304-byte ceiling. The foundation grew by 736 bytes before compression and shrank by 657 bytes with gzip level 6. The prototype hierarchy pass used 179,999,990 of its 180 million candidate tests. These figures describe the retained private build and its data, independent of later lighting or client changes.

Two software rasterization sweeps used during development found 74 → 32 interior misses across 3,800 views and 178 → 65 across 10,000 more. After fixing the cooker, an independent set of 8,192 cameras varied field of view, roll, distance and elevation. Interior misses fell from 159 to 34 across 72,403,011 protected pixels. The count more than nine pixels inside fell from 79 to 14. These measurements cover the opaque wall in isolation. They do not establish coverage for arbitrary angles or the separate [full-scene motion and foliage checks](motion-sweep.md#streaming-coverage).

The first two 32-bit words of the final section module's SHA-256 supplied fresh seeds for the browser and software checks. In 192 new WebGPU views per profile, protected misses fell from four to two in Standard and five to three in Compact. Each remaining miss was one pixel, eight or nine pixels from an edge. Both profiles had zero misses beyond nine pixels.

Both profiles passed all 14 residency checks. Requests with missing pages still drew 13,242 clustered triangles on the arch approach, compared with 11,288 coarse and 36,396 leaf triangles. Depth and material IDs matched with occlusion enabled and disabled. One Compact repeat showed 388 small albedo channel differences among 1.2 million samples. The largest was 0.00171, below 1/255. A second run matched exactly. The motion sweep retained all 272 allocations and the same replay digest in both profiles.

The separate four-frame shaded wall comparison used the same diagnostic client as the previous study. The mean bounded HDR difference over 20,500 resident pixels fell from 0.00806 to 0.00761. Samples above 0.05 fell from 563 to 483.

#### Limit of the earlier leaf-only rule

The ray certificate gives a lower bound for one branch of the retained wall. Its root has 734 ordinary triangles. The four immediate children have 212, 213, 208 and 267 triangles. With the earlier first-split cap, that allowed only 166 additional faces while waiting. The independent verifier reads the actual mesh pages and checks all 211 rays with double-precision triangle intersections. Each ray misses the entire ordinary cut and intersects exactly two source faces owned by that branch. All 9 × 257 samples in its surrounding four-row margin have source coverage.

The face pairs form disjoint sets. In each set every pair has its own ray. Omitting any two faces leaves their ray uncovered, so a set of size `k` needs at least `k − 1` selected faces. The certificate contains 97 sets of two, 34 of three and two of four. They need at least `97 + 34 × 2 + 2 × 3 = 171` faces. Consequently, at least five of these rays must remain uncovered under the earlier immediate-child allowance with candidates limited to terminal faces. This bound is on model-local probes. It does not predict a specific number of missed screen pixels.

Run the verifier against the retained geometry or an equivalent recook. It checks the position fingerprint and hierarchy before replaying the rays. Neither the cooker nor the player reads this certificate.

### Mixed support while awaiting a page

This earlier comparison precedes [repeated sharp corners](#repeated-sharp-corners). It preserves the original camera coordinates for regression tests.

The paired measurements compare the previous rotating sections against a recook of the same licensed wall in an isolated copy of the project. The ordinary roots, every node and all five detail pages are unchanged. The wall keeps 7,818 ordinary triangles and 23,600 terminal triangles. A full stall can draw another 2,469 faces, up from 1,954. Of the new selection, 285 match only an intermediate cut. The verifier checks position, winding, material, packed UVs, normals, tint and owner against the real detail pages. A fallback is temporary. Its count drops to zero as soon as that branch gets the requested detail or satisfies the regular error target.

Root 3 has room for 1,412 extra triangles in its terminal storage. The limit of 125% of its first split allows 391 extras. It uses 254, for 988 triangles total. The previous cut missed 23 of 211 certified rays. The revised cut hits all 211. Separately, every one of the 130,330 distinct candidate groups seen with a two-row interior margin gets a witness. At a one-row margin 620 of 64,730 groups remain uncovered. At zero margin this rises to 17,855 of 64,074. The groups overlap and do not count screen pixels.

The local hardware study uses identical client bytes, maps, executable scripts, cameras, animation and renderer state for both cooks. The client accepts safe terminal allocations. The original client cap would reject this cook. All measurements use real 512 × 320 WebGPU object IDs captured with time and jitter held fixed.

| Comparison set | Matched views | Protected samples | Interior misses | Uncovered plus excess |
|---|---:|---:|---:|---:|
| Regular, grazing and distance sweeps | 644 | 9,588,022 | 0 → 0 | 59,513 → 58,471 |
| Compact forced leaves | 160 | 1,529,080 | 0 → 0 | 12,932 → 12,718 |
| Five additional regression seeds | 1,920 | 16,353,124 | 18 → 0 | 173,536 → 169,276 |
| New seed `0xe715d5a4` | 384 | 3,404,182 | 2 → 0 | 34,298 → 33,680 |
| **All** | **3,108** | **30,874,408** | **20 → 0** | **280,279 → 274,145** |

Each count compares the fallback mask to its own resident reference. A protected pixel lies more than five pixels from an empty sample in the reference. Every set improved its outline difference. Across all views, uncovered pixels fell from 159,920 to 152,549 and excess pixels rose from 120,359 to 121,596. A single set of camera positions can change both numbers. The final browser seed is the first 32 bits of the cooked foundation's SHA-256 and was unavailable during the cook.

Raw optional data rose from 96,600 to 111,548 bytes, inside the 112,640-byte mixed allowance. With both the foundation and manifest included, gzip level 6 adds 6,162 bytes and Brotli adds 8,274. Two optimized recooks produced byte-identical payloads.

Both profiles passed 14 residency checks. The held arch approach drew 13,242 → 13,757 clustered triangles. Ordinary coarse (11,288) and terminal (36,396) counts stayed fixed. Peak page storage gained 14,948 bytes and peak geometry buffers gained 21,128 bytes. The cut buffer did not grow.

The matched isolated color comparison over 20,500 reference pixels measured a bounded HDR difference of 0.00599 → 0.00590. Values above 0.05 changed from 317 to 314. The 95th percentile changed from 0.02389 to 0.02391. This one camera checks shaded consistency. The 3,108-view sweep measures silhouettes.

#### Remaining gaps in the independent software holdout

The software check compares the full terminal mask to ordinary roots plus the selected fallback triangles using perspective scan conversion in single precision. It has its own edge rules and always uses the entire model. Actual WebGPU projection, clipping and resident cuts can differ. Development sets totaling 62,952 views changed from 402 interior misses to 19. Their locations informed diagnosis, so they are regression checks only.

The held-out seed `0x6eac095d` came from the **second** 32-bit word of the final foundation hash after cooking. In four groups of 2,048 new views, interior misses fell from 43 to **4 of 73,458,993** protected samples. The count deeper than nine pixels changed from 20 to **1**. Every remaining example is a single pixel. All four remain uncovered in an independent double-precision reprojection of the packed geometry.

| Camera series | Zero-based view | Pixel (x, y) | Inset in pixels | Terminal hits | Support hits |
|---|---:|---:|---:|---:|---:|
| Random roll | 774 | (239, 163) | 8 | 4 | 0 |
| Near horizon | 1,533 | (318, 141) | 6 | 2 | 0 |
| Near approach | 953 | (189, 155) | 6 | 2 | 0 |
| Full sphere | 1,939 | (296, 179) | 11 | 2 | 0 |

At the deepest miss, two triangles meet at a single vertex. The survey saw each triangle alongside other candidates and covered all those recorded groups. This perspective ray intersects only that pair. Neither was selected. Finite angular sampling and face budgets still allow such gaps. Do not infer universal coverage from the WebGPU sweep.

To verify the revised cook, run the strict 211-ray test, then replay the four independent perspective misses. Both commands check each selected triangle against its source branch and validate the split and terminal budgets.

The second command reports the four residuals. Adding `--require-hit` to it intentionally fails on this earlier build. The current cook hits all four. For a fresh browser test, derive a seed from a new cook after freezing its geometry. Use `--paired --opaque` with a reference carrying the exact same cameras. Preserve the earlier seeds separately as regression tests.


#### Repeat the checks

Keep both unpacked apps in separate directories. Capture the baseline first, then reuse its cameras. Add `--compact` to both calls for that profile. The strict `--opaque` option fails on any protected miss. Without it the sweep writes a report even when a hole remains.

Choose a fresh unsigned 32-bit `--seed` **after** cooking for an independent 192-view check. It generates 48 each of near-horizontal, broad elevation, close and distant cameras. A reference file carries the seed and the exact camera positions into the comparison.

Use `--cuts` to attach actual GPU decisions for the selected cluster instances. Use `--leaves` to request zero projected error. A missing page still falls back to the parent. Use `--captures` alone for the scene in context or add `--isolated` for the selected surface on transparent pixels. The latter requires the current `diagnosticFrame` color pass.

### Repeated sharp corners

The procedure now looks for repeated corners in a mixed hierarchy. The key comprises two sorted triples of edge lengths and nine sorted distances between vertices of different faces. Distances are rounded at one part in 65,536 of the model's widest axis. A pair qualifies only when the face normals make an angle of 60 to 120 degrees. Reversing winding, reflecting a part or splitting UVs leaves that test unchanged. Near a quantization boundary, similar corners may still get different keys.

The paired study froze the licensed model and tested the change with release 198 of the WebGPU client. The mixed fallback has 2,606 extra faces, 137 more than the preceding cook. It uses 241 intermediate-only faces. The 7,818 ordinary triangles, 23,600 terminal triangles, every node and all five detail pages stayed fixed. Two builds produced identical geometry when the new comparisons were charged to the pass budget. The survey matched 822 extra pairs. The selected triangles hit all 211 certified rays and all 130,330 direct two-row groups. Uncovered direct groups decreased from 620 to 582 at one row and from 17,855 to 17,686 at the boundary.

The first study used the archived foliage to isolate the geometry change. The next study repeated the main and grazing tests with [fitted crown UVs](foliage.md#card-uvs-on-uneven-texture-sheets) in both cooks. All views use actual 512 × 320 WebGPU ID masks and matched cameras. The first new seed came from the leading 32 bits of the frozen foundation SHA-256. Additional checks use different geometry only where indicated.

| Set | Views | Protected samples | Interior misses | Uncovered plus excess |
| --- | ---: | ---: | ---: | ---: |
| Earlier WebGPU gates | 3,108 | 30,874,408 | 0 → 0 | 274,145 → 272,232 |
| New WebGPU seed `0x630e47f3` | 384 | 3,513,071 | 0 → 0 | 35,638 → 35,370 |
| Combined | 3,492 | 34,387,479 | 0 → 0 | 309,783 → 307,602 |
| Separate regular and grazing repeat with fitted crowns | 324 | 6,544,002 | 0 → 0 | 31,858 → 31,624 |

The 3,492 views lost 2,514 fewer pixels and gained 333 excess pixels. The Compact run at seed `0xb0a80113` added 32 changed pixels. The combined asset repeat's regular Compact views added seven, with no protected misses. On the isolated lit camera the mean bounded HDR difference fell from 0.00590 to 0.00586. Among 20,500 pixels, 314 → 315 exceeded 0.05.

Support used 117,928 raw bytes, up 6,380. With the foundation and manifest together the isolated cook added 1,507 Brotli bytes. The combined foliage cook added 2,761. Each profile passed all 14 residency checks on both combined cooks. The held arch approach drew 13,757 → 13,894 clustered triangles. Coarse stayed at 11,288 and terminal at 36,396. Peak resident page bytes grew by 6,380 and geometry buffers by 8,024. The cut buffer stayed fixed.

#### Software checks before the second pass

The four previously missing samples now each have one covering triangle in independent double precision. The second SHA word supplied a new software seed after the cook. Keep those two trials separate from the 62,952 development views used to diagnose earlier gaps.

| Software perspective set | Protected samples | Interior misses | Deeper than 9 pixels |
| --- | ---: | ---: | ---: |
| 62,952 development views | 567,270,639 | 19 → 14 | 11 → 7 |
| Prior 8,192 views, `0x6eac095d` | 73,458,993 | 4 → 0 | 1 → 0 |
| New 8,192 views, `0xa5523e44` | 72,912,083 | 1 → 0 | 1 → 0 |

The 14 remaining regression cases each miss one pixel, between 6 and 23 pixels inside the terminal mask. The independent verifier projects all available source faces from below the ordinary root level, including intermediate triangles. It reports 36 distinct possibilities across the 14 gaps. No face covers two of them. The current cut uses its entire 2,606-face allowance. Hitting this finite set therefore requires exchanging at least 14 faces.

A separate count in source-index space found that 53 selected faces could be removed together while retaining every currently hit direct section group, the certified rays and measured software samples. Fourteen such removals could free 25 exclusive vertices. Taking the cheapest witness at each gap would require at most five new vertices and every branch has at least 125 unused slots. The finite observations alone thus fit in the existing byte and face budgets.

The geometrically inferred pairs complicate that substitution. Even if all 36 possible new faces appeared together, just nine existing faces would lack a sole measured or predicted obligation outside those new faces. Exactly 14 substitutions would therefore lose at least five measured or predicted groups. This bound applies to a minimum-size edit. It leaves open the possibility of a larger rearrangement. The engine receives no camera list, gap positions or manual substitutions. Arbitrary views can still expose holes.

Run the strict test for all 211 rays and the previous four misses. Run the regression set separately to inspect its remaining gaps and disjointness bound. Adding `--require-hit` to the latter fails on that earlier cook. The second pass below addresses these samples.
### Second pass over the terminal surface

The post-206 comparison uses an independent terminal-only section pass when a hierarchy contains repeated sharp corners and intermediate simplifications. It starts with all the primary faces already in the fallback. Another sequence of up to 2,048 section stacks and 48 directions per stack finds rays with one or two remaining intersections. The cooker also tracks pairs that share an edge, have distinct opposite vertices and occur in a single interior group with other blockers. Such an edge can be exposed from a slightly different angle. The added triangles come from the original terminal mesh in the same branch, preserving attributes and winding.

The secondary pass shares a scene-wide ceiling of 288 million work units. Each hierarchy may add up to 12 KiB and one face per six ordinary root faces. The combined local cap is 128 KiB. The global 256 KiB, per-branch terminal and 125% first split ceilings still apply. A depleted budget cannot evict earlier winners. No new renderer pass, runtime geometry generation or camera list is involved.

Two independent cooks produced identical manifests and page bytes. For the wall, 358 more faces and 202 vertices raised the cost by 10,760 raw bytes. The foundation and manifest together grew by 932 bytes with Node Brotli defaults and 5,109 bytes with gzip level 9. The held close approach drew 14,252 triangles instead of 13,894. Coarse and terminal stayed at 11,288 and 36,396.

- The strict verifier now hits 211 certified rays, four earlier perspective samples and all 14 recorded gaps. A separate full rerun of the eight historical camera streams preserved all 567,270,639 protected samples across 62,952 views. The rerun also cross-checked the original triangle ownership lists against the new fallback.
- The independent software sweep retained coverage in the two previous 8,192-view sets. A third seed from the second SHA-256 word of the new manifest preserved all 72,920,929 protected pixels across 8,192 more views on both cooks.
- Standard and Compact WebGPU each passed all 14 residency checks plus 90 archived, 72 grazing and 192 freshly seeded opaque views. Across 708 observations, 9,954,702 interior pixels remained covered with pages late. Boundary pixels can differ. These finite checks cannot guarantee every view.

The command below accepts an unpacked application, a prototype slot and piece, an unsigned seed and an optional view count per series. It rejects corrupt pages, renders the two opaque masks and reports up to 128 failing poses in local coordinates. Its four paths vary roll, camera elevation and distance. Use the WebGPU checks for alpha masks, material IDs and actual page feedback.

```sh
cargo run -p art --release --example coverage -- "$APP" 7340038 0 0xa5d3069a
```

## Limits

Bounded residency, moving and GPU-posed skinned placements, a shared output with a coarser floor, cutout simplification that keeps covered area, a portable lock-free compute Visibility Buffer for small and sub-pixel opaque clusters, and separate build limits for `game.budgets.target = "web"` and all other projects are in place. See [graphics memory](graphics-memory.md#build-ceilings) for the ceilings.

* **Blend shapes and bound deformations** keep conventional levels, reported as `deformed` and `animated`. Skinned node bounds and root floors are posed on the GPU from `model_joints` each frame before `assess` (with CPU posing retained as a fallback and reference). A box around transformed boxes is conservative but loose where a joint turns far from its bind pose. Projected error grows with the largest stretch among a node's joints, not by how far each joint moved. The locks where the dominant joint changes keep more triangles near each bend.
* **Cutout coverage** is kept as surface and texture area, because the cooker has no texture data for models. Each level keeps both areas within 1.5% and 0.5% of what its children cover, so a deep hierarchy can drift by a few percent from the source. A level that cannot keep them stops the branch there. The simplifier keeps every disconnected part of a cutout, so a model made mostly of separate cards keeps most of its source indices in the foundation and gains little from asking. Cards are neither thinned nor merged. The stall coverage pass still uses opaque masks.
* **Shared output** sheds whole placements, not nodes. When the nearest buckets fill the budget, every placement beyond them draws its floor for that frame, and the error scale rises over the next frames because it follows the readback ring. A placement just past the edge goes straight to its floor. Scenery prototypes have no apex, because the scenery's near-only suffix follows the foundation. Their floor stays at the roots.
* **Very small triangles** on opaque `Program::Plain` model clusters (diameter <= 64 px, average triangle <= 4 px, <= 512 triangles) rasterize through the portable lock-free Reverse-Z compute Visibility Buffer (`visBuffer: true` on Standard) using 32-bit `atomic<u32>` depth + payload passes and analytic-derivative shading in `vis_resolve`. Alpha-masked cutouts, the programs for relief maps, eyes, skin, hair and coats, fallback support spans, and Compact/Mobile profiles remain on hardware rasterization. An actor that wears a runtime decal with `localSpace` stays with the ordinary pipelines, because the compute rasterizer does not keep where in its model a surface lies.
* **Residency** covers model hierarchy pages only. Prototype hierarchy pages, conventional detail levels and the foundation stay resident. The hold is a fixed eight observed frames. A compaction moves every resident page at once, on the frame that admits the page: 2.0 MB in the relief fixture. A deferred page is fetched again only after a cut misses it while room exists.
* **The guidance** was measured on one GPU, this Mac's Apple GPU, which discards hidden fragments before shading them. Its thresholds come from rippled sheets on a grid and one crowd of reliefs, at 960 × 540 in the browser. Source triangles are only a proxy. A model whose triangles are much smaller than a pixel gains more than its count suggests, and a large model seen only from far away gains nothing. Every profile shares one cook, so Mobile cannot choose differently from Standard. The Mobile tier was measured only on this Mac, not on a phone. Scenery prototypes were not measured.
* **The depth cut** cost more than it saved on this GPU in both measured scenes. It stays on by default. See [Overhead at small scale](#overhead-at-small-scale).
* **Moving placements** take their motion vectors from the previous placement row, as conventional draws do. The frame after a teleport carries a vector across the jump.
