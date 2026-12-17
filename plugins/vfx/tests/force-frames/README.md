# Check force frames in a moving effect

An effect may select the coordinate frame for each `gravity`, `attract`, `repel`, `orbit` or `vortex` update. See [Move a force with its source](../../README.md#move-a-force-with-its-source). The [preview](../../examples/force-frames.psy) maps named modules to the instance frame without editing the installed portal. Its default leaves gravity pinned to world coordinates. The same source is available from `describe({topic:"motion"})`.

The comparison uses five games on one SDK. The first four play the same seeded portal on two distinct carriers. The right carrier later lifts and rotates. Both use emitter-local motion. Their update modules use one of these choices.

| Directory | Release | Frame |
| --- | --- | --- |
| previous | 0.11.0 | Omitted |
| default | 0.12.0 | Omitted |
| world | 0.12.0 | Explicit world |
| instance | 0.12.0 | Explicit instance for angular and radial updates |

[The reference](owners.py) rotates the left sample by the carrier's independently specified yaw. It compares that result to the right sample relative to its moving center. A world orbit about the original coordinate origin should diverge. An instance orbit should track both centers.

[The fifth game](animated.py) synthesizes an animated model. Two anchors follow a socket and a weighted vertex. In each case a marker follows the local X axis and another particle stays in world space. The latter runs five instance updates plus a separate world-gravity update in one emitter. The test uses the observed marker and pose to predict the next velocity and position with an independent vector calculation. It measures seven consecutive tick pairs per anchor. A snapshot at tick 14 must restore the exact tick-81 history.

## Reproduce from a source checkout

Use a reviewed local SDK with its web player and test dependencies, Rust with the wasm32 target, a WebGPU-capable Chromium, and the extracted 0.11.0 release. The fixture assumes the engine test environment supplies `CHROMIUM`, the browser harness dependencies and `NODE_LIB` or a resolvable `pngjs`. Run from the engine root. Set `VFX_SDK` and `VFX_PREVIOUS` to absolute paths. The SHA below identifies SDK 221.

```sh
set -eu
: "${VFX_SDK:?Provide the local SDK root}"
: "${VFX_PREVIOUS:?Provide the extracted VFX 0.11.0 package}"
export VFX_SDK_SHA256=f962290739bb4f3fd670ea6a7d94e8fbf3a0dcdd445a67ea612116122100c6d9
export ENGINE_HOME="$VFX_SDK" ENGINE="$VFX_SDK/bin/pe"
export PYTHONPATH="$VFX_SDK/scripts:$VFX_SDK/tests"
export CARGO_BUILD_JOBS=1
out="$PWD/target/frames-check"
test ! -e "$out"
mkdir -p "$out"
export ENGINE_STATE="$out/state"
testdir="$PWD/plugins/vfx/tests/force-frames"
package="$out/package"
suite="$out/games"
python3 -B plugins/vfx/build.py --out "$package"
cargo test --locked --manifest-path plugins/vfx/cook/Cargo.toml --lib -- --test-threads=1
python3 -B "$testdir/owners.py" "$VFX_PREVIOUS" "$suite/previous" default
for name in default world instance
do
  python3 -B "$testdir/owners.py" "$package" "$suite/$name" "$name"
done
python3 -B "$testdir/animated.py" "$package" "$suite/animated"
python3 -B "$testdir/contract.py" "$VFX_PREVIOUS" "$package" "$suite" "$out/public"
node "$testdir/play.mjs" "$suite" standard
node "$testdir/play.mjs" "$suite" compact
```

[Public checks](contract.py) compare CLI, MCP and Psychoscript discovery, execute the preview, and reject invalid fields. The project check updates an existing input-required game through a reviewed recook. A rollback using a document with new fields must be rejected by the earlier cooker. It then restores the original document before rolling back. Running revisions are monitored through all changes.

[The WebGPU check](play.mjs) opens each real export with the SDK harness. It reads the submitted particle buffer, compares the selected positions and velocities with the public queries, and hashes all used 64-byte rows. The query observed in the gameplay script at tick `n+1` describes the committed state at tick `n`. Both that observation and the exact simulation digest must agree with the native run. Captures include an earlier checkpoint restored and advanced again. Images in each `captures-*` directory have their hashes and pixel differences in `result.json`. A changed pixel has at least one RGB channel differing by eight or more levels on a scale of 0–255.

The execution test separates a 2,048-particle pool without update modules from 512-particle bursts with orbit and gravity. A third test checks 816 unframed particles close to the existing 4M fuel limit. The 1,024 and 2,048 orbit-plus-gravity probes exercise that limit on both releases. They are expected to exceed the budget. A larger pool cannot guarantee that every combination of modules fits the simulation budget. Fuel is a Wasm execution count and gives no measurement of latency or frame rate.

The synthetic tests establish the selected transforms, query agreement and compatibility of these sources on the pinned host. The analytic particle sampler requires motion independent of a changing pose. For a framed force, inspect a committed `particle` row in a running game instead.
