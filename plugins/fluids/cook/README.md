# Fluids authoring tools

Create, validate, position and compile editable regions using pure Wasm and JSON. The source uses the public schema 1 recipes. The compiled plan contains the same ordered setup commands as the packaged Psychoscript helper for all nine examples. Saving the document alone leaves the running world unchanged.

## Try a fountain

On a host with installed authoring support, check `plugin.tools` for the reviewed release, method names and limits. This Psychoscript proposes a document and returns the plan artifact.

~~~js
const fluids = (await studio().plugin("fluids")).methods
const made = await fluids.create({preset:"fountain"})
const save = {
  id:"fluids",document:"spring",base:ctx.revision,
  invocation:made.invocation.id,source:made.files.source.id
}
return {
  review:await call("plugin.apply",{...save,dryRun:true}),
  save,plan:made.files.plan.id,report:made.report
}
~~~

After review, commit with `plugin.apply` using the same fields and a fresh request key. Inspect the plan with `artifact.read`. Issue `plan.calls` in order from project Psychoscript at tick one. Use `plan.ids` for subsequent controls and queries. The stable numeric IDs use the low 24 bits of FNV-1a over the ASCII name, replacing zero with one. Different names mapping to the same handle fail preparation.

## Methods

| Method | Purpose |
|---|---|
| describe | List solver keys, examples, packaged materials, input ranges and capacity limits. |
| create | Start with flood, fountain, fire, volcano, vortex, campfire, blaze, burst, mud or a complete recipe. Flood is the default. |
| edit | Apply atomic JSON Pointer add, remove, replace and test operations. Recompute all limits before writing. |
| translate | Add a world XYZ `offset` to every region, unbound input and shared field. Preserve target-relative offsets. |
| validate | Check `report.ok`, `issues` and `warnings`. Fix the first invalid field before retrying. |
| budget | Estimate cells, work, graphics usage, Courant limits and full-rate requests. |
| compile | Emit a setup plan for an existing source. |

Select a preset, pass `args.source` or provide a JSON file named `source`. Edits allow 1–32 operations. For edit and translate, pass `expected` from `report.documentSha256` to check the tool input. Use the prior host document digest separately for `plugin.apply.expected`.

This edit defines a custom brine response and changes the flood rate.

~~~json
{"ops":[
  {"op":"add","path":"/materials","value":{"brine":{"density":1100}}},
  {"op":"replace","path":"/regions/0/material","value":"brine"},
  {"op":"replace","path":"/regions/0/emitters/0/flowM3s","value":0.75}
]}
~~~

## Context and limits

- Positions and sizes use XYZ metres. A linked input center is local to its target. Region bounds accept normalized yaw quaternions. Gas2d and Flip2d use XY, shallow uses XZ, and the remaining solvers use XYZ. Use one cell on the collapsed axis.
- Each of two possible regions allows up to 320 cells, 96 FLIP particles, four source and drain slots in total, four colliders, four fields including shared fields, and four liquid watchers. The two regions share a work limit of 3,520,000 units. Work includes the bounded substeps and solver iterations. Actual fuel varies with activity.
- A delayed return requires full-rate FLIP, a single supplied emitter, sufficient initial volume and one particle slot per tick of delay. Nominal volume estimates ignore pulses, ramp, blockage, overflow, local bed shape and losses. The solver's live ledger determines actual transfer.
- Pass `entities` to check target names, including `["baffle"]` for fire. Inspect `requiredEntities` and `requiresTerrain`. Body dimensions, assignment and ground coverage require the actual project. The tool returns a three-tick `plan.probe` for `plugin.run` only for self-contained geometry.
- Pass `providers` for explicitly named dependencies. Set `active` to existing graphics use in bytes, passes, invocations and vertices before adding Fluids. The default is an empty project. Up to 64 entries in `source.materials` add or override definitions, followed by the region's `response`. Unspecified fields retain guest defaults.

## Reproduce

From the repository root, set SDK to a public SDK with the authoring helper. Set ENGINE_HOME, ENGINE and PIN for the reviewed runtime SDK, launcher and digest.

~~~sh
python3 -B tools/cookguest.py plugins/fluids --sdk "$SDK" --test --attach
node plugins/fluids/cook/check.mjs
python3 -B tools/cookguest/verify.py fluids
python3 -B plugins/fluids/cook/installed.py
~~~

An optional argument to installed.py selects a separate Fluids checkout with its public tests. The Wasm harness checks determinism, edits, references and failure paths. The installed runtime test compares all nine recipes, stable IDs, allocation fields and 59 setup calls with the public Psychoscript planner. The repository verification tool compares every installed example through the CLI, dynamic MCP aliases and the independent Wasm harness. The Psychoscript example above uses a dry run so the agent can review changes before committing.

## Detailed recipe

Set an optional `detail` object on a `gas3d`, `shallow` or `flip3d` region, with an explicit `enabled`. An emitter in that region may carry a `nozzle` object. The plan issues `detail` before the region's inputs, and each `nozzle` right after its emitter. See [settings](../DETAIL.md#settings) for every field.

~~~json
{"ops":[
  {"op":"add","path":"/regions/0/detail","value":{"enabled":true,"turbulence":5,"fuelRatio":1.5}}
]}
~~~

`budget`, `validate` and `compile` then add two things to the report:

- `allocation.detail` lists, for each region, the grid, cell size, particles and liquid capacity on Standard and Compact.
- `warnings` names planned liquid that will pass the capacity, with the number of seconds until then, and emitters that cover no committed cell centre.

Settings out of range, a planar or gameplay-only region, a `nozzle` without `detail`, and two regions that do not both use `share: 2` are rejected with the path of the field.

## Thermal recipe

Set an optional `radiator` object on a combined gas region. An explicit `enabled` is required. For example, set `radiator` to `{"enabled":true,"ambientK":300,"fullHeatK":2110,"areaPerM3":0.0032,"emissivity":0.75}`. The tool allocates the stable region ID and emits the command immediately after the material. See [units and bounds](../METHODS.md#thermal-light-from-gas).

The build derives [resources.json](resources.json) and [fields.json](fields.json) from the linked graph, published channels and input descriptors. Use the returned project charges with the current project allocation. Every installation reserves two 64-byte light rows even with no active lamp. The budget does not guarantee global or per-tile admission. Inspect the running renderer for visibility.
