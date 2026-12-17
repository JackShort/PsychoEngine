# Prepare an assembly

A recipe owns an `id`, a physical material preset, an optional `fracture` operation and either a single `source` or a list of uniquely named `regions`. Start with [arch.json](../examples/arch.json). Keep source files, derived products, trial folders and the SDK separate.

## Inputs

- A generated box takes `kind: "box"`, positive `size` and optional `centre`. Lengths are metres. Its exterior material slot defaults to `outside`.
- A mesh takes `positions`, zero-based `triangles`, either `materials` per triangle or one exterior `material`, and optional `uv`, `normals` and `tangents` per vertex. Duplicate vertices at shading seams. Check winding, closed boundaries, units, positive volume and complete material assignments before cutting. A consistently oriented open plane can opt into extrusion by setting `thickness` on the region.
- A reference takes just `{"file":"source.json"}`. The file must resolve below the recipe directory. A change to the recipe or any referenced bytes invalidates an outstanding proposal.
- Use `source` against a registered model to prepare static fitted geometry. The reader pins `models.mesh` pages to one immutable revision and mesh identity. It handles material pieces, morph defaults and rest skinning. Live joint deformation is outside the resulting rigid mesh.

```sh
python3 -B author/destruction.py --out "$job/source.json" source \
    --session "$session" --id "$model" --lod fine
```

Select a subset with `--piece 0 2`. Preserve source dependencies. `--allow-distribution` can carry a recorded distribution grant through a derivative. It cannot grant rights. The local geometry tests and the crossing use generated inputs. Project-specific source meshes stay outside this package.

## Fracture choices

| `fracture.pattern` | Parameters |
| --- | --- |
| `existing` | Leave each supplied region intact. This is the default. |
| `uniform` or `voronoi` | Seeded `count`, `minDistance` and `density`. A list of spherical or axis-aligned `regions` assigns density locally. |
| `clustered` | Additional `centres`, `spread` and `concentration`. |
| `directional` | Anisotropic Voronoi with `grain` and `elongation`. |
| `radial` | `centre`, plane `normal`, `divisions`, `variation`, optional `rings` and `thickness`. |
| `masonry` | `width`, `courseHeight`, `depth`, `joint` gap, `stagger` and `variation`. A deliberate gap needs an authored join for continuity. |
| `planar` | `spacing` and `grain`, or an explicit `planes` list. A plane uses a normal with a point or offset. Three cutter points define another supported plane representation. |
| `custom` | Supply distinct `sites` or explicit planes. Three points define a cutting plane. Arbitrary solid Boolean subtraction is outside this operation. |

Use `seed` for repeatability, `minVolume` to flag small pieces and `surfaceNoise` to request complementary relief on supported interfaces. See [geometry tests](../tests/preparation.py) and [relief tests](../tests/surfaces.py) for executable recipes and negative cases. Interior UV repeat equals `texelsPerMetre / textureSize`. Set `interior.material` to select the cut surface separately from the exterior.

Physical profiles are editable [JSON](materials.json) for glass, wood, stone, brick, concrete, metal, ceramic, ice and crystal. Inspect effective values and where they came from with `material brick` or `material brick --overrides overrides.json`. The profile controls normalized response, density and cosmetic appearance. Visual assets and pressure thresholds are separate decisions.

## Ownership and costs

Use named `clusters` to group physical leaves hierarchically and named `groups` for selections. An `anchors` entry names the group and its support. Omit the target for the world. A moving assembly uses one common support frame. An unanchored aggregate can be bound with `free: true`. Bindings include rest pivots, mass, inertia, shape data, available pool entries, stable part and join keys, named masks and a revision. Every possible intermediate partition used by the planned cascade needs a prepared owner.
Preparation allows up to 1,024 pieces and up to 96 Voronoi sites per operation. One active structural binding has 1–32 physical leaves, 96 joins, one moving or world support and up to 64 dynamic pool entries. `pool` in the options file names the connected subsets allowed to move. `active` limits concurrent dynamic owners. `rate` limits joins changed per tick. `effects: false` omits the optional chip emitter. Keep physical slots for obstructions, masses and major silhouettes. Cosmetic chips never determine clearances.

A cluster's inertia and its collision approximation are separate outputs. Inspect proxy excess volume and overlap before using a simplified collider. Check `report.changes` for rebuilt and reused regions. Use `inspect --plan HASH --part NAME` and `connections --plan HASH --failed BOND_NAMES` in the local CLI to investigate an unsupported region. Editing the recipe and preparing it again retains unrelated regions by content. Reverting a binding leaves shared assets intact.

## Inspect before use

Each job needs a new path. Use the plan from the quick start.

```sh
python3 -B author/destruction.py --library "$library" preview --plan "$plan" --job "$job/views"
node author/preview.mjs "$job/views"
python3 -B author/destruction.py --library "$library" bake --plan "$plan" \
    --scenario examples/release.json --job "$job/take"
```

The preview builds an isolated project with matched intact, exploded, cluster, anchor, interior and collision views. Supply `--materials` to map prepared slots to project appearances. [publish.py](publish.py) also accepts a reviewed set of body proxies from a controller and an explicit project base. Review a dry run and use a unique, retryable request key before a project edit. [Cache controls](cache.md) explain shot construction and sampling.
## Exact convex library colliders

Use `"collision":"convex"` in the binding options when every requested owner has a filled, convex outline. The Python adapter invokes public `geometry.collision` on the reconstructed vertices and `geometry.convex` on each selected shape. The CLI opens a temporary blank project for these read-only calls. It needs the SDK launcher in `ENGINE`. A typical run from the plugin folder looks like this.

```sh
printf '%s\n' '{"collision":"convex"}' > "$job/options.json"
python3 -B author/destruction.py --library "$library" --out "$job/binding.json" \
    bind --plan "$plan" --options "$job/options.json"
```

For a prepared asset and a live authoring client, use `binding(asset, collision="convex", shape_call=project.call)`. The same options work with `simulate` and `bake`. Each collider has a local shape, a volume check and a fit digest under `publication`. Ordinary render pivots, collider origins, group mass centres and principal axes can all differ. Density and angular inertia still come from the individual pieces. See [the mixed-density rail](../tests/volumes.py) and [the spinning four-part assembly](../tests/asteroid.py).
The convex option checks every possible owner in the selected pool. It refuses shapes with more than 64 support points, padded solids, or relative volume and enclosure errors above two parts per million. This catches a filled opening even if the hull contains all source vertices. For a concave profile composed of convex pieces, use the compound option below.

The default library option `"bounds"` preserves existing box-based scenes. Its excess ratio describes the box volume relative to the selected pieces. Contact with an empty corner of that box can affect motion. The independent [installed cutter](../cook/README.md#cut-a-solid) supports `compound` and has its own `auto`, `convex` and `innerBox` policies.
## Preserve openings

Use `"collision":"compound"` in the same options file, or `binding(asset, collision="compound", shape_call=project.call)`. A leaf must fit one closed convex solid. The library fits each leaf once and reuses its supports when checking the possible owners in the pool. Multiple leaves share one rigid body, with the origin at their mass centre. The local `fit.centroid` records the volume centre, which can differ when the densities differ.

The library reconstructs points from the original mesh pivots and rounds them in the final body frame. A change of origin can change a support polygon's best diagonal. [The boundary routine](rounded.py) checks the exact binary coordinates, retains a valid triangulation and rebuilds an invalid one with oriented horizon edges. It cannot fill a hole between pieces. The host validates all children together with `geometry.compound`, including seam tolerances and disjoint interiors. Every accepted owner must agree with the sum of its member volumes to two parts per million.

A body accepts up to 16 convex children, 256 vertices and 496 triangles in total. The per-child limits are 64 vertices and 124 triangles. A one-piece owner keeps a simple convex collider. A single concave leaf needs an earlier cut. Reduce the chosen owner sets or author smaller rigid groups for larger structures. Inspect `publication[owner].fit.components` for the name, mass, volume and mesh offsets of each compound child.

[The rotating doorway test](../tests/portal.py) uses three densities. It checks the open passage, both posts and the beam while moving. It then separates one post and splits the remainder.
