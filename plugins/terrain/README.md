# `pe-terrain` — Partitioned 3D Mesh Terrain Plugin

UE6-aligned, agent-native **Partitioned 3D Mesh Terrain** authoring plugin for PsychoEngine. Compiles declarative JSON modifier stacks into watertight spatial `VMD1` `.model` mesh partitions, deduplicated 4-layer world-space triplanar PBR `MaterialInstance`s, and static `Shape::Mesh` colliders.

- **Author-only Tier-1 crate**: Links into `pe` (`author` feature). Shipped game players (`crates/player` `.wasm` and `crates/desktop`) link **0 bytes** of `pe-terrain` code.
- **GPU erosion isolation**: `crates/pe` stays 100% `wgpu`-free; WGSL compute erosion dispatches transparently to the warm headless `psychoengine-player --preview-worker` (with bit-for-bit scalar CPU fallback).

## Operations

- `terrain.plan` — Validate a `TerrainSpec`, partition grid, volumetric vs. projected chunk split, and BLAKE3 prefix cache reuse.
- `terrain.build` — Evaluate landforms, GPU/CPU erosion, self-solving constraints (`pad`, `road`, `river`, `lake`), 3D SDF volumetrics (`cave`, `arch`, `overhang`, `boolean`, `noise3d`), and `weights`/`paint`, then cook watertight `VMD1` partitions + colliders + triplanar materials.
- `terrain.inspect` — Inspect constraint telemetry, automated gameplay audits (pad flatness/flooding, road grade compliance, river monotonicity, cave headroom, 3D sightlines, elevation profiles), and render annotated 2×2 composite or single-channel topographic PNGs (`topo: true`).
- `terrain.sample3d` — Query up to 256 `[x, z]` columns for elevation, normal, slope, curvature, physical masks, dominant material, `roadMask`, semantic `regions`, and multi-level 3D `hits`.
- `terrain.remove` — Remove an authored terrain document and all of its cooked partition entities, assets, and material instances.

## Quick Example (CLI / Psychoscript)

```js
await call("scene.patch", {
  base: ctx.revision,
  requestKey: "setup-void",
  ops: [{ op: "terrain.configure", value: { form: "void", water: "dry" } }]
})

const built = await call("terrain.build", {
  base: ctx.revision,
  requestKey: "build-valley",
  spec: {
    id: "alpine_pass",
    seed: 17,
    bounds: { min: [-96, -96], max: [96, 96], minY: -20, maxY: 100 },
    partitionSize: 64,
    resolution: "author",
    regions: [
      { id: "camp", shape: { type: "circle", center: [-36, 32], radius: 12 }, falloff: 6 },
      { id: "summit", shape: { type: "circle", center: [28, -28], radius: 10 }, falloff: 6 }
    ],
    modifiers: [
      { kind: "landform", primitive: "ridged", amplitude: 36, wavelength: 110, octaves: 4, offsetY: 6 },
      { kind: "erosion", iterations: 64 },
      { kind: "pad", id: "camp_pad", region: "camp", material: "dirt" },
      { kind: "pad", id: "summit_pad", region: "summit", material: "dirt" },
      { kind: "road", id: "pass_road", from: "camp_pad", to: "summit_pad", width: 4.5, maxGrade: 0.09, autoSwitchback: true, material: "dirt" },
      { kind: "cave", id: "pass_tunnel", points: [[-10, 8, -12], [12, 8, -12]], radius: 3.8, floorFlatness: 0.85 },
      {
        kind: "weights",
        rules: [
          { material: "grass", strength: 1.0, maxSlopeDeg: 30 },
          { material: "rock", strength: 1.0, minSlopeDeg: 35 },
          { material: "rock", strength: 0.9, minWear: 0.35 },
          { material: "scree", strength: 0.85, minTalus: 0.25 }
        ]
      }
    ]
  }
})

// Inspect annotated 2x2 topographic PNG + automated invariant audit
const report = await call("terrain.inspect", {
  id: "alpine_pass",
  topo: true,
  topoMode: "composite",
  sightlines: [{ name: "summit_to_camp", from: "summit_pad", to: "camp_pad", eyeHeight: 4.0 }]
})

// Scatter 3D foliage avoiding roads and stalactites on cave ceilings
const scatter = await call("geometry.scatter", {
  items: [
    { state: { seed: 1 }, bounds: [-80, -80, 80, 80], count: 64, spacing: 4, surfaceMode: "top", terrainMaterial: "grass", avoidRoads: true },
    { state: { seed: 2 }, bounds: [-16, -20, 18, -4], count: 16, spacing: 1.2, surfaceMode: "ceiling", caveInterior: true, alignNormal: true }
  ]
})

return { constraints: built.details.constraints, audit: report.audit, topo: report.topoPath, scatter }
```

See [docs/terrain.md](../../docs/terrain.md) and `pe guide terrain` for full reference documentation.
