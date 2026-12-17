# Independent qualification

Work from a frozen registry copy with all nine packages and the common registry tools. Point `ENGINE_HOME`, `ENGINE` and `PIN` at a previously verified external SDK, its launcher and the reviewed SHA-256 of `sdk.json`. Put the job outside both trees. Export tasks can need several minutes, cinema and timing longer. Use a supported WebGPU browser with the pinned SDK's harness.

```sh
export ENGINE="$ENGINE_HOME/engine"
job=$(mktemp -d)
python3 -B tests/qualify.py unit "$job" --pin "$PIN"
python3 -B tests/qualify.py exports "$job" --pin "$PIN"
python3 -B tests/qualify.py web "$job" --pin "$PIN"
python3 -B tests/qualify.py cinema "$job" --pin "$PIN"
python3 -B tests/qualify.py measure "$job" --pin "$PIN"
```

Each phase checks the SDK inventory before and after. Each task has a log, arguments and exit code. The phase receipt tracks missing tasks and input hashes. Use `--only` for a subset, for example `exports ... --only journal delivery` followed by `web ... --only journal delivery delivery-player`. Use a new job for reruns. The runner protects prior logs. The application receipt identifies the actual package lock. A completed timing job means data was collected. Read the per-run verdicts, failing assertions and unavailable counters separately.

| Evidence | Checks |
| --- | --- |
| `package.json` | Permission refusal, repeat installation, declared fixtures, script example, removal, rollback and SDK identity. |
| `fractures.json`, `surfaces.json`, `imported.json`, `library_transactions.json` | Seeded partitions, cap pairing, fitted static geometry, invalid data, source hashes, concurrent edits and retries. |
| `patterns` | Installed solid geometries including strict multi-part fits, explicit outward convex cells, open groups, interior face matching, mass, area and host acceptance. The caller also compares the full tensor on the three coordinate axes against `geometry.convex` for every dynamic convex body in these uniform-density fixtures. |
| `library-volumes/fit.json` | Compare the library CLI and Python binding on two materials with separate render pivots. Refuse a concave rigid group that would gain an unwanted filled corner. |
| `fitted` | Compare fitted source geometry with an independent reader. Refuse stale or mismatched attribution, shape, document and permission inputs before writing. |
| `publication`, `background` | Publish 64 prepared surfaces from the same slab in two bounded pages in each of the interactive and background profiles. Read again from the verified asset cache. |
| `solid` | Play the asymmetric slab split, test gravity and off-axis angular momentum, then replay a pending release and compare both graphics profiles. |
| `visuals` | Vertex readback, material slots, independent source permissions and six views per profile. |
| `partition` and `rank` logs | Compare the split planner with direct connectivity and the contact selector with an independent full sort. |
| `materials.json`, `interaction.json`, `loads.json` | Retention and brittle thresholds, four overlapping fields, cancellation, partial constraints, point loads and contact ranking. |
| `pressure.json`, `journal`, `cascade` | Up to 65 independent plates across 32 members. Match 512 selected starts, two consecutive contact appendices and cosmetic keys. Verify a single 96-join release and the same graph split one join per tick. |
| `safety`, `repair.json`, `cleanup` | Recheck occupied space at handoff. Test missing slots and permissions, cleanup, restoration of unextended collision, navigation and visual effects. |
| `bridge`, `village` | Connection loss, exposed interior surfaces, visible owners, colliders and route changes. |
| `coupons` | Apply the same cumulative and peak loads to glass and metal. Only glass releases. Verify rejected damage after separation, restored state, zero new velocity and visible owner changes in one exported scene. |
| `breach`, `spill` | Use the emitted gate event to authorize a single transfer between two Fluids reservoirs. Verify all and partial destination capacity, spill, exact retry, rejected conflicts and 25 restored states per route. Requires the Fluids 0.3.1 gate contract and its own grants. |
| `owner_motion.json`, `projections.json` | Test independent collections, inactive actors and missing bindings. Compare full snapshots with on-demand parent reads for the same three projects. Report transfer totals for the full route and query counts for the first 120 ticks or fewer. |
| `portal` | Compare installed, library and enclosing-box paths. Check passage, post and beam against committed rays, a capsule sweep, WebGPU object IDs, depth, a retry, nine restored samples and two momentum-preserving splits. |
| `illumination` | Compare the real chip draw under direct sun, a moving roof, colored local lights, eight additive sources, a partial blocker, an opaque blocker and removal. Compare linear samples before temporal resolve on a depth mask. |
| `cargo` and `pontoons` | With a compatible Ocean package, split the timber and the twin hull. Use clipped, approximate and unbound control arms. Check force and impulse during each handoff. Match 26 browser checkpoints on both profiles and 11 restored states. |
| `vehicle`, `asteroid`, `cells` | Moving support release, free rotation, mass, momentum and rebased world positions. |
| `policy` | Compare material-filtered requests with actual GPU chip shapes and counts for a piece, a broken bond and a loose group. |
| `cosmetic`, `effects` | Compare active, reduced and suppressed presentations, read back GPU lanes and check first landing notices. |
| `observe` and `replica` tests | Pin committed snapshots and compare retries, delayed network commands and rollback. |
| `canvas`, `canvas-bar`, `forest`, `entry`, `traffic` | Optional consumers exercise cloth, tree state, wind, water and a navigating character with planted feet. |
| `residency` | Eight independent material emitters. Check 40 admission, retirement and expiry snapshots with zero, partial and full budgets, then restart after all sources stop. Compare post-physics transfers and inspect the empty final channel. |
| `delivery`, `static` | The crossing and the core fallback, recorded input and manual controls through a sealed keyboard and touch browser test. |
| `cinema` | Recorded bridge, village and freely rotating parts. Test cache dependencies, shot timing, restored draws, 24 and 60 fps frames with explicit sampling seed `0x0D35C710`, audio and a separately encoded viewing copy. |
| `delivery-cost`, `static-cost` | SDK measurements at both profiles, five cold and five warm trials. A warm trial lasts 60 seconds. |

Review images and motion separately from numerical tests. A matching digest checks state. Image hashes, readbacks and review of rendered frames cover different failure modes. For fixed-tick contacts use the event journal and a committed digest. Predicted cosmetic cues do not establish a physical collision.
## Installed documents

The five phases include the [authoring test](../cook/README.md#reproduce) and a separate boundary run. It exercises the exact package's CLI and MCP catalog, a Psychoscript proposal and a saved-document edit, the runtime records for each reference assembly, same-tick inspection and rollback. [Boundary cases](../cook/stress.py) cover a 32-part free assembly, a full 96-join graph and long identifiers. A source guard uses the canonical content hash. Use the invocation's own file ID when applying the reviewed product. Provenance IDs may differ across equivalent numeric encodings.
## Compare two sealed crossing releases

Use the same pinned SDK and two trusted `delivery` directories. Supply an even number of timed rounds. Choose zero for the state check alone.

```sh
node tests/compare.mjs "$job/paired.json" "$prior/delivery" "$job/delivery" 6
```

The player and its JavaScript wrapper must match byte for byte. The check compares commands, every native checkpoint and every tick's full ledger. Both paths then warm up before the order alternates. Each timed observation measures one uninstrumented Wasm tick in Node. A separate replay reads per-hook fuel and exchange volume. The report contains the player and package hashes, tick series, machine description and load samples. It excludes rendering, display cadence, network startup, encoding and thermal qualification. Use `measure` for browser results.
## Compare event readers

This comparison uses the original 0.10.1 simulation guest and a candidate built from the same component schema. The candidate requires the public simulation ABI 2 `get_range` import. Keep the old release as a separate directory and use absolute paths.

```sh
node tests/journal-diff.mjs "$prior" lib/destruction.wasm "$job/window-checks.json"
```

The Node fixture runs both actual Wasm modules. Its local import adapter implements component reads, typed array windows, writes, method I/O and channel submission. Unexpected imports fail the test. Cases include the empty log, the 15/16/17-row boundary, a full and wrapped 336-event ring, a head at the largest unsigned 32-bit sequence number, overwritten events, contact bursts at and beyond a full page, preceding requests and forward cursors. Each runs once with a per-source override table and once without. The guest only reads the part and bond columns when a source needs that table. Unused slots start with nonzero data. A zeroed suffix on a dirty write would change the comparison. The check compares every emitted byte and records transferred bytes by operation. It cannot measure host fuel, rendering cost or scheduling. For those use the installed SDK, the public pressure and residency tests, and the export comparison.
