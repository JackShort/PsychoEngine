# Parallel headless simulation

`run.sweep` runs many variants of one stored run across CPU cores and measures each with the probes of `run.measure`. A variant changes the seed, adds interventions, adds inputs, or any mix of the three. The stored run is only read. Reports are the same for 1 worker and for 16, and each variant reports what the single-run commands report for the same changes.

Use it to compare counterfactuals at one point of a run, to scan seeds, or to tune a parameter over a grid. Use [`run.profile`](instrumentation.md) for timing and [`render.sweep`](visual-diagnostics.md#compare-the-tiles-of-a-sweep) for pictures.

## Run a sweep

```sh
pe --session "$SID" run.sweep --run "$RUN" --ticks 600 --every 6 --key gravity \
  --probes '[
    {"name":"height","entity":"crate","field":"/translation/1","test":"lt","value":0.5},
    {"name":"score","field":"/state/score"}]' \
  --variants '[
    {"name":"stock"},
    {"name":"moon","interventions":[{"changes":{"gravity":[0,-1.62,0]}}]},
    {"name":"late","interventions":[{"tick":900,"changes":{"gravity":[0,-20,0]}}]},
    {"name":"jump","inputs":[{"id":"jump","action":"input","input":{"jump":1}}]},
    {"name":"seed 7","seed":7,"tick":0,"ticks":1200}]'
```

`RUN` is the `run` that `run.start` returned. In the result each entry of `variants` has a `status` and a `summary`, for example `summary.height.firstMatchTick`.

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

Call `job.wait` with that `id` as `job`. Its `result` is the report above with `mode: "job"`. `job.status` shows `progress.completed` and `progress.total` while the job runs. `job.cancel` or closing the session stops the workers within a quarter second and publishes nothing, including no persisted runs. An actor has two job slots, shared with builds, renders and scripts.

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

A run holds a script session and cannot move between threads, so no run is ever shared. The calling thread reads the ledger and every program it names from the journal, checks the plan against the rebuilt base run, and hands plain data to scoped worker threads. Sweep-level threading lives in [run_sweep.blood](../packages/engine/src/run_sweep.blood), while intra-tick parallelism lives in the `world` package and the plugins (see [Intra-tick world parallelism](#intra-tick-world-parallelism) below). Both use the same thread pool, and a parallel call inside a worker runs on that worker alone, so concurrent `run.sweep` workers never oversubscribe the machine.

Script errors, rejected interventions and invariant failures are ordinary results of that variant, and the rest continue.

## Measuring one run

`run.measure` was also made faster, within what is sound. It used to rebuild the run from its ledger, which replays every tick to verify the recording, and then seek back and replay the measured window again. It now reads the probes during the verifying replay. A measurement over the whole run costs one replay, not two. Results are identical, and the samples count only after the recording has verified.

One run is not split across threads. Each tick starts from the state the previous tick committed, the script session cannot leave its thread, and a ledger stores inputs, not intermediate states to start from. To use several cores, measure several variants with `run.sweep`.

## Benchmark

The measurement swept 24 seed variants and 24 intervention forks at each worker count, checked that every count gives the same reports, and timed one full-length `run.measure` against the earlier two-pass path.

Two optimized runs on a 12-core Apple silicon Mac gave the figures below. Four other sessions were compiling on the same machine at the time, with a load average between 13 and 30, so treat the scaling as a lower bound. The scene is the small test fixture: one script, four bodies, seven probes read every tick.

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

```sh
./scripts/with-env venom test --release packages/engine/src/core_ops_tests.blood
./scripts/with-env venom test --release targets/pe/src/job_worker_tests.blood
```

The first runs `run.sweep` and `run.measure` on a small game. The second runs a queued sweep in the detached worker process that a real client gets, and publishes its result once.

## Intra-tick world parallelism

In addition to multi-variant `run.sweep` parallelism in `engine`, the `world` package and some plugins parallelize independent read-only and disjoint-mutable work **within a single simulation tick** on native targets and in the browser player with threads while preserving **100% bit-identical digests, physics states, NPC facts/stats/traces, animation poses, and replay recordings** across `1, 2, 4, 8, ...` threads, native or WebAssembly (`wasm32`).

### Deterministic worker pool (`std.sync.SimPool`)

- **No extra packages:** the pool is part of Venom's standard library, `std.sync.SimPool`. Work is handed out with `par_chunks_mut`, which gives each piece its own slice to write, so two threads never write the same data.
- **Persistent bounded spin-before-park pool:** up to 16 threads, the caller among them, start on the first parallel call and are reused across 60 Hz ticks. A worker spins for a moment before it parks, so consecutive passes of one tick rarely need a system call and an idle pool uses 0% CPU. Work is handed out in about twelve pieces per thread, because the cores of one processor can differ several times in speed.
- **Re-entrancy:** a parallel call from inside a worker runs on that worker alone. This prevents self-deadlock and nested oversubscription.
- **Configuration & WebAssembly parity:**
  - The number of threads is the scoped override `SimPool.with_threads(n, f)`, which the tests use, else the process-wide `SimPool.set_threads(n)`, else the number of cores, from 1 to 16.
  - In the ordinary browser player the number is always 1, and the same code runs serially. In the [browser player with threads](live.md#optional-threaded-browser-player) the simulation has a crew of workers, and the number is that of the crew and itself.
  - Work-item thresholds gate every subsystem so small scenes pay zero synchronization overhead.

### Parallelized subsystems vs. serial boundaries

| Subsystem | Parallel phase (above a threshold, native and in the browser player with threads) | Serial phase & bit-parity guarantee |
| --- | --- | --- |
| **Physics ([packages/world/src/physics](../packages/world/src/physics))** | Contact patches of the candidate pairs (`solver_pairs.blood`), the pair search from 256 bodies (`broad.blood`), CCD (`ccd.blood`), **island solving** (`solver.blood`: small islands side by side, large ones by a graph colouring in `solver_large_island.blood`), and batched `MoveAndSlide` and `Wheel` sweeps (`walk.blood`, `wheel.blood`). | Pairs are sorted into canonical order. Static and kinematic bodies never merge islands, so islands do not depend on each other. Contacts and contact events are written in canonical order. |
| **NPC perception ([perception_sense.blood](../plugins/npc/src/perception_sense.blood))** | `NpcStorage.observe` checks range, cone, proximity, occlusion, exposure and atmosphere for each due agent. `NpcStorage.emit` evaluates sound attenuation and occlusion for each listener. | Views, probes, heard queues and `Stats` are committed in canonical group and agent order. |
| **NPC decisions (`policy_evaluate.blood`, `statetree_tick.blood`, `spots_score.blood` in [plugins/npc/src](../plugins/npc/src))** | Policies and state trees of the agents, and the scores of spots from 128 candidates. | The results are applied in the order of the agents. |
| **Walk meshes ([packages/pe-walk/src](../packages/pe-walk/src))** | Baking of floor columns and tiles (`bake_columns.blood`, `tiles_update.blood`) and batched path costs (`mesh_queries.blood`). | Steering of followers and their route searches run one after another. |
| **Animation ([clip_samples.blood](../packages/world/src/clip_samples.blood), [world_visual.blood](../packages/world/src/world_visual.blood))** | `ClipSamples.sample_batch` from 12 clips and `motion_match_batch` from 16 actors. | `sample_batch` assigns cache slots in canonical index order before the parallel part. |
| **Entities by archetype ([archetype_schedule.blood](../packages/world/src/archetype_schedule.blood))** | Systems of one wave that touch different columns, and the chunks of one system. | Waves run one after another. |
| **Gameplay modules** | None. | Modules run strictly one after another in canonical order, because state writes must commit atomically. |

### Intra-tick benchmark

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
./scripts/with-env venom test --release packages/world/src/world_tests.blood
./scripts/with-env venom test --release packages/world/src/physics_parity_tests.blood
./scripts/with-env venom test --release packages/world/src/physics_groups_tests.blood
./scripts/with-env venom test --release packages/world/src/clip_samples_tests.blood
```
