# Atmosphere authoring tools

The tools create and inspect weather source documents without changing a world. They use the same [harbour](../presets/harbour.json) and [mountain](../presets/mountain.json) presets as the example games. A returned document works with `weatherCheck`, `weatherFrame` and `weatherDirect` in [library.psy](../presets/library.psy). The game keeps its fixed clock, guest, sound graph and weather feedback.

Use `plugin.tools` for the installed release and examples. For CLI or MCP, select that release hash and a fresh request key. For authoring through Psychoscript, the following returns a reviewable proposal.

```js
const air = (await studio().plugin("atmosphere")).methods
const draft = await air.create({
  preset:"harbour",
  patch:{name:"crosswind",region:{wind:[11,0,3],rain:.6},audio:{timing:"sample"}}
})
const plan={base:ctx.revision,id:"atmosphere",document:"quay",
            invocation:draft.invocation.id,source:draft.files.source.id}
return {plan,review:await call("plugin.apply",{...plan,dryRun:true})}
```

After review, commit the same proposal with a new request key. Supply `files:[{id:"source",document:"quay"}]` to `plugin.cook` for subsequent work. Replace the document with its prior digest under `expected` and a new invocation against the current base. The actions produce JSON. Only `create` and `edit` produce a new `source`. Use `artifact.read` to inspect each named file.

| Method | Inputs and output |
| --- | --- |
| `describe` | Presets, examples, units and limits. An optional `section` gives public field bounds. |
| `create` | `preset` and an optional object `patch`. Emits the editable `source`. |
| `edit` | Supply a source and at least one of `patch`, `appendTrack` or `appendStrike`. Merge nested objects and replace arrays. Insert new tracks after any with the same start. Increment the version once. |
| `validate` | Report source digest, requested grid size and document consistency. The guest can reduce grid detail under load. |
| `frames` | Supply 1–16 entries in `ticks`. The `frames` product contains the requested values in input order, with strikes filtered to their issue tick and the static track definitions omitted. |
| `compile` | Supply optional `start`, `count`, `listener` and `layers`. The `commands` product contains 1–64 consecutive sets of ordered guest requests. |
| `timeline` | Supply an optional fixed XYZ listener. The `timeline` product lists strike starts and forecast thunder times, 48 kHz offsets, range and delayed-confirmation risks. |

## Editing and timing

The project uses metres, +Y up, 60 ticks per second and 800 stereo sample frames per tick. Tick 1 sets up the field. A compiled window beginning later expects all preceding edits already applied. Layer count and listener position stay fixed during a window. The listener defaults to the document's sample point.

```json
{
  "patch":{"region":{"rain":0.1}},
  "appendTrack":{
    "section":"region","start":121,"ticks":240,"ease":"smoothstep",
    "fields":{"rain":0.9,"wind":[-5,0,7]}
  },
  "appendStrike":{"id":41,"issue":360,"startTick":361,"point":[18,2,-10],"intensity":0.8}
}
```

An interrupted curve begins from its value at the new track’s start tick. Set one of `linear`, `smoothstep` or a zero-duration `cut`. A discrete property or quaternion requires an explicit `switchTick` inside the track. Leave the built-in discrete fields intact. A document allows up to 64 tracks, 256 individual field edits and eight unique strikes. The grid is bounded to eight samples per axis and 256 cells. The tool checks field ranges, dependent fields at breakpoints and midpoints, and every requested output tick. Verify each receipt at runtime.

## Runtime use

Prefer `weatherDirect` for games with moving listeners, live wetness, shelter response and synchronized thunder. The `commands` artifact also supports inspection and short deterministic rehearsals. Supply its decoded rows to project code and forward each `{name,args}` through the public request interface at its matching tick. Check every receipt on the next tick. Choose a single writer for each property.

A forecast cannot see the committed weather sample, changed wind, audio readiness or an absent plugin. It omits gameplay-driven deposition and never plays sounds. Always match strikes to retained guest events. Their sound IDs and actual thunder ticks determine playback. A short delay may be over before the guest confirms a strike. The project helper can play late cues at offset zero. The numerical forecast of distances in metres and sample offsets assumes a stationary listener.

## Reproduction

Run the shared authoring builder with `--test`. From this package directory run `node cook/check.mjs`. Supply the package directory as an additional argument to compare all seven tables in `wire.json` to the current public manifest and both presets to the originals. Regenerate the tables from the corresponding `wasm.manifest.simulation.methods[method].params` entries whenever those signatures change. The host separately checks fuel, package identity, grants, input lineage and document application.
