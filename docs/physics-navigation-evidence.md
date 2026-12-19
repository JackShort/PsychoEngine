# Physics, navigation, perception and geometry verification

The checks below cover the physical world and world-building portions of design chapters 8–9 and requirements P0-04 and sections 1–5. Each public test creates an isolated project through the same commands available to authors. Counts and timings in ticks describe the supplied fixtures.

| Capability | Public surface | Verification and measured result |
| --- | --- | --- |
| [3D rigid bodies and controller](physics.md) | `Body`, `game.play.physics`, `moveAndSlide`, `wheel`, `physics.query` | [Rust tests](../crates/world/src/physics/tests.rs) cover rotating and moving casts, contacts, layers, sleeping, joints, suspension, slopes, stairs and platform carry. Reversed insertion order produced identical state for 10,000 ticks with JSON restores every 120 ticks. |
| [Convex solids](convex.md) | `geometry.convex`, `geometry.fit`, `psy_v2.mesh`, body casts, mass frames | [Core 197](evidence/convex-197.json) kept complementary prisms stationary through tick 12. The enclosing-box control separated by 0.999975 m. A fast rotor produced sensor begin and end on ticks 6 and 7. All ten native, Node and Chromium checkpoints and nine restore continuations matched. [Development builds 201 and 200](evidence/convex-201-200.json) reproduced all ten core 197 state hashes. The extended [Rust test](../crates/world/src/physics/convex/tests.rs) passed 50,000 seeded rotating pairs. |
| [Compound bodies](compound.md) | `geometry.compound`, `settings.kind:"compound"`, `COMPOUND`, `mesh_parts` | [Native 201 and web 200](evidence/compound-201-200.json) extended [pair 198](evidence/compound-198.json) to 11 checkpoints and 10 restores in Node and Chromium. The test preserves a fitted notch, walks a capsule 4 m, measures a 2.5 m sweep, changes mass, navigates independent stacked decks and balances a partly submerged frame with its pivot on land. [Seam tests](../crates/world/src/physics/convex/compound_tests.rs) check a frictionless ball crossing touching slabs, edge queries and scale-aware overlap rejection. |
| [Stepped seam](compound.md#release-two-bodies-that-share-a-seam) | `Body`, `impulse`, `play.inspect` | [Three pairs](evidence/compound-release-201-200.json) of rotated L-shaped assemblies spanning 4 cm to 40 m registered contact with zero drift through tick 12. The enclosing-box control moved 0.394 m per body. All three pairs separated on command and collided again on tick 108. Nine states and eight restores matched on each player. |
| [Primitive regression check](compound.md#check-existing-primitive-workloads) | `run.profile`, `cpu.physics` | [Twelve paired trials](evidence/physics-legacy-193-201.json) on one shared machine showed median p50 changes of −14.90%, −4.39% and −3.25% for 48 awake spheres, boxes and capsules respectively. All three final digests and seven mixed-pile digests matched between native hosts 193 and 201. |
| [Joint limits, springs, sliders, cone-twist joints and ragdolls](physics.md#joint-limits-springs-sliders-and-cone-twist-joints) | `game.play.physics.joints`, `joints` in script frames, `c.joint`, `c.tuneJoint`, `geometry.ragdoll`, `world::physics::ragdoll` | [Joint tests](../crates/world/src/physics/joint_tests.rs) hold every kind at its limits at 2 substeps and 8 iterations and replay 900 ticks with a JSON restore every 37 ticks. A [ragdoll](../crates/world/src/physics/ragdoll_tests.rs) walks off a landing, falls down three steps, comes to rest asleep and replays bit for bit. Both suites compare digests at 1, 2, 3 and 8 contact threads. |
| [Solver scaling](physics.md#replays-and-limits) | `world::physics::set_threads`, body, contact and joint caps | The [benchmark](evidence/physics-solver-scaling.json) gave identical digests before and after the change and at 1 and 8 threads in 13 scenes. [The portable check](../tests/physics_portable.mjs) matched native and single-threaded WebAssembly digests in six scenes. Timings came from a shared, loaded machine. |
| [Side view and top down](physics-planar.md) | `physics.plane`, `geometry.query`, `physics.query`, `ui.test` | [Both axes](../tests/physics_plane.py) crossed one sensor, stopped at X = 1.04988 m and reported the same 0.791 m sight distance across 6 m of sprite depth. WebGPU samples and sprite coordinates agreed with the bodies, including the inside and outside of a 45° rectangle. Four invalid requests were rejected per axis. Each run matched 151 native and WebAssembly states. |
| [Walkable surfaces and live routes](navigation.md) | `navigation.configure`, `navigation.inspect`, `navigation.route`, `navigation.check`, `navigate`, `navigation.query` | [Walk tests](../crates/world/src/navigation/walk/tests.rs) cover stacked floors, low ceilings, footing, grade, water, one-way doors, disconnected regions, ferry boarding and fair scheduling. A [moving obstacle](../tests/navigation.py) invalidated edge 7. Two plans consumed 158 expansions across ticks with a budget of five per tick. |
| [Synchronous gameplay queries](scene-queries.md) | `c.scene`, `c.read`, `navigate`, `run.profile` | The [blank project](../tests/navigation_sdk.py) climbed a 0.60 m irregular slope, rode a platform and triggered a gate. Ray, sweep, movement preview and route invalidation agreed about the obstruction for 24 ticks. Arrival was observed at tick 356 with continuous support. Native and Wasm restored ticks 172 and 238 and matched all 361 states. The query tree visited 4,661 candidates against a full-scan baseline of 211,400. |
| Moving supports | `platform` links with `ride`, `kinematicTarget` or `velocity` | A [deck departed during boarding](../tests/navigation_platform.py) and the rider waited 30 ticks for the landing to clear. Only the two banks and deck supported the crossing. Restore during boarding reproduced arrival on tick 232. All 233 states matched. A separate Rust fixture raised a rider by 3 m on a vertical lift. |
| Controller proof and diagnostics | `navigation.prove`, `view.diagnose`, `view.records` | The same obstacle course took 242 ticks with zero unsupported ticks. The browser observed arrival on tick 243. All 261 state comparisons passed after restoring a partial search. Diagnostic records reported 10 blocked cells, 36 portals and 11 waypoints without changing the simulation. |
| [Level transitions](levels.md) | `level.configure`, `navigation.configure` with `level`, `navigation.query` | A [transition during search](../tests/navigation_levels.py) preserved a carried actor’s handle, changed the terrain and navigation resolution on tick 6 and rejected the old route ticket. Restoring the pending search reproduced arrival on tick 129. All 191 states matched. |
| [Streaming cells](cells.md) | `level.inspect`, `level.members`, `Level` | The [three-cell test](../tests/levels_cells.py) exercised a delayed load, a distant event and deterministic coordinate rebasing. The [window test](../tests/levels_cells_window.py) compared 697 terrain samples, five interpolated camera positions and neighboring static landmarks across the handoff. Each run matched all 241 native and Wasm states. |
| [NPCs](npc.md) | `play.npc`, `play.actors`, `onDecide`, `onDecideBatch` | [Public test](../tests/npc.py) hid a target, delivered an obstructed sound and expired a fact. It reproduced `follow`, `recall`, `investigate` and `rest` after restore and replay. All 101 state comparisons passed. [Rust tests](../crates/world/src/npc/tests.rs) compare individual and batched decisions, sharing, generations, lighting and failed transactions. |
| [Procedural geometry](geometry.md) | `geometry.curve`, `geometry.sweep`, `geometry.polygon`, `geometry.mesh`, `geometry.sample`, `geometry.query`, `geometry.random`, `geometry.scatter`, `geometry.instance` | [Geometry tests](../crates/world/src/geometry/tests.rs) cover transported frames, UV seams, junctions, rigid and deformed placements, booleans, cuts, offsets, holes, filtered queries, deterministic stream resume and terrain sampling. The [public test](../tests/geometry.py) generated 24 placements and triangulated a region with a hole to area 96 m². |
| Terrain layers and path traversal | `geometry.layer`, `geometry.layers`, `geometry.generate`, `navigation.prove` | The [curved trail](../tests/navigation_trail.py) raised a 0.45 m hill, refreshed its dependent path, checked UVs at 128, 64 and 32 triangles and preserved the neighboring patch. The controller crossed 9.523 m in 194 ticks with continuous support from only the 64-triangle trail. A prior route ticket became invalid and recovered when the hill was disabled. All 196 states matched. |
| [Settlements and biomes](district.md) | `district` authoring library, `geometry.layer`, `navigation.prove` | The [district](../tests/district.py) generated five houses, six parcels, three roads, a wall, bridge, junction and 25 trees. A 1.8 m capsule crossed 35 m with continuous support. Each interior was reachable. Regeneration preserved a moved tree and a deletion. |
| Collision fitting and overrides | `geometry.collision`, `geometry.fit`, `geometry.inspect` | [Fit tests](../crates/world/src/geometry/tests.rs#L584) check transformed primitive enclosure, closed hulls, flat inputs and concavity. [Authoring tests](../crates/engine/src/geometry/tests.rs) cover provenance, stale fits, retained edits, tombstones and orphaned overrides. Reports expose sampled gaps and ray-test counts. |
| [Water interaction](water.md) | `water.configure`, `water.sample`, `water.query`, `Body.buoyancy` | The [water test](../tests/water.py) exercised a moving dry deck, drift, wakes, rewind and 211 matching states. Across 3,176 CPU and WebGPU probes, maximum height disagreement was 0.293 mm. |

## Reproduce

From the engine directory, build a matching browser client with `scripts/wasm.sh` or use an existing one. Set `CLIENT` to its directory. Browser checks require the local Chromium and Playwright setup used by the other player tests.

```sh
cargo build --locked -p engine --bin engine
cargo build --locked -p world --features compiler --example trace
cargo test --locked -p world --features compiler --lib
cargo test --locked -p engine --lib
CLIENT=target/client
python3 -B tests/geometry.py --engine target/debug/engine
python3 -B tests/npc.py --client "$CLIENT"
python3 -B tests/navigation_trail.py --client "$CLIENT"
python3 -B tests/navigation_levels.py --client "$CLIENT"
python3 -B tests/navigation_platform.py --client "$CLIENT"
python3 -B tests/navigation_sdk.py --client "$CLIENT"
python3 -B tests/levels_cells.py --client "$CLIENT" --browser
python3 -B tests/levels_cells_window.py --client "$CLIENT" --browser
python3 -B tests/district.py --client "$CLIENT" --browser
python3 -B tests/navigation.py --client "$CLIENT" --browser
python3 -B tests/convex.py --client "$CLIENT" --browser
python3 -B tests/compound.py --client "$CLIENT" --browser
python3 -B tests/physics_plane.py --client "$CLIENT" --browser
python3 -B tests/water.py --client "$CLIENT" --browser
cargo build --locked --release -p world --example physics_bench
cargo build --locked --release -p world --example physics_portable --target wasm32-unknown-unknown
node tests/physics_portable.mjs 1 3 8
```

## Limits

- The custom Rust solver uses bounded substeps, conservative casts and finite sampling. No comparative Rapier benchmark was run. Replay checks cover these pinned native and WebAssembly builds on this machine.
- Navigation refines a sampled grid of walkable floors. Narrow or highly curved features can require finer cells. Door and platform motion must be authored. Level transitions exchange the active world at one tick. The tests cover one active navigation mesh at a time. A controller proof uses supplied physical changes and excludes gameplay scripts. Check the actual scripted run too.
- Generated scenery stores explicit levels of detail and a selected collision level. The `hull` and `decompose` fits are static triangle surfaces. Use the opt-in `convex` and `compound` fits for [moving solids](compound.md). Sampled residuals and deterministic query counts cannot certify every clearance or predict wall-clock cost.
- Light exposure uses gameplay lighting and occlusion probes. Water displacement uses a shared analytic surface and approximate rigid-body pressure. These tests do not measure final lighting quality or simulate fluid volume transport.

