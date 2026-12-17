# Harbour · nine simulation packages with optional VFX and Audio

This is a small synthetic integration test. A launch leaves a pier, an animated guide reaches out, wind loads a sail, vegetation ages and a flock crosses the water. When the gate detaches, a tagged event transfers two cubic metres between liquid volumes. The route checks the gate’s actual clearance before opening the path. The assets are original testing geometry. The game has no marketplace requirements.

Each plugin is independently installed through `plugin.package.install`. The project grants come from the reviewed root `permissions.json`. [project.json](project.json) selects the nine releases and declares project fuel allocations. Editing these caps does not change release hashes. They are specific to this scene. A larger cloth mesh, navigation population, animation set or body count needs a new profile.

## Run from the registry root

Use a reviewed, sealed SDK with matching host, browser player and schema. Set `ENGINE_HOME` to its absolute directory and `SDK_SHA256` to the independently supplied digest of `sdk.json`. Use the SDK’s browser test prerequisites, including Node, Chromium and a WebGPU adapter. Do not run with Python optimization enabled. Choose a new output directory outside both the registry and the SDK.

```sh
export ENGINE="$ENGINE_HOME/pe"
if [ ! -f "$ENGINE" ]; then export ENGINE="$ENGINE_HOME/engine"; fi
run="$(mktemp -d)/harbour"
python3 -B tests/harbour/suite.py all "$run" --pin "$SDK_SHA256"
```

The suite checks the SDK inventory before and after execution. It also requires each package to ship the exact TypeScript interface generated from its installed guest. `coinstall.json` names the matching files and their SHA-256 digests. It rebuilds the scene from source and writes `summary.json` with the exact package versions, grants, limits, simulation digests, frame references, live instance evidence and per-hook CPU statistics. Full captures and source receipts stay alongside the summary in their own directories. Timings describe this short replay on the current device. Use the full engine measurement protocol for budget approval.
For separate CPU and browser queues, use `native` on a new path, followed by `web` on its completed folder. Both use the same reviewed SDK and fixture sources. `report` checks the saved evidence and current package archives without launching a browser. A report comparison lists exact differences in the gameplay fields, ownership and full digests at each tick.

```sh
job="$(mktemp -d)/harbour"
python3 -B tests/harbour/suite.py native "$job" --pin "$SDK_SHA256"
python3 -B tests/harbour/suite.py web "$job" --pin "$SDK_SHA256"
python3 -B tests/harbour/suite.py report "$job" --pin "$SDK_SHA256" --compare "$run/route"
```

## Evidence

| File | What it establishes |
| --- | --- |
| `coinstall.json` | A blank project installs each archive after checking the approved permissions. The publisher’s cases run with the project limits. |
| `catalog/catalog.json` | The CLI, pure Wasm tools and dynamically discovered MCP methods agree on release identity, reports and products. Removing Ocean takes exactly its methods out of discovery. Rollback restores the same set. |
| `scripts/scripts.json` | Executable Psychoscript examples from [script_examples.py](script_examples.py) run against the same releases. The source is included with every product checksum. |
| `catalog/charges.json` | Compares every graph with the installed host estimates and permissions. Checks explicit cooker forecasts with all other guests active, at the exact project limits, then one unit above each limit. Counts include initialization and full capacities. Measured frame costs are separate. |
| `weather/summary.json` | All 16 combinations of Atmosphere, Ocean, Cloth and Vegetation, including no plugins. Each case restores tick 12 and reproduces tick 27. |
| `route/route.json` | Build and package identities, all 21 native checkpoints and the capture schedule. `restore.json` records the five comparisons replayed after the gate snapshot. |
| `route/profile.json` | Separate fixed-tick measurements. Missing counters remain unavailable. `host-limits.json` records actual reservations as seen by the host. |
| `route/standard/frames.json` and `route/compact/frames.json` | Real WebGPU readbacks on two profiles, including submitted draw counts, presented frame, camera, owners and Ocean time. The images come from these browser runs. |
| `pier/selection.json` | The prepared development project’s lock and build. This matches the standalone route. |
| `live/live.json` | Same-instance read-only attachment, denied control, explicit authorized input on a separate connection, first presented frame, interpolation, reattachment and distribution check. Frame numbers and exact input ticks depend on the device. |

The `prefixVertices` totals sum eligible draw commands once per recorded checkpoint. Each total counts requested vertices against that draw’s full allocation. It excludes draws without a dynamic prefix, internal subframes and host geometry. A lower submitted vertex count alone cannot establish a frame-time improvement.

## Check the public types

The package step compares each release's declaration file with the installed engine's generated declaration. With a local TypeScript compiler, also exercise the combined gameplay API in strict mode. Use a new external folder.

```sh
python3 -B tests/harbour/typing_probe.py "$run/coinstall.json" "$(mktemp -d)/types" --tsc tsc --harbour
```

This compiles a call and result check for every simulation method alongside the full set of component types. An unknown call must fail for each guest. The test writes the generated calls, declaration copies, compiler flags, log and `types.json` into the output folder. It expects the same registry and SDK used to produce `coinstall.json`.

## Isolate a failure

For an individual step, use a fresh directory. These invocations leave the source and registry intact.

```sh
out="$(mktemp -d)"
python3 -B tools/coinstall.py "$out/packages.json" --project tests/harbour/project.json --tests --types
python3 -B tests/harbour/installed.py "$out/catalog"
python3 -B tests/harbour/script_examples.py "$out/catalog/catalog.json" "$out/scripts"
python3 -B tests/harbour/compose.py "$out/route"
node tests/harbour/capture.mjs "$out/route"
python3 -B tests/weather/verify.py "$out/weather"
python3 -B tests/harbour/live.py "$out/standalone"
```

Use `compose.py --only ocean vehicles` for the coupled drive and flotation path. The gate demonstration uses Destruction and Fluids together. `--published-limits` is for small controls where all declared ceilings fit. Keep the default project limits for the full nine-package run.
## Update an active project

Use two trusted registry trees and the corresponding completed Harbour suites. The harness imports the older tree’s Python helpers to create the original scene in an isolated temporary project. It confirms the package hashes from both archived routes before installing changes. Only use source and permission files you have reviewed.

```sh
python3 -B tests/harbour/upgrade.py \
  "$before/registry" "$after/registry" \
  "$before/suite/route" "$after/suite/route" \
  "$(mktemp -d)/updates" --pin "$SDK_SHA256"
```

This checks the permission review, a denied request, approved retry and project lock after every change. It follows the old simulation through the update, then changes the project back while the newer run continues. A third run after rollback must reproduce the original digests and project state. This is a package update across project revisions. The running game keeps its original code.

## Check Fluids removal

Start with the base particle, water and sky controls. Install Fluids in the same project, activate the gas volume and its thermal point source, then remove the script dependency and uninstall. Export each state and retain the app files and native hashes.

```sh
controls="$(mktemp -d)/afterglow"
python3 -B tests/harbour/remove_fluids.py "$controls" --pin "$SDK_SHA256"
node tests/harbour/remove_fluids.mjs "$controls"
```

The browser test compares every exported file and every measured simulation tick. For Standard and Compact it checks screenshots, submitted particles, weather, reported GPU memory and the active extension passes. The restored measurements must equal those of the original project.

## Eleven active packages

The `complete` composition in [compositions.json](../../compositions.json) adds the Audio and VFX packages to the same nine releases. It runs an actual waterfall and a continuous sound graph on the original route. The gate detaches at tick 18. On tick 19 the script increases flow and starts the chime 31 samples into that tick. It then changes brightness and pitch while the sound is playing and stops it at a scheduled offset. The native mix after restore is compared to the exported Wasm graph at seven different block sizes.

Run these commands from the source root with a [verified SDK](../../docs/plugin-sdk.md), Node and the browser dependencies. Use a new output directory each time.

```sh
job="$(mktemp -d)/complete"
python3 -B tests/harbour/effects.py "$job"
"$ENGINE_HOME/scripts/with-env" node tests/harbour/capture.mjs "$job" standard
"$ENGINE_HOME/scripts/with-env" node tests/harbour/capture.mjs "$job" compact
python3 -B tests/harbour/effects_report.py "$job" > "$job/combined.json"
```

Read [the recorded result](../../docs/evidence/sdk212/README.md) and [the gameplay logic](effects.game.psy). The source checks and the separate nine-package suite above remain independent. The measured eleven-package configuration leaves just 80,000 unreserved system units per tick. Re-evaluate the project limits before increasing the active population.
