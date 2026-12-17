# VFX qualification

## Core 221 · forces on moving instances

The [0.12.0 measurements](../../docs/evidence/sdk221/vfx-frames.json) compare the local package against 0.11.0. The choice of frame is per update. An omitted frame still means world. [Run the controls](tests/force-frames/README.md) from a source checkout.

* For two copies of the same portal, enabling instance orbits reduced the largest measured difference between their center-relative particle positions from 4.224 m to less than 1 μm. Both default and explicit world settings preserved the 0.11.0 images and submitted particle rows.
* The animated case mixed five moving forces and world gravity in one emitter. Over seven steps per attachment, the largest position and velocity differences from an independent calculation remained below 0.1 μm and 0.1 μm/s. The anchors were a hand socket and a weighted mesh vertex.
* Standard and Compact each matched 32 native commits. Restoring the early checkpoints reproduced the five sampled particle buffers and PNGs exactly in each profile.
* All eight existing presets retained their cooked configurations, state and channel digests at ticks 1, 17 and 61. Repeat these checks with `python3 -B "$testdir/presets.py" plugins/vfx/tests "$VFX_PREVIOUS" "$package" "$out/presets"` in the reproduction environment.
* Upgrading an input-required game and rolling it back preserved 16 observations across four running revisions. To roll back after introducing a new frame field, restore a document the earlier cooker supports and review the recook first.
* The 816-particle legacy burst remained within the same 4M fuel limit. The instance mode costs more per live particle in this test. With orbit and gravity, both releases ran 512 particles and exceeded the limit at 1,024. This test counts Wasm fuel and does not measure GPU speed.

## Core 220 and 221 · optional material images

The [0.11.0 results](../../docs/evidence/sdk220/vfx.json) compare against 0.10.0 on one player. The simulation Wasm and all 18 permissions are unchanged. The new package uses `gpu.productVariant.v1`. Core 220 resolves each coverage probe with the same shader and bindings as its draw.

* Both profiles reproduced the same pixels across package versions at ticks 3 and 15 and after restore. At 640 × 360 the filter excluded 22,558 block pixels and retained 22,468 ground pixels.
* Immutable exports with no policy saved 921,600 bytes at 640 × 360 and 3,686,400 bytes at 1280 × 720 when no other pass requested material IDs. A separate presentation input preserved the optimization. A second material reader kept one shared image. Live edits kept the conservative graph and restored the original 576-byte table.
* The [reproduction steps](tests/materials/README.md) include 1,152 GPU frame samples across both profiles and filter states. Timing differences varied on shared hardware. The consistent result was the smaller renderer allocation.
* The [Core 221 recook checks](../../docs/evidence/sdk221/vfx-recook.json) exercised four combinations of presentation and material products. Updating and rolling back preserved the required input, rejected the wrong compiled digest and kept old runs playable. The native simulation digests matched at ticks 15 and 32.

## Core 215 · projected decal materials

The local VFX 0.10.0 package `d15f395619605b6d44d7adfe9ef37a1da38a08ae87cac44e767d782d93bc8932` requires GPU ABI 1 `@materialIds`. SDK 215 manifest `a3ec54e3b5c217646f0d3d81f37c7cab2d0475d8439a0ff1395e6c03439bd49f` and its development pair produced the same WebGPU build `eeb0a8e176341c7bac12` and native observations. A clean build with the sealed SDK reproduced all 66 package files.

* [The editable fixture](tests/decals.psy) puts one projected circle across flat ground and a shallow block. At tick 15 the public `view.diagnose` and `view.buffer` calls resolved the two kinds to 2 and 193. The installed package selected both via Psychoscript. Invalid IDs, duplicate entries, unsupported renderer types, stale markers and altered readbacks are exercised by [cooker tests](cook/surface_tests.rs).
* [The Standard and Compact replay](tests/decals.mjs) compared each positive-weight sample against an independent material diagnostic at 640 × 360 on Chromium 147. The 45,026-pixel footprint split exactly into 22,468 ground and 22,558 block pixels. The two-emitter case had two depth submissions at peak and one positive hit per covered pixel. Selecting an absent material and clearing the effect each reproduced the off pixels. The ordinary unfiltered draw matched the earlier 0.9.0 package and a separate 0.10.0 game with no policy product.
* [Full-capacity guest tests](tests/decals.py) reached 2,048 particles over 16 emitters. Guest Wasm, configuration bytes, channel digests and three post-physics fuel counts matched across the baseline, plain and filtered cases. The installed graph reserves 1,692,736 bytes, up 576 for a zero-initialized table. Its 25 passes and upper bounds of 34,816 compute invocations and 2,236,512 vertices are unchanged. The host also reserves one shared material image at four bytes per internal pixel with or without active filters. GPU timing parity on other scenes and devices remains unmeasured.
* An installed Standard visibility sweep on a private candidate counted 5,604 positive pixels for the selected emitter and 11,235 across both overlapping emitters. The image matched the uninstrumented control. The original active document and revision were retained. Read `coverage.positiveWeight` to measure filtering. The hardware depth channel also counts rejected receivers.
* A private Compact variant with `sweep --use-pick` put camera-measured kind 193 in the eighth and last slot of the allow list. It covered 5,631 plate pixels with and without hardware depth. The entire draw covered 11,235. The control image and project source were unchanged.
* During a Standard `live` check, two read attachments to one continuing game independently verified the complete table. Tick 22 and GPU frame 30 showed the open emitter. Tick 39 and GPU frame 46 showed the ground-only emitter. The captured frame metadata matched the readback. These live ticks depend on scheduling. Use the sealed replay for exact sample times.
* On SDK 215, use `node tests/decals.mjs OUTPUT PROFILE --controls --all-restores` after the `prepare` and `controls` phases. Independent restores from tick 15 to ticks 33, 51 and 87 repeated the original allow, deny and simultaneous-filter images, coverage maps, queries and native digests on both profiles. The profile tool matched all 20 observations and rejected deliberate changes to one marker and one ID on each profile.

### Complete 0.10.0 run

The [verified local report](../../docs/evidence/sdk215/vfx.json) records all 67 successful steps, 26 installed methods and 81 checked artifacts. Both WebGPU profiles completed the portal route with 879 births each. The 24 matching film frames differed by a mean 0.617 on the eight-bit scale. For the waterfall, 49 frames at 24 fps and 121 at 60 fps shared 25 center samples and 75 shutter samples. Each compared state matched. The largest mean image difference was 2.576 on a scale of 255, inside the 8-level limit. The previous source and its evidence remain pinned independently from subsequent variants.

## Core 213 · programmable fields

VFX 0.9.0 (`711060ea8f81147e8f8884050d4e9ddaa76cf95a4864920363adcff2336dc340`) ran on kit `48b654bb05e28c3ff7c0159e8272c5ef76e119ce42f0a49312d69654a32b189a`, using Chromium 147 and Apple Metal on the M2 Max. The field test compares two otherwise identical particle systems. The left emitter samples the generated field. The right emitter bypasses the field. Compare both with the field disabled using the same source rows and cameras.

* The Standard and Compact checks measured 256 reference cells per profile. The maximum absolute error was 1.79 × 10⁻⁷. The separate attached measurements found a live 8 × 8 field during pause and no active field after reducing quality.
* At tick 12, 3,054 Standard and 3,052 Compact pixels changed by at least 8/255 in one channel. Clearing at tick 31 left identical frames. Repeating tick 24 and restoring its state reproduced the RGBA hashes. A different camera at the same tick reproduced the grid values.
* A 16-instance test preserved particle inputs with the display field enabled. The graph reserves 1,692,160 bytes and 34,816 invocations in this release. Its predecessor reserved 1,621,248 bytes and 30,720 invocations. Omitting a field in an effect saves generation work but leaves the reserved capacity in place. These are upper bounds, not measured frame times.

The [full run](../../docs/evidence/sdk213/vfx.json) passed all 67 steps across the nine scenarios. All 81 artifact hashes were verified. At 24 and 60 fps the waterfall bakes shared 25 frame centers and 75 subframes with identical published world rows. The maximum mean absolute image difference was 2.56 levels out of 255. The separate film check found 879 births on each profile over 450 ticks, restored tick 197 and checked 144 poses per profile.

After running both profile checks for [presentation](tests/presentation.py) and [live inspection](tests/grid_live.py), build an offline page from the two evidence directories. It validates hashes, camera poses, the repeated tick and the control captures before copying the selected results to a fresh folder. Use the final command to check the comparison page at three widths.

```sh
python3 -B plugins/vfx/tests/grid_review.py target/grid09 target/live09 target/review
node plugins/vfx/tests/grid_review.mjs target/review
```

## Core 212

Package 0.4.0 (`b586a4d9a18b1ed005e702692cdfbdd26ff3bc53c7a9cdc7d110470713b52856`) passed 67 recorded steps across the same nine fixtures on [Core 212](../../docs/evidence/sdk212/README.md). The tests exposed 23 installed tools and 14 documentation topics. Both graphics profiles ran on the same Mac.

- In build `0b5c7c4f92a66ed20989`, a named renderer resource changed 9,617 Standard pixels at tick 21. The control at tick 19 was unchanged. The test kept 256 live rows through the switch and checked the restored image. The project comparison accepted the transfer, refused the alternate and identified the exposure change as an incompatible comparison.
- The live waterfall in `42b5a0f98d2b9fb5fb43` returned observations at committed ticks 55, 130 and 203. At tick 241 the reference pool recorded 640 requests, 530 contacts, 1,584 children and zero reported losses. An independent saturation case admitted 2,048 ribbon points and reported the other 256.
- The waterfall bake matched 25 center states and 75 shutter samples at 24 and 60 fps. Published world rows agreed exactly. Mean absolute image difference was 1.268 on an eight-bit scale. The separate portal comparison covered 24 matching frames and measured 0.627.
- A separate [shader replay](tests/standalone-shaders/README.md) for 0.8.0 ran 74 cases through five generated compute functions in both orders. Maximum absolute error versus the guest and inspector was 0.00000287 or less. Seeded replay requires the full `bound_` inputs. Short forms supply defaults. This test measures exported shader math. The package executes its authoritative simulation in a fixed-tick guest.

## Core 210

Package 0.3.0 passed 64 recorded checks on the [Core 210 SDK](../../docs/evidence/sdk210/README.md). Chromium 147 ran Standard and Compact on one Apple Silicon Mac. The nine fixtures cover authoring, replay, rendering, diagnosis, film and portability. The package digest is `0afb7785f117f5e53c7832772d8d5ca79e6174a45ae3e08f7fda4690ed1317b0`. The later 0.4.0 source adds resource selection tests. Its results are tracked separately.

- The waterfall in build `591c12b442ec43c3ef91` requested 640 drops. By tick 241, 530 had made first contact, 1,584 child particles had spawned and no spray was lost on the larger pool. The constrained variant reported 1,200 losses. The agent identified `capacity.exhausted`.
- Publishing a change to a live instance and reverting it produced observations at ticks 43, 161 and 243. Incompatible replacements, stale inputs, tick conflicts and a changed migration receipt were rejected.
- A module-event stress case exercised 120 subscriptions. Counters distinguished two events lost at the queue from 464 births lost at the particle pool. The ordinary GPU path and the restored path were checked independently on each profile.
- The 24 and 60 fps waterfall takes agreed on published rows and center state over 25 matching times and 75 shutter samples. The mean image difference was 1.167 levels on a 0–255 scale. Portal build `4f7116e93f3cf513c8d6` agreed across 451 simulation ticks and differed by 0.731 levels on average over 24 paired frames.

## Core 206

**Local package 0.2.0 on Core 206, Apple Silicon, Chromium 147.** This run used the [sealed public SDK](../../docs/evidence/sdk206/README.md), an independently packaged cook and simulation guest, and two WebGPU profiles on the same Mac. All 50 recorded steps completed, including a Witchlight comparison. See the [checked results](../../docs/evidence/vfx206.json), step times, file hashes and [separate cache and atlas checks](../../docs/evidence/vfx-baking206.json).

- SDK manifest SHA-256 `2694b002c0424d1f629d746977a3993d5a5065a5f2c30f6ab1ec61c8207824e6`
- Package digest `e0e10c478f444927ec9206f3bf92e29ecc763d1395f9bdc42f7581d463a78e59`
- Waterfall build `33744ff0f388061de0f2` and portal build `1dbdc31373bd77ce4d61`

### Checks on Core 206

| Scenario | Observation |
|---|---|
| Discover and author | MCP listed 23 package methods. The installed examples generated a preset, repaired a private candidate and compared rendered images. A matching pair passed, an intentional tint change failed, and mismatched cameras were marked incomparable. The three live reads used the actual presented frame and committed tick. Frames 63, 179 and 322 showed 206, 195 and 307 live particles at committed ticks 55, 131 and 204. |
| Waterfall | 18 Standard views. Two flow rates, three ages and three distances were repeated on both profiles at both capacities. Of 640 drops, 530 reached first contact before the cut. Delivery on the following step produced 1,584 child births with six pending. Restricting spray to 64 slots dropped 1,200 children. Restoring, draining and restarting restored the expected counts. Separate water tests used a moving surface and the built-in provider. |
| Portal | Isolated layers and six-second movie. Narrow and wide variants changed 59,147 and 206,535 display pixels respectively on Standard. Mesh, sprite, ribbon, decal, light and distortion each changed the display. The disabled control changed none. These are thresholded RGB differences. |
| Receiving light | In the waterfall test, an amber source changed 37,805 HDR pixels on Standard and 15,533 on Compact. The occluded control changed zero above the threshold. Both restored frames matched their original PNGs. Blue light changed the color response. |
| Emitting light | The native light test selected 16 of 18 active particles for the world with up to eight affecting each tile. Switching them on changed 216,546 display pixels against the muted view on Standard and 219,641 on Compact. Both restored images matched exactly. A 2,048-particle burst reported 2,032 suppressed lights and used up to 3,909,867 of four million fuel units. |
| Custom module | The same cooling program ran through a CPU reference and an isolated generated WGSL pass on both profiles. Maximum absolute error was 3.73 × 10⁻⁹ against a 10⁻⁵ limit. Invalid WGSL left the revision intact. The ordinary effect update runs in the fixed-tick guest. |
| Moving sources | A wheel, socket and skinned mesh used distance-based spawning and a pause. Replaying at 24, 60 and 120 presentation steps per second preserved the logical simulation. |
| Diagnose and repair | Three private candidates isolated zero opacity, a subpixel projected size and insufficient capacity. A single-field edit repaired each. The tests rejected stale input and a cycle. |
| Scale and recovery | At tick 42, 2,304 requests filled 2,048 slots and reported 256 losses. Four strips had 2,044 edges. Both profiles checked every link and cumulative length over 14 draws including a pause, teleport, drain and rollback. The restored PNG matched byte for byte. The queue stress case separately reported 2,048 denied events. |
| Gameplay isolation | Two copies of Witchlight, one without the package and one with a live effect, agreed on a gameplay projection at all 18 checkpoints through tick 539, stage three at the summit. The projects have different package state and build IDs. |
| Cinema | Both portal profiles agreed on 451 logical ticks. Across 24 paired frames at 24 and 60 fps, mean absolute image difference was 0.714 on an 8-bit scale. Waterfall at 24 fps and 60 fps matched 25 centers and 75 shutter times, including a return to the first angle. All 235,800 atlas pixels matched, including padding. |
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
