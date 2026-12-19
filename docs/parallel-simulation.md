# Parallel headless simulation

`run.sweep` runs many variants of one stored run across CPU cores and measures each with the probes of `run.measure`. A variant changes the seed, adds interventions, adds inputs, or any mix of the three. The stored run is only read. Reports are the same for 1 worker and for 16, and each variant reports what the single-run commands report for the same changes.

Use it to compare counterfactuals at one point of a run, to scan seeds, or to tune a parameter over a grid. Use [`run.profile`](instrumentation.md) for timing and [`render.sweep`](authoring-tools.md) for pictures.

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
| `variants` | required | 1 to 256 variant objects, described below. |
| `probes` | required | What to read at each sampled tick. |
| `tick` | the run's current tick | Fork tick of each variant. At most the run's recorded tick. |
| `ticks` | 0 | Ticks to advance after the fork, 0 to 36000. |
| `from` | each variant's fork tick | First sampled tick. It may precede the fork. |
| `every` | 1 | Sample cadence in ticks. |
| `keepInputs` | false | Keep the stored run's commands after the fork tick. |
| `workers` | one per core | Worker threads, 1 to 16. |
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
| Variants per sweep | 256 |
| Variants per persisting sweep | 32 less the session's active runs |
| Worker threads | 16, at most one per variant |
| Finished variants waiting for the collector | one per worker |
| Simulated ticks per inline sweep | 144000 |
| Simulated ticks per sweep | 9216000, which is 256 variants at the 36000 tick limit |
| Inputs per variant | 2048 |
| Interventions per variant | 32, and 128 with those inherited from the base run |
| Samples per variant | 300000 across all probes |
| Events and receipts per variant | 250000 |
| Report per variant | 16 KiB, or 3 MiB divided by the variant count if that is less |
| Stored ledger per persisted variant | 4 MiB |
| Request | 1 MiB |
| Estimated memory of live runs | 2 GiB |

A worker holds one run at a time. Its size is estimated as 52 copies of the serialized state, for the checkpoint cache, plus the ledger, and reported as `execution.workerBytes`. The worker count is lowered until that estimate times the count fits the memory limit. One worker always runs.

## Threads and panics

A run holds a script session and cannot move between threads, so no run is ever shared. The calling thread reads the ledger and every program it names from the journal, checks the plan against the rebuilt base run, and hands plain data to scoped worker threads. All threading is in the `engine` crate. The `world` crate has none.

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

The Rust tests run a queued sweep on a thread inside the test process. The [command-line check](../tests/sweep.py) drives a built `engine` binary instead, so a queued sweep runs in the detached worker process that a real client gets. It compares one and four workers, rebuilds one variant with the single-run commands, waits for a queued and persisted sweep, measures each stored variant again with `run.measure`, and cancels a sweep that was queued because of its size. It needs `cargo build --locked -p engine` first.

```sh
./scripts/with-env cargo test --locked -p engine --lib runner::
./scripts/with-env cargo test --locked -p world --lib
./scripts/with-env python3 tests/sweep.py --engine target/debug/engine
./scripts/with-env cargo test --locked --workspace --no-fail-fast
```
