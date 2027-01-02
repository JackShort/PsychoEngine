# Author a WebGPU pass

The programmable screen-pass stage shares the renderer with games and film. The [code of the scene](scene-recipes.md) says which passes there are:

```venom
screen_passes([
    screen_pass("ink", "return abs(p.left - p.right) + abs(p.up - p.down);"),
    screen_pass("drawn", "return p.color * 0.5 + p.layer * p.params.xyz;", reads: ["scene", "ink"], params: [0.1, 0.9, 1.0]),
])
```

`pe guide "scene materials"` lists the options. A build refuses a shader that does not compile, with its line. `gpu.validate` checks a graph without a project, and `gpu.inspect` tells what the project has and what it costs. Below are the names that the finished `game.gpu` uses. A new build of the game pins the new revision, and existing running builds keep their own graph.

> **Looking for programmable materials?** Reserve `game.gpu.passes` for compute and linear post-processing screen chains. For custom surface/mask materials, zero-compile `MaterialInstance`s, reusable WGSL `MaterialFunction`s, typed named parameters, built-in `oe_*` stdlib helpers, and `material.bake` texture baking, use the first-class `material.*` system documented in [Custom programmable materials](custom-materials.md) (`pe guide materials`).

Try [the Chromatic example](../tests/fixtures/graphics.venom) from a blank project. Its [graph](../tests/fixtures/graphics.data.json) stripes a material, computes an edge image, then mixes it over a desaturated scene.

```sh
python3 scripts/author.py tests/fixtures/graphics.venom --out target/chromatic --browser
```

## Contract

A v1 graph has a `budget` with `width`, `height`, `bytes` and `operationsPerPixel`. Each dimension can be up to 4096, scratch storage up to 256 MiB and static cost up to 2048 operations per pixel. Use an adequate budget for the largest intended internal frame. If a target exceeds the declared bounds, the renderer bypasses the screen chain, sets `graphics.overBudget` and keeps the surface materials. Inspect actual dimensions for each film or automatic-resolution setting.

Use ASCII WGSL function bodies up to 8192 bytes. The engine supplies entry points, parameters, bindings, texture sampling and output storage. No extra resources, unbounded work, loops, discard or external calls are allowed. A host preflight checks Naga parsing, types, shader capabilities, resource limits, estimated operations and the assembled modules. Installation also checks referenced scene IDs. An invalid replacement leaves the current revision and running builds unchanged. `warnings` in the report of `gpu.validate` names lines that may go wrong on some computers, see [custom materials](custom-materials.md#validator-safety-rules--validation-output). A successful preflight is independent of a particular device's pipeline compilation and timings.

- Up to 64 legacy `materials` (prefer [Custom programmable materials](custom-materials.md) via `material.*` for new work). Each legacy row has a unique `id`, an optional four-number `params`, `source` and targets `terrain:true` and/or up to four `entities` with Visual components. `p` supplies linear `base`, `normal`, `position`, `uv`, `roughness`, `metallic`, `seconds`, `wetness` and `params`. Return `SurfaceOutput(base, roughness, metallic, emission)`. Surface work is part of forward lighting.
- Up to 64 `passes` in execution order. Give each a unique `id`, `stage` set to `compute` or `post`, `inputs` of one or two image names, a fresh `output` name and `source`. The first image can be `scene`, the linear atmospheric composite (including depth-composited planet-scale volumetric clouds and fog shafts when active), or any earlier output. `p.color` and `p.layer` are the two RGB inputs. The first is repeated for an omitted layer. `p.left`, `right`, `up` and `down` are clamped neighbors of the primary image. Other values include `uv`, `size`, `depth` from the primary distance channel, `seconds` and `params`. Return linear `vec3f`. The distance channel is preserved. Compute uses 8 × 8 workgroups. Post uses a fullscreen draw. The last result feeds temporal reconstruction or the offline integrator.

## Allocation and measurement

`gpu.validate` forecasts an `allocationPlan` at budget size. A single-sample RGBA16Float texture costs eight bytes per pixel. The compiler finds each output's writer and final consumer. An output can reuse a slot only after the last reader has finished. The final image stays live through delivery. A pass cannot alias its input. `dedicated:true` requests one texture for each logical output for comparison. The scratch budget charges the physical allocation. Scene history, shadow maps and the primary scene remain separate.

Request `parts:["passes","renderer"]` with `runtime.query` from an attached development instance. `passes.graph` records the stages actually encoded — including `cloudShadow` and `volumetricClouds` with `cloudShadow`, `cloudHistory` and `cloudMeta` resources when volumetric clouds are active — their image reads and writes, buffer groups, `atmosphere.clouds` telemetry (resolution, bytes, shadow map size, active/temporal flags and GPU pass milliseconds), and the inclusive first and final use of each logical texture. Match `frame` with `stamp.gpuFrame` and `tick` with `stamp.tick`. A resize invalidates the journal until the next frame. The graph is also retained as `frameGraph` in a `view.capture` record. Buffer groups summarize dependencies. The byte totals cover frame targets and shadow maps only. See `memory` separately for scene allocations. The display is external. A physical texture name in this table is local to one target configuration.

Inspect `graphics.stages[].timing` for measured GPU milliseconds and the submission frame associated with the completed sample. A missing or pending timer includes a reason. Do not assign delayed timestamps to the newest frame. Keep static cost estimates separate from measurements. Use [the profiling guide](profiling.md) for full-route budgets.

The first check exercises the public interfaces, invalid replacements and actual browser output. The second uses a four-pass chain, compares reference and pooled captures and attaches to the live renderer. At 960 × 544 the test saved 8,355,840 bytes across two textures. All 522,240 pixels, including alpha, matched at threshold zero. This figure applies to that chain. It does not estimate savings for a game with no custom passes.
