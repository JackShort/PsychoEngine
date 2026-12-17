# VFX qualification

**Local package 0.2.0 on Core 206, Apple Silicon, Chromium 147.** This run used the [sealed public SDK](../../docs/evidence/sdk206/README.md), an independently packaged cook and simulation guest, and two WebGPU profiles on the same Mac. All 50 recorded steps completed, including a Witchlight comparison. See the [checked results](../../docs/evidence/vfx206.json), [step times](../../../outputs/vfx/check206/steps.json), [file hashes](../../../outputs/vfx/check206/qualification-input.json) and [separate cache and atlas checks](../../docs/evidence/vfx-baking206.json).

- SDK manifest SHA-256 `2694b002c0424d1f629d746977a3993d5a5065a5f2c30f6ab1ec61c8207824e6`
- Package digest `e0e10c478f444927ec9206f3bf92e29ecc763d1395f9bdc42f7581d463a78e59`
- Waterfall build `33744ff0f388061de0f2` and portal build `1dbdc31373bd77ce4d61`

## What was verified

| Scenario | Observation |
|---|---|
| Discover and author | MCP listed 23 package methods. The installed examples generated a preset, repaired a private candidate and compared rendered images. A matching pair passed, an intentional tint change failed, and mismatched cameras were marked incomparable. The three live reads used the actual presented frame and committed tick. Frames 63, 179 and 322 showed 206, 195 and 307 live particles at committed ticks 55, 131 and 204. |
| Waterfall | [18 Standard views](../../../outputs/vfx/check206/falls.png). Two flow rates, three ages and three distances were repeated on both profiles at both capacities. Of 640 drops, 530 reached first contact before the cut. Delivery on the following step produced 1,584 child births with six pending. Restricting spray to 64 slots dropped 1,200 children. Restoring, draining and restarting restored the expected counts. Separate water tests used a moving surface and the built-in provider. |
| Portal | [Isolated layers](../../../outputs/vfx/check206/portal.png) and [six-second movie](../../../outputs/vfx/check206/iris.mp4). Narrow and wide variants changed 59,147 and 206,535 display pixels respectively on Standard. Mesh, sprite, ribbon, decal, light and distortion each changed the display. The disabled control changed none. These are thresholded RGB differences. |
| Receiving light | In the [waterfall test](../../../outputs/vfx/check206/lighting/lighting.json), an [amber source](../../../outputs/vfx/check206/lighting/standard/amber.png) changed 37,805 HDR pixels on Standard and 15,533 on Compact. The [occluded control](../../../outputs/vfx/check206/lighting/standard/occluded.png) changed zero above the threshold. Both restored frames matched their original PNGs. [Blue light](../../../outputs/vfx/check206/lighting/standard/blue.png) changed the color response. |
| Emitting light | The [native light test](../../../outputs/vfx/check206/lights/standard/native-light-proof.json) selected 16 of 18 active particles for the world with up to eight affecting each tile. [Switching them on](../../../outputs/vfx/check206/lights/standard/native.png) changed 216,546 display pixels against the [muted view](../../../outputs/vfx/check206/lights/standard/muted.png) on Standard and 219,641 on Compact. Both restored images matched exactly. A 2,048-particle burst reported 2,032 suppressed lights and used up to 3,909,867 of four million fuel units. |
| Custom module | The same cooling program ran through a CPU reference and an isolated generated WGSL pass on both profiles. Maximum absolute error was 3.73 × 10⁻⁹ against a 10⁻⁵ limit. Invalid WGSL left the revision intact. The ordinary effect update runs in the fixed-tick guest. |
| Moving sources | A wheel, socket and skinned mesh used distance-based spawning and a pause. Replaying at 24, 60 and 120 presentation steps per second preserved the logical simulation. |
| Diagnose and repair | Three private candidates isolated zero opacity, a subpixel projected size and insufficient capacity. A single-field edit repaired each. The tests rejected stale input and a cycle. |
| Scale and recovery | At tick 42, 2,304 requests filled 2,048 slots and reported 256 losses. [Four strips](../../../outputs/vfx/check206/ribbons.png) had 2,044 edges. Both profiles checked every link and cumulative length over 14 draws including a pause, teleport, drain and rollback. The restored PNG matched byte for byte. The queue stress case separately reported 2,048 denied events. |
| Gameplay isolation | Two copies of Witchlight, one without the package and one with a live effect, agreed on a gameplay projection at all 18 checkpoints through tick 539, stage three at the summit. The projects have different package state and build IDs. |
| Cinema | Both portal profiles agreed on 451 logical ticks. Across 24 paired frames at 24 and 60 fps, mean absolute image difference was 0.714 on an 8-bit scale. [Waterfall at 24 fps](../../../outputs/vfx/check206/bake/falls-24.webm) and [60 fps](../../../outputs/vfx/check206/bake/falls-60.webm) matched 25 centers and 75 shutter times, including a return to the first angle. All 235,800 [atlas pixels](../../../outputs/vfx/check206/bake/falls-atlas.png) matched, including padding. |
| Transfer and removal | A clean project imported the variant and custom module. The standalone export responded to input, rejected an unsupported device and recovered from device loss. Removal withdrew discovery and invalidated old method calls. A required dependency failure preserved the previous export. Core particles ran again with 256 active slots. |

These tests cover the nine acceptance scenarios. They do not establish a universal frame budget, a second device or an independent visual sign-off. The current guest has 2,048 shared slots. A package that emits [world lights](../../docs/plugin-lights.md) needs `lights.write`. Native transport uses fixed ticks and supports world illumination. The screen transport operates only on rendered pixels. The [renderer reference](render/README.md) describes each channel and approximation. The [Core 204](../../docs/evidence/vfx204.json), [Core 197](../../docs/evidence/vfx197.json) and [Core 191](../../docs/evidence/vfx191.json) reports preserve earlier package checks. A [controlled discard comparison](../../docs/evidence/lighting203/README.md) measured fragment writes separately.

## Reproduce

From the engine root with the local toolchain, matching debug dependencies, browser harness and a reviewed SDK. Run the cook tests and [module tests](modules/README.md) before the full comparison. The runner refuses different package or SDK files in a reused output directory. Its optional `--witchlight` comparison requires the licensed local project. All other checks can start from blank projects.

```sh
sdk="$PWD/../OuterEngineSDK/core-206"
pin="2694b002c0424d1f629d746977a3993d5a5065a5f2c30f6ab1ec61c8207824e6"
out="$PWD/target/vfx-release-review"
python3 -B plugins/vfx/build.py --out "$out/package"
"$sdk/scripts/with-env" python3 -B plugins/vfx/tests/run_release.py \
  "$sdk" "$out/package" "$out/check" --expect "$pin" --witchlight
```

Use `--phase native`, `--phase browser` and `--phase report` in order to separate the GPU window. See the [bake workflow](bake/README.md#reproduce-a-qualification) for the second film and atlas check, using `"$out/check/vfx-f"` as the source take. Cinematic pixels and the audio mix come from the engine. Video encoding is a separate delivery step.
