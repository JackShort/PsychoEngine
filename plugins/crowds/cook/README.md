# Crowds recipe tools

On Core 186 install the reviewed release, then use `plugin.tools` with `{"id":"crowds"}` in the current project session. Verify the returned SHA-256 against the lock. Use the advertised MCP names in that session or call `plugin.cook` directly. The authoring tool has no imports and requires no additional runtime grants.

## Preview and commit a source document

1. Run [propose.psy](propose.psy) with `script.run` to propose a new `crowds-motion` document from the `walkers` preset. Read the plan, preview and cost. The script makes no project change.
2. Read the source using `artifact.read` with `id` set to the returned `plan.source`. To commit the reviewed source, call `plugin.apply` with the fields in `plan` and a fresh `requestKey`. There is no `config` output or simulation binding.
3. Read the document and its digest with `plugin.documents` using `{"id":"crowds","document":"crowds-motion"}`. Select it for further authoring with the following `plugin.cook` input, substituting the reviewed release hash.

```json
{"id":"crowds","method":"plan","sha256":"<release hash>","args":{},
 "files":[{"id":"source","document":"crowds-motion"}],"requestKey":"inspect-crowds-1"}
```

4. Read the proposed plan with `artifact.read` and the returned `files.plan.id`. For `edit`, supply ordered changes below, then use the new invocation and source IDs to preview and commit the replacement. Include the prior document digest as `expected` and the current revision as `base`. Recompute after any intervening project edit.
5. Use the saved document's `value` with [the project helper](../examples/lib/crowds.psy) to compose the scene. A document edit alone leaves live gameplay untouched.

## Operations

| Method | Input | Result |
| --- | --- | --- |
| `describe` | Optional `{"command":"stream"}` | Supported commands, units, capacities, presets, member fields and the selected command signature |
| `create` | Preset, recipe or source | Editable `source` after checking the plan |
| `edit` | One source plus ordered `changes` | Revised `source` only if all edits and the final plan pass |
| `validate` | One source | Summary or first validation error, with no output file |
| `plan` | One source | Derived `plan` with actors, bindings, slots, commands, schedule and reservation estimates |

Pass exactly one of `args.preset`, `args.recipe` or a selected JSON file named `source`. For example, send `{"preset":"walkers"}` to `create` for a controller project. For a new group moving between two points, supply `create` with the following arguments.

```json
{"recipe":{"groups":[
  {"name":"porters","count":8,"from":[0,0.9,-5],"to":[0,0.9,6],
   "formation":{"columns":4,"spacing":[1.2,1.3]}}
]}}
```

Select that source and use these ordered JSON Pointer operations with `edit`. Each edit accepts 1–128 operations from `test`, `add`, `replace` and `remove`. The maximum document size is 512 KiB, with up to 32 nesting levels.

```json
{"changes":[
  {"op":"test","path":"/groups/0/count","value":8},
  {"op":"replace","path":"/groups/0/count","value":12},
  {"op":"replace","path":"/groups/0/formation/columns","value":6}
]}
```

Run `plan` on the new document. Positions are world XYZ metres with +Y up, speeds use m/s and times are 60 Hz simulation ticks. Review the following fields.

* `actors` and `bindings` give stable labels, IDs, controller settings and placement. Existing bodies need their actual project IDs.
* `preview.slots` gives projected destination positions. `spawnBounds` and `nearestSurfaceGapM` describe the initial group footprints. Terrain, collisions and moving obstacles still need simulation tests.
* `commands` contains only group-generated commands. `schedule` combines preparation, group commands and authored events in tick order. Use one scheduling route to avoid duplication.
* `reservedByTick` and `peakMethodFuel` use declared method ceilings. Check the project's other calls and per-phase budgets separately. An actual measured fuel count requires an installed runtime test.
* Physical or monitored members, logical streams and the decorative audience have separate capacities of 256, 5,000 and 10,000. Stream and audience records have no independent physical controllers.

Use `plugin.apply` to save the reviewed source as a document, then feed it to `crowdPlan` in Psychoscript. The tool creates no actors or controllers by itself.

## Plan and edit a crossing

Use the `junction` preset for the Citrus Exchange game. It combines two streams of 500 logical walkers each and seven additional physical customers at a three-position counter. Inspect `preview.budget.junctions` in the plan. Each entry holds two stream IDs, their longitudinal entry and exit distances in metres, and the time quantum in simulation ticks. The first ID wins a simultaneous first request. Subsequent contested turns alternate after the previous occupants clear.

The following change sets a 3.5-second crossing quantum and a 2.8-second stay at a physically occupied counter position.

```json
{"preset":"junction","changes":[
  {"op":"replace","path":"/prepare/2/args/quantum","value":210},
  {"op":"replace","path":"/counter/dwell","value":168}
]}
```

Register both streams before their `junction`. The planner checks their projected widths, radii and clearance at the authored angle. It rejects a missing or repeated arm, unsupported update stride, a blocked exit and a destination in the protected section. A set `checkIndividualDestinations` flag means the goal offsets could straddle the boundary. Verify the live result of `junction` and inspect both `crossing` reports. Existing progress and redirects can prevent later changes. Projects with a counter also supply `counter.point` set to 1, one exit per customer and a positive dwell in multiples of six ticks up to 36,000. The sample gameplay owns service timing, release and onward travel. Command estimates cover the authored schedule. Allow extra requests for these live decisions and user inputs.
