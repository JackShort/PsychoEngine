# Partitioned 3D Mesh Terrain (`pe-terrain`)

PsychoEngine authors outdoor landscapes, cliffs, caves, arches, overhangs, terraced plateaus, eroded river basins, and switchback mountain roads as **Partitioned 3D Mesh Terrain** via the compiled Tier-1 authoring plugin `pe-terrain` (`plugins/terrain`).

Legacy 2.5D CDLOD heightfield landscapes (`terrain.landscape`, `terrain.paint`, `terrain.hole`, `terrain.brush`, `terrain.path`) are retired. Instead of maintaining a separate heightfield renderer and 2.5D hole hacks, `pe-terrain` evaluates a deterministic, non-destructive JSON modifier stack at author/cook time and emits ordinary spatial **`VMD1` `.model` mesh partitions**, deduplicated **4-layer world-space triplanar PBR `MaterialInstance`s**, and static **`Shape::Mesh` colliders** (with per-triangle physical surfaces). Shipped game players (`targets/player-web` `.wasm` and `targets/player-desktop`) link **0 bytes** of terrain authoring, erosion, or meshing code—every terrain chunk streams, shades, casts shadows, traces GI, collides, and bakes into `pe-navigation` through the standard 3D mesh pipeline.

Everything on this page is written in the [code of the scene](scene-recipes.md). The simple ground is still there for a yard, a field or a test level: the word `terrain` with the form `flat`, `hills` or `island`, and its paths. `pe guide "scene game"` lists its options:

```venom
terrain(land("hills", water: "dry", paths: [path(2.4, [[0.0, 2.0], [0.0, 12.0], [6.0, 20.0]])]))
```

This ground grows its own grass. A [`Clearing`](materials.md#clearings) on a house keeps it out of the rooms.

---

## Core Workflow

1. Write the ground with `sculpted` in `recipes/<scene>.scene.venom`. `pe guide "scene ground"` has every word and option.
2. Save the file, or call `scene.build`. The engine cooks the partitions, colliders and materials, and runs the erosion on the graphics card (or bit for bit the same on the CPU). It cooks again only when the ground in the code has changed.
3. Look at it with `terrain.inspect`, which checks the gameplay rules and draws an annotated 2×2 topographic map. Query exact multi-level 3D surfaces with `terrain.sample3d`.

A game with sculpted ground has no simple ground below it, unless the code says `terrain(…)` too.

```venom
pub fn scene() needs { Scene } {
    camera([0.0, 90.0, 150.0], [0.0, 10.0, 0.0], fov: 50.0)
    environment(weather(sun: [0.4, 0.8, 0.3], sun_strength: 3.5))
    sculpted("coastal_island", [-128.0, -128.0], [128.0, 128.0], [
        landform("island", 46.0, 150.0, octaves: 4.0, lift: 2.0)
        landform("ridged", 12.0, 72.0, octaves: 3.0, blend: "add")
        erosion(48.0)
        pad("harbor", [-44.0, 46.0], 14.0, material: "gravel")
        pad("watchtower", [0.0, -28.0], 13.0, material: "gravel")
        roadway("way-up", "harbor", "watchtower", 5.0, steepest: 0.09, switchbacks: true, material: "gravel")
        riverbed("stream", [[-10.0, -14.0], [-8.0, 14.0], [4.0, 42.0], [18.0, 76.0], [28.0, 108.0]], 6.0, 2.2, bed: "sand", banks: "sand")
        cave("den", [[24.0, 10.0, 12.0], [44.0, 10.0, 18.0], [66.0, 10.0, 24.0]], 4.2, flat: 0.85, radii: [4.6, 3.6, 4.6], wall: "cliff", floor: "cave_floor")
        layered([
            layer("meadow", slope_to: 30.0)
            layer("cliff", slope_from: 35.0)
            layer("sand", strength: 0.85, slope_to: 22.0, wet: 0.75)
            layer("cliff", in_caves: true, ceiling: true)
        ])
    ], seed: 42.0, low: -24.0, high: 120.0, piece: 64.0, materials: [
        ground_material("meadow", "#4f7c3c", roughness: 0.9, meters: 4.0)
        ground_material("cliff", "#645f59", roughness: 0.84, meters: 6.0, walkable: false)
        ground_material("gravel", "#a8987e", roughness: 0.9, meters: 3.0)
        ground_material("sand", "#c9b385", roughness: 0.88, meters: 3.5)
        ground_material("cave_floor", "#58514a", roughness: 0.86, meters: 3.0)
    ])
}
```

Then look at the result:

```sh
pe --session "$SID" terrain.inspect --id coastal_island --topo true --topoMode composite \
  --contourInterval 4 \
  --sightlines '[{"name":"tower-to-harbor","from":"watchtower","to":"harbor","eyeHeight":6}]' \
  --profiles '[{"name":"ridge-to-harbor","from":"watchtower","to":"harbor","steps":48}]'
```

The answer has its findings in `audit`, the pads, roads, rivers and lakes in `constraints`, and the path of the map in `topoPath`.

The engine keeps the plan that the code makes in `documents/terrain.plan.<id>.json`. The fields that this page names, such as `amplitude` or `skirtSlopeDeg`, are those of the plan. Where a word has no option for one, `sculpt("overhang", fields().…)` writes a modifier by its `kind` and fields, and `.with(…)` adds a field to any of them.

---

## Commands (`pe-terrain`)

| Command | Effect | Purpose |
| --- | --- | --- |
| `terrain.plan` | read | Validate the plan of a ground, by its `id` or as `spec`, and return the spatial partition grid, volumetric vs. projected chunk split, BLAKE3 prefix digests, and reusable prefix count without mutating the project. |
| `terrain.build` | edit | Cook the ground `id` of the code once more, with BLAKE3 prefix caching and warm GPU erosion. `scene.build` does this by itself when the plan has changed. |
| `terrain.inspect` | read | Return authored spec, partition lists, constraint reports, automated gameplay audits (pad flatness/flood margin, road grade compliance, river monotonicity, cave vertical headroom, 3D landmark sightlines, slope histogram), cross-section elevation profiles, and optional annotated topographic PNGs (`topo: true`, `topoMode`, `topoSize`, `contourInterval`). Over MCP, the rendered PNG is attached inline. |
| `terrain.sample3d` | read | Sample up to 4,096 `[x, z]` world points returning `[x, y, z]`, outward normal, slope, curvature, dominant material, blended layer weights, `roadMask`, matching semantic `regions`, physical erosion `masks`, and multi-surface 3D `hits` arrays inside volumetric caves/arches/overhangs. |

---

## Modifier Stack & Prefix Caching

Modifiers execute strictly in array order. Each prefix stage is hashed with BLAKE3 (`PrefixDigests`): editing a downstream `road`, `cave`, or `weights` rule reuses cached upstream `landform` and `erosion` fields in sub-milliseconds without re-running hydraulic simulation.

### 1. Landforms (`kind: "landform"`)
Deterministic primitives (`flat`, `fbm`, `ridged`, `voronoiCrags`, `mesa`, `island`, `valley`, `dune`, `terrace`, `heightmap`) with `blend` (`add`, `replace`, `max`, `min`, `multiply`), `amplitude`, `wavelength`, `octaves`, `offsetY`, `seedOffset`, and optional semantic `region` masking (`circle`, `rect`, `polygon` with smooth `falloff`).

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
- The build installs one shared programmable world-space 4-layer triplanar Master `MaterialAsset` (`terrain_triplanar`, working identically on Standard Thin G-Buffer, Compact, shadows, and texture baking with zero UV stretching on vertical cliffs or cave ceilings) and deduplicates per-partition `MaterialInstance`s from up to 16 palette materials.
- `weights` rules blend materials automatically using elevation, slope, curvature, `minFlow`/`minWear`/`minSediment`/`minTalus`/`minWetness`, `caveInterior`, `ceiling`, and `region`. Explicit `paint` strokes override on top.
- Bounce light, reflections and lamps see the ground in its materials' mean colours, mixed by the same weights. The means come from each material's `color` and `surface` when the ground is cooked, so call `terrain.build` after exchanging a surface.
- `resolution` presets (`draft`, `author`, `final`, or custom `{ minEdge, maxEdge, gridStep, voxelSize }`) and optional `remesh` modifiers control border-locked QEM adaptive simplification and collision triangle caps.

---

## Copies on sculpted ground

`pe-terrain` samples its meshes column by column ([surface_bridge.blood](../plugins/terrain/src/surface_bridge.blood)). Whenever a project has authored mesh terrain, `scattered` in the code of the scene, with these names in `more: fields()…`, and `geometry.scatter` sample 3D multi-surface columns with:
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
- `scene.audit` looks at bodies, sightlines and ways only. For the ground ask `terrain.inspect`.

---

## Simple ground

For flat arenas, indoor stages or tests that need no sculpted terrain, write `terrain(land("flat", water: "dry"))`, or `land("void", …)` for none at all. `surface("gravel", 2.0)` puts a material of the project on it.
