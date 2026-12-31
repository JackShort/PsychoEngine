# Gameplay timing and spike investigation

Use `run.profile` to replay a committed run on the native host. It accepts the same arguments through Venom scripts, CLI and MCP. The read uses a private reconstruction and leaves the stored run, its cursor, future commands and checkpoints untouched. Use [live profiling](profiling.md) to observe a browser frame and GPU passes.

## Mark the work

Gameplay callbacks can name work, add counters, sample gauges and track small values. `f.span_begin(name)` opens a span and `f.span_end(name)` closes it. A span counts the steps between the two calls, so it is the same in every run. The script cannot read the clock, dropped count, recorder mode or buffer occupancy.

```venom
@derive(std.Json)
pub struct State {
    pub choice: u32 = 0
}

pub fn step(mut s: State, mut f: pe.Frame) {
    f.span_begin("sample")
    let count = if f.tick == 24u32 { 6000u32 } else { 2u32 }
    f.gauge("visits", count.to_f64(), "items")
    f.span_begin("burst")
    let hash = 0u32
    for i in 0u32..count { hash = (hash * 73u32 + i) % 100003u32 }
    f.track("checksum", hash.to_f64(), "code")
    f.span_end("burst")
    f.counter("buckets", 2.0, "bins")
    s.choice = hash % 4u32
    f.span_end("sample")
}
```

In `on_batch`, call `f.speak_for(all[i].owner)` before the marks of an individual row, and close each span before the next `speak_for`. Marks before the first `speak_for` belong to the group. The engine identifies the shared invocation once. Unmarked work inside a group remains a shared cost. Each module has a stable name and each individual binding uses `entity/binding`. Keep labels reusable across entities.

| Limit | Effect |
| --- | --- |
| 128 distinct module and marker-name pairs per recorder | Each pair retains its first kind and unit. Later changes drop the conflicting sample. |
| 256 callbacks per invocation, including begin and end | Oversized workloads keep executing subject to the normal gameplay budget. Excess telemetry is dropped. |
| 12 levels | A deeper begin and its enclosed markers are discarded together to preserve outer parentage. |
| 48 bytes per name, 24 per unit, 96 per string value | Use stable IDs for names. Values are numbers. They must be finite and within ±10¹⁸. |
| 4,096 telemetry records and 4,096 CPU ticks | Independent rolling histories can start on different ticks. Module distributions also keep up to 4,096 calls per module. |

`telemetry.dropped` counts rejected markers and unclosed spans. `expired` counts overwritten records. A missing parent can indicate an expired or rejected marker. Module roots use `id:0`. Resolve a child’s `parent` against `id` within the same `call`. Each call gets a fresh serial, even after a browser drain. The parent field and serial disambiguate identical timestamp readings.

## Separate transfer from execution

A script is compiled and reads the world in place, so the call of a module is one interval. `rows[].scriptMs` has its distribution, and `module.world` its samples in the selected ticks. The module's per-call telemetry has `costs` with `instructions`, `instructionBudget`, `commands` and `directRows`. A named span is the right way to isolate a part of a call. Pose gathering before the call is part of `cpu.frame`, and applying what the script asked for is `cpu.applyChanges`. The fields `vmTotals`, `hostMs`, `inputBytes`, `outputBytes` and `heapGrowthBytes` are `null`.

Do not add overlapping measures to estimate total tick time. Browser precision can put short intervals below a measurable increment.

## Find an expensive tick

```sh
pe --session "$SID" run.profile --run "$RUN" --spike span.world.burst \
  --radius 4 --trace true --pairs 8 --limit 512 > profile.json
python3 -c 'import json; r=json.load(open("profile.json")); print(r["selection"], r["metrics"]["cpu.script"], r["metrics"]["self.world.sample"], r["overhead"]["delta"])'
```

`RUN` is the `run` field of the `run.start` reply. Step the run past the ticks that you want to see first.

- `center` selects a retained tick. `spike` selects the highest individual numeric sample with the earliest tick breaking ties. Choose one. `radius` defaults to 12 ticks on each side and accepts 0 through 120. With no center or spike, a window request ends at the latest tick. `selection.clipped` reports an unavailable edge.
- With no window options, the original module summary and paged telemetry remain available. `window` reports the history capacity. `rows` always covers the whole replay, including lifetime totals and maximum. Percentiles and `windowMax` use the last 4,096 calls to that module.
- `samples` contains the selected raw CPU timings. `telemetry.rows` contains the selected module and script observations. `start` and `limit` page the marker data, up to 512 records. `telemetry.next` is the next start offset. Each request replays the run. Pin a numeric `center` to select the same ticks across pages. Timing samples come from separate executions.
- `owner` filters the selected script samples to `world`, `batch` or one `entity/binding`. Global CPU timings remain visible. In filtered traces, shared ancestors retained to draw a call tree have `contextOnly:true`. They do not enter that actor’s metric totals.
- `metrics` reports count, min, mean, nearest-rank p50/p95/p99, maximum, population variance, standard deviation, median absolute deviation and p95 of absolute successive differences. A single sample has no successive difference. Counters include `delta` over the selection. `tracked` contains the last value per track.
- `trace:true` adds a Chrome trace JSON object under `trace`. Write that object to a file for Perfetto. Event timestamps and durations are microseconds relative to the first selected tick. CPU and nested script lanes share a native monotonic clock. Trace requests above 4,096 events or 4 MiB fail with a narrower-window hint. The read does not write to the project.

```sh
pe --session "$SID" run.profile --run "$RUN" --center 24 --radius 4 --trace true \
  | python3 -c 'import json,sys; json.dump(json.load(sys.stdin)["trace"],sys.stdout)' > gameplay.trace.json
```

## Attribute costs

| Metric | Interpretation |
| --- | --- |
| `cpu.tick` | One committed fixed step including dispatch, synchronization, simulation and journal bookkeeping. The remaining CPU stages partition this time. |
| `cpu.levelLoad` | Transition dispatch, synchronization and preparation before the new step on a destination boundary. Work that completed asynchronously before this interval cannot be inferred from this wait. |
| `cpu.perception`, `cpu.frame`, `cpu.script` | Sensing, preparation of the shared view, then SDK dispatch including validation and application of the behavior command buffer. |
| `cpu.queries`, `cpu.navigation`, `cpu.physics`, `cpu.locomotion` | Deferred scene requests, route following, the physical step with pose writeback and contact events, then locomotion. Immediate `f.scene` calls run inside the caller’s script measurement. See [scene queries](scene-queries.md). |
| `module.traffic`, `selfModule.traffic` | The time of one call. Spans count steps, so nothing is subtracted for them and both numbers are equal. |
| `span.traffic.move`, `self.traffic.move` | The steps of a named region, and the same less directly nested spans. Avoid summing inclusive parent and child times. A literal dot in the module segment of a custom key is escaped as `%2E`. |
| `commands.traffic` | Proposed gameplay changes per call. |
| `instructions.traffic` | Steps per call. Its `max` against the module’s budget shows how close the largest call came to the limit. |
| `observer.telemetry.traffic` | Time in the telemetry callbacks. Argument conversion, post-call buffering and export are outside this number. |

A walking or formation simulation uses its own stages. Missing markers are omitted. `instructions` counts the steps that finished calls took, in the unit of `instructionBudget`, which is a reservation. The count includes the engine’s own part of a call and is the same in every run, so it compares two versions of a script without noise. It leaves out what the engine does for a script, such as a scene query. Without a clock and for a call that failed it is missing. Allocation counts are unavailable and reported as `null`.

The browser runtime exposes the same script hierarchy, inclusive and exclusive timings and owner labels when a development observer enables profiling. Use `runtime.window` with `raw:true` for a frame range and `runtime.trace` to retain a compressed timeline. Browser CPU timings use the player’s existing seven boundaries, so browser movement includes locomotion where the offline replay separates it. GPU time is a distinct clock. See [spatial cost buffers](visual-diagnostics.md) for per-pixel work and [profile comparison](profiling.md) for hardware, build and workload matching.

`vmMemory` measures the scripts at the committed cursor. `worldStateBytes` is the size of the world script's state, and `savedScriptBytes` that of everything the scripts keep in a snapshot. Code, shared runtime tables and allocator overhead are left out.

## Inspect a paused tick

A run that stopped at a failed tick adds `fault` to its profile as long as the same process holds it: an MCP server, a [daemon](daemon.md) or a script that steps the run and then profiles it. A later CLI command continues from the last committed tick, without the failure. The native host reconstructs the committed prefix, retries only the failed next tick in private, and verifies the same failure with unchanged state, event count and receipt count. The original session stays paused. The main profile excludes all discarded work.

`fault.tick` is the tick that failed, and `fault.message` names the module, script, callback, owner and the line of the script. A batch failure identifies the scheduled group without attributing it to the first entity. See [sandbox and replay checks](qualification.md) for budget exhaustion and rolled-back effects.

## Measure the observer

Request an even `pairs` count between 2 and 12. Each pair executes the same selected ticks with monitoring disabled (A) and full native observation enabled (B), alternating AB and BA order. The request is capped at 2,048 timed ticks across both arms and all pairs. Seeking to the prefix, setting the mode, checking digests and emitting the report occur outside the measured interval.

Each arm must agree on prefix and final state digests, effect events and input receipts. The authoritative digest includes seeded random streams. `overhead.rows` preserves raw timings. `overhead.delta` reports the signed instrumented-minus-plain milliseconds per tick over pairs. The observer operates on the complete step even with an owner filter. Both arms execute the same script including its marker calls. The comparison measures recording overhead, with normal scheduling noise. A negative difference is possible. This experiment cannot price browser scheduling, GPU readbacks or a change to the authored script.

## The check

The scripts of this check have since been removed. The authoring program starts in a new blank project. The native test queries the CLI and MCP, verifies parentage and exclusive time, exercises refusals, rewinds a cursor, and profiles the same route after reducing the artificial workload. It compares input and output digests and game events. The Wasm test drives two copies of the exported player, compares the enabled and disabled ledgers, recordings, events and receipts at every tick, and checks the live window and compressed Perfetto path.

One release run on macOS arm64 and CPU-only Chromium 147.0.7727.15 produced 49 matching states, 768 Wasm marks, 282 native trace events and 241 events in the live-format trace. Both numeric and elapsed-time spike selection located tick 24. The authored work at that tick went from 6,000 iterations to two. The named span measured 0.1683 ms then 0.0020 ms with the same authoritative outcome. Eight matched pairs over ticks 20–28 measured medians of 0.1892 ms/tick in ordinary play and 0.2710 ms/tick with full native recording. The signed differences had a median of +0.0799 ms/tick and a median absolute deviation of 0.0156 ms/tick. One pair was negative. These are single-machine diagnostic observations under uncontrolled host load. No device qualification or statistical significance follows from them.

The check also provoked invalid state on the first tick, a denied Transform write at tick 49 and a 50,000-step work-limit failure at tick 49. Each attempt reproduced privately with its earlier committed state unchanged. A test counted zero profiler heap walks in ordinary play and browser marker-only mode, and four in a full native profile with two invocations.

The optional report directory receives `checked.json` with executable and Wasm hashes and before/after results, `profile.json` with raw observations and paired timings, and `trace.json` for Perfetto.
