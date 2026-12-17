# Plugins on existing game controllers

A scripted game keeps its `game.play` host. A game driven by an existing controller acquires an optional `game.passive` host on the first install. The walking character or formation controller still owns movement, seats, input and game outcome. Installing a guest leaves project scripts and UI in place. The same WebAssembly module executes for headless and exported games.

## Find and attach actors

Call `plugin.inspect` and read `mode`. It reports `available` before a controller has any plugins, `passive` when a controller has an extension host and `scripted` for an ordinary scripted scene. With a simulation-v2 guest installed, call `plugin.subjects`. Its filters are `type` (`authored` or `controller`), `kind`, `entity`, `source` and `plugin`. Page with `limit` and `cursor`. An authored scene root uses its entity ID. A controller row includes a stable entity ID and numeric ABI key, source, part, asset, type, kind, object tag and optional partner ID. An empty asset means the logical actor has no authenticated rig.

This Psychoscript program assumes a guest named `observe` with a component named `Track`. The [public example](../tests/plugin-subjects.py) creates the guest and runs both kinds of controller.

```js
const bindings = {}
let cursor
do {
  const page = await call("plugin.subjects", {
    revision:ctx.revision, type:"controller", limit:128, cursor
  })
  for (const row of page.rows) bindings[row.entity] = {Track:{}}
  cursor = page.cursor
} while (cursor)
if (!Object.keys(bindings).length) return {attached:0}
return await call("plugin.bind", {
  base:ctx.revision, id:"observe", bindings, requestKey:ctx.task+"/attach"
})
```

The CLI and MCP expose the same operations as `plugin.subjects` and `plugin.bind`, or `plugin_subjects` and `plugin_bind` in the plugin tool group. One edit accepts up to 4,096 subjects and replaces the component map for that plugin on each listed actor. A null entry clears it. Unlisted actors and other plugins retain their values. The ordinary 4,096-record and 2 MiB field budgets apply to the whole host. A missing subject, duplicate ownership, stale identity or bad value rejects the transaction.

An authored root stores records in `components.Extensions`. A controller subject stores them in `game.passive.bindings`. Use the returned IDs, including distinct mounted rider and mount IDs. Inspect both during movement with `play.actors`, supplying `run`, optional `id`, and `fields:["subject","translation","rotation","extensions"]`. Use `play.inspect` for the host, component totals and channel digests. The passive lens is an inspection reference. For the browser camera use the exact [live frame](live.md).
 
## Execution and recovery

On each fixed tick the host runs `prePhysics` against the last committed poses. The controller processes normal orders or walking input. The body solver integrates any extension-controlled bodies, then the controller poses are sampled again. The `animation` and `postPhysics` hooks receive the new frame. The host commits controller and guest changes together. A late trap rejects the step. Check `run.step.failure` and the last tick and digest. A successful transport reply alone does not mean the simulation advanced.

Use `psy_v2.pose` with `transform.read` for logical root transforms. Access to skeletal animation needs explicit [asset bindings and joint permissions](animation-bindings.md). A controller subject does not implicitly acquire a physics body. The [kinematic controller operations](controller-extensions.md) apply to eligible authored bodies. No gameplay SDK callback is added to a controller game.

Installing, updating and removing packages uses [normal package operations](plugin-packages.md). Removing a module prunes its controller bindings and project limits. Explicitly clear authored components and other authored references first. Removing the final module from a controller removes the passive host. Guest state, bindings, project limits and module bytes participate in replay identity. For a changed project, start a run at the new revision.

## Reproduce

```sh
cargo build --locked -p world --example trace
python3 -B tests/plugin-subjects.py --engine target/release/engine --client target/client
```

The two fixtures step through a duel with 24 controller actors and a walking scene with one. They check input, prior and current roots, publication, restore, a late guest failure, removal and a return to the original project tree. With `--client` the test also exports each game and compares every native ledger state with WebAssembly. [Observed results](evidence/composition/README.md) · [Guest source](../tests/fixtures/subjects.rs) · [Roster example](../tests/plugin_ensemble.py)
