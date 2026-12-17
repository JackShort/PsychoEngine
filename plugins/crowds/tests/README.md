# Crowds qualification

For version 0.5.1, use a fresh development project, the PsychoEngine SDK and the checked-out registry's guest helpers. Direct `ENGINE_HOME`, `ENGINE` and `ENGINE_STATE` to the SDK, its CLI executable and an isolated state directory. Use the SDK launcher at `./engine` or its `pe` command when installed. From the package directory run

```sh
python3 -B tests/heights.py
python3 -B tests/bridges.py
python3 -B tests/exact_cells.py
python3 -B tests/volumes.py
python3 -B tests/controllers.py
python3 -B tests/surface.py
```

The [height test](heights.py) compares 160 stationary actors with independent geometry and checks 66 moving-pair samples in forward and reversed entity order. Dense rows exercise ground footprints at capacities up to 256 members and 32 levels. The tests cover negative heights, folded band indices, separated decks, unequal heights, stable ties, close projections and different metrics for ground and aerial movement. The 30-candidate limit still applies to crowded floors and large overlapping bodies. These checks establish deterministic logic and fuel bounds. They do not set a hardware frame rate.

The [stacked surface test](bridges.py) imports a baked 216-cell graph over three parallel floors and measures 717 member observations in each of two runs. One run ends with three arrivals. In the other, one destination belongs to an unconnected floor. Both restore tick 65 and compare the final state and digest at tick 240. The main surface test separately measures live gate invalidation.

## Historical qualification

Use core-191 or a compatible newer SDK for the 0.4.1 draw and junction checks. Set `ENGINE_HOME`, `ENGINE` and `ENGINE_STATE` as for the earlier checks below. Save the project in a fresh directory.

```sh
out=$(mktemp -d)
python3 -B tests/preview.py
python3 -B tests/draw_rows.py
python3 -B tests/junction.py "$out/crossings.json"
python3 -B tests/marketplace.py "$out/market" --export
node tests/shopper.mjs "$out/market"
"$ENGINE_HOME/scripts/with-env" node tests/browser.mjs "$out/market" --captures
"$ENGINE_HOME/scripts/with-env" node tests/visible.mjs "$out/market"
REPORT="$out/market" FRAMES="$out/controls" "$ENGINE_HOME/scripts/with-env" node tests/device.mjs
```

`junction.py` checks body surface clearance on every sampled tick, including an oblique crossing and closure during occupancy. `marketplace.py` checks live committed queries, a mid-crossing save and replay, the complete 1,000-trip population, seven shoppers at a three-slot stall and a 4,800-tick deadline. Six shoppers complete timed service over two sets of bookings, one cancels and all seven reach their exit goals. The second restore replays the physical handoff across the first and second sets of customers. The sealed shopper check records every physical state and occupancy count, the previous committed crossing report on each tick after startup and the queue as sampled by gameplay every six ticks. The film ID pass counts only logical pedestrians with at least one visible pixel. Capture-only checks establish presentation and replay consistency. Benchmark wall-clock cost separately with a defined profile.

The draw tests read committed data for empty, shrinking, mixed and full populations. The expected submission count is four times the number of complete rows. Inspect the actual renderer pass in a browser as well. The identity capture reports measured submissions per frame and counts surviving diagnostic IDs from their pixels. It separates the draw ceiling, submitted instances and visible travellers.

## Earlier frozen baselines

The earlier checks use the official plugin checkout and a public core-176 SDK. The reference SDK contains 466 entries and is identified by digest `82f26807d63ca84b9a37df9b8bbb289c7a1cb5a16607a40d09d206181e7d4aaf`. Verify the SDK separately. These checks rely on public authoring tools, the portable simulation header, the sealed player and the SDK's bundled test harnesses. Run from the package root with `ENGINE_HOME` and the absolute `ENGINE` launcher exported. Use a fresh writable output directory outside the checkout. No third-party media is required for the nine supplied projects.

## Reproduce

```sh
set -eu
out=$(mktemp -d)
export ENGINE_STATE="$out/state"
python3 -B build.py > "$out/package.log"
for check in exact_cells sdk preview group flow controllers surface reservations diagnostics volumes scale population budget interfaces removal gate
do
  python3 -Bu "tests/$check.py" > "$out/$check.log"
done
for name in procession market aviary shoal walkers stream1000 stream5000 audience
do
  python3 -Bu tests/showcase.py "$out/$name" "$name" --trace
done
python3 -Bu tests/showcase.py "$out/arena" arena --trace --network
for name in procession market arena aviary shoal walkers stream1000 stream5000 audience
do
  "$ENGINE_HOME/scripts/with-env" node tests/browser.mjs "$out/$name"
done
for name in stream1000 stream5000 audience
do
  "$ENGINE_HOME/scripts/with-env" node tests/visible.mjs "$out/$name"
done
for name in procession market arena aviary shoal walkers stream1000 stream5000 audience
do
  REPORT="$out/$name" FRAMES="$out/$name/controls" W=1280 H=750 \
    "$ENGINE_HOME/scripts/with-env" node tests/device.mjs
done
```

Each authoring run tests the original package in an isolated blank project, previews the population, applies the scene, installs the portable UI, cooks and verifies a sealed WebGPU distribution. A trace run compares every ledger digest in the native simulation and the sealed WebAssembly build. Camera changes, seek and save/restore exercise the same simulation again. A run with `--captures` skips the warm throughput measurement and should never serve as a frame-rate claim.

The device run checks visible menu geometry and the HUD against the recipe's available actions, then drives the sealed game with key presses and pointer clicks. A pause and rebind check confirms that the displayed camera key and the actual binding change together. Open `controls/proof.json` for input and presentation receipts.

## Read the evidence

| File | What it establishes |
| --- | --- |
| `author.json`, `recording.json`, `parity.json` | Release and runtime identities, project inputs, seed, recipe, order stream, tick deadline and digest comparison |
| `native.json` | A native replay profile including a late window of up to 241 ticks, CPU stage distributions and module telemetry. The final digest must agree with the recording |
| `assessment.json`, `trace.ndjson.gz` | Per-tick actor records, service samples, traversal times, slow movement, spacing, contact observations, height excursions and restoration point for physical examples |
| `density.json`, `density.svg` | One-metre XZ cells, mean count per square metre, velocity and cumulative wait for physical examples. Overlapping heights share the same cell |
| `browser.json`, `view-*.png`, `alternate.png` | Browser and hardware, resolution, camera transforms, warm tick and frame percentiles, available GPU timestamps, memory estimates, alternate view and replay checks. The procession also records the GPU detail table around a camera change |
| `visibility.json` | Submitted capacity and visible active logical or decorative IDs. Visibility requires at least one pixel surviving a matched depth-tested camera view |
| `network.json` | Authoritative and predicted state after delayed input, rollback and a late observer in the arena |

All physical examples use the 60 Hz fixed clock. The deadlines, speeds, body sizes, initial positions and recorded actions are editable in the [profiles](../profiles). The scale budgets in [budgets.json](../profiles/budgets.json) are local qualification targets. The frame test advances one tick per draw and excludes screenshot readback, camera probes and the first delta of each segment. The timing distribution includes simulation and display pacing on the tested host. An unavailable GPU timer is inconclusive. A successful digest comparison does not imply that any budget passed. Check each boolean under `constraints.checks`. Keep machine load and browser settings with the results.

## Neighbour lookup in 0.2.1

The source rehearsal on core-176 used guest SHA-256 `023a0d624dd38cf0755a290a54cd72a657faacb08ebdea7313bc846ce96b690b`. Rebuild and check the module digest before comparing interpreter fuel. [exact_cells.py](exact_cells.py) runs two full-rate fixtures, each with 256 monitored bodies. It repeats each three-tick case with reversed inputs and separately retrieves and verifies every neighbour list by ID. The peak post-physics allowance stays at 3,800,000 per tick.

| Arrangement | 0.2.0 baseline | 0.2.1 guest |
| --- | ---: | ---: |
| All cells share ten low hash bits | Exhausted allowance | 604,078 |
| Groups of 36 to 44 coincident sensors | Exhausted allowance | 2,769,091 |

The first fixture expects isolated bodies. The second proves the scan limit of 30 eligible peers and a maximum of eight retained peers. The truncation flag must be set throughout the second fixture. Neither test promises globally nearest results after truncation or guarantees capacity for an arbitrary combination of systems. Review the separate pre-physics and post-physics costs in your project. In small scenes, some pre-physics costs rose while the post-physics costs fell.

## Test coverage and status

The following results describe the preview implementation. Re-run the tests for any new pin, build or workload. Performance and visual judgments are separate from the numeric fixtures.

| Area | Status and check |
| --- | --- |
| Package and API | Passed. Seven built-in cases and an executable six-person example. The interface fixture compares CLI, MCP and Psychoscript for one 63-tick order |
| Admission | Passed. Duplicate offsets, a duplicate actor name, 257 members, 5,001 lane records and 65 requests at one tick preserve the project revision. Invalid runtime edits leave the committed comparison run unchanged |
| Physical controller | Passed. Up to 256 kinematic walkers use controller pages. Eight walkers step a 0.17 m sill with all arrivals by the 468-tick deadline. A competing PS movement owner aborts the first tick |
| Walk surface | Passed. A moving door changes a 256-cell surface with 1,840 directed edges and one link. Compare both revisions with the core query, invalidate twice, check solver output and restore from a closed-door snapshot. A 400-cell request receives code 6 |
| Directed graph | Passed. Compare 30 cell samples against independent relaxation, including one-way edges, insufficient width, disallowed flags, a closure, reopening, disconnected floors and shared consumers |
| Gate | Passed in the development fixture. Require five columns to narrow to two and reform. All 50 walkers must arrive within 1,500 ticks. A member of radius 0.86 m fails clearance while 49 proceed. With adaptation disabled no one crosses |
| Queue and arena | Passed in the development fixtures. Check stale and expired tokens, priority aging, cancellation, seat closure and vacancy. The market caps occupancy at three. The arena requires twelve unique occupied seats and an obstacle detour |
| Flock and school | Passed in the development fixtures. Remove each steering weight, reverse insertion order, and compare moving-obstacle clearance and trajectory. Test fixed current and still water through a split and rejoin. No external fluid simulation is needed |
| Diagnostics | Passed in the development fixtures. Distinguish unreachable, closed queue, stationary reachable, repeated reversals and clean travel over the same clock |
| Lane scale | Partial. The 1,000- and 5,000-member workloads check every persistent ID, destination, update age and longitudinal gap. Members share straight lanes and local closure rules. General junction navigation and physical reservations at those counts remain unqualified |
| Decorative population | Rendering-only. Identify 10,000 active cosmetic seats separately from the 15,000-instance draw capacity and from the controller population. The coverage test counts post-occlusion pixels |
| Removal | Passed in the development fixture. A denied permission preserves the original revision. After removal, a core route, NPC decision and layered procedural character still work |
| Visual review | Human review of natural motion, spacing and transitions remains open. Captures and heatmaps support that review |

The current preview has no unbounded population claim. One project owns at most 256 physical or monitored members, 16 groups, eight field handles, 32 predictive obstacles and 32 interaction points of eight positions. These are individual limits. Fuel and host work can constrain a composite scene earlier. The guest uses explicit graph refreshes and authored lane and volume routes. Automated conversion of arbitrary worlds to traffic networks, platform boarding and high-fidelity animation matching need additional integration.

## Optional private roster comparison

Only use an authorized local project with the Four Banners roster. Set `ENSEMBLE_SOURCE` to the read-only project root and keep `ENSEMBLE_PROOF` outside the package. The SDK's roster fixture copies permitted project files to a fresh directory. Keep the copied media, exports, images and detailed records private.

```sh
export ENSEMBLE_PROOF="$out/local-roster"
python3 -Bu tests/banners.py --ticks 410 --stride 6 --control --export
node tests/passive.mjs "$ENSEMBLE_PROOF"
"$ENGINE_HOME/scripts/with-env" node tests/banners.mjs "$ENSEMBLE_PROOF"
PROFILE=compact "$ENGINE_HOME/scripts/with-env" node tests/banners.mjs "$ENSEMBLE_PROOF"
```

The project controller keeps movement ownership. A paired export without the extension checks that groups, units, inputs and game results agree at the sampled ticks. This verifies a passive integration with 200 people and 40 mounts. It cannot establish that the plugin replaces the project's controller. Inspect `profile.json`, `paired.json`, `camera.json` and `camera-compact.json` for independent results. The route picks the earliest highest count of inter-group pairs within four horizontal metres at tick 1, every 12 ticks and the final tick. It checks four camera cuts, actor and partner identity, both IDs on the close-up, and a stable digest around camera changes. A mount's visible ID is measured directly. The renderer reports per-actor submission only for human rows, so the separate mount submission count remains unavailable.

Identity, replay and visibility passed on the 0.2.0 baseline with core-176. The initial 1920 × 1080 Standard route missed the battle timing targets. On an Apple M2 Max under concurrent load, Chromium 147 recorded a 19.8 ms p95 frame interval, 9.9 ms simulation and 13.43 ms measured GPU work with six-tick observer cadence. The respective targets are 18, 3 and 12 ms. This remains an open performance result. The isolated lane and decorative measurements cannot establish a supported 200-person battle profile.
