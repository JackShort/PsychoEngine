# Ocean authoring tools

The pure Wasm tools prepare sea, hull, rock and ripple documents. All products are JSON. The game continues to receive ordinary Ocean commands and components. Saving a recipe leaves the running world unchanged.

## Propose a sea

On a host with installed authoring support, inspect `plugin.tools` for the release, method names and limits. This Psychoscript returns a proposed document and the setup plan artifact.

~~~js
const ocean = (await studio().plugin("ocean")).methods
const made = await ocean.create({preset:"passage"})
const save = {
  id:"ocean", document:"westernSea", base:ctx.revision,
  invocation:made.invocation.id, source:made.files.source.id
}
return {
  review:await call("plugin.apply",{...save,dryRun:true}),
  save, plan:made.files.plan.id, report:made.report
}
~~~

Review the proposal, then call `plugin.apply` with those fields and a fresh request key to commit. Read the JSON plan through `artifact.read`. Send its `probe` object to `plugin.run` for five ticks over a flat twelve-metre basin. Only commands in those five ticks enter the probe. For full gameplay, create actors with the listed Body and Extensions components at their world centers. Dispatch the ordered `calls` at their indicated simulation ticks from project Psychoscript.

## Methods

| Method | Purpose |
|---|---|
| describe | Return public fields, units, bit positions, examples and limits. |
| create | Start with lagoon, passage, shore, crossing, still or a complete source. Lagoon is the default. |
| edit | Test and edit nested values atomically. Return revised source and plan. |
| validate | Read `report.ok`, `issues` and `warnings`. Fix the first invalid field before retrying. |
| spectrum | Estimate wind energy and both swell systems, including their snapped FFT bins. |
| trim | Predict upright displacement, reserve mass and per-column loads under standard gravity. |
| compile | Emit a plan product for an existing source. |

Select a preset, provide `args.source` or select one JSON file named `source`. An edit accepts 1–32 JSON Pointer operations from add, test, replace and remove. Pass `expected` from `report.documentSha256` to check a tool input. Use the host's prior document digest for `plugin.apply.expected` when committing a replacement.

The following edit uses an existing Passage document.

~~~json
{"ops":[
  {"op":"test","path":"/hulls/0/id","value":"packet"},
  {"op":"replace","path":"/hulls/0/massKg","value":142000},
  {"op":"replace","path":"/sea/wind","value":[-11,3]},
  {"op":"add","path":"/ripples/-","value":{"tick":80,"point":[2,0],"amplitude":0.4,"radius":1}}
]}
~~~

## Units and limits

- World positions use XYZ metres. A swell uses `[travelX, travelZ, amplitudeM, wavelengthM]`. Zero direction disables it. The estimate integrates 4,096 midpoint samples over the finite angular-frequency band. Significant height assumes independent contributions. Interference, shoaling and local wakes affect actual heights.
- Optional `weatherWind` takes the signed scene control from −10 to 10, scaled by five metres per second. Optional `volumeVelocity` supplies local air motion in XZ. The guest blends both with authored wind using `sea.weather`. Omitting scene wind preserves authored wind before adding explicit local motion. Effective speed clips at 50 m/s.
- Up to four hulls and eight rock caps fit. Each dynamic hull uses a box with half-extents, mass in kg and optional twelve local `[x, keelY, z, areaM2]` columns. Positive areas contribute. Zero cap height uses twice the box half-height. Omit both arrays for default quadrature.
- Forces and centers use the solver's +X bow convention. `bowMinusZ` maps the box axes into this frame. Trim assumes an upright hull in calm water without contact. A hull with insufficient sealed capacity has no supported equilibrium height. Use installed simulation queries for actual pitch, heel, drag and acceleration.
- The local patch spans 128 metres with 0.5 m spacing. A plan allows 96 ordered ripple events with at most eight in any 20 consecutive ticks.

## Reproduce

From the repository root, set SDK to a public SDK with the authoring helper. Set ENGINE_HOME, ENGINE and PIN for the reviewed runtime SDK, launcher and digest.

~~~sh
python3 -B tools/cookguest.py plugins/ocean --sdk "$SDK" --test --attach
node plugins/ocean/cook/check.mjs
python3 -B tools/cookguest/verify.py ocean
python3 -B plugins/ocean/cook/installed.py
~~~

An optional argument to installed.py selects a separate Ocean checkout with its public tests. The Wasm harness checks determinism and edits. The runtime test compares six cases with the installed guest, independent 32,768-point spectral integration and an asymmetric skiff. The repository verification tool compares every installed example through the CLI, dynamic MCP aliases and the independent Wasm harness. The Psychoscript example above uses a dry run so the agent can review changes before committing.
