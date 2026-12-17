# PsychoEngine development kit 223

[657 verified files](receipt.json) · [Actor snapshots](actors.json) · [Crossing](crossing.json) · [Component arrays](prefix.json)

## One actor can drive an entire formation

An agent can now ask for `{ids:["pawn000"], fields:["translation"], components:[]}` in `game.play.sdk.actorView`. The world script reads one position and writes all 240 actors by known ID. Omit `ids` to keep the existing snapshot. [Actor view rules](../../sdk.md#choose-the-world-actor-view) cover inactive slots and separate behavior reads.

Native Rust and the exported WebAssembly player under Node 24.24.0 agreed on gameplay digests and byte counts in six independent builds. Each row below compares 48 ticks on 240 receiving actors. Each pair ended with identical positions and gameplay digests.

| Inputs to the same world script | Original bytes | Selected bytes |
|---|---:|---:|
| Stationary actors, full snapshot to no actors | 6,371,328 | 29,424 |
| All actors move, full snapshot to all positions | 6,439,368 | 1,612,452 |
| All actors move, all positions to the leader only | 1,612,452 | 36,003 |

The second check used a staged Destruction 0.14.0 project. The only change was `ids:["courier"]`. All 28 checked states through tick 510 agreed in the two exports and their native runs. The input fell from 2,096,936 to 1,443,748 bytes. Both issued 19 commands and 985 scene calls, including 449 routes. Output was 411,897 bytes each.

Six alternating rounds measured 3,060 uninstrumented WebAssembly ticks per build on a shared machine. The median changed from 0.688 to 0.666 ms and p95 went from 1.086 to 1.271 ms. The evidence supports a smaller input. It does not establish a consistent speed improvement or a browser frame rate.

## Writing a variable number of rows

The [prefix setter](../../simulation-extensions.md#write-active-rows-and-clear-the-tail) copies active rows and clears the rest to valid zero values. It retains the ownership, write count and transaction rules of an ordinary write. An 18-contact write to 336 three-vector slots copied 216 bytes and filled 3,816 bytes locally. The total host exchange was 260 bytes including the other 44 bytes in the hook. A full write used 4,076. The short version used 955 fuel versus 953 for the full write.

Across eight sample counts from zero through 336, transfer was 5,164 versus 32,608 bytes. The two builds restored from tick 5 and finished at tick 64 with the same state. Each matched all 65 native and WebAssembly states. The fixture checked public Rust guest declarations over MCP and compiled both C and C++ header examples.

## Installed packages and delivery

The [local registry](registry.json) gained VFX 0.12.0 while retaining the 21 earlier records. The checks covered 81 package tests, 15 examples, 14 individual targets and four combinations. Each target and combination matched its native state and restored its exported WebAssembly state. No packages were uploaded. See [moving forces](../sdk221/vfx-frames.json) and [v7 delivery](../../startup.md) for separate checks.

## Repeat the two public fixtures

Use the matching source tree, a verified kit, the guest Rust target and Node. The single-project results use Node to run the actual exported player. They do not include WebGPU timings.

```sh
export ENGINE="$ENGINE_HOME/pe"
export TRACE="$ENGINE_HOME/target/debug/examples/trace"
python3 -B tests/component-prefix.py --engine "$ENGINE" --trace "$TRACE"
python3 -B tests/actor-views.py --engine "$ENGINE" --trace "$TRACE" \
  --client "$ENGINE_HOME/target/client" --out target/actor-view-check.json
```
## Startup

[Six cold starts](startup.md) checked three host configurations on both profiles. Charged startup sizes ranged from 5,581,077 to 5,877,617 bytes. The identity host still lets the application fetch precompressed copies by their own filenames. Its HTTP server does not apply compression. No browser downloaded the same startup item twice. Standard missed separate short-window frame checks in two of the runs. The [measurement record](startup.json) includes those results and the earlier wire-format control.
