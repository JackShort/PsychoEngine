# Gameplay timing and spike investigation

Use `run.profile` to replay a committed run on the native host. It accepts the same arguments through Psychoscript, CLI and MCP. The read uses a private reconstruction and leaves the stored run, its cursor, future commands and checkpoints untouched. Use [live profiling](profiling.md) to observe a browser frame and GPU passes.

## Mark the work

Gameplay callbacks can name work, add counters, sample gauges and track small values. `span` returns its callback result and closes in a `finally` block. The other three methods return `undefined`. The callbacks cannot read the clock, dropped count, recorder mode or buffer occupancy.

```js
function step(f) {
  f.state.choice = f.span("sample", () => {
    const count = f.tick === 24 ? 6000 : 2
    f.gauge("visits", count, "items")
    f.span("burst", () => {
      let hash = 0
      for (let i = 0; i < count; i++) hash = (hash * 73 + i) % 100003
      f.track("checksum", hash, "code")
    })
    f.counter("buckets", 2, "bins")
    return f.draw("observations")
  })
  return {}
}
return {step}
```

In `onBatch(c, rows)`, use `c.span` for group work and `row.span` for an individual row. The engine identifies the shared invocation once. Unmarked work inside a group remains a shared cost. Each module has a stable name and each individual binding uses `entity/binding`. Keep labels reusable across entities.

| Limit | Effect |
| --- | --- |
| 128 distinct module and marker-name pairs per recorder | Each pair retains its first kind and unit. Later changes drop the conflicting sample. |
| 256 callbacks per invocation, including begin and end | Oversized workloads keep executing subject to the normal gameplay budget. Excess telemetry is dropped. |
| 12 levels | A deeper begin and its enclosed markers are discarded together to preserve outer parentage. |
| 48 bytes per name, 24 per unit, 96 per string value | Use stable IDs for names. Numeric values must be finite and within ±10¹⁸. Tracks can also store strings and booleans. |
| 4,096 telemetry records and 4,096 CPU ticks | Independent rolling histories can start on different ticks. Module distributions also keep up to 4,096 calls per module. |

`telemetry.dropped` counts rejected markers and unclosed spans. `expired` counts overwritten records. A missing parent can indicate an expired or rejected marker. Module roots use `id:0`. Resolve a child’s `parent` against `id` within the same `call`. Each call gets a fresh serial, even after a browser drain. The parent field and serial disambiguate identical timestamp readings.

## Separate transfer from execution

With timing enabled, `rows[].vmTotals` on a native replay sums each module's VM costs. The module's per-call telemetry has `costs.vm`. `enterMs` opens a live session, `marshalMs` transfers input, `invokeMs` covers the SDK wrapper, gameplay handler and synchronous host calls, `detachMs` extracts the reply, and `leaveMs` returns the session. A named `span` is the right way to isolate an individual gameplay callback inside `invokeMs`. Use `vm.world.marshalMs` or `vm.world.invokeMs` in a spike query.

`hostPrepareMs` covers final view assembly, input size accounting and any pre-call heap measurement. Earlier pose gathering is part of `cpu.frame`. `dispatchMs` includes the timed VM phases and observer overhead. The browser records boundary timings without walking the heap. Do not add overlapping measures to estimate total tick time. Browser precision can put short intervals below a measurable increment.

## Find an expensive tick

```js
const report = await call("run.profile", {
  run: ctx.input.run,
  spike: "span.world.burst",
  radius: 4,
  trace: true,
  pairs: 8,
  limit: 512
})
return {
  selection: report.selection,
  phase: report.metrics["cpu.script"],
  self: report.metrics["self.world.sample"],
  overhead: report.overhead.delta
}
```

- `center` selects a retained tick. `spike` selects the highest individual numeric sample with the earliest tick breaking ties. Choose one. `radius` defaults to 12 ticks on each side and accepts 0 through 120. With no center or spike, a window request ends at the latest tick. `selection.clipped` reports an unavailable edge.
- With no window options, the original module summary and paged telemetry remain available. `window` reports the history capacity. `rows` always covers the whole replay, including lifetime totals and maximum. Percentiles and `windowMax` use the last 4,096 calls to that module.
- `samples` contains the selected raw CPU timings. `telemetry.rows` contains the selected module and script observations. `start` and `limit` page the marker data, up to 512 records. `telemetry.next` is the next start offset. Each request replays the run. Pin a numeric `center` to select the same ticks across pages. Timing samples come from separate executions.
- `owner` filters the selected script samples to `world`, `batch` or one `entity/binding`. Global CPU timings remain visible. In filtered traces, shared ancestors retained to draw a call tree have `contextOnly:true`. They do not enter that actor’s metric totals.
- `metrics` reports count, min, mean, nearest-rank p50/p95/p99, maximum, population variance, standard deviation, median absolute deviation and p95 of absolute successive differences. A single sample has no successive difference. Counters include `delta` over the selection. `tracked` contains the last value per track.
- `trace:true` adds a Chrome trace JSON object under `trace`. Write that object to a file for Perfetto. Event timestamps and durations are microseconds relative to the first selected tick. CPU and nested script lanes share a native monotonic clock. Trace requests above 4,096 events or 4 MiB fail with a narrower-window hint. The read does not write to the project.

```sh
engine run.profile '{"session":"<session>","run":"<run>","center":24,"radius":4,"trace":true}' \
  | python3 -c 'import json,sys; json.dump(json.load(sys.stdin)["trace"],sys.stdout)' > gameplay.trace.json
```

## Attribute costs

| Metric | Interpretation |
| --- | --- |
| `cpu.tick` | One committed fixed step including dispatch, synchronization, simulation and journal bookkeeping. The remaining CPU stages partition this time. |
| `cpu.levelLoad` | Transition dispatch, synchronization and preparation before the new step on a destination boundary. Work that completed asynchronously before this interval cannot be inferred from this wait. |
| `cpu.perception`, `cpu.frame`, `cpu.script` | Sensing, preparation of the shared view, then SDK dispatch including validation and application of the behavior command buffer. |
| `cpu.queries`, `cpu.navigation`, `cpu.physics`, `cpu.locomotion` | Deferred scene requests, route following, the physical step with pose writeback and contact events, then locomotion. Immediate `c.scene` calls run inside the caller’s script measurement. See [scene queries](scene-queries.md). |
| `module.traffic`, `selfModule.traffic` | One VM invocation including marshalling, then the same duration less direct child spans. The module row’s `costs.dispatchMs` includes surrounding host scene-query setup and metric collection. |
| `span.traffic.move`, `self.traffic.move` | A named region and its duration less directly nested spans. Avoid summing inclusive parent and child times. A literal dot in the module segment of a custom key is escaped as `%2E`. |
| `host.traffic` | Frozen per-invocation frame building, transfer-size validation and pre-call retained-memory reading. |
| `input.traffic`, `output.traffic`, `heapGrowth.traffic` | Serialized JSON byte counts and positive retained VM heap growth. These are proxies for data movement and retention. |
| `visits.traffic`, `matches.traffic`, `commands.traffic` | Candidate visits, query matches and proposed gameplay changes per call. The marker’s `costs.scene` has immediate physical-query work. |
| `instructions.traffic` | Steps per call. Its `max` against the module’s budget shows how close the largest call came to the limit. |
| `observer.telemetry.traffic` | Time in the telemetry callbacks. VM argument conversion, post-call buffering and export are outside this number. |

A walking or formation simulation uses its own stages. Missing markers are omitted. `instructions` counts the steps that finished calls took, in the unit of `instructionBudget`, which is a reservation. The count includes the engine’s own part of a call and is the same in every run, so it compares two versions of a script without noise. It leaves out what the engine does for a script, such as a scene query. Without a clock and for a call that failed it is missing. Allocation counts are unavailable and reported as `null`, and `heapGrowthBytes` excludes bytes reclaimed before measurement.

The browser runtime exposes the same script hierarchy, inclusive and exclusive timings and owner labels when a development observer enables profiling. Use `runtime.window` with `raw:true` for a frame range and `runtime.trace` to retain a compressed timeline. Browser CPU timings use the player’s existing seven boundaries, so browser movement includes locomotion where the offline replay separates it. GPU time is a distinct clock. See [spatial cost buffers](visual-diagnostics.md) for per-pixel work and [profile comparison](profiling.md) for hardware, build and workload matching.

`vmMemory` samples the VM at the committed cursor. `allocated` estimates backing capacity across heap chunks, payloads, prototypes, interned strings, VM tables and host data. `retained` uses the VM’s reachable-heap model. These overlap and both are shared. A module marker also records the retained readings immediately before and after its dispatch. The engine skips both heap walks during ordinary play and browser marker-only observation.

## Inspect a paused tick

A paused run adds `fault` to its profile. The native host reconstructs the committed prefix, retries only the failed next tick in private, and verifies the same failure with unchanged state, event count and receipt count. The original session stays paused. `fault.rows` contains the attempted invocation costs and rejected operation counts. The main profile excludes all discarded work.

`fault.rejection` identifies a handler, state validation or rejected command when the SDK has this context. For example, a denied write reports the owner, module, script, zero-based command index, operation, target and component key. A batch failure identifies the scheduled group without attributing it to the first entity. Other failures retain the original diagnostic in `fault.message`. See [sandbox and replay checks](qualification.md) for budget exhaustion and rolled-back effects.

## Measure the observer

Request an even `pairs` count between 2 and 12. Each pair executes the same selected ticks with monitoring disabled (A) and full native observation enabled (B), alternating AB and BA order. The request is capped at 2,048 timed ticks across both arms and all pairs. Seeking to the prefix, setting the mode, checking digests and emitting the report occur outside the measured interval.

Each arm must agree on prefix and final state digests, effect events and input receipts. The authoritative digest includes seeded random streams. `overhead.rows` preserves raw timings. `overhead.delta` reports the signed instrumented-minus-plain milliseconds per tick over pairs. The observer operates on the complete step even with an owner filter. Both arms execute the same script including its marker calls. The comparison measures recording overhead, with normal scheduling noise. A negative difference is possible. This experiment cannot price browser scheduling, GPU readbacks or a change to the authored script.

## The check

The scripts of this check have since been removed. The authoring program starts in a new blank project. The native test queries the CLI and MCP, verifies parentage and exclusive time, exercises refusals, rewinds a cursor, and profiles the same route after reducing the artificial workload. It compares input and output digests and game events. The Wasm test drives two copies of the exported player, compares the enabled and disabled ledgers, recordings, events and receipts at every tick, and checks the live window and compressed Perfetto path.

One release run on macOS arm64 and CPU-only Chromium 147.0.7727.15 produced 49 matching states, 768 Wasm marks, 282 native trace events and 241 events in the live-format trace. Both numeric and elapsed-time spike selection located tick 24. The authored work at that tick went from 6,000 iterations to two. The named span measured 0.1683 ms then 0.0020 ms with the same authoritative outcome. Eight matched pairs over ticks 20–28 measured medians of 0.1892 ms/tick in ordinary play and 0.2710 ms/tick with full native recording. The signed differences had a median of +0.0799 ms/tick and a median absolute deviation of 0.0156 ms/tick. One pair was negative. These are single-machine diagnostic observations under uncontrolled host load. No device qualification or statistical significance follows from them.

The check also provoked invalid state on the first tick, a denied Transform write at tick 49 and a 50,000-step work-limit failure at tick 49. Each attempt reproduced privately with its earlier committed state unchanged. A [Rust test](../crates/world/src/sdk/instrumentation_tests.rs) counted zero profiler heap walks in ordinary play and browser marker-only mode, and four in a full native profile with two invocations.

The optional report directory receives `checked.json` with executable and Wasm hashes and before/after results, `profile.json` with raw observations and paired timings, and `trace.json` for Perfetto.
