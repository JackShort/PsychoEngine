# Partitioned 3D Mesh Terrain (`pe-terrain`)

PsychoEngine authors outdoor landscapes, cliffs, caves, arches, overhangs, terraced plateaus, eroded river basins, and switchback mountain roads as **Partitioned 3D Mesh Terrain** via the compiled Tier-1 authoring plugin `pe-terrain` (`plugins/terrain`).

Legacy 2.5D CDLOD heightfield landscapes (`terrain.landscape`, `terrain.paint`, `terrain.hole`, `terrain.brush`, `terrain.path`) are retired. Instead of maintaining a separate heightfield renderer and 2.5D hole hacks, `pe-terrain` evaluates a deterministic, non-destructive JSON modifier stack at author/cook time and emits ordinary spatial **`VMD1` `.model` mesh partitions**, deduplicated **4-layer world-space triplanar PBR `MaterialInstance`s**, and static **`Shape::Mesh` colliders** (with per-triangle physical surfaces). Shipped game players (`targets/player-web` `.wasm` and `targets/player-desktop`) link **0 bytes** of terrain authoring, erosion, or meshing code—every terrain chunk streams, shades, casts shadows, traces GI, collides, and bakes into `pe-navigation` through the standard 3D mesh pipeline.

The simple ground of a scene is still there for a yard, a field or a test level: `terrain.configure` with `form` `flat`, `hills` or `island`. Its paths and brushes are data now, without commands of their own. `schema.describe {"name":"terrain"}` lists all fields, and `game.set` changes one:

```sh
pe --session "$SID" scene.patch --base "$REV" --key way-to-the-door --ops '[
  {"op":"game.set","field":"terrain.paths","value":[{"points":[[0,2],[0,12],[6,20]],"width":2.4}]}]'
```

`REV` is the current revision, the `revision` that `session.attach` or the last edit returned.

This ground grows its own grass. A [`Clearing`](materials.md#clearings) on a house keeps it out of the rooms.

---

## Core Workflow

1. Disable the legacy flat ground plane with `terrain.configure { value: { form: "void", water: "dry" } }` so entity transforms stay purely world-Y and no duplicate ground plane renders underneath.
2. Preflight partition counts, volumetric vs. projected chunk splits, and BLAKE3 prefix cache reuse with `terrain.plan`.
3. Cook partitions, colliders, and triplanar materials with `terrain.build` (runs GPU erosion automatically on the warm `psychoengine-player` compute worker, falling back bit-for-bit to CPU if no GPU is available).
4. Inspect gameplay invariants and render an annotated 2×2 topographic map with `terrain.inspect` (or `scene.audit { checks: ["terrain"] }`), query exact multi-level 3D surfaces with `terrain.sample3d`, and scatter biome foliage/props on top surfaces, cliffs, cave floors, and cave ceilings via `geometry.scatter` / `geometry.pcg`.

Write the recipe to a file, here `island.json`:

```json
{
  "id": "coastal_island",
  "seed": 42,
  "bounds": { "min": [-128, -128], "max": [128, 128], "minY": -24, "maxY": 120 },
  "partitionSize": 64,
  "resolution": "author",
  "materials": [
    { "id": "meadow", "color": "#4f7c3c", "roughness": 0.9, "triplanarMeters": 4.0, "walkable": true },
    { "id": "cliff_rock", "color": "#645f59", "roughness": 0.84, "triplanarMeters": 6.0, "walkable": false },
    { "id": "gravel", "color": "#a8987e", "roughness": 0.9, "triplanarMeters": 3.0, "walkable": true },
    { "id": "river_sand", "color": "#c9b385", "roughness": 0.88, "triplanarMeters": 3.5, "walkable": true },
    { "id": "cave_floor", "color": "#58514a", "roughness": 0.86, "triplanarMeters": 3.0, "walkable": true }
  ],
  "regions": [
    { "id": "watchtower_ridge", "shape": { "type": "circle", "center": [0, -28], "radius": 13 }, "falloff": 8 },
    { "id": "harbor_village", "shape": { "type": "circle", "center": [-44, 46], "radius": 14 }, "falloff": 8 }
  ],
  "modifiers": [
    { "kind": "landform", "primitive": "island", "amplitude": 46, "wavelength": 150, "octaves": 4, "offsetY": 2 },
    { "kind": "landform", "primitive": "ridged", "blend": "add", "amplitude": 12, "wavelength": 72, "octaves": 3 },
    { "kind": "erosion", "iterations": 48 },
    { "kind": "pad", "id": "harbor_pad", "region": "harbor_village", "skirtSlopeDeg": 28, "material": "gravel" },
    { "kind": "pad", "id": "watchtower_pad", "region": "watchtower_ridge", "skirtSlopeDeg": 30, "material": "gravel" },
    {
      "kind": "road", "id": "switchback_road", "from": "harbor_pad", "to": "watchtower_pad",
      "width": 5.0, "maxGrade": 0.09, "autoSwitchback": true, "bankSlopeDeg": 36,
      "material": "gravel", "clearanceMargin": 2.5
    },
    {
      "kind": "river", "id": "island_river",
      "source": { "mode": "spline", "points": [[-10, -14], [-8, 14], [4, 42], [18, 76], [28, 108]] },
      "width": 6.0, "depth": 2.2, "bankSlopeDeg": 32, "monotonic": true,
      "bedMaterial": "river_sand", "bankMaterial": "river_sand"
    },
    {
      "kind": "cave", "id": "smuggler_cave",
      "points": [[24, 10, 12], [44, 10, 18], [66, 10, 24]],
      "radius": 4.2, "radii": [4.6, 3.6, 4.6], "floorFlatness": 0.85, "roughnessAmplitude": 0.12,
      "wallMaterial": "cliff_rock", "floorMaterial": "cave_floor"
    },
    {
      "kind": "weights",
      "rules": [
        { "material": "meadow", "strength": 1.0, "maxSlopeDeg": 30 },
        { "material": "cliff_rock", "strength": 1.0, "minSlopeDeg": 35 },
        { "material": "cliff_rock", "strength": 0.9, "minWear": 0.4 },
        { "material": "river_sand", "strength": 0.85, "minWetness": 0.75, "maxSlopeDeg": 22 },
        { "material": "cliff_rock", "strength": 1.0, "caveInterior": true, "ceiling": true }
      ]
    }
  ]
}
```

Then build it and look at the result:

```sh
pe --session "$SID" scene.patch --base "$REV" --key void-ground --ops '[
  {"op":"terrain.configure","value":{"form":"void","water":"dry"}}]'
pe --session "$SID" terrain.build --base "$REV" --key island-1 --spec "$(cat island.json)"
pe --session "$SID" terrain.inspect --id coastal_island --topo true --topoMode composite \
  --contourInterval 4 \
  --sightlines '[{"name":"tower_to_harbor","from":"watchtower_pad","to":"harbor_pad","eyeHeight":6}]' \
  --profiles '[{"name":"ridge_to_harbor","from":"watchtower_pad","to":"harbor_pad","steps":48}]'
```

For the second command `REV` is the `revision` that the first one returned. The build's reply reports the pads, roads and rivers under `details.constraints`. The inspection has its findings in `audit` and the path of the map in `topoPath`.

---

## Commands (`pe-terrain`)

| Command | Effect | Purpose |
| --- | --- | --- |
| `terrain.plan` | read | Validate a `TerrainSpec` and return the spatial partition grid, volumetric vs. projected chunk split, BLAKE3 prefix digests, and reusable prefix count without mutating the project. |
| `terrain.build` | edit | Evaluate the ordered modifier stack (with BLAKE3 prefix caching and warm GPU erosion), cook watertight `VMD1` chunk meshes, deduplicated triplanar `MaterialInstance`s, and static `Shape::Mesh` colliders, and return build + constraint telemetry (`pads`, `roads`, `rivers`, `lakes`). Also works inside `scene.patch`, where the ground is built once after the last operation, on the processor, so its receipt lists no partitions yet. |
| `terrain.inspect` | read | Return authored spec, partition lists, constraint reports, automated gameplay audits (pad flatness/flood margin, road grade compliance, river monotonicity, cave vertical headroom, 3D landmark sightlines, slope histogram), cross-section elevation profiles, and optional annotated topographic PNGs (`topo: true`, `topoMode`, `topoSize`, `contourInterval`). Over MCP, the rendered PNG is attached inline. |
| `terrain.sample3d` | read | Sample up to 4,096 `[x, z]` world points returning `[x, y, z]`, outward normal, slope, curvature, dominant material, blended layer weights, `roadMask`, matching semantic `regions`, physical erosion `masks`, and multi-surface 3D `hits` arrays inside volumetric caves/arches/overhangs. |
| `terrain.remove` | edit | Remove an authored terrain document and clean up all of its cooked partition entities, `VMD1` assets, and generated triplanar material instances. |

---

## Modifier Stack & Prefix Caching

Modifiers execute strictly in array order. Each prefix stage is hashed with BLAKE3 (`PrefixDigests`): editing a downstream `road`, `cave`, or `weights` rule reuses cached upstream `landform` and `erosion` fields in sub-milliseconds without re-running hydraulic simulation.

### 1. Landforms (`kind: "landform"`)
Deterministic primitives (`flat`, `fbm`, `ridged`, `billow`, `valley`, `island`, `plateau`, `crater`, `terrace`, `heightmap`) with `blend` (`add`, `replace`, `max`, `min`, `multiply`), `amplitude`, `wavelength`, `octaves`, `offsetY`, `seedOffset`, and optional semantic `region` masking (`circle`, `rect`, `polygon` with smooth `falloff`).

### 2. GPU / CPU Erosion & Physical Masks (`kind: "erosion"`)
GeoGen-class Mei/Decaudin/Hu virtual-pipe hydraulic erosion with bedrock depth & horizontal strata resistance plus double-buffered 8-neighbor thermal/talus erosion and rock crumble:
- Runs via 6-pass WGSL compute shaders on the warm native `psychoengine-player --preview-worker` GPU worker (deterministic bit-for-bit across runs; falls back automatically to matching scalar CPU execution when no GPU worker is available).
- Automatically derives 6 normalized `[0, 1]` physical masks via Multi-Flow-Direction (Holmgren `p = 1.2`) hydrology, Topographic Wetness Index, 8-ray horizon sky occlusion, and 98th-percentile robust normalization: `flow`, `wear`, `sediment`, `talus`, `wetness`, and `skyOcclusion`.

### 3. Self-Solving Gameplay Constraints (`pad`, `road`, `river`, `lake`)
- **`pad`**: Flattens a semantic `region` or inline `shape` to an explicit `elevation` or earthwork-balanced mean elevation, grades slope-capped retaining skirts (`skirtSlopeDeg`, `skirtWidth`), locks the flat pad interior against downstream road trenching, stamps `material`, and reports `cutVolumeM3`, `fillVolumeM3`, and `maxInteriorSlopeDeg`.
- **`road`**: Connects named pads/regions or `[x, z]` anchors (`from`, `waypoints`, `to`). When `autoSwitchback: true`, runs deterministic heading-aware multi-ring A* over the terrain to generate contour switchbacks obeying `maxGrade`, holds elevations flat across start/end pad interiors so roads meet pads flush, carves cut/fill roadbeds, stamps `material`, populates `roadMask` (`clearanceMargin`) for `pe-pcg`, and reports `compliant`, `maxGradeObserved`, `switchbackCount`, and 3D `centerline`.
- **`river`**: Carves U-shaped channels from either `source: { mode: "spline", points }` or `source: { mode: "autoFlow", minAccumulation, maxChannels }` (auto-tracing downhill drainage from eroded `flow`), enforces strictly monotonic downhill bed elevation when `monotonic: true`, boosts `flow` & `wetness` along riparian banks, stamps `bedMaterial`/`bankMaterial`, and exports `waterSurface` polylines (`bedY + depth * 0.65`) for `pe-ocean` / `pe-fluids`.
- **`lake`**: Carves a basin below `waterY - depth` with graded underwater shelves (`shoreSlopeDeg`), paints `bedMaterial`, and raises shoreline `wetness`.

### 4. True 3D Volumetric Modifiers (`cave`, `arch`, `overhang`, `boolean`, `noise3d`)
Only spatial partitions overlapped by 3D modifiers allocate narrow-band 3D SDF grids—open plains stay lightweight projected chunks. Touched chunks extract manifold meshes via Sharp-Feature QEF Dual Contouring / Surface Nets on a globally aligned Y lattice and stitch perimeter borders watertightly to adjacent projected partitions:
- **`cave`**: Variable-radius swept 3D spline cavity (`points`, `radius`, `radii`, `floorFlatness`, `roughnessAmplitude`, `wallMaterial`, `floorMaterial`) with walkable flat tunnel floors ready for `pe-navigation` and physics capsules.
- **`arch`**: Swept natural stone bridge (`start`, `end`, `apexY`, `radius`, `pillarRadius`, `material`) with true open air underneath.
- **`overhang`**: Directional undercut cliff lip (`polyline`, `direction`, `baseY`, `crestY`, `depth`, `lipThickness`, `material`).
- **`boolean`**: 3D CSG `add` / `subtract` / `smoothAdd` / `smoothSubtract` with `sphere`, `ellipsoid`, `box`, `capsule`, or `cylinder` shapes.
- **`noise3d`**: Slope-gated 3D rock stratification / overhang displacement.

### 5. Triplanar Material Layering (`weights`, `paint`) & Resolution (`remesh`)
- `terrain.build` installs one shared programmable world-space 4-layer triplanar Master `MaterialAsset` (`terrain_triplanar`, working identically on Standard Thin G-Buffer, Compact, shadows, and texture baking with zero UV stretching on vertical cliffs or cave ceilings) and deduplicates per-partition `MaterialInstance`s from up to 16 palette materials.
- `weights` rules blend materials automatically using elevation, slope, curvature, `minFlow`/`minWear`/`minSediment`/`minTalus`/`minWetness`, `caveInterior`, `ceiling`, and `region`. Explicit `paint` strokes override on top.
- Bounce light, reflections and lamps see the ground in its materials' mean colours, mixed by the same weights. The means come from each material's `color` and `surface` when `terrain.build` runs, so build the terrain again after exchanging a surface. A terrain built before 23 December 2026 lit its surroundings in the red, green and blue of its weights until it is built again.
- `resolution` presets (`draft`, `author`, `final`, or custom `{ minEdge, maxEdge, gridStep, voxelSize }`) and optional `remesh` modifiers control border-locked QEM adaptive simplification and collision triangle caps.

---

## 3D Terrain ↔ `pe-pcg` Coupling

`pe-terrain` samples its meshes column by column ([surface_bridge.blood](../plugins/terrain/src/surface_bridge.blood)). Whenever a project has authored mesh terrain, `geometry.scatter`, `geometry.instance`, and `geometry.pcg` (`sample`, `filter`, `transform`) automatically sample 3D multi-surface columns with:
- `surfaceMode`: `"top"` (default), `"all"`, `"caveFloor"`, or `"ceiling"` (downward normals `normal.y < -0.25` for hanging stalactites/vines/lamps)
- Physical erosion & volumetric filters: `minFlow`/`maxFlow`, `minWear`/`maxWear`, `minSediment`, `minTalus`, `minWetness`/`maxWetness`, `caveInterior`, `overhang`
- Semantic filters: `terrainMaterial`, `terrainRegion`, and `avoidRoads` (skips `roadMask > 0.25`)

The `gpuPlan` and `higen` of a PCG graph and a `biomeConfig` without its own `terrain` read only the height field. In a game that has terrain meshes and no height field (`terrain.form` is `void`) they are refused.

See [geometry.md](geometry.md) for scatter and PCG graph details.

---

## Topographic Visualization & Automated Audits

Call `terrain.inspect` with `topo: true` to render a deterministic top-down PNG (`topoSize`: `128..=1024`, default `512`) persisted to `.engine/previews/`:
- `topoMode: "composite"` (default): 2×2 contact sheet showing **Relief** (material albedo + directional hillshade + sky occlusion + elevation contours + cyan semantic regions + amber roads + blue rivers + dashed magenta caves + cyan arches + red violation crosshairs), **Slope** (`0..60°`), **Flow + Wetness**, and **Wear + Sediment + Talus** RGB.
- Single-channel modes: `"relief"`, `"slope"`, `"flow"`, `"wear"`, `"sediment"`, `"talus"`, `"wetness"`, `"skyOcclusion"`.
- `audit` checks pad interior flatness (`<= 3°`) and lake flood clearance (`>= 0.25 m`), road max-grade compliance, river monotonicity, cave vertical floor-to-ceiling headroom (`minCaveHeadroom`, default `2.2 m`), and 3D sightlines (`sightlines` & `profiles` accept `[x, z]` points or named pad/region IDs).
- `scene.audit { checks: ["floating", "overlaps", "terrain"] }` folds terrain error-severity violations directly into the scene audit summary.

---

## Simple Flat / Void Baselines (`terrain.configure`)

For flat arenas, indoor stages, or unit fixtures that do not need sculpted terrain, `terrain.configure` sets a simple `form: "flat" | "void"` baseline with optional `water` (`dry` | `sea`) and `surfaces`. When authoring with `pe-terrain`, always set `terrain.configure { value: { form: "void", water: "dry" } }`.
