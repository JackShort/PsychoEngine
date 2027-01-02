# `pe-terrain` — Partitioned 3D Mesh Terrain Plugin

Agent-native **Partitioned 3D Mesh Terrain** authoring plugin for PsychoEngine. Compiles the ground that the code of a scene describes into watertight spatial `VMD1` `.model` mesh partitions, deduplicated 4-layer world-space triplanar PBR `MaterialInstance`s, and static `Shape::Mesh` colliders.

- **Tier-1 package**: Links into `pe` for authoring. The players have it behind `// #if pe-terrain`, so the custom player of a game that does not need it links **0 bytes** of `pe-terrain` code.
- **GPU erosion isolation**: `targets/pe` stays 100% `wgpu`-free; WGSL compute erosion dispatches transparently to the warm headless `psychoengine-player --preview-worker` (with bit-for-bit scalar CPU fallback).

## Operations

The word `sculpted` in the [code of the scene](../../docs/scene-recipes.md) makes the ground: landforms, GPU/CPU erosion, pads, roads, rivers and lakes that solve themselves, caves, arches, overhangs, and the layers of material. `scene.build` cooks it when it has changed.

- `terrain.plan` — Validate a plan: partition grid, volumetric vs. projected chunk split, and BLAKE3 prefix cache reuse.
- `terrain.build` — Cook the ground `id` of the code once more, for example after a surface was exchanged.
- `terrain.inspect` — Inspect constraint telemetry, automated gameplay audits (pad flatness/flooding, road grade compliance, river monotonicity, cave headroom, 3D sightlines, elevation profiles), and render annotated 2×2 composite or single-channel topographic PNGs (`topo: true`).
- `terrain.sample3d` — Query up to 4096 `[x, z]` columns for elevation, normal, slope, curvature, physical masks, dominant material, `roadMask`, semantic `regions`, and multi-level 3D `hits`.

## Quick Example

The materials `ground`, `rock`, `scree` and `soil` are there without a `materials` list.

```venom
sculpted("alpine_pass", [-96.0, -96.0], [96.0, 96.0], [
    landform("ridged", 36.0, 110.0, octaves: 4.0, lift: 6.0)
    erosion(64.0)
    pad("camp", [-36.0, 32.0], 12.0, material: "soil")
    pad("summit", [28.0, -28.0], 10.0, material: "soil")
    roadway("pass-road", "camp", "summit", 4.5, steepest: 0.09, switchbacks: true, material: "soil")
    cave("tunnel", [[-10.0, 8.0, -12.0], [12.0, 8.0, -12.0]], 3.8, flat: 0.85)
    layered([
        layer("ground", slope_to: 30.0)
        layer("rock", slope_from: 35.0)
        layer("rock", strength: 0.9, worn: 0.35)
        layer("scree", strength: 0.85).number("minTalus", 0.25)
    ])
], seed: 17.0, low: -20.0, high: 100.0, piece: 64.0)
```

Inspect an annotated 2×2 topographic PNG and the automated audit. The picture is at `topoPath` and the findings are in `audit`.

```sh
./pe --session "$SID" terrain.inspect '{"id":"alpine_pass","topo":true,"topoMode":"composite",
  "sightlines":[{"name":"summit_to_camp","from":"summit","to":"camp","eyeHeight":4.0}]}'
```

Scatter 3D foliage that avoids roads, and stalactites on cave ceilings.

```sh
./pe --session "$SID" geometry.scatter '{"items":[
  {"state":{"seed":1},"bounds":[-80,-80,80,80],"count":64,"spacing":4,"surfaceMode":"top","terrainMaterial":"ground","avoidRoads":true},
  {"state":{"seed":2},"bounds":[-16,-20,18,-4],"count":16,"spacing":1.2,"surfaceMode":"ceiling","caveInterior":true,"alignNormal":true}
]}'
```

See [docs/terrain.md](../../docs/terrain.md) and `./pe guide --topic terrain` for full reference documentation.
