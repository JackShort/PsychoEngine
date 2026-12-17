# Replace a compiled plugin input during play

A development agent can recook one plan, inspect what would change, publish it on a committed tick and observe the next presentation. The package remains pinned. This path works for changes such as emitter topology, a simulation table or the vertex count in a predeclared mesh product. A normal gameplay command is cheaper for frequent changes such as flow, wind and tint.

Call `plugin.inspect` and check `host.simulation.compiledInput.version`. Version 1 supports the operations below. Check out the [simulation ABI](simulation-extensions.md), [project products](authoring-tools.md#project-graphics) and [attachment protocol](live.md).

## Review a pair

1. Keep the build ID of the running development instance. After an earlier swap use its **inputBuild** instead. Read the source document with `plugin.documents`.
2. Use `plugin.cook` and `plugin.apply` to produce a new revision. Pass the current **document digest** as `expected` when updating an existing source. This is different from the compiled input digest.
3. Run `build.create` with that revision. Wait for completion. Keep both immutable builds locally.
4. Call `plugin.preflight {id,fromBuild,build}`. A negative result lists incompatibilities under `issues`. A positive result names the guest module, old and new input digests, reset or migration policy, optional command, incoming GPU binding names and byte count.

The program, guest code, permissions, graph declarations, scene, assets, UI, gameplay and every other bound input must agree. The editable documents can differ. The candidate must provide an actual replacement for an already bound input. Switching the package version, adding a new pass or changing a shader requires a new launch. A positive static review cannot predict a guest's decision on a future tick or a device allocation failure.

## Apply through Psychoscript

Run this as an authoring script with `script.run`. Supply the ID, the two build IDs and the control attachment. `runtime.open` must have opted into controls. The default read attachment works for observation only.

```js
const {id, fromBuild, build, attachment} = ctx.input
const pair = {id, fromBuild, build}
const plan = await call("plugin.preflight", pair)
if (!plan.compatible) return {issues:plan.issues}
const change = await call("plugin.swap", {
  ...pair, attachment, requestKey:ctx.task+"/publish"
})
const observed = await call("runtime.query", {
  attachment, parts:["renderer","gameplay"]
})
const live = observed.renderer?.extensions?.packages?.find(p => p.id === id)
return {
  change, stamp:observed.stamp, input:live?.inputDigest,
  acknowledged:observed.stamp.inputBuild===change.inputBuild &&
    (!live || live.inputDigest===plan.review.target)
}
```

Supply `expectedTick` when the change is only valid at one boundary. Omit it during continuous play to use the next available committed tick. Retries use the original request key and arguments. Use the CLI operation names above or the MCP tools `plugin_preflight` and `plugin_swap` with the same fields.

The `epoch` field has the committed tick, `epoch.before` and `epoch.after` state hashes and `epoch.input` with the review and typed migration result. The separate `receipt` contains the retry key, ID and retention period. `afterFrame` is the worker frame preceding publication. A later `runtime.query` or `runtime.capture` reports the original instance and base build together with `stamp.inputBuild` and `stamp.inputRevision` for its actual simulation edition. Starting with Core 210, the retained capture descriptor also records `metadata.inputBuild` and `metadata.inputRevision` from this same frame. Before any swap these default to the launch build and revision. The artifact remains filed under the launch revision. A frame queued before publication may still appear. Match the stamp and the renderer's GPU frame before attributing an image. A GPU package exposes its active `inputDigest`, `inputResetTick`, resource origins, digests and submitted draw counts in `renderer.extensions.packages`. A simulation-only guest has no GPU row.

For an explicit reversal on the current state, call `plugin.swap` with `{...change.rollback,attachment,requestKey:ctx.task+"/restore"}`. It goes through the same checks in the opposite direction. It cannot resurrect particles or events intentionally discarded by the guest. To recover the exact earlier state, restore an earlier checkpoint or seek its recording. The development host audits attempted and committed interventions. Standalone exports contain the game and its validated input. They have no attachment service or development worker hook.

## Headless simulation and replay

```js
const {run, id, revision} = ctx.input
const before = await call("run.inspect", {run})
const snap = await call("run.snapshot", {
  run, expectedTick:before.tick, requestKey:ctx.task+"/before"
})
const after = await call("run.reload", {
  run, expectedTick:before.tick, revision,
  pluginInput:{id, expected:before.pluginInputs[id]},
  requestKey:ctx.task+"/adopt"
})
return {snapshot:snap.snapshot, change:after.pluginInput, digest:after.digest}
```

The old **compiled input digest** includes immutable GPU products in key order. An ordinary code reload refuses to change those bytes implicitly. A run records up to 32 code and input transitions in total. Seek selects the edition at the requested tick. A fork discards future transitions. Replays require the same trusted revisions or builds. `run.recording` returns `baseBuild` for a build-backed history. Pass that value to `run.start` with the recording and its final revision. Restoring verifies the review, guest response and both state hashes. No executable supplied by a recording runs in the host.

## Guest contract

An input change without a hook clears the selected guest's private state and publication channels. Bound components remain. To migrate instead, declare a parameterless command in `manifest.simulation` and give its name in `onInputChange`. For example, this fragment opts into a migration with a bounded receipt.

```json
{
  "onInputChange": "reconfigure",
  "methods": {
    "reconfigure": {
      "mode": "command", "fuel": 120000,
      "params": {},
      "results": {"status": {"type":"u32"}, "reason": {"type":"u32"}}
    }
  }
}
```

Declare `psy_v2.config` and, if needed, `psy_v2.previous_config` with `config.read`. During this command the first reads the new CPU product and the second reads the old one. The previous product is available only while the host migrates. All other invocations read zero bytes through `previous_config`. Both imports accept a byte pointer and capacity followed by three zeros. Capacity zero returns the required length. A short nonzero destination fails. GPU buffers never appear as CPU configuration.

The guest receives its old private memory with its old channels cleared. Validate all active handles before encoding updated state. Return command status `1` through `psy_v2.result` and return zero from the Wasm entry point. Any other status rejects the transition. Output is limited to 64 typed words and 4,096 serialized bytes. Ordinary method permissions and metering apply. The hook cannot issue physics or joint actions.

The host stages memory, checks the new state, then evaluates one private fixed step with the pending commands for that tick. It discards this trial. The WebGPU renderer allocates and binds a new set of the selected guest's resources inside validation and memory error scopes. Existing pipelines and other packages survive. The selected graph receives a local first-frame reset and zero delta. A stale guard, trap, rejected status or staging error leaves the previous edition active. The next real frame can still encounter device loss or later script errors. Normal recovery applies.

[Driver for two native histories](../plugins/vfx/tests/input_epochs.py) · [GPU product readback](../plugins/vfx/tests/input_graphics.py) · [VFX migration policy](../plugins/vfx/sim/README.md#replace-a-cooked-input)
