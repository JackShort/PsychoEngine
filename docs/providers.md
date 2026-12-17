# Replacing built-in algorithms

A simulation-v2 package can supply a typed query, a GPU pass or a published field to a named engine slot. The built-in implementation is always available. A project selects a replacement by installing the package and granting its capabilities. A slot has one owner. There is no precedence or implicit chain between plugins.

## Discover and inspect

Use `plugin.inspect` in a project session, `plugin_inspect` over MCP or the following Psychoscript call. The catalog contains versions, binding kinds, required grants, shapes and limits. The resolved map reports every occupied slot, including when the inspection selects a single package with `id`.

```js
const plan = await call("plugin.inspect", {})
return {slots:plan.host.simulation.providers, selected:plan.providers}
```

An empty `providers` object means all defaults. A binding includes `owner`, `version` and its `method`, `pass` or `channel`. For a live instance inspect `runtime.query` with the renderer part, or call `water.query` on a committed simulation. An installed project revision can differ from an already running build. Record the build, revision and matching tick with each observation.

## Declare bindings

The example is the `simulation` section inside a [portable manifest](simulation-extensions.md). The surface method can have any valid method name. A guest may declare either slot independently.

```json
{
  "methods": {
    "surface": {
      "mode": "query",
      "params": {"point": {"type":"vec3"}},
      "results": {
        "height": {"type":"f32"},
        "normal": {"type":"vec3"},
        "velocity": {"type":"vec3"},
        "foam": {"type":"f32"},
        "wet": {"type":"bool"}
      }
    }
  },
  "providers": {
    "water.surface": {"version":1, "method":"surface", "outside":"builtin"},
    "water.render": {"version":1, "pass":"surfaceDraw"}
  }
}
```

Declare `water.surface` and `water.render` in the manifest capabilities for the corresponding slots. Include `psy_v2.param` and `psy_v2.result` imports with `method.read` and `method.write` for the query. Declare the [GPU graph](extension-gpu.md) with an existing `draw` pass named `surfaceDraw` and all the GPU capabilities it needs. Separately review and grant all of the selected permissions. A data-only field provider can use `atmosphere.field` with `{"version":1,"channel":"field"}`, described below.

The compiler rejects an unknown slot, version mismatch, malformed signature, non-query method, missing pass, wrong pass stage, missing grant or second owner. Removing a provider or installing a compatible package version without that binding restores the corresponding built-in algorithm on the next build. No base terrain, water configuration or environment is rewritten. A failed edit leaves the previous project revision available. Use [package rollback](plugin-packages.md) to restore a previous set of releases and grants.

## Water queries

`water.surface` receives a single `point` containing XYZ world metres. It must write all five results on every successful call. A vector is three little-endian float words. A Boolean is a u32 containing 0 or 1. The ABI uses the ordinary `step` entry point and method token. The host validates and normalizes the result.

| Field | Contract |
|---|---|
| `wet` | True if the provider supplies this column. It is independent of the test point's height above the water. |
| `height` | Absolute surface Y in metres within ±10,000. |
| `normal` | Nonzero, finite, upward world-space normal. The host normalizes it. |
| `velocity` | World-space flow and surface velocity in m/s, each component within ±10,000. |
| `foam` | Coverage in [0, 1]. |

A dry response with `outside:"builtin"` samples the unmodified default field. With `outside:"dry"` it returns no surface. The host applies existing dry boxes, terrain, deck ownership and immersion rules. A supplied surface reports its owner as the `id`, with unit density and default drag 2.5. Use `Body.buoyancy` above zero for the built-in flotation solver. A package that submits all forces itself can use zero to avoid applying both. A trap, incomplete result, invalid wet surface, write attempt or exhausted budget fails the observation or staged tick. A fault never silently switches algorithms.

Existing `{type:"water",point:[x,y,z]}` sensors work with `scene`, deferred SDK requests and the direct query map. Sensors in the step for tick `n` see the previous completed time `n-1`. Physics queries use the frozen pre-integration state after `prePhysics` at tick `n`. A live `water.query` observes the completed tick including `postPhysics`, with tick zero available before the first step. The authored `water.sample`, navigation bake and static scatter operate on authored data and do not execute guests.

```js
const observation = await call("water.query", {
  run:ctx.input.run,
  points:[[1,0,1],[-1,0,1]]
})
return {tick:observation.tick, owners:observation.providers,
        cost:observation.providerCost, samples:observation.samples}
```

Each invocation uses an isolated guest store with explicit state loaded. Queries cannot mutate the world or publish data. A guest's `psy_v2.surface` reads the base terrain, avoiding provider recursion. Each execution batch is limited to 1,024 calls, 16 million fuel and 128 MiB of combined per-call declared linear memory and state. Each invocation requires room for the declared fuel ceiling before launch and charges actual consumption afterward. SDK requests, direct queries with physics, isolated probes and inspection requests have bounded ledgers. `water.query` accepts up to 256 points per request. Use realistic memory declarations. An unnecessarily high memory ceiling reduces the number of samples that can fit in a batch.

## Drawing and fields

`water.render` suppresses the built-in water composite for the whole view. It preserves atmospheric and lighting passes and the temporal resolve. The named draw and all other passes run once at their declared graph stages. The package owns visual coverage, including outside any simulation bounds, camera immersion and motion output. Query fallback applies to CPU sampling only. This interface does not generate visual effects or synchronize a GPU displacement texture with the simulation automatically.

`atmosphere.field` uses the [versioned field header, bounds and masks](atmosphere.md). Declare a publication channel, `psy_v2.publish`, `channel.write` and `atmosphere.write`. The older `simulation.atmosphere` spelling addresses the same unique slot. Supplying both fails. The renderer continues to handle physical sky lighting when no field is published.
## Verified slot behavior

[The public test](../tests/provider-slots.py) starts from authored water and uses a constant-height [Wasm probe](../tests/fixtures/provider-slots.wat) plus a [small corner marker](../tests/fixtures/provider-slots.wgsl). The fixture has no wave solver. It tests nine scenarios, including separate CPU and draw owners, a combined owner, both outside policies, a trapped query and complete removal. It also checks 24 expected refusals, session and package installs, tick-zero queries, failed replacements and saved-state recovery.

The [native record](evidence/providers/native.json), [portable replay](evidence/providers/portable.json) and [browser captures and sampled depths](evidence/providers/browser.json) are from release 166. With an active query the east buoy settled at Y 1.262 m at tick 180, versus −0.014 m on the original. A dry region let the west buoy rest on the bed at −1.700 m. The trap left tick 3 intact on all three runners.

In the draw-only control the marker and world state stayed fixed. The center ray reached 12.070 m instead of 8.047 m on Standard and 12.062 m instead of 8.039 m on Compact. After removal, both profiles reproduced the original image bytes. Compare the [baseline](evidence/providers/baseline.png), [replacement](evidence/providers/combined.png) and [restored frame](evidence/providers/restored.png). These measurements qualify the basic slot behavior. They say nothing about the physical fidelity of a separately developed plugin.

```sh
./scripts/with-env python3 -B tests/provider-slots.py target/provider-proof --engine ./engine --browser
```
