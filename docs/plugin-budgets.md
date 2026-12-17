# Sharing a simulation budget

A project can lower a simulation-v2 system or method limit without changing a release. A guest's original manifest, signature of the pinned runtime, archive checksum, imports and grants stay the same. Project limits travel with the game revision, apply in headless and WebGPU builds, and affect replay compatibility. A global installation never grants project permissions or carries project limits.

Each guest starts with `manifest.limits.fuel`. A publisher may lower a hook with `simulation.systemFuel` or a method with `simulation.methods.<name>.fuel`. The project can set an integer between 1 and the applicable published ceiling. Names must identify declared hooks or methods. The interpreter receives the effective fuel on every call. No unused fuel can raise another guest's limit.

## Compose a project

Use a package permission preview before installing. This Psychoscript example assumes a session with the required permissions, the chosen release in a registry, and an independently reviewed `allow` map. It assumes a package named `spring` with a pre-physics hook and a `sample` method.

```js
const args = {
  base:ctx.revision, id:"spring", allow:ctx.input.allow,
  budgets:{spring:{systemFuel:{prePhysics:160000},methodFuel:{sample:8000}}}
}
const preview = await call("plugin.package.install", {
  ...args, dryRun:true, requestKey:ctx.task+"/estimate"
})
if (!ctx.input.apply) return preview
const installed = await call("plugin.package.install", {
  ...args, requestKey:ctx.task+"/install"
})
return (await call("plugin.inspect", {revision:installed.revision})).reservations
```

The `budgets` object can limit newly resolved packages, dependencies and already installed packages in the same transaction. The package manager validates and tests each resolved guest under its selected limits. Raising the budget above a publisher's ceiling, an unknown ID, a failed fixture or an over-reserved graph prevents the change. Global installs and staged releases must fit the default limits. A project rollback restores the prior managed limits with the prior package set. Independent manual plugins retain their own limits.

Use `plugin.budget` on an installed guest. Pass `base`, `requestKey`, `id`, `budget` and optionally `expected` with the current module digest. The operation replaces that guest's whole override. Give `{}` to restore its published limits. This edit validates the graph without executing the guest. Test the updated project with `plugin.package.test` and an appropriate gameplay route. For a manual `plugin.install` pass a single `budget`. A missing field preserves existing limits on replacement. Removing a plugin removes its project budget.
 
## Inspect and test

The `reservations` field from `plugin.inspect` reports total encoded bytes and the ABI 2 guests' per-tick system reservation. Each `guests[id]` entry separates the published `declared` values, sparse `project` override and complete `effective` ceilings. `plugin.run` returns measured `fuel` and `fuelLimit` in method and hook costs.

| Limit | Scope |
|---|---|
| 4,194,304 bytes | Sum of standard base64 code strings, including padding, across up to 16 installed modules |
| 524,288 bytes | Decoded Wasm per ABI 2 module. ABI 1 retains its 131,072-byte maximum |
| 16,000,000 fuel | Sum of effective fixed system limits per tick across pre-physics, animation and post-physics |
| 16,000,000 fuel | Separate reservation across up to 64 script method calls in a batch |
| 4 MiB | Combined declared state and published channel capacity |

An exhausted system stops the whole simulation tick. Inspect `failure` on `run.step` and compare the last committed digest, channel revisions and state. Test another project revision after a limit change. Limits on transfers, pages, ownership and GPU allocations continue to apply.

```sh
cargo build --locked -p world --example trace
python3 -B tests/plugin-budgets.py --engine target/release/engine --client target/client
```

The [fixture](../tests/plugin-budgets.py) composes nine synthetic packages with distinct executable digests. It checks over-reservation, publisher ceilings, unknown entries, overrun during the last guest's hook, state rollback, project rollback, independent release hashes, export, deterministic replay and removal. The fixture is independent of the nine first-party implementations. See the [seven-package and nine-guest measurements](evidence/composition/README.md) for the reservations, refusal cases and portable replay results.
