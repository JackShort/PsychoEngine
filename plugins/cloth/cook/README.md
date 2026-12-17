# Preparing a cloth asset

Use this directory from a registered Cloth release inside the engine tree. Python 3.9+ is needed at preparation time. Geometry and mask processing use the standard library. The optional SDK tests exercise an isolated project.

## Start with an editable garment

Set `ENGINE` and `ENGINE_HOME` to the absolute launcher and SDK directory. Choose a fresh path outside the package for `OUT`. The tests generate editable JSON for an irregular cape, a segmented sail and a net, along with expected measurements.

```sh
python3 -B tests.py "$OUT" --installed
python3 -B fabric.py preview "$OUT/recipe.json" --output "$OUT/plan.json"
python3 -B fabric.py prepare "$OUT/recipe.json" --output "$OUT/asset.json"
python3 -B fabric.py bind "$OUT/asset.json" --entity mantle --output "$OUT/patch.json"
python3 -B texture_tests.py
python3 -B mesh_tests.py
python3 -B installed_mesh.py
python3 -B lod.py "$OUT/detail"
node lod.mjs "$OUT/detail"
```

Preview and preparation run the same validations. A failure returns `ok:false` with a diagnostic and exits with code 2. The bind command emits a single `component.set` operation and makes no project changes. If the actor already has Extensions, supply the complete existing value as `--other extensions.json`. Verify the project revision before applying the result. For multiple actors, use [plan.psy](../examples/plan.psy) and [bind.psy](../examples/bind.psy) to test the combined budget and preserve other components.

## Source, simulation and binding

The `source` value accepts an inline JSON mesh or a relative path to JSON or triangulated OBJ under the recipe directory. Use XYZ metres, +Y up and a consistent winding. Supply `positions` and `triangles`, each triangle holding three zero-based indices. Optional `ids` and `faceIds` name physical vertices and faces. Assign one `panels` string per triangle. Disconnected panels can touch at authored stitches, but should have separate vertices. `groups` maps a name to IDs or an object of ID to weight. `edgeGroups` maps a name to ordered pairs of IDs. Use `uv` per vertex or `cornerUV` per face corner. Texture islands share physical vertices. The OBJ reader keeps material UV corners separate and uses object names as panel IDs.

Supply `simulation` as a separate indexed rest surface, or a target with `triangles` or `targetSpacing` and optional `preserve` IDs. Omitting it uses the source positions. A reduction keeps the rims, seam sides, UV splits and named features. A supplied mesh must retain the panel IDs, boundary IDs, holes and groups. Mapping returns a triangle, two barycentric weights and a signed offset along its normal. Default reconstruction tolerance is 0.001 m and maximum normal offset is 0.05 m. The report includes per-domain counts, physical mass, fit error, selection weights and work estimates. `ids` resolves source, group, seam and attachment names to the bindings and runtime keys. The full and compact limits are in [Cloth](../README.md).
## Controls

* Select a baseline from [the presets](presets.json). Override `density` in kg/m², `thickness` in metres, friction, damping, grain angle in degrees or directional compliance. Visual fabric settings live under `fabric`. `solver` takes the published Surface solver controls, including substeps, iterations, contact policy and impulse return.
* Each entry in `maps` selects a property and numeric value. `mode` defaults to `replace`. The other modes are `add` and `multiply`. A second write to the same physical lane requires `overlap:"ordered"`. Selections intersect named groups, explicit vertices or edges, a panel, a box or sphere and optional weights. A `sphere` is [x, y, z, radius]. A `box` has two XYZ corners. Links and bend constraints sample their common edge midpoint. A material map with no positively weighted targets reports `material.empty` with the map index, property and domain. Use `paint.weights` to inspect a mask without applying it. The Python cooker can expand edges to endpoint vertices for offline material maps. The [installed recipe tools](TOOLS.md) and runtime require a named vertex group for vertex properties.
* An `expression` can use `x y z r u v pi`, arithmetic, comparisons, conditional expressions and the functions `sin cos abs sqrt min max clamp smoothstep`. Inputs allow 384 characters, 80 syntax nodes and exponents in [−8, 8]. A `texture` can be a scalar array or a relative PNG path. Use non-interlaced eight-bit grey, RGB, grey-alpha or RGBA, up to 12 MB encoded and 4,194,304 texels. Set `channel` to r, g, b or a. The sampler clamps UVs, flips V by default, interpolates linearly and reads raw bytes. Write `flipY:false` for unflipped V. Across a split UV, disagreeing samples fail unless `uvRule` is `min`, `max` or `mean`.
* An attachment needs a stable `id` and selection. Use the owner frame by default, `world` for scene coordinates, `target` for another entity or `bone` or `socket` with a current rig. Set `local` to one XYZ or a map of vertex IDs to XYZ positions. A mesh-to-node `transform` also works for a bone. Choose `pin`, `tether`, `drive`, `backstop` or `maxDistance`. One attachment writer owns each vertex.
* Each seam has an `id` and equal ordered lists `left` and `right` naming distinct boundary chains. The index along a chain is the zero-based stitch segment. Control `compliance`, `breakLoad` in newtons and `duration` in solver ticks. [example.py](example.py) shows a curved seam with nine independent stitch pairs.
## Existing engine models

Call `mesh.read(call, id, revision, lod="coarse", piece=0, rig=True)` with a session-bound client. The reader checks every page against the first revision and pin. `mesh.placement` checks a public `plugin.animation.inspect` response for the exact bound model. Use `mesh.prepare_snapshot` and `mesh.scatter(asset, slot=0, count=snapshot["streamCount"])` for one representation. Use `weld=True` in the selection only to join opposite halves of an exporter split with identical skin weights. A selected piece can share stream vertices with another piece. Such vertices necessarily follow the same displacement.

For two streamed LODs use `mesh.prepare_lods(fine, coarse, slot=1, ...)` as in [lod.py](lod.py). Both snapshots require the same cooked pin and a combined stream length of at most 512 vertices. The fine selection determines mass, pins, masks and physical topology. The coarse representation projects onto the same simulation and must preserve a unique match for each boundary, including holes. An ambiguous or missing rim is refused. The adapter accepts a single cooked piece per representation. For explicit tear seams keep the full representation and its independently named sides, as in [loom.py](../examples/yard/loom.py). Do not reduce a paired seam by proximity.

Assign the returned `deformation` to the model Visual and `records` to `Extensions.cloth`. Choose a distinct slot in [0, 3] per live physical surface. Initial and detailed pages have disjoint spans in the same tick-sampled buffer. Unmapped stream lanes preserve ordinary skinning. Inspect with `plugin.deformation.inspect`. The browser test reads the live buffers, both motion samples, depth-tested IDs, draw selection, committed digests and a random seek.

Use [distance policies](DISTANCE.md) for multiple simulation densities, curved edges and verified clip fallback.
