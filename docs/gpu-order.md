# Ordering passes across GPU plugins

Two independent [GPU ABI 1](extension-gpu.md) plugins can process the same scene in a specified order. The dependency belongs to the installed plugin ID and its public pass ID. Repositories, filenames, installation time and version strings play no part in choosing the order.

## Declare an order

Suppose `alpha` draws a base and then runs a post pass named `show`. Another package `z.layer` may add a pass called `coat`. To see that layer in `show`, put the following field inside `alpha`’s `manifest.gpu`.

```json
{
  "order": {
    "version": 1,
    "edges": [
      {"pass":"base","before":"z.layer.coat","optional":true},
      {"pass":"show","after":"z.layer.coat","optional":true}
    ]
  }
}
```

Every edge has one local `pass`, precisely one of `before` or `after`, and an optional boolean `optional`. The peer name splits on the last period. In this example the peer ID is `z.layer` and its pass ID is `coat`. Both IDs are case-sensitive. A graph may declare up to 128 edges.

- Omit `optional` for a required peer. Its pass must exist in the installed set. Install the peer first or use a package dependency to include both in the same installation. Removing a required peer is rejected while a dependent remains.
- Use `optional:true` to run without that plugin. If the owner is absent the edge becomes inactive. Every local pass still runs at its original cadence. Installing the named peer activates the relationship. A present peer that lacks the pass, including a CPU-only guest, fails validation.
- Keep each plugin’s internal order in `passes`. Local edges, malformed or duplicate edges, unknown local passes and unknown order versions fail validation.

The order contract carries no grant, resource alias, shared storage or automatic package download. Resolve package versions and archives separately. Standalone package validation checks the local declaration. The project applies peer checks to the final installed set. Rejected edits leave the current revision unchanged.

## Execution contract

Without an `order` object on any installed graph, mode `package` preserves the historical order. The renderer visits ascending plugin IDs, recording all passes in their original order before moving to the next plugin.

One or more `order` objects select mode `ordered` for the whole set, including peers using earlier manifests. An empty `edges` array opts into the stage barriers. All passes remain subject to the same [stage cadence](extension-gpu.md#pass-behavior).

| Phase | Stages | When recorded |
|---|---|---|
| 1 | `init` | First sample and resource resets |
| 2 | `update`, `particle`, `compute` | Updates and particles on reset or a new tick. Compute on every color sample |
| 3 | `draw`, `post` | Every color sample |

Within each phase, select the first ready pass by ascending plugin ID and local declaration index. All earlier passes in the same graph and all active explicit predecessors must be scheduled first. Draw and post share one phase, so a composite can feed another draw. Reversing a phase barrier fails. A cycle error includes an actual path such as `alpha.show -> z.layer.coat -> alpha.show`. The cycle can include implicit declaration order. The installed set remains limited to 128 passes.

The renderer resolves the schedule at setup. Per sample it skips inactive passes without forcing an update or replaying initialization. It refreshes `@scene` and `@depth` on first use after each relevant writer in that physical sequence. Offline shutter samples that share a committed tick therefore retain their individual compute and raster passes without advancing fixed simulation twice.

## Inspect and verify

```js
const receipt = await call("plugin.install", {
  id:ctx.input.id,
  manifest:ctx.input.manifest,
  grants:ctx.input.grants,
  base:ctx.revision,
  requestKey:ctx.task+"/install"
})
const checked = await call("plugin.inspect",{revision:receipt.revision})
return {revision:receipt.revision,order:checked.gpuOrder}
```

Use `plugin.inspect` or MCP `plugin_inspect` to discover `host.simulation.gpuOrder`. The top-level `gpuOrder` always covers the installed set, even when filtering plugin details by ID. It lists the mode, complete ordered pass names and each declared edge with its owner, direction, optional flag and active state. Local sequence and phase constraints are implicit.

In a running WebGPU frame, compare `JSON.parse(r.report()).extensions.order` against the inspection result. Per-pass rows under `extensions.packages` include a zero-based global `order`, `executed`, copy flags and optional timestamp samples. The frame graph includes executed stages and actual snapshot copies. Its names have a `plugin.` prefix.

From a fresh target folder, run the [CLI and Psychoscript fixture](../tests/gpu-order.py) and [WebGPU assertions](../tests/gpu-order.mjs).

```sh
python3 -B tests/gpu-order.py target/order-test --browser
```

The fixture makes a blank game and exercises 11 rejected requests, dry run, reverse installation, removal and agreement among CLI, MCP and Psychoscript. It verifies each build before loading its sealed player. The GPU check changes channel order and intensity with two noncommuting shaders. It checks actual HDR bytes, submitted stages and their copy order on the first, repeated, advanced, restored and rewound tick, with a resize in real time.

### Recorded result

Release 170 passed on Chromium 147 with an Apple Metal WebGPU adapter. Standard, Compact and offline film gave the same center sample to the four decimal places shown. These results are specific to the [verified host, client and manifests](evidence/gpu-order/order.json) and [measured frames](evidence/gpu-order/order-browser.json).

| Case | Build | Raster order | Measured scene-linear RGB |
|---|---|---|---|
| Optional peer absent | `544edccfea98f7f842e1` | base, show | 0.2000, 1.0996, 0.2499 |
| Ordered | `c246570953278870b457` | base, coat, show | 0.7998, 0.5498, 0.2499 |
| Legacy | `19da993beca6d7f2b59c` | base, show, coat | 0.1000, 0.7998, 0.2499 |

This is a generic two-graph integration test. A separately authored plugin should repeat the check with its own peer identifiers, stages and output measurements.

With the 171 development host, [the live query and capture](evidence/gpu-order/order-live.json) confirmed the interleaved WebGPU stages and matching HDR at frames 25 and 43 of the ordered 170 build. The [live test](../tests/gpu-live.py) checks agreement among the resolved plan, timing names, frame graph, gameplay tick and readback frame through Psychoscript and MCP.

```sh
python3 -B tests/gpu-live.py target/order-test
```

The [managed package test](../tests/gpu-package-order.py) uses two local GPU template packages. Each example can compile alone without its peer. The real install still resolves ordering against the whole dependency set. The [development-host receipt](evidence/gpu-order/packages.json) records both examples, both installed graphs and rejected attempts to omit a required peer, reference the wrong pass, introduce a cycle or remove the dependency. Run `python3 -B tests/gpu-package-order.py` with a current engine to repeat it. Managed package identifiers use lowercase characters without dots. The direct plugin interface still supports dotted identifiers.
