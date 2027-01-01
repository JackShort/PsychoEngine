# Procedural worlds and collision preparation

Use `guide {"topic":"geometry"}` or `describe {"name":"geometry.sweep"}` to discover executable request shapes. CLI command names and the names in the `calls` of a Venom script match. MCP replaces the dot with an underscore, for example `geometry_sweep`. The native authoring host does the geometry work. Exported games use ordinary `Visual`, `Body` and terrain components. Their frame scripts need no filesystem or geometry compiler.

Coordinates are right-handed metres with Y up and local forward along −Z. Quaternions use XYZW. Ground contours and footprints use XZ. These tools take world-space inputs and convert authored root heights to terrain-relative storage. A conforming curve instead adds its supplied Y and elevation offsets to the current terrain.

## Build and revise a trail

Run this authoring script in a blank project with `script.run`. The same curve supplies a path for animation, a render mesh and a physical surface.

```venom
@deterministic
pub fn run(_state: str, _input: str) -> Result<str, str> {
    let curve = r#"{"kind":"catmullRom","points":[[-5,0.2,1],[0,0.2,0],[5,0.2,1]],"conform":true,"widths":[1,1.25,1]}"#
    let sweep = r#"{"curve":CURVE,"profile":[[-1,0],[0,0.03],[1,0]],"segments":32,"lods":[16,8]}"#.replace("CURVE", curve)
    .Ok(r##"{"calls":[
      {"op":"geometry.sweep","args":{"items":[SWEEP],"buffers":true}},
      {"op":"geometry.generate","args":{"id":"walk","recipe":{
        "sweep":SWEEP,"collision":true,"collisionLod":1,"appearance":{"color":"#876544"}}}},
      {"op":"geometry.layer","args":{"id":"rise","input":{"type":"brush","value":{"center":[0,0],"radius":3,"add":1}}}},
      {"op":"geometry.curve","args":{"revision":"$revision","items":[{"curve":CURVE,"sampling":{"fractions":[0,0.5,1]}}]}},
      {"op":"geometry.query","args":{"revision":"$revision","items":[{"type":"ray","origin":[0,5,0],"direction":[0,-1,0],"distance":10}]}}
    ],"return":{"revision":"$revision","levels":"$calls.1.details.info.levels",
      "beforeUV":"$calls.0.rows.0.levels.0.mesh.uv",
      "midpoint":"$calls.3.rows.0.samples.1","hit":"$calls.4.rows.0.hits.0"}}"##.replace("SWEEP", sweep).replace("CURVE", curve))
}
```

The three levels have 128, 64 and 32 triangles. The middle of the physical surface rises to 1.23 m above the original flat ground. Change `enabled` to `false` on `rise` to restore the earlier grade. `geometry.inspect` with `id:"walk"` and `source:true` returns the recipe, output digests, terrain dependencies, manual overrides and suppression state. `revision.revert` can undo an entire edit.

### Bulk reads and edits

* Send 1–128 `items` to a read operation. The response includes ordered `rows`, `total`, `offset`, `truncated`, `cursor` and `revision`. `limit` defaults to 64 items per page. Resume with the same revision, request and output options. Pages stop at 960 KiB of rows.
* Mesh summaries contain `levels` with bounds, counts, surface area, signed volume, buffer bytes and a digest. Volume is meaningful on a closed, consistently wound mesh. Set `buffers:true` for complete small meshes up to 8,000 vertices across levels. For larger buffers request `slice:{level:0,vertexOffset:0,triangleOffset:0,limit:1024}`. Each offset has its own continuation. Slice indices refer to the original vertex buffer. Limits are 1–4,096.
* Supply `base`, `id` and a unique `requestKey` on edits. Preview with `dryRun:true`. Regenerate an existing `geometry.generate`, `geometry.instance` or `geometry.fit` by omitting `recipe`. `scene.patch` can combine `geometry.layer`, `geometry.generate`, `geometry.instance` and `geometry.remove`. `geometry.fit` is a standalone edit because it can read immutable local model data.

## Curves, sweeps and junctions

`geometry.curve` takes `{curve,sampling}`. Choose `linear`, `catmullRom` or `bezier`. A cubic Bézier chain uses 3n+1 points, or 3n for a closed chain. With `closed:true` omit the repeated final anchor. Catmull–Rom tension ranges from zero to one. The maximum is 256 spans, with a default arc tolerance of 0.0005 m.

`widths` are profile X multipliers. `twist` uses degrees around the tangent. `elevation` adds metres. Each channel accepts an array with a single constant or one value per anchor. An optional `up` initializes a parallel-transported frame. The solver distributes closed-loop frame correction across the curve. Choose one sampling mode.

| Sampling field | Result |
| --- | --- |
| `segments` | Equally spaced stations including both ends |
| `fractions` | Normalized arc distances between zero and one |
| `distances` | Metres along the curve |
| `parameters` | Normalized control parameters with equal length per span |

Each sample has `distance`, `fraction`, `parameter`, `position`, `tangent`, `right`, `up`, `rotation` and channel values. Pass frame arrays into a camera or movement policy. Distances allow constant-speed playback through unevenly spaced control points.

`geometry.sweep` accepts the sweep object directly. Profiles contain local `[x,y]` pairs. Use `closedProfile:true` for a tube and `caps:true` to close its ends on an open curve. Optional `start` and `end` select a distance interval. U follows the profile. V follows absolute distance from the start of the full curve, so adjacent intervals meet at the same V. `uvMeters` controls the repeat distances. Terrain conformity resamples displaced vertices. Use strictly decreasing segment counts for `lods` after the base level.

`geometry.mesh` accepts a recipe with exactly one source.

| Source | How to use it |
| --- | --- |
| `mesh` | Provide `positions`, flat triangle `indices`, `normals` and `uv`. Missing indices use sequential triples. Missing attributes use area-weighted normals and planar UVs. |
| `sweep` | Supply the same sweep used for `geometry.sweep`. |
| `repeat` | Provide `curve`, `mesh` and `count`. Local −Z follows the path. `deform` and `stretch` default to true. Disable deformation for rigid copies. |
| `junction` | Combine 2–32 open `mouths` from sweep reports. An optional `center` defines a star-shaped fan with existing rim vertices. Crossing mouths are rejected. |
| `polygon` | Use a `triangulate` request to produce an indexed surface with holes. |

An optional `transform` applies translation, unit rotation and nonzero scale, including reflection with winding correction. Place conforming geometry through its control points. `geometry.generate` also takes `appearance` with Visual surface fields, `tags`, `lod`, `collision` and `collisionLod`. Each persisted mesh uses one selected visual level and one optional static physical level. Regeneration can choose another level. These generated levels do not create an automatic runtime LOD chain. Mesh operations allow 240,000 vertices and 240,000 triangles. A physical mesh allows 65,536 vertices and 131,072 triangles.

## Planar regions

`geometry.polygon` takes `regions:[{outer,holes}]`. Each contour is an array of XZ pairs, with optional repeated closing point. The compiler normalizes winding and stable ordering. It rejects self-intersections, collapsed edges, overlapping holes and holes that escape or touch their outer ring. Each operand permits up to 256 regions and 4,096 combined vertices.

| `op` | Other fields |
| --- | --- |
| `union`, `intersect`, `subtract`, `xor` | `other` contains the second region array |
| `clip` | `bounds:[minX,minZ,maxX,maxZ]` |
| `clipPath` | `path` and optional `outside` return polyline fragments |
| `split` | Either `line` with two points for an infinite cut or a finite `path` |
| `offset` | Positive `distance` expands. Negative distance insets. Choose `miter`, `round` or `bevel` for `join`. |
| `triangulate` | Optional `height`, `conform` and `uvMeters` |

Read `regions`, `paths`, `area`, `holes` and `collapsed`. Triangulation also returns mesh levels. Keep all resulting regions to preserve disconnected islands.

## Terrain, spatial queries and reversible layers

`geometry.sample` accepts `{points:[[x,z]],radius,overhead,filter}` with up to 1,536 points. Inspect height, normal, grade, slope in degrees, surface classification, sand fraction, normalized path distance, water level and depth. Navigation clearance and walkability use the cooked ground grid where available. An optional `overhead` distance adds a vertical Body ray starting one millimetre above ground. Void terrain leaves ground fields null.

`geometry.query` uses authored poses. For live poses, use `physics.query` on a run. The same ray, sweep, overlap, masks and sensor semantics apply to both. See [Physics for scripted worlds](physics.md). Two additional searches use transformed entity origins.

* `{type:"nearest",origin:[x,y,z],maxDistance,filter}` orders entity origins by distance and then stable ID.
* `{type:"region",bounds:[x0,y0,z0,x1,y1,z1],regions,filter}` accepts bounds, polygon regions or both. With both present it uses their intersection.

Origin searches default to all three coordinates and XZ polygons. For `nearest` or `region`, add `plane:"xy"` or `plane:"xz"` to ignore draw depth when checking distances and XYZ bounds. Polygon pairs then use the selected axes. Results preserve the original XYZ position. Body casts automatically follow the [physics plane](physics-planar.md).

Origin filters support `tags`, `ignore`, `bodiesOnly`, `sensors`, `disabled`, `mask`, `layer` and `limit`. Read `total` and `truncated` for bounded results.

Nearest and region searches share a balanced bounding-volume hierarchy across an authored query batch. `index.indexed` counts origins, `index.visitedNodes` counts tree nodes tested and `index.candidates` counts origins examined inside overlapping leaves before exact filtering. Engine code can build `world.PointIndex` (`packages/world/src/world_scene.blood`) once from finite XYZ positions. Its closed-box `query_aabb` returns the original input offsets and the query counts. Query projections can leave one axis unbounded. Use [level segment inspection](cells.md#inspect-a-segment) for routes across authored cell addresses.

`geometry.layer` maintains stable layer IDs. Its default `set` action accepts `input`, `enabled`, zero-based `index` and `dependsOn`. Dependencies must precede their consumers. Disabled or missing inputs block dependent layers. A layer can be a `brush` with `center`, `radius`, `core`, `add` or `level`, a `path` with XZ `points` and `width`, or a `curvePath` with `curve`, `width` and 1–255 `segments`. Wrap the data as `{type,value}`.

Use `action:"override"` with an input to retain an artist's edit through regeneration. Use `clearOverride` to return to generated content or `remove` to remove a layer. `geometry.layers` reports input digests, order, dependencies, blocked layers, footprints, affected outputs, brush counts, path segments, arc intervals and orphaned overrides. Add `source:true` to inspect original and manual inputs.

Dirty bounds include a margin for terrain normals. Layer edits rebuild affected recipe outputs and keep disjoint ones intact. Changes to global terrain parameters can invalidate every output. Direct terrain operations remain available after the generated prefix. A three-way merge preserves hand-edited output fields. Deleted entities stay suppressed until `restoreRemoved:true`. `geometry.remove` drops the recipe and unchanged output entities, retaining modified ones as reported orphans.

Every command writes back what it does not work with. A `Body` keeps its damping, `ccd`, `gravityScale`, centre of mass and every other field, and components of other plugins stay with their entity. This also holds in prefabs, their copies and the terrain. A field or a component that you add to a generated entity counts as a hand edit, so a rebuild keeps it and `geometry.remove` leaves the entity as an orphan. If a command cannot read an entity, a prefab or the terrain, it refuses, names it and writes nothing.

## Reproducible scatter and instancing

`geometry.random` takes a `state` with unsigned 32-bit `seed`, named `stream` and optional `cursor`. Request `count` and a `distribution` of type `uniform`, `integer`, `normal`, `weighted` or `noise`. Uniform values use a half-open interval. Integer endpoints are inclusive. Normal inputs are `mean` and `deviation`. Weighted draws return indices into `weights`. Noise takes XZ `points`, `wavelength`, `octaves`, `lacunarity` and `persistence`. It consumes no random words. Store `next` to resume an ordinary stream at the exact word offset.

```sh
SCATTER='{"state":{"seed":17,"stream":"canopy"}, "bounds":[8,8,18,18], "count":24,
  "spacing":1, "scale":[0.8,1.4], "offset":0.5, "alignNormal":true, "clearance":0.2}'
pe --session "$SID" geometry.scatter --items "[$SCATTER]" --slice '{"offset":0,"limit":8}'
pe --session "$SID" geometry.instance --base "$REV" --id grove --key plant --recipe '{"scatter":'"$SCATTER"',
  "visual":{"kind":"box","size":[0.4,1,0.4]},
  "body":{"kind":"static","shape":{"type":"box","halfExtents":[0.2,0.5,0.2]}}}'
```

`rows[0].accepted` of the first answer counts the places. `REV` is the `revision` of `session.attach`.

Each requested slot gets an independent branch with up to `attempts` candidates. Rejection counts distinguish regions, spacing, height, slope, water, paths, Body clearance, and 3D terrain surface/mask/material/region filters (`surface`, `mask`, `material`, `terrainRegion`). Optional constraints include `regions`, `heightRange`, `maxSlopeDegrees`, `maxWaterDepth`, `clearPaths`, and a query `filter`. When a [Partitioned 3D Mesh Terrain](terrain.md) (`pe-terrain`) is present, `geometry.scatter` and `geometry.instance` natively sample multi-level 3D surface columns using `surfaceMode` (`"top"`, `"all"`, `"caveFloor"`, `"ceiling"`), physical erosion masks (`minFlow`/`maxFlow`, `minWear`/`maxWear`, `minSediment`, `minTalus`, `minWetness`/`maxWetness`), `caveInterior`, `overhang`, `terrainMaterial`, `terrainRegion`, and `avoidRoads` (skips carved `roadMask > 0.25`). `clearance` tests a sphere in metres above each candidate (or below the soffit for `"ceiling"` hits). The next cursor advances by requested slots. It preserves independent candidate streams. Spacing is evaluated within one request.

`geometry.instance` accepts `visual` or `prefab` plus one of `scatter`, `transforms` or `path:{curve,count,scaleWidth}`. A copy of a tree prefab has all of its children, such as `grove--7--lamp--bulb`. Every part keeps its tags. Only the first entity also gets the `tags` and the `body` of the recipe, and a prefab with children is refused with any scale but `[1,1,1]`. Templates may include a Body with uniform per-instance scaling. Outputs have stable IDs such as `grove--7` and use the renderer's shared model slots. The upper bounds are 8,192 placements per call, 16,384 scene entities, 8,192 physics bodies and 16 MiB of expanded templates per recipe. Use shared model assets for detailed scenery.

## Composable PCG graphs (`geometry.pcg`)

`geometry.pcg` executes a flat, declarative, deterministic PCG pipeline over authored bounds, planar polygon regions, splines, and terrain, emitting flat or nested [Scene Graph prefab](scene-graph.md) instances with full 3-way override preservation and deletion tombstones (`geometry.inspect`, `restoreRemoved:true`, `geometry.remove`).

A graph declares `{ seed, nodes: [...] }` evaluated in topological order (up to 64 nodes, 4,096 points per node, and 1,024 spawned prefab instances):

| Node `type` | Purpose |
| --- | --- |
| `sample` | Generate deterministic candidate points (`mode`: `random`, `grid`, `terrain`, or `spline`) across `bounds`, planar `regions`, or a `spline` (`count` or `spacing`, with `conformTerrain`, `alignNormal`, and 3D terrain `surfaceMode`: `"top"` \| `"all"` \| `"caveFloor"` \| `"ceiling"`). |
| `filter` | Prune points by `heightRange`, `minSlopeDegrees` / `maxSlopeDegrees`, `maxWaterDepth`, `clearPaths`, `includeRegions`, `excludeRegions`, `excludeTags` + `excludeRadius`, `requireTags`, `clearance`, `spacing`, `density`, and 3D mesh terrain filters (`surfaceMode`, `minFlow`/`maxFlow`, `minWear`/`maxWear`, `minSediment`, `minTalus`, `minWetness`/`maxWetness`, `caveInterior`, `overhang`, `terrainMaterial`, `terrainRegion`, `avoidRoads`). |
| `transform` | Apply deterministic seeded `offset`, `jitterTranslation`, `yawDegrees` / `pitchDegrees` / `rollDegrees`, uniform `scale` range, `alignNormal`, `snapTerrain` (layer-preserving with optional `surfaceMode`), and `addTags`. |
| `merge` | Union multiple point streams in stable node order. |
| `spawnPrefab` | Instantiate a declared flat or nested `prefab` (with optional per-node `overrides`, `tags`, and `maxInstances`) at each surviving point. `prefabs` in its place lists several, as names or `{prefab, weight}`, and each point gets one of them. The choice depends on the seed and the point alone, so a point keeps its prefab when others are added or filtered out. `model.build` makes such sets from one recipe: see [variants](modeler.md#variants). |

## 2D floorplans to 1:1 walkable 3D interiors (`geometry.interior`)

`geometry.interior` compiles a declarative 2D multi-storey floorplan into a reusable nested [Scene Graph prefab](scene-graph.md) containing walkable floors, exterior and interior walls with doorway and window cutouts, automatic stairwell floor cutouts, connected walkable staircases between storeys, optional roof plates, static physics colliders, and nested fixture/prefab slots (doors, lamps, props).

* **Floors & rooms:** Define `floors` (`level`, `rooms`, `walls`, `autoWalls`) plus top-level `storeyHeight`, `wallThickness`, `slabThickness`, `roof`, `materials`, and `fixtures`. Rooms specify `[minX, minZ, maxX, maxZ]` `bounds` on XZ; explicit walls accept `openings` (`kind: "door" | "window"`, `at`, `width`, `height`, `sillHeight`, optional nested `prefab` + `prefabOverrides`).
* **Connected staircases:** Declare `stairs` connecting `fromFloor` to `toFloor` with `from`, `to`, `width`, `stepHeight`, optional `railings`, and `collider` (`"ramp"` for smooth capsule traversal or `"steps"`). The generator automatically cuts the matching stairwell opening out of the destination floor's slab so characters walk continuously from floor 0 up through doorways to upper storeys (verifiable via `navigation.prove`).
* **Packaging & live propagation:** `geometry.interior` stores the compiled hierarchy as a named `PrefabTree` (`prefab`) and can optionally `instantiate` it immediately with per-instance `overrides`, by the path of a part. A path that the prefab does not have is refused. Editing the floorplan refreshes all instances live via 3-way inheritance while preserving artist tweaks to doors, lights, and materials.

## Collision fitting

Read `geometry.collision` with one source per item. Choose a `mesh`, `visual`, project `asset` or scene `entity` with a Visual. Entity sources include the whole parent transform. Other inputs accept an optional world `transform`. Models use the bind pose, including node transforms, skin weights and import correction. Set `coarse:true` for the base model level. The source remains immutable.

```sh
RECIPE='{"asset":"gate","transform":{"translation":[-10,1,0]},
  "settings":{"kind":"decompose","maxShapes":6,"tolerance":0.025}}'
pe --session "$SID" geometry.collision --items "[$RECIPE]"
pe --session "$SID" geometry.fit --base "$REV" --id solid --recipe "$RECIPE" --key cook-gate
```

| `settings.kind` | Fit |
| --- | --- |
| `box` | A bounding box with optional XYZW `rotation` |
| `sphere` | The smaller of centered and expanded enclosing spheres |
| `capsule` | Volume-selected Cartesian or principal axis, or explicit `axis` |
| `convex` | A [solid polyhedron](convex.md) from the point cloud. Up to 64 hull vertices and 124 outward-wound triangles. |
| `compound` | One [rigid assembly](compound.md) of up to 16 filled convex pieces from a bounded decomposition |
| `hull` | A closed convex triangle shell built from the point cloud |
| `decompose` | Approximate convex decomposition with welded islands and volume-reducing plane cuts |
| `mesh` | Exact indexed surface after degenerate triangle removal |

`thickness` defaults to 0.01 m for flat sheets. `maxShapes` ranges from 1 to 32 for `decompose` and 1 to 16 for `compound`. `tolerance` is the minimum fraction of parent volume removed by a split. Planar hulls are padded. Decomposition clips intersected triangles into both halves before fitting. A bounded work budget rejects overly dense fits with a request for a lower model level.

Each report has bounds, shape count, placement transforms, collision vertex and triangle counts, volume when available and source provenance. Read `residuals` for sampled vertex gaps in metres. Hull gaps use signed face-plane distances. Sampling does not certify all interior clearances. `queryCost` counts candidate Body and narrow-phase tests through the simulation BVH for three 9×9 grids of axis-aligned rays. These are deterministic counts. For elapsed render or simulation time, profile the actual scene.

Use `buffers:true` or `slice:{shape:0}` for full collision geometry. `geometry.fit` creates independent Body roots such as `solid--0`. Roots default to static. A `convex` or `compound` recipe can supply `body.kind` as `dynamic` or `kinematic`. Read volume, centroid and tensors with `geometry.convex` or `geometry.compound` using the returned local shape. `hull` and `decompose` use two-sided triangle surfaces. A query starting entirely inside a triangle shell can miss the surface. When placing a returned shape manually, include its placement transform. Fitted roots do not animate with a source skeleton. After a model replacement or manual source change, read `geometry.inspect.stale` on the fitted recipe and regenerate with `geometry.fit`. Source asset IDs, digests, authors, licenses and distribution grants remain visible for attribution and export checks.

## Verification

Run `./scripts/with-env venom test --release plugins/pcg/src/pcg_tests.blood`, and the same with `plugins/pcg/src/rust_port_tests.blood`, for native coverage.

