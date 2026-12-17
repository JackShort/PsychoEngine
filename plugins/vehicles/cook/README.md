# Vehicles recipe tools

On Core 186 install the reviewed release, then use `plugin.tools` with `{"id":"vehicles"}` in the current project session. Verify the returned SHA-256 against the lock. Use the advertised MCP names in that session or call `plugin.cook` directly. The authoring tool has no imports and requires no additional runtime grants.

## Preview and commit a source document

1. Run [propose.psy](propose.psy) with `script.run` to propose a new `vehicles-motion` document from the `sports-car` preset. Read the plan, preview and cost. The script makes no project change.
2. Read the source using `artifact.read` with `id` set to the returned `plan.source`. To commit the reviewed source, call `plugin.apply` with the fields in `plan` and a fresh `requestKey`. There is no `config` output or simulation binding.
3. Read the document and its digest with `plugin.documents` using `{"id":"vehicles","document":"vehicles-motion"}`. Select it for further authoring with the following `plugin.cook` input, substituting the reviewed release hash.

```json
{"id":"vehicles","method":"plan","sha256":"<release hash>","args":{},
 "files":[{"id":"source","document":"vehicles-motion"}],"requestKey":"inspect-vehicles-1"}
```

4. Read the proposed plan with `artifact.read` and the returned `files.plan.id`. For `edit`, supply ordered changes below, then use the new invocation and source IDs to preview and commit the replacement. Include the prior document digest as `expected` and the current revision as `base`. Recompute after any intervening project edit.
5. Use the saved document's `value` with [the assembly helper](../recipes/author.psy) to compose the scene. A document edit alone leaves live gameplay untouched.

## Operations

| Method | Supply | Read back |
| --- | --- | --- |
| `describe` | Optionally `{"type":"wheel"}` | Available presets, part types, units, capacity and defaults |
| `create` | A preset, recipe or source file | Editable `source` JSON and assembly summary |
| `edit` | The same input plus `changes` | A new `source` only if every edit and the complete assembly pass |
| `validate` | One source | First validation error or a summary, without a product |
| `plan` | One source | Detailed `plan` JSON with body and component records, channel ranges, bindings, origins, prepared release bodies and capacity |
| `fleet` | `entries` with one preset, recipe or file per entry | Combined demand and remaining vehicles, casts, fuel, component bytes and records |

Use exactly one of `args.preset`, `args.recipe` or the JSON file named `source`. An inline recipe can inherit a vehicle and override just one part. The following request creates a new source with a shorter final drive.

```json
{"recipe":{"preset":"sports-car","body":"rally","parts":{"gearbox":{"finalDrive":3.91}}}}
```

A source stores edited values and may still inherit defaults. Use `plan.recipe` to inspect fully resolved values. Each top-level property and part field has a `project`, `preset` or `default` entry under `plan.provenance`. For example, `parts.gearbox.finalDrive` has origin `project` for the recipe above. Changes operate on the actual stored document, so use `add` for an inherited field that has no explicit value yet.

## Plan a change

With the saved source selected as `source`, apply these ordered changes to `edit`. Paths are JSON Pointers. There are 1–128 operations per edit, each using `test`, `add`, `replace` or `remove`. Documents are limited to 512 KiB, with at most 32 nesting levels.

```json
{"changes":[
  {"op":"test","path":"/parts/gearbox/finalDrive","value":3.91},
  {"op":"replace","path":"/parts/gearbox/finalDrive","value":4.1},
  {"op":"add","path":"/parts/gearbox/ratios","value":[3.2,2.1,1.5,1.15,0.95]}
]}
```

Inspect wheel order and power shares in `components.Vehicle.roles`, keyed by `wheelOrder`. Steering weight, drive fraction, brake and parking multipliers occupy the four columns. Use distinct axle and X values to avoid ambiguous wheel ordering when reordering source keys.

The following source supplies three chassis principal moments about the mass center and a 45° rotation of their axes around local Z. Each moment is measured in kg·m². The quaternion maps principal axes into chassis axes and requires explicit `inertia`.

```json
{"recipe":{"body":"cart","mass":400,"inertia":[200,400,500],"inertiaOrientation":[0,0,0.3826834323650898,0.9238795325112867]}}
```

Use `plan` to inspect `preview.inertia` in body axes and `preview.offDiagonal` in YZ, ZX and XY order. For this source the diagonal is [300, 300, 500] and the cross terms are [0, 0, −100]. The reconstructed principal moments in `body.inertia` pair with `body.inertiaOrientation`, which defaults to the identity. Equivalent principal frames can use different axis signs or ordering. To compare two plans reconstruct the tensor from the rotation and diagonal. The body collider, sockets and local center remain in their own frame.

To estimate the total demand of several assemblies, attach the new source with file ID `rally` and pass the following arguments to `fleet`.

```json
{"entries":[{"file":"rally","count":5},{"preset":"hovercraft","count":2}]}
```

Use `count` for repeated entries. A negative remaining value identifies an overage. The estimate describes these vehicles at the public planner's full update rate. Other scene and plugin costs still require a project test.

## Apply and verify

Review the source returned by `create` or `edit` and use the normal document-only `plugin.apply` workflow. Pass that recipe to `vehicleTools(schema,presets).resolve(recipe)`, then use its revision with `bind` in Psychoscript. No actor or project mutation occurs in the tool.
