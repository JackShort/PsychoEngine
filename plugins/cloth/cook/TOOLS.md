# Cloth recipe tools

The authoring guest turns editable JSON into regular simulation components. It can build a panel, inspect its physical properties and estimate the force from a proposed wind before a scene exists. It has no runtime imports and never fetches project assets implicitly. A tool invocation returns a report and artifacts. The project owns the decision to apply a document or change an entity.

The local Wasm harness checks the authoring ABI independently from the installed Cloth simulation. To use the project workflow below, first confirm `plugin.tools` lists all six methods under the reviewed Cloth release. A simulation-only release can run the generated probes without exposing the authoring methods.

| Method | Arguments | Products |
| --- | --- | --- |
| `describe` | Empty object | Report with executable examples, pattern defaults, material ranges, shape limits, solver and fabric controls |
| `create` | Recipe fields. Optional JSON file `mesh` | `source`, `records`, `ids`, optional `probe` |
| `edit` | `patch` and optional `expected` against one source | `source`, `records`, `ids`, optional `probe` |
| `validate` | One source | Report with topology, binding, work, area, mass, dependencies and diagnostics |
| `compile` | One source | `records`, `ids`, optional `probe` |
| `load` | `wind` as a 3-vector in m/s and one source | Report with force, torque, pressure and first-tick force |

Each method that consumes a source accepts it once, as the JSON file `source` or the inline object `args.source`. A document has `schema:1` and a `preset`. The default `create` recipe is a linen banner. One document describes one surface. Use distinct documents when garments have different constraints.

## Prepare a sail

Use this Psychoscript to return a plan without changing the project. Read `plugin.tools` and pin the release before committing.

```js
const methods = (await studio().plugin("cloth")).methods
const made = await methods.create({
  preset:"sail", shape:{camber:0.16,breakLoad:95,duration:4},
  material:{preset:"canvas",density:0.68}, fabric:{wind:[0,0,5]}
})
const plan = {
  id:"cloth",base:ctx.revision,document:"mainsail",
  invocation:made.invocation.id,source:made.files.source.id
}
const review = await call("plugin.apply",{...plan,dryRun:true})
return {plan,review,report:made.report,artifacts:made.files}
```

To save the editable document, send the reviewed plan to `plugin.apply` with a fresh `requestKey` at the same revision. When replacing an existing document, use its project digest in the apply call's `expected`. The tool's optional `edit.expected` is the `sourceSha256` from `validate`. The host checks the project document independently of that tool-level check.

For a revision with a saved document, send this body to `plugin.cook` through the CLI or MCP. Substitute the reviewed release hash. A merge patch replaces arrays as a whole. Set a property to `null` to remove its override.

```json
{
  "id":"cloth",
  "method":"edit",
  "sha256":"<reviewed release>",
  "files":[{"id":"source","document":"mainsail"}],
  "args":{"patch":{"shape":{"breakLoad":78},"fabric":{"wind":[1,0,7]}}},
  "requestKey":"inspect-sail-load-2"
}
```

Read the returned `probe` JSON with `artifact.read` and pass that object to `plugin.run`. The probe measures a three-tick isolated surface and requests `budget` before the third physics hook. External supports, reaction forces, disabled solvers and skeletal bindings require a project-specific scene. Such recipes omit the standalone probe and report the reason. The built-in cape probe uses a static capsule.

Use `records` as the owner entity's `Extensions.cloth` member. Preserve unrelated extensions and other independently authored components. When replacing a surface, remove its previous Surface, Render, Textile, Anchors and Stitches records including any Mini forms. Apply the new layout together. Re-evaluate mapping and binding identity before reusing Scatter or Playback data. There is no `config` product or implicit scene modification.

## Recipe choices

| Pattern | Default grid | Characteristics |
| --- | --- | --- |
| `banner` | 3 × 4 | Linen, red and gold, top rail |
| `sheet` | 5 × 5 | One square metre of cotton |
| `curtain` | 7 × 3 | Fold count and fold depth, silk |
| `cape` | 6 × 6 | Flare, trailing edge, wool, collar and separate clasp |
| `sail` | Two 2 × 8 halves | A curved seam, nine stitches, upper yard, two tensioned corners |
| `net` | 5 × 5 | Four open holes and linked elastic strips |
| `mesh` | Supplied triangles | Explicit positions, IDs, UVs, panels, seams and groups |

The standard generators use zero-based names such as `0_0` for the first point. A sail prefixes port names with `p` and starboard names with `s`. Width and height are in metres. Configure these in `shape`. A sail's `columns` value counts cells per side. `describe.patternDefaults` includes each generated selection and attachment. The net retains its four openings at every size.

An explicit `mesh` requires positions and zero-based index triples. Named selections refer to `ids`. Missing IDs default to the string form of each index. Supply optional per-node `uv` and per-face `cornerUV` to represent discontinuous UVs. Each UV island receives a separate render vertex. Physical nodes stay shared. Each physical node belongs to one panel. Duplicate boundaries between panels and name the two consecutive chains in `seams`. No nearest-point welding occurs. The cooker checks winding, disconnected vertex fans, boundary continuity, finite geometry at runtime precision, orphaned nodes, repeated faces and unsupported seams.

```json
{
  "schema":1,
  "preset":"mesh",
  "mesh":{
    "positions":[[0,0,0],[0,-1,0],[1,0,0],[1,-1,0]],
    "ids":["a","b","c","d"],
    "triangles":[[0,1,2],[2,1,3]],
    "cornerUV":[[[0,0],[0,1],[0.4,0]],[[0.6,0],[0.6,1],[1,1]]],
    "groups":{"top":{"a":0.65,"c":1}},
    "edgeGroups":{"rib":[["b","c"]]}
  },
  "attachments":[{"id":"rail","group":"top","weight":0.8}],
  "maps":[{"property":"bend","edgeGroup":"rib","value":0.025}]
}
```

`material` accepts a fabric preset and physical overrides. `maps` target density, thickness, friction and damping on vertices, warp, weft, shear and grain on links, and bend on internal hinges. A vertex group can select a constraint when both endpoints belong to that group. The smaller weight controls blending. Edge groups target constraints directly. Overlapping writes to a property require explicit `overwrite:true`. The first group in lexical order supplies a node's single runtime region ID. The report counts overlaps. Orient grain in degrees from the local UV axis.

Use `attachments` to replace the defaults. Select disjoint groups or `vertices`. Modes are pin, tether, drive, maxDistance and backstop. Each entry has a stable `id`. A local point can be uniform or keyed by node ID. With no explicit target the owner is used. `world` uses a fixed position with no actor. To follow a bone or socket, pass an inspected `rig` with its entity, assetKey, partKey, meshId and named poseKey records. Supply the attachment's corresponding target and local coordinates or transform. A zero pose key is valid. A missing mesh identity, conflicting actor or part, explicitly stale binding or unbound placement is refused. The authoring guest cannot query live binding state. Refresh the inspected rig and let the installed guest verify its identity again when the actor changes.

## Inspect costs and forces

`compact:"auto"` uses the lossless Mini form whenever the complete topology fits. `"mini"` refuses larger sources and `"full"` retains full arrays. The full limit is 96 physical nodes, 160 triangles, 256 edges, 224 hinges, 16 mounts and 64 stitch pairs. An explicit render UV split must fit the corresponding render capacities. This tool maps a single physical mesh with independent split UVs. Use the package's offline preparation path for triangle reduction, texture map files, remeshing, imported render scatter streams and multiple display levels.

The reported work is the runtime's per-surface admission estimate. A scene shares 196 indexed vertices, 3,850,000 work units and 128 scene casts across active panels. Other panels consume the same budgets. The guest's separate metered fuel and host-call limits still apply. `solver.authority:false` disables reaction transfer and permits lower-cost cosmetic quality. Use `plugin.run` for installed measurements before combining several independently valid records.

For `load` supply the final uniform world airflow with magnitude at most 48 m/s. The report treats the owner as stationary at the origin, applies cloth orientation and offset, integrates each rest triangle's pressure, drag and optional lift, and sums torque about that origin. `firstTick60HzN` additionally includes density-dependent implicit damping. Moving cloth, volume velocities, occlusion, changes in shape and subsequent contacts require live simulation.

The SHA-256 values identify the source, cooked rest topology, bindings and component products separately. Runtime IDs are nonzero 32-bit keys. Keep the full digests for provenance. Different cookers may choose different equivalent incident triangles and serialization, so recompile before changing tools or reusing a saved simulation.

## Reproduce the checks

From the tool repository root use the reviewed SDK containing the public authoring ABI. `cookguest.py` builds the same source for native tests and Wasm. `check.mjs` exercises the resulting Wasm in a fresh instance per call.

```sh
python3 -B tools/cookguest.py plugins/cloth --sdk "$AUTHORING_SDK" --test
node plugins/cloth/cook/check.mjs
```

To check recipe results against a separately installed simulation, select a compatible public simulation SDK and set `ENGINE_HOME`, `ENGINE` and `PIN` for that SDK. Use a reviewed runtime package with the Cloth cook helpers and test fixtures. Specify its lock and choose a fresh output outside the package.

```sh
python3 -B plugins/cloth/cook/runtime_check.py "$CLOTH_RUNTIME" "$OUT" --lock "$CLOTH_LOCK" --expect "$PIN"
```

The comparison exercises all six generated patterns, indexed seams and split UVs, world pins, weighted materials, both array layouts, the largest supported node count and reduced cosmetic quality. It checks live mass and work, prescribed pressure, reversed wind, edge-on drag, lift, a partial cut and project revision preservation. The harness does not grant installation permissions, apply a project document or substitute for an installed `plugin.cook` test.
