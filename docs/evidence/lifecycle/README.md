# Gameplay lifecycle verification

The [test](../../../tests/lifecycle.py) creates two empty projects. Each installs the
same [Psychoscript fixture](../../../tests/fixtures/lifecycle.psy) through `script.run`.
One selects `onTick` and the other selects `onBatch`. A shared pool gives each
reservation an observable ID. The test compares each state digest and the ordered
event records, including message destinations and generations.

## Verified result

The [local run](public.json) used a pinned debug CLI and the host 205 player.
Native Rust, Node Wasm and Chromium 147 agreed at all 11 checkpoints in both
projects. The ordered journal contained the same 79 events in native Rust and
Chromium. Chromium restored each of the ten earlier checkpoints, imported
the native recording and verified all eleven positions in reverse order.
Both negative cases rejected the tick without a state or journal change.

The standalone exports also accepted Enter and R. The serial run reported
generation 2 on frame 17 at tick 24 and the batched run on frame 15 at tick 22.
Both remained active for at least one full timer period after reuse. These
checks measure gameplay and input correctness. They provide no frame-rate
or visual-quality qualification.

## Reproduce

From the engine directory, point the test at a matching host and exported player.
The browser check uses the repository's Playwright harness and requires WebGPU.

```sh
python3 -B tests/lifecycle.py --engine target/debug/engine --client target/client --browser
```

Omit `--browser` to run native and Node Wasm checks. Omit both `--browser` and
`--client` for native checks only. Each run uses temporary projects and isolated
session storage. The test prints JSON after all assertions pass.

## What the fixture checks

* The first owner posts from its ordinary update while the next owner posts from
  spawn, start, timer, message, disable and enable callbacks. Tick 6 requires both
  update-only owners in a single batch.
* The creator copies provisional handles before sending a message and retiring a
  newborn. That generation never runs lifecycle callbacks. Its replacement gets
  the next generation and receives only its own ticket.
* A newly enabled binding retired immediately and one retired at its disable
  boundary each emit exactly one disable and one destroy event.
* The snapshots at ticks 1 and 8 preserve pending messages, a timer and future
  input. The collected mailbox cannot leave a timer for its replacement.
* Duplicate retirement and an attempt to retire a different owner's actor both
  leave the last committed state and events intact.
* The [browser test](../../../tests/lifecycle.mjs) replays the exported program
  through the public `Game` API and imports the native recording. A separate
  page starts the standalone export and presses R to recycle a mailbox through
  normal input. Frame numbers in that playback depend on browser scheduling.
