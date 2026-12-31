# Gameplay isolation and replay checks

## Scripted sessions

Blank projects have a limit of 2,147,483,647 ticks. Set `game.tickLimit` when the design requires a shorter session. For example, 216,000 ticks allow one hour at 60 Hz. For a long session, use consecutive `run.step` calls with the preceding committed tick as `expectedTick`.

For large worlds with many changing actors, set `"cacheSeeks": false` in `game.json` to skip periodic in-memory copies of the world during play. By default the engine keeps a set of checkpoints starting at tick 120 so backwards seeks can skip work. Turning the cache off can save memory and smooth frame times at the cost of slower backwards seeks. Inputs, save states, replay identity and checks stay the same. Seeking can still use a restored state or replay from the start.

A run is stored as its inputs. A call that has to open the game's world replays the run from tick zero, which takes seconds in a large game or after many ticks. The calls after it find the world open: `pe mcp`, `pe daemon` and `script.run` keep it in memory, and a [process that stays](daemon.md#a-process-that-stays) keeps it for single commands. A call opens the world each time on a run that was started from a `build` or has a live patch or an intervention. Step far in one call there. `script` in the answer counts the work of that one call.

## Run the developer proof

A script that fails takes its whole tick back. To see it, put this `game` script and an actor `probe` into a blank project:

```venom
@derive(std.Json)
pub struct State { pub n: u64 = 0u64 }

pub fn step(mut s: State, mut f: pe.Frame) {
    s.n += 1u64
    if f.tick == 9u32 {
        f.set_visible("probe", false)
        let sum: u64 = 0u64
        for i in 0u64..900000000u64 { sum = sum.wrapping_add(i) ^ s.n }
        s.n = sum
    }
}
```

Start a run with `run.start` and step 8 ticks. They succeed. Then try tick 9, with the run's ID in `RUN`:

```sh
./pe --session "$SID" run.step --run "$RUN" --expected-tick 8 --ticks 4 --key too-long
```

The script changes an actor and then works longer than its budget allows. The answer has `tick` 8, the digest of tick 8 and an `error` that names the module, script, function, owner, budget, cause and line. `failure.lastValidTick` is 8 as well. `play.actors` still shows `probe` as visible. Another try with a fresh key reports the same fault. For a multi-row callback the error labels the first scheduled owner.

These tests compare states, effects and replays after a failure and after a restore, and check that a script cannot use unsafe code or reach the file system:

```sh
./scripts/with-env venom test --release packages/engine/src/game_scripts_tests.blood -k rollback
./scripts/with-env venom test --release packages/world/src/actor_changes_tests.blood -k "simulation budget"
./scripts/with-env venom test --release packages/pe-script/src/pe_script_fault_tests.blood
./scripts/with-env venom test --release packages/pe-script/src/pe_script_tests.blood -k confinement
```

For a paused project, [gameplay instrumentation](instrumentation.md#inspect-a-paused-tick) separates the failed attempt from costs through the last committed tick. It can also identify a denied write, its binding and command index, and the retained VM memory estimate.

## Cross-target gates G2 and G3

This is the record of a measurement from 16 December 2026. Its reference game, native reference and timed workload left the engine with the old battle mode, so the commands below no longer run.

Run from the engine directory. Use a matching ordinary player, host and verification build. `APP` points to the directory containing the sealed reference game's `world.json` and `orders.venom`. Set a new `QUALIFICATION_DIR` under `target` to retain earlier results.

```sh
export QUALIFICATION_DIR=target/qualification-g23
export APP=examples/four-banners/dist/3f3a5f00476e38e12712/app-3f3a5f00476e38e12712
scripts/build.sh
scripts/wasm.sh web --verification
cargo run --locked --release -p world --features compiler,verification --example qualify -- "$APP"
```

The browser harness uses the local Chromium and Playwright environment. Set `CLIENT` and `VERIFICATION` to alternate subdirectories of `target` and `ENGINE` to a different matching host if needed. The normal run prepares the blank project afresh. For a deliberate replay of previously prepared inputs, `QUALIFICATION_PREPARED=1` reuses that project's three test files and verifies the recorded hashes. No verification-only API is present in the ordinary player.

* The native reference (`qualify.rs`) compares the independent Rust order policy with native Rust-hosted Psychoscript. Both see the same game, inputs and state checks. The fixture runs for 10,000 ticks with point cost 120 and contact stress interval 1,200 to keep all sides active. The player content remains unchanged.
* Browser test checks each digest, the event log, order receipts, full terminal state and recording using the normal Wasm player. Both harnesses repeat the full route and replay every state from ticks 241, 3,003 and 7,465. Retrying the held input reproduces tick 776. Changing that order leaves all earlier digests intact and changes tick 776.
* Both runtime targets compile or load fault fixtures with the same policy as the reference through tick 775. The script mutates its detached argument and proposed verdict, then throws or exceeds the actual 100,000-step limit on tick 776. Retrying, seeking and restoring must preserve orders, morale, the input suffix, state and effects. Direct Rust separately checks a rejected policy call.
* A browser worker publishes only the prefix through tick 775. After receiving the suffix, a test progress message proves it executed tick 776 privately. The harness terminates it and gives another worker the last published save plus 38 inputs. The replacement must reproduce the entire terminal ledger. This deliberately tests interrupted publication and recovery. It does not measure a production watchdog timeout.
* The independent blank-project run verifies the same two failure modes inside a behavior in the exported player. It compares the entire Wasm ledger and checks all 17 state digests against the native receipts.

`native.json` retains the native tick samples, input hash, checkpoints, failure records, effects, every baseline digest and native order-call samples. `checked.json` retains browser timing samples, cross-target results, player hashes, device and runtime identifiers, worker recovery and the complete timing matrix. `gameplay/native.json` contains the fresh project's native results. A failed browser run writes `last-failure.json`. Keep distinct output directories for independent measurements.

## Measured sample

On 2026-12-16, Chromium 147.0.7727.15 on an Apple M2 Max, arm64 Darwin 27.2, passed the route with seed 41, 200 roster members, 594 events and 42 order receipts. Native Rust, hosted Psychoscript and browser Wasm agreed on all 10,001 baseline states and the 29,295 additional replay states. The final digest was `c029ad40ba0504f944430f475c8a94742a49862fdc18693c97615968b3f991db`. The tested player SHA-256 was `9cebe6f8cbbd97ec147713d7ff6761c13b14700ca31a80b0bb5982ea900a5a55`. The SDK test recovered `5673eb0cc7f9e38ed8111fe9fc5f47f658555628b73b6e9c399b2a8d499c5b75`.

The table gives **p95 milliseconds per complete workload**, with individual calls followed by a single batched call. The timed workload used one deterministic order intent per actor and validates every verdict against the independent Rust contract. It measures the policy boundary including marshalling and collection. It excludes world simulation, rendering, actor queries and VM startup.

| Actors | Direct Rust | Hosted Psychoscript | Browser Wasm Psychoscript |
| ---: | ---: | ---: | ---: |
| 1 | 0.000035 / 0.000044 | 0.001736 / 0.001757 | 0.003660 / 0.002835 |
| 100 | 0.004696 / 0.001863 | 0.173096 / 0.111029 | 0.283000 / 0.154500 |
| 200 | 0.007850 / 0.004142 | 0.355300 / 0.226675 | 0.486000 / 0.294000 |
| 1,000 | 0.040334 / 0.016917 | 1.849375 / 1.175417 | 2.365000 / 1.510000 |

Each row and mode has one warm-up and 21 raw samples. Tiny calls may fit within one timer interval, so each sample covers exactly 1,000 decisions. Divide the measured duration by 1,000, 10, 5 or 1 repetitions respectively. The result is a per-workload block average. The percentiles summarize these averages. The harness verifies invocation and decision counts and rejects a missing, zero or non-finite timing. One actor uses one call in either mode.

The reference route's separate simulation tick p95 values were 0.089 ms for direct Rust, 0.087 ms for hosted Psychoscript and 0.120 ms for Wasm. The browser used a cross-origin isolated clock and CPU-only execution. Other work on the machine, power and thermal conditions were uncontrolled. These figures do not establish a graphics performance tier or the cost of a thousand independent SDK behavior bindings.
