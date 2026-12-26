# Parallel headless simulation

`run.sweep` runs many variants of one stored run across CPU cores and measures each with the probes of `run.measure`. A variant changes the seed, adds interventions, adds inputs, or any mix of the three. The stored run is only read. Reports are the same for 1 worker and for 16, and each variant reports what the single-run commands report for the same changes.

Use it to compare counterfactuals at one point of a run, to scan seeds, or to tune a parameter over a grid. Use [`run.profile`](instrumentation.md) for timing and [`render.sweep`](visual-diagnostics.md#compare-the-tiles-of-a-sweep) for pictures.

## Run a sweep

```js
const sweep = await call("run.sweep", {
  run, requestKey: ctx.task + "/gravity",
  ticks: 600, every: 6,
  probes: [
    { name: "height", entity: "crate", field: "/translation/1", test: "lt", value: 0.5 },
    { name: "score", field: "/state/score" }
  ],
  variants: [
    { name: "stock" },
    { name: "moon", interventions: [{ changes: { gravity: [0, -1.62, 0] } }] },
    { name: "late", interventions: [{ tick: 900, changes: { gravity: [0, -20, 0] } }] },
    { name: "jump", inputs: [{ id: "jump", action: "input", input: { jump: 1 } }] },
    { name: "seed 7", seed: 7, tick: 0, ticks: 1200 }
  ]
})
return sweep.variants.map(v => [v.name, v.status, v.summary.height.firstMatchTick])
```

`run` is any active run of the session. `probes` are `run.measure` probes: 1 to 32, each with a JSON pointer `field`, an optional `entity`, `reduce` and `test`. The request takes these fields.

| Field | Default | Meaning |
| --- | --- | --- |
| `variants` | required | One or more variant objects, described below. |
| `probes` | required | What to read at each sampled tick. |
| `tick` | the run's current tick | Fork tick of each variant. At most the run's recorded tick. |
| `ticks` | 0 | Ticks to advance after the fork. The run stops at the game's tick limit. |
| `from` | each variant's fork tick | First sampled tick. It may precede the fork. |
| `every` | 1 | Sample cadence in ticks. |
| `keepInputs` | false | Keep the stored run's commands after the fork tick. |
| `workers` | one per core, fewer when memory is short | Worker threads, 1 to 1,024. |
| `persist` | false | Keep each variant as an experimental run. |
| `background` | false | Queue the sweep as a job whatever its size. |
| `requestKey` | required | Reuse it for an identical retry. The first result is returned again. |

## Variants

A variant object takes `name`, `seed`, `tick`, `ticks`, `keepInputs`, `inputs` and `interventions`. `tick`, `ticks` and `keepInputs` override the request for that variant. Names are unique and default to `v0`, `v1` and so on.

A variant without `seed` is the run that these commands produce, in this order:

1. `run.fork` at `tick` with `experiment: true`. The stored run's commands, interventions and module reloads up to that tick are kept. Later ones are dropped.
2. With `keepInputs`, `run.input` for each later command of the stored run.
3. `run.input` for each entry of `inputs`, in order. An entry is a `run.input` command. Without a `tick` it lands on the tick after the fork.
4. For each entry of `interventions`, `run.step` to its `tick` and `run.intervene` with its `changes`. Order the entries by tick. Without a `tick` an entry applies at the fork.
5. `run.step` to the last tick, `tick + ticks`, bounded by the game's tick limit.
6. `run.measure` with `from`, `every` and the probes, up to the tick the run reached.

A variant with `seed` starts the same revision or build again with that seed, as `run.start` does, and replays the stored run's commands up to `tick`. The remaining steps are the same. Set `tick: 0` for a start with no inherited commands. A seed variant needs a base run without module reloads, and its fork tick must precede the base run's first intervention, because both are bound to the stored seed by their checksums.

## Reports

The result lists one report per variant in request order.

```json
{
  "mode": "inline", "run": "run_…", "count": 5, "failed": 0, "work": 9300,
  "base": { "run": "run_…", "tick": 300, "digest": "…", "revision": "r_…", "build": null, "version": 4, "experiment": false },
  "variants": [{
    "index": 1, "name": "moon", "status": "completed", "seed": 1, "forkTick": 300,
    "tick": 900, "digest": "…", "outcome": null,
    "from": 300, "to": 900, "every": 6, "samples": 101, "lastSample": 900,
    "summary": { "height": { "samples": 101, "min": { "tick": 300, "value": 4.2 }, "firstMatchTick": null, "…": "…" } },
    "interventions": [{ "tick": 300, "before": "…", "after": "…" }], "skipped": 0, "events": 14
  }],
  "execution": { "workers": 5, "wallMs": 412.6, "workerBytes": 545346 }
}
```

`summary` has the fields of `run.measure`'s `summary`. Raw sample rows are not returned. Persist the variant and call `run.measure` with `raw` to page through them. `work` is the number of simulated ticks: the sum of every variant's last tick, because a fork replays its prefix from tick 0.

| `status` | Meaning |
| --- | --- |
| `completed` | The variant reached its last tick. |
| `ended` | The game ended first. `tick` is where. Interventions after it are counted in `skipped`. |
| `paused` | A script failed. `failure.message` holds the error and `tick` is the last valid tick, as after `run.step`. |
| `failed` | The variant could not run: a rejected input or intervention, a report over its size limit, or a panic. `error` says why. Other variants are unaffected. |

## Determinism

A variant's report depends only on the stored run and the request. It does not depend on the worker count, the order workers finish in, the machine, or whether the sweep ran inline or as a job. Two sweeps of the same request differ only in `execution`, in `mode` and in the IDs of persisted runs.

This holds because workers share nothing mutable. A worker builds each variant as a new run from the ledger and programs, steps it from tick 0 and reads probes after each committed tick. The clock is read only for `execution.wallMs`.

Recordings and digests are unchanged. A variant's digest equals `run.inspect` on the fork built by hand, and a persisted variant stores the same ledger bytes that fork would store, apart from its edit counter.

## Keep variants as runs

With `persist: true` every variant that ran is stored as an experimental run whose origin is the base run. Its report gains `run`, and the result lists the IDs in `persisted`. Failed variants store nothing. Continue a kept variant with `run.step`, `run.intervene`, `run.measure`, `run.snapshot` or `state.diff`. Like every experimental run it refuses `run.recording`.

All runs of a sweep are stored in the transaction that records the result, so a retry with the same `requestKey` returns the same IDs. A session holds 32 active runs. A persisting sweep is refused before it starts when its variants would not fit. Stop runs you no longer need with `run.stop`.

## Long sweeps

A sweep of more than 144000 simulated ticks, or one with `background: true`, is queued through the job system. The call returns at once.

```json
{ "mode": "job", "id": "job_…", "state": "queued", "count": 64, "work": 2304000, "base": { "run": "run_…", "tick": 300, "version": 4, "digest": "…" } }
```

Call `job.wait` with the `id`. Its `result` is the report above with `mode: "job"`. `job.status` shows `progress.completed` and `progress.total` while the job runs. `job.cancel` or closing the session stops the workers within a quarter second and publishes nothing, including no persisted runs. An actor has two job slots, shared with builds, renders and scripts.

A job is pinned to the base run it was checked against. If that run is stepped, sought or stopped before the job starts, the job fails with `base run changed since scheduling`. An interrupted job starts over when `job.wait` reclaims it. It keeps no partial results.

## Limits

| Limit | Value |
| --- | --- |
| Worker threads | 1,024, at most one per variant |
| Finished variants waiting for the collector | one per worker |
| Simulated ticks per inline sweep | 144000 |
| Estimated memory of live runs | Three quarters of the memory free at the start, only for the default worker count |

The number of variants, simulated ticks, inputs, interventions, samples, events and active runs is not limited, nor is the size of a request, report or stored ledger. A larger sweep than the inline one runs as a job.

A worker holds one run at a time. Its size is estimated as 52 copies of the serialized state, for the checkpoint cache, plus the ledger, and reported as `execution.workerBytes`. Without `workers`, the count is lowered until that estimate times the count fits three quarters of the memory that is free when the sweep starts, on Windows, macOS and Linux. If the system does not say how much is free, the engine assumes 2 GiB. An explicit `workers` is never lowered for memory. One worker always runs.

## Threads and panics

A run holds a script session and cannot move between threads, so no run is ever shared. The calling thread reads the ledger and every program it names from the journal, checks the plan against the rebuilt base run, and hands plain data to scoped worker threads. Sweep-level threading lives in the `engine` crate, while intra-tick world parallelism lives in `crates/world/src/parallel.rs` (see [Intra-tick world parallelism](#intra-tick-world-parallelism) below). Because `world`'s persistent worker pool serializes outer dispatches, concurrent `run.sweep` workers never oversubscribe the machine.

In test and development builds a panic inside a variant is caught. That variant reports `failed` and the rest continue. Release builds are compiled with `panic = "abort"`, so a panic there ends the process: an inline sweep takes the calling process down and a job's worker exits, leaving the job `interrupted` until `job.wait` restarts it. Script errors, rejected interventions and invariant failures are ordinary results in every build and never panic.

## Measuring one run

`run.measure` was also made faster, within what is sound. It used to rebuild the run from its ledger, which replays every tick to verify the recording, and then seek back and replay the measured window again. It now reads the probes during the verifying replay. A measurement over the whole run costs one replay, not two. Results are identical, and the samples count only after the recording has verified.

One run is not split across threads. Each tick starts from the state the previous tick committed, the script session cannot leave its thread, and a ledger stores inputs, not intermediate states to start from. To use several cores, measure several variants with `run.sweep`.

## Benchmark

The benchmark sweeps 24 seed variants and 24 intervention forks at each worker count, checks that every count gives the same reports, and times one full-length `run.measure` against the earlier two-pass path.

```sh
./scripts/with-env cargo test --locked --release -p engine --lib runner::sweep_tests::benchmark -- --ignored --nocapture
```

Set `SWEEP_BENCH_TICKS` to change the variant length and `SWEEP_BENCH_BODIES` to add falling bodies to the scene. The output is JSON.

Two optimized runs on a 12-core Apple silicon Mac gave the figures below. Four other sessions were compiling on the same machine at the time, with a load average between 13 and 30, so treat the scaling as a lower bound and repeat the command on a quiet machine before quoting it. The scene is the small test fixture: one script, four bodies, seven probes read every tick.

| Workers | 24 seed variants of 3000 ticks | Speed-up | 24 forks at tick 600 plus 600 ticks | Speed-up |
| --- | --- | --- | --- | --- |
| 1 | 9.6 s and 10.9 s | 1.0 | 3.5 s and 3.3 s | 1.0 |
| 2 | 6.8 s and 6.3 s | 1.4 and 1.7 | 1.9 s and 1.8 s | 1.8 and 1.9 |
| 4 | 3.2 s and 4.3 s | 3.0 and 2.5 | 1.2 s and 1.0 s | 3.0 and 3.3 |
| 8 | 2.3 s and 3.0 s | 4.3 and 3.7 | 1.0 s and 0.7 s | 3.5 and 4.9 |
| 12 | 2.2 s and 2.0 s | 4.5 and 5.4 | 1.0 s and 0.7 s | 3.3 and 5.0 |

Across both tables one worker simulated 6600 to 8600 ticks per second and twelve simulated 27500 to 43000. Every worker count returned the same reports. A full-window `run.measure` of a 6000-tick run took 1510 ms and 1343 ms with two passes and 814 ms and 717 ms with one, a speed-up of 1.86 and 1.87.

Throughput stops scaling linearly well before twelve workers here. Workers share no locks or mutable data during a variant, so the likely causes are the competing builds, the mix of performance and efficiency cores, and allocator contention from the JSON a scripted tick produces. That was not isolated in this measurement.

## Tests

The first command below runs the [sweep tests](../crates/engine/src/runner/sweep_tests.rs). They compare 1, 2, 5 and 16 workers, compare each variant's digest, summary and stored ledger with the single-run commands, cover seeds, staged interventions, kept inputs, experimental bases, module reloads, script failures and an injected panic, exercise every limit, run and cancel sweep jobs, and compare the one-pass `run.measure` with the two-pass reference over 75 windows.

The Rust tests run a queued sweep on a thread inside the test process. The command-line check drives a built `engine` binary instead, so a queued sweep runs in the detached worker process that a real client gets. It compares one and four workers, rebuilds one variant with the single-run commands, waits for a queued and persisted sweep, measures each stored variant again with `run.measure`, and cancels a sweep that was queued because of its size. It needs `cargo build --locked -p engine` first.

```sh
./scripts/with-env cargo test --locked -p engine --lib runner::
./scripts/with-env cargo test --locked -p world --lib
./scripts/with-env cargo test --locked --workspace --no-fail-fast
```

## Intra-tick world parallelism

In addition to multi-variant `run.sweep` parallelism in `engine`, the `world` crate parallelizes independent read-only and disjoint-mutable work **within a single simulation tick** on native targets while preserving **100% bit-identical digests, physics states, NPC facts/stats/traces, animation poses, and replay recordings** across `1, 2, 4, 8, ...` native threads and WebAssembly (`wasm32-unknown-unknown`).

### Deterministic worker pool (`crates/world/src/parallel.rs`)

- **Zero external dependencies:** built strictly on Rust's standard library (`std::thread`, `std::sync::{Arc, Condvar, Mutex, OnceLock}`, `std::sync::atomic`). No external runtime crates (such as `rayon`) are added to the locked workspace.
- **Persistent bounded spin-before-park pool:** worker threads (`pe-world-1..N`, capped at `MAX_THREADS = 16`) are spawned lazily on first parallel dispatch and reused across 60 Hz ticks so substeps never pay OS `pthread_create` latency. A worker spins for ~1024 `spin_loop` iterations before it parks, so consecutive passes of one tick rarely need a system call and an idle pool uses 0% CPU. Each thread wakes at most two others. A worker joins a job by one atomic step on a packed state word (generation, running workers, open places). When the caller finds no work left it closes the job and waits only for the workers that joined, so a worker the system has not scheduled yet holds nobody up. Work is handed out in about twelve pieces per worker, because the cores of one processor can differ several times in speed.
- **Re-entrancy & panic safety:** thread-local `IN_PARALLEL_SCOPE` forces any nested parallel call onto the inline serial path (preventing self-deadlock and nested oversubscription). Worker panics are caught with `catch_unwind`, synchronized before the caller's stack frame exits, and resumed on the caller thread.
- **Configuration & WebAssembly parity:**
  - Native thread count precedence: scoped thread-local override `parallel::with_threads(n, f)` (race-free deterministic testing) → process-wide `parallel::set_threads(n)` / `physics::set_threads(n)` → `PSYCHOENGINE_WORLD_THREADS` environment variable → `std::thread::available_parallelism().clamp(1, 16)`.
  - On `wasm32-unknown-unknown`, all thread spawning is compiled out under `#[cfg(not(target_arch = "wasm32"))]` and `configured_threads()` always returns `1`, executing the identical serial path.
  - Work-item thresholds gate every subsystem so small scenes pay zero synchronization overhead.

### Parallelized subsystems vs. serial boundaries

| Subsystem | Parallel phase (native above threshold) | Serial phase & bit-parity guarantee |
| --- | --- | --- |
| **Physics (`crates/world/src/physics/`)** | Narrowphase contact patch evaluation (`Scene::examine`), CCD swept pair casts (`Scene::travel`), **connected-component dynamic island solving** (`solve_islands` via Union-Find where static/kinematic bodies never merge islands, heaviest first; each task builds the contact rows of its islands, warm-starts and solves them and writes the bodies back), the padded pair search, and passes over 1024+ bodies (setup, bounds, kicks, drift, position correction, publication), and batched read-only `MoveAndSlide` / `Wheel` sweeps against an immutable `FrameTree`. | Pair sorting and filtering, contact recording, supports of kinematic bodies and contact events run serially in exact canonical order. Within each island, `JointRow` and `ContactRow` preserve exact global canonical order; non-dynamic bodies have zero inverse mass and zero inverse inertia, so independent islands commute bit-for-bit with single-threaded Gauss–Seidel. |
| **NPC perception (`plugins/npc/src/runtime/perception.rs`)** | `NpcStorage::observe` looks up every watched actor once per tick (`Marks`). Each due agent then checks range, cone, proximity, occlusion, exposure and atmosphere against that table and one shared immutable `QueryIndex`, with exposure caches per chunk. Once an agent's 64 probes are full, a grid over the samples gives it only what it can reach. `NpcStorage::emit` evaluates per-listener sound attenuation and occlusion raycasts in parallel. | `observe` has one path for one and many threads. It commits views, probes, heard queues, and `Stats` in exact canonical group/agent order, and `seen_lights` counts the light rays of a target once. `emit` validates sounds serially first and applies `pending` pushes and `trim_sounds` in canonical order. |
| **Followers of `navigate` (`plugins/navigation/src/walk/`)** | Avoidance (`steer` in `drive.rs`) reads frozen positions and wishes, and finds neighbours in a grid (`avoid::Grid`). The revision of each follower that is an obstacle itself (`Shared::rest` in `live.rs`) hashes one common text. | Neighbours are sorted by distance and ID, so the grid's order never shows. Routes are still searched one after another, because they share `expansionsPerTick`. |
| **Frame of the world script (`frame_with_xr_counted` in `crates/world/src/arcade.rs`)** | One JSON value for each actor and for each NPC observation. | The values are put together in the order of the names. |
| **Animation & rig evaluation (`crates/world/src/visual/`)** | `evaluator::evaluate_poses`, `Rig::evaluate_batch`, `Rig::evaluate_batch_staged`, and `ClipSamples::sample_batch` evaluate independent actor skeletons (clips, fades, C² quintic inertialization, layers, morphs, facial expressions, foot planting, look-at, 2-bone IK, FBIK, rig constraints, ragdoll blend, joint palettes) into disjoint `&mut Pose` slots. `animation.rs` also parallelizes `advance_animations`, `interpolate_batch`, and `Timelines::evaluate_markers_batch`. The native player poses the characters of a picture the same way before it plans the picture (`crates/render/src/visual_ready.rs`), once the poses of the picture before took about 0.15 ms on one thread. While another thread uses the pool, it does not wait and poses them alone. | `ClipSamples::sample_batch` assigns cache hit/population slots in canonical index order before parallel evaluation and fills cache entries/reused outputs in exact index order. All batch APIs return `PoseStats` and outputs in exact input index order. |
| **SDK read-phase (`crates/world/src/sdk/dispatch.rs`)** | `Turn::new` parallelizes pending contact JSON projection and bound animated actor marker extraction. `Turn::frame` parallelizes pure read-only behavior batch row assembly (`Turn::row`) for `batch: true` modules (up to 128 owners per frame). | **Psychoscript VM execution** (`rules.bounded` / `rules.timed_frame`), pool handle reservation, and transactional `commit::Changeset::apply` remain **strictly serial** in canonical `(priority, module, owner)` order because the Psychoscript VM is `!Send` and state writes must commit atomically. |
| **Formation simulation (`crates/world/src/sim.rs`)** | `State::steer` parallelizes target selection and independent per-formation steering, A* `nav.path` queries, obstacle separation, and compression checks (snapshotting immutable `g.center` first). `State::plans` precomputes multi-group `Move`/`Regroup` paths in parallel. `State::resolve` evaluates per-pair contest distributions in parallel. | Events, contest damage hits, unit gestures, trace contributions, morale updates, and elimination checks commit in exact canonical formation/pair/unit index order. |

Four more places share out their work and put the results together in the order of the names:

| Place | On several threads | In order |
| --- | --- | --- |
| Changes of a script (`Changes::from_json`) | From 64 actors on, each actor's row is read by itself. | The changes are applied one after another. |
| Trails of moving emitters (`record_emitter_trails`) | The place, speed and samples of each trail. | New trails enter the table by the number of their emitter. |
| Falling wrecks (`plugins/destruction/src/wreck/fall.rs`) | The copy that a tick may write, for every wreck that moves. | Bodies are changed one wreck after another. |
| Tables with one row for each actor (`shared::Shared`) | From 256 rows on, a tick's copy of a table that the last tick still holds. | |

`shared::Shared` keeps two old copies of a table and writes over them, so that a tick needs no new memory for it.

`parallel.rs` also has helpers for work that is no loop: `beside(a, b)` does two things at once and waits for both, `errand` gives a small task to a thread that waits for them, `aside` starts a longer one whose result somebody collects later, and `discard` lets another thread free what is no longer needed. On WebAssembly all of them do the work where they are called.

### Intra-tick benchmark

Run the release benchmark (which also asserts exact bit-identical digests across `threads = 1, 2, 4, 8`):

```sh
./scripts/with-env cargo test --locked --release -p world --features compiler --lib parallel::tests::benchmark -- --ignored --nocapture
```

Measured on Apple silicon (`--release`, `bitIdentical: true` across all thread counts) on a combined workload of:
- **Physics:** 24 independent islands (272 bodies: box stacks, hinged/cone-twist/ball jointed chains, bouncing spheres/capsules, 8 wheeled chassis, 8 `MoveAndSlide` characters) × 150 ticks (`substeps = 2`, `iterations = 8`)
- **NPC perception:** 96 agents observing 24 targets across 16 static LOS occluders + directional sun + 4 shadow-casting lights + 8 emitted sounds/tick × 60 ticks
- **Animation rig evaluation:** 128 articulated 19-bone rigs (transitions, inertialization, additive/masked layers, look-at, 2-bone IK, FBIK with bone limits, 4 rig constraints, morphs, facial expressions) × 120 frames

| Threads | Physics (ms) | Physics speed-up | NPC perception (ms) | NPC speed-up | Animation rigs (ms) | Animation speed-up | Combined total (ms) | Total speed-up |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 1 | 270.76 | 1.00× | 567.16 | 1.00× | 176.75 | 1.00× | 1014.66 | 1.00× |
| 2 | 246.55 | 1.10× | 312.68 | 1.81× | 99.03 | 1.78× | 658.26 | 1.54× |
| 4 | 214.03 | 1.27× | 182.10 | 3.11× | 52.95 | 3.34× | 449.08 | 2.26× |
| 8 | 238.79 | 1.13× | 114.60 | 4.95× | 32.35 | 5.46× | 385.73 | 2.63× |

These times are from before islands were solved in place. The [physics table](physics.md#replays-and-limits) has later ones. On this 272-body physics scene (~1.8 ms/tick single-threaded), many islands settle and sleep mid-run while serial bookkeeping (`BTreeMap` body snapshots, broadphase sorting, contact event diffs, and periodic JSON fingerprints) forms Amdahl's serial floor (~1.27× at 4 threads). Compute-heavy per-agent workloads scale strongly up to 8 threads (**4.95×** on NPC raycast/shadow perception and **5.46×** on full articulated rig/IK/FBIK evaluation), yielding **2.63×** overall speedup with zero digest divergence.

### Intra-tick determinism tests

```sh
./scripts/with-env cargo test --locked -p world --features compiler --lib parallel
./scripts/with-env cargo test --locked -p world --features compiler --lib physics::tests::joint_tests::every_joint_kind_ignores_the_contact_thread_count
./scripts/with-env cargo test --locked -p world --features compiler --lib physics::tests::ragdoll_tests::thread_count_never_changes_a_result
```
