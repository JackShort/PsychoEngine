# Procedural worlds and collision preparation

Shapes, copies, buildings and the bodies that fit a model are written in the [code of the scene](scene-recipes.md), and `scene.build` makes them. The commands on this page look, measure and try things out. They change nothing. `guide {"topic":"scene forms"}` and `guide {"topic":"scene copies"}` show the words of the code, and `describe {"name":"geometry.sweep"}` shows what a command takes. CLI command names and the names in the `calls` of a Venom script match. MCP replaces the dot with an underscore, for example `geometry_sweep`. The native authoring host does the geometry work. Exported games use ordinary `Visual`, `Body` and terrain components. Their frame scripts need no filesystem or geometry compiler.

Coordinates are right-handed metres with Y up and local forward along −Z. Quaternions use XYZW. Ground contours and footprints use XZ. The commands take places in the world. In the code, a height counts from the ground, as for every thing. A conforming curve adds its supplied Y and elevation offsets to the current terrain.

## Build a trail

The same form is what one sees and what one walks on:

```venom
pub fn scene() needs { Scene } {
    terrain(land("flat", water: "dry", brushes: [raised([0.0, 0.0], 3.0, 1.0)]))
    let way = spline([[-5.0, 0.2, 1.0], [0.0, 0.2, 0.0], [5.0, 0.2, 1.0]], on_ground: true, widths: [1.0, 1.25, 1.0])
    let walk = swept(way, [[-1.0, 0.0], [0.0, 0.03], [1.0, 0.0]], segments: 32.0)
    place("walk", shape(walk, color: "#876544"), [0.0, 0.0, 0.0], with: [solid(walk)])
}
```

With `on_ground` the trail follows the hill under it, and the next build lays it down again when the ground changes. `facets` is a form from corners and triangles, `repeated` sets a form along a line, and `plate` is a flat one with holes.

### Bulk reads

* Send 1–128 `items` to a read operation. The response includes ordered `rows`, `total`, `offset`, `truncated`, `cursor` and `revision`. `limit` defaults to 64 items per page. Resume with the same revision, request and output options. Pages stop at 960 KiB of rows.
* Mesh summaries contain `levels` with bounds, counts, surface area, signed volume, buffer bytes and a digest. Volume is meaningful on a closed, consistently wound mesh. Set `buffers:true` for complete small meshes up to 8,000 vertices across levels. For larger buffers request `slice:{level:0,vertexOffset:0,triangleOffset:0,limit:1024}`. Each offset has its own continuation. Slice indices refer to the original vertex buffer. Limits are 1–4,096.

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

An optional `transform` applies translation, unit rotation and nonzero scale, including reflection with winding correction. Place conforming geometry through its control points. Mesh operations allow 240,000 vertices and 240,000 triangles. A physical mesh allows 65,536 vertices and 131,072 triangles.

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

## Terrain and spatial queries

`geometry.sample` accepts `{points:[[x,z]],radius,overhead,filter}` with up to 1,536 points. Inspect height, normal, grade, slope in degrees, surface classification, sand fraction, normalized path distance, water level and depth. Navigation clearance and walkability use the cooked ground grid where available. An optional `overhead` distance adds a vertical Body ray starting one millimetre above ground. Void terrain leaves ground fields null.

`geometry.query` uses authored poses. For live poses, use `physics.query` on a run. The same ray, sweep, overlap, masks and sensor semantics apply to both. See [Physics for scripted worlds](physics.md). Two additional searches use transformed entity origins.

* `{type:"nearest",origin:[x,y,z],maxDistance,filter}` orders entity origins by distance and then stable ID.
* `{type:"region",bounds:[x0,y0,z0,x1,y1,z1],regions,filter}` accepts bounds, polygon regions or both. With both present it uses their intersection.

Origin searches default to all three coordinates and XZ polygons. For `nearest` or `region`, add `plane:"xy"` or `plane:"xz"` to ignore draw depth when checking distances and XYZ bounds. Polygon pairs then use the selected axes. Results preserve the original XYZ position. Body casts automatically follow the [physics plane](physics-planar.md).

Origin filters support `tags`, `ignore`, `bodiesOnly`, `sensors`, `disabled`, `mask`, `layer` and `limit`. Read `total` and `truncated` for bounded results.

Nearest and region searches share a balanced bounding-volume hierarchy across an authored query batch. `index.indexed` counts origins, `index.visitedNodes` counts tree nodes tested and `index.candidates` counts origins examined inside overlapping leaves before exact filtering. Engine code can build `world.PointIndex` (`packages/world/src/world_scene.blood`) once from finite XYZ positions. Its closed-box `query_aabb` returns the original input offsets and the query counts. Query projections can leave one axis unbounded. Use [level segment inspection](cells.md#inspect-a-segment) for routes across authored cell addresses.

The ground itself is code too: `land(…)` takes `paths` and `brushes`, where `path(3.6, curve(points, 12u64))` is a bent road, `raised` a hill or a hollow and `levelled` a flat place. `sculpted(…)` makes [ground with caves, roads and rivers](terrain.md).

A build, and every change by hand, writes back what it does not work with. A `Body` keeps its damping, `ccd`, `gravityScale`, centre of mass and every other field, and components of other plugins stay with their thing. This also holds in prefabs, their copies and the ground. A field or a component that you add to a thing of the code counts as a change by hand, so the next build keeps it. If a command cannot read a thing, a prefab or the ground, it refuses, names it and writes nothing.

## Random numbers, scatter and copies

`geometry.random` takes a `state` with unsigned 32-bit `seed`, named `stream` and optional `cursor`. Request `count` and a `distribution` of type `uniform`, `integer`, `normal`, `weighted` or `noise`. Uniform values use a half-open interval. Integer endpoints are inclusive. Normal inputs are `mean` and `deviation`. Weighted draws return indices into `weights`. Noise takes XZ `points`, `wavelength`, `octaves`, `lacunarity` and `persistence`. It consumes no random words. Store `next` to resume an ordinary stream at the exact word offset.

```sh
pe --session "$SID" geometry.scatter --slice '{"offset":0,"limit":8}' --items '[{
  "state":{"seed":17,"stream":"canopy"}, "bounds":[8,8,18,18], "count":24, "spacing":1, "scale":[0.8,1.4], "alignNormal":true, "clearance":0.2}]'
```

`rows[0].accepted` counts the places. The same rules in the code put things there. Their stream has the name of the copies:

```venom
scattered("canopy", shape(box([0.4, 1.0, 0.4]), color: "#4d6b2a"), 24u64, [8.0, 8.0, 18.0, 18.0], seed: 17.0, spacing: 1.0, scale: [0.8, 1.4], lift: 0.5, leaning: true, clearance: 0.2, with: [solid(box([0.4, 1.0, 0.4]))])
```

Each requested slot gets an independent branch with up to `attempts` candidates. Rejection counts distinguish regions, spacing, height, slope, water, paths, Body clearance, and 3D terrain surface/mask/material/region filters (`surface`, `mask`, `material`, `terrainRegion`). Optional constraints include `regions`, `heightRange`, `maxSlopeDegrees`, `maxWaterDepth`, `clearPaths`, and a query `filter`. When a [Partitioned 3D Mesh Terrain](terrain.md) (`pe-terrain`) is present, `geometry.scatter` and `scattered` natively sample multi-level 3D surface columns using `surfaceMode` (`"top"`, `"all"`, `"caveFloor"`, `"ceiling"`), physical erosion masks (`minFlow`/`maxFlow`, `minWear`/`maxWear`, `minSediment`, `minTalus`, `minWetness`/`maxWetness`), `caveInterior`, `overhang`, `terrainMaterial`, `terrainRegion`, and `avoidRoads` (skips carved `roadMask > 0.25`). `clearance` tests a sphere in metres above each candidate (or below the soffit for `"ceiling"` hits). The next cursor advances by requested slots. It preserves independent candidate streams. Spacing is evaluated within one request. `scattered` has words for the common rules and takes the others by these names in `more: fields()…`.

The copies are ordinary things with IDs such as `canopy--7`. Their bodies grow and shrink with them, and they share one model on the graphics card. Code that changes builds them anew, and what somebody moved or took away by hand stays so. The limits are 8,192 copies in one call, 16,384 things in a scene and 8,192 bodies.

`in_a_row` sets copies along a `spline`, all as far from each other. With `others`, each copy is one of several things, for both words. `model.build` makes such sets from one recipe: see [variants](modeler.md#variants). Copies of a model with `built(…)` get the bodies of its parts, with the joints at rest. For any other rule, write a loop with `place`.

## Buildings that one can walk through

`building` makes a house from its floor plans: floors, walls with doorways and windows, stairs, a roof, bodies for all of it, and what stands or hangs inside.

```venom
building("cottage", [
    storey([chamber("hall", [-3.0, -3.0, 3.0, 3.0])], walls: [
        house_wall("north", [-3.0, -3.0], [3.0, -3.0], gaps: [door_gap(3.0)])
        house_wall("south", [-3.0, 3.0], [3.0, 3.0], gaps: [window_gap(3.0, width: 1.4)])
        house_wall("west", [-3.0, -3.0], [-3.0, 3.0]), house_wall("east", [3.0, -3.0], [3.0, 3.0])
    ])
    storey([chamber("loft", [-3.0, -3.0, 3.0, 3.0])])
], [20.0, 0.0, 0.0], stairs: [stairway("main", [1.5, -2.0], [1.5, 2.5])], looks: [house_look("wall", color: "#d8d2c6")],
   fittings: [fitting("lamp", 0u64, [0.0, 2.5, 0.0], light("#ffddaa", 240.0, 8.0))])
```

- **Rooms** have bounds `[min x, min z, max x, max z]`. Without `walls`, each room gets its own.
- **Gaps** sit so many metres from the beginning of their wall. A door begins at the floor, and a window at its `sill`.
- **Stairs** go from one floor to the next and cut their hole into the slab above. `navigation.prove` shows whether somebody can walk up there.
- **A row of houses** is a loop around `building`. Each needs an ID of its own.

## Collision fitting

Read `geometry.collision` with one source per item. Choose a `mesh`, `visual`, project `asset` or scene `entity` with a Visual. Entity sources include the whole parent transform. Other inputs accept an optional world `transform`. Models use the bind pose, including node transforms, skin weights and import correction. Set `coarse:true` for the base model level. The source remains immutable.

```sh
pe --session "$SID" geometry.collision --items '[{"asset":"gate","transform":{"translation":[-10,1,0]},
  "settings":{"kind":"compound","maxShapes":6,"tolerance":0.025}}]'
```

The code gives a model such a body with `fitted`:

```venom
place("gate", model("gate"), [-10.0, 1.0, 0.0], with: [solid(fitted("gate", pieces: 6.0, tolerance: 0.025))])
```

`fitted` makes the kinds `compound`, `convex` and, for things that stand still, `mesh`. A model of `model.build` needs none of it, because `built(…)` has the bodies of its parts.

| `settings.kind` | Fit |
| --- | --- |
| `box` | A bounding box with optional XYZW `rotation` |
| `sphere` | The smaller of centered and expanded enclosing spheres |
| `capsule` | Volume-selected Cartesian or principal axis, or explicit `axis` |
| `convex` | A [solid polyhedron](convex.md) from the point cloud. Up to 64 hull vertices and 124 outward-wound triangles. |
| `compound` | One [rigid assembly](compound.md) of filled convex pieces that touch and never overlap |
| `hull` | A closed convex triangle shell built from the point cloud |
| `decompose` | Approximate convex decomposition with welded islands and volume-reducing plane cuts |
| `mesh` | Exact indexed surface after degenerate triangle removal |

`thickness` defaults to 0.01 m for flat sheets. `maxShapes` is 8 by default and 256 at most. `tolerance` is the minimum fraction of parent volume removed by a split. Planar hulls are padded. Decomposition clips intersected triangles into both halves before fitting. A bounded work budget rejects overly dense fits with a request for a lower model level.

Each report has bounds, shape count, placement transforms, collision vertex and triangle counts, volume when available and source provenance. Read `residuals` for sampled vertex gaps in metres. Hull gaps use signed face-plane distances. Sampling does not certify all interior clearances. `queryCost` counts candidate Body and narrow-phase tests through the simulation BVH for three 9×9 grids of axis-aligned rays. These are deterministic counts. For elapsed render or simulation time, profile the actual scene.

Use `buffers:true` or `slice:{shape:0}` for full collision geometry. Read volume, centroid and tensors with `geometry.convex` or `geometry.compound` using the returned local shape. `hull` and `decompose` use two-sided triangle surfaces. A query starting entirely inside a triangle shell can miss the surface. When you write a returned shape into the code yourself, include its placement transform. A fitted body does not move with a skeleton. After a new version of the model, run `scene.build`, which fits its bodies again. Source asset IDs, digests, authors, licenses and distribution grants remain visible for attribution and export checks.

## Verification

Run `./scripts/with-env venom test --release plugins/pcg/src/pcg_tests.blood`, and the same with `plugins/pcg/src/rust_port_tests.blood`, for native coverage.

