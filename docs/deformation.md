# Vertex deformation for imported models

Use GPU ABI 1 with a version 1 vertex stream to move a model's existing surface. The engine submits the ordinary material, depth, motion, shadows and object identity for that placement. The plugin owns the displacement calculation. A fullscreen overlay or a separate draw pass does not change the original mesh.

## Prepare the geometry

1. Read `plugin.inspect` and check `host.simulation.deformation`. Request and explicitly grant `gpu.frame`, `gpu.storage` and `gpu.deform`. A compute writer also needs `gpu.compute`. Declare any channels or other inputs as described in [the GPU interface](extension-gpu.md).
2. Call [models.mesh](model-mesh.md) for the imported asset. Retain `meshId`. For each intended LOD read `summary.streamVertices`, then page through `table:"vertices"` on each piece. Index the buffer with `row.streamIndex`. Use `row.restPosition` for corrected, posed bind geometry, `row.position` for raw mesh space and `streamIndices` for triangles. Pieces may share vertices. Use the stream length, even when fewer distinct vertices are referenced. Check `stream` and `summary.hasDetail` before binding a fine range.
3. Declare a storage buffer and output in `manifest.gpu`. The following fragment allocates space for 24 vertices after a three-record prefix. A source must have a compute writer, initial data or a simulation channel. Include space for both host history copies in the GPU byte budget.

```json
{
  "resources": {
    "shape": {"kind":"buffer","format":"vec4f","bytes":1728}
  },
  "deformations": {
    "sheet":{"version":1,"buffer":"shape","space":"offset","sample":"tick","maxDisplacementMm":6500}
  }
}
```

4. Add `deformation` to a model `Visual` or a nested model part. The plugin name is the installed package ID. The following Psychoscript fragment accepts the `models.mesh` response for the coarse representation in `mesh`.

```js
const part = {
  kind: "model",
  asset: mesh.asset,
  deformation: {
    plugin: "surface",
    stream: "sheet",
    meshId: mesh.meshId,
    coarse: {first: 3, count: mesh.summary.streamVertices}
  }
}
```

5. Call `plugin.deformation.inspect` with optional `revision`, `level`, `entity`, `part`, `asset` or `plugin`. It reports the mesh ID, exact counts, active spans and source. A missing package leaves a dormant binding. The default surface resumes and the declaration can be reused on reinstall. A stale ID or span count fails validation when the owning plugin is active. Update the cook and binding together. No placement means no geometry is changed.

Both `first` and `count` are **vertices**. Multiply `first + streamIndex` by the record stride to get a byte offset. A coarse-only binding stays coarse. A fine-only binding uses the ordinary coarse model until the fine page arrives, then holds the fine representation. When both are supplied, ordinary projected-size and residency selection applies. Each span must cover its complete representation. The first draw of a representation resets its deformation history. Bound models use conventional indexed streams so clustered remeshing cannot reorder indices under the plugin.
## Records and scheduling

Write four little-endian 32-bit floats per vector. Positions are metres. `world` supplies an absolute world-space position. `offset` supplies a world-axis displacement relative to the current skinned and morphed vertex. Normals are world directions for either mode.

| Byte offset | xyz | w |
|---|---|---|
| 0 | Current position or offset | Position influence |
| 16 | Current normal | Normal influence |
| 32, tick only | Previous position or offset | Previous position influence |
| 48, tick only | Previous normal | Previous normal influence |

`frame` uses 32 bytes per vertex. `tick` uses 64 bytes, current then previous. The renderer applies each pair and interpolates the results with `oe.clock.w`. A zero influence retains the base attribute. Positive influences saturate at one. The shader ignores invalid vectors and zero-length normals. Supply unit normals to preserve shading. For tick data, keep the previous pair even when multiple presentations use the same committed state. The renderer separately retains the prior presentation and its interpolation for motion vectors.

Declare `maxDisplacementMm` from 1 through 1,000,000. Pick a conservative radius for the full world-space travel, including the difference between actual and authored motion. The vertex stage clamps displacement radially before blending. Placement, piece and local shadow bounds grow by that radius. Large bounds submit more geometry. For physical interaction use the authoritative simulation API. GPU-only motion leaves CPU collisions, navigation, ray queries and indirect-light proxy bounds on the underlying animated model.

- Up to 32 streams per graph. Each designates one distinct `vec4f` buffer. The renderer reserves twice the buffer bytes for presentation history, at most 64 MiB across the project. Shared placements reuse history. The original resource, frame uniform and other allocations also count towards the graph and project budgets.
- Compute producers and their transitive prerequisites run before shadows. A producer cannot require `@scene`, `@depth`, `@normals` or `@ids` from the frame it is creating. Put consumers after the writer. [Ordering edges](gpu-order.md) work across packages. Inspect `gpuOrder.beforeGeometry` for the prefix length. Initial data or a published buffer can drive an otherwise empty graph.
- At runtime inspect `geometry.visuals.deformation` in the renderer report. It gives transfers, prior and current interpolation, history bytes, and per-part visibility, LOD and stride. In the frame graph look for the producer, the copy named `<plugin>.deform.<buffer>`, shadow and forward passes, then observers.

## Reproduce

Run with fresh, separate output directories. The GPU checks need a WebGPU browser. All inputs are original, generated test geometry.

```sh
python3 -B tests/gpu-deformation.py target/vertex-probe --engine ./engine --browser
python3 -B tests/gpu-vertex-lod.py target/vertex-detail --engine ./engine --browser
```

[The executable example](../tests/gpu-deformation.py) includes a complete manifest and WGSL. It moves a culled placement six metres, compares a CPU control, checks both shader inputs and diagnostic outputs, and removes the plugin. [The detail example](../tests/gpu-vertex-lod.py) cooks a separate pair of world-space ranges from the public geometry tables. [The film test](../tests/film_deformation.py) independently decodes the exported EXR passes at 24 and 60 fps.
