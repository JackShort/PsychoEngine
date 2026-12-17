# PsychoEngine development kit 214

The [local kit](receipt.json) contains 625 verified files for macOS arm64 and browser WebGPU. Verify `sdk.json` against `57079e0610ecfae90d0386befe3c32ac16bb99236206ca6176c34e570731d1f6` with [the SDK verifier](../../plugin-sdk.md). This is an immutable local test kit. No production release was made.

## Absent terrain

A GPU terrain resource can set `missingElevationMm` to a signed integer height in millimetres. Its samples are still elevations in metres. In worlds that use `form:"void"`, the CPU has no ground. Older resources return zero there. This makes absent ground indistinguishable from the surface of a flat world at elevation zero. A plugin can now reserve a height below the authored minimum to distinguish the two. The new value only applies when a ground sample is absent. It does not establish water level or control how an effect uses the bed.

The [paired capture](terrain.json) uses the same 256 × 256 grid in two development games. One resource specifies −10,000,000 mm and one uses the earlier behavior. At six grid positions the opt-in resource returned −10,000 m throughout the empty scene and 0 m on real terrain. The control returned 0 m in both. Both profiles gave identical results in a live query and in the captured frame's buffer. This checks the source supplied to plugins, independently of any water simulation.

Reproduce on a WebGPU device after setting `ENGINE_HOME` to the kit directory.

```sh
python3 -B tests/terrain_gpu.py target/void-comparison --engine "$ENGINE_HOME/pe" --phase all
```

## Asset preparation

The [surface inspector](../../fab.md#generated-material-identity) can reproduce derived texture hashes from a verified parent. The [earlier collection audit](../export-assets213.json) checked three tiers of a generated layer separately from the 128 imported records. The [foliage guide](../../foliage.md) covers inspection and refinement of the parent geometry.

## Cold frame repeatability

The sealed client ran the same eight-frame saddle view on four new Standard pages and six new Compact pages. [Standard](gradient-standard.json) and [Compact](gradient-compact.json) record raw and resolved pixel hashes for the same 192 × 192 region of an 800 × 450 frame. All 160 measurements repeated on this device. The files also match the local pre-seal shader test byte for byte. This checks a known small-triangle artifact on Chromium 147 with Apple Metal. GPU vendors and camera routes can differ.

The test substitutes the sealed client for an earlier export so both client versions draw identical content. [Reproduction details](../../../tests/gradient-repeat.md) describe the input and scope.

## Delayed tree geometry

The [paired residency check](held.json) uses actual startup geometry from builds `b2d7ae93e0eb4e48b044` and `295f174ecd074271e8cd` with the Core 214 player. Both arms run the same game. The comparison varies the scenery table and foundation mesh while later pages are withheld. Both controls use the earlier 24 KiB near-support setting. The second arm adds the [8 KiB mixed canopy allowance](../../near-support.md#trees-with-opaque-branches-and-leaf-cards). Each profile checks 152 different views at tick 188. The 269 successive gameplay state hashes and all recorded visibility tables match the independent pre-seal run.

| Measurement | Standard before → after | Compact before → after |
|---|---:|---:|
| Isolated tree misses at radius 5 | 2,353 → 2,079 | 2,343 → 2,068 |
| Isolated tree misses at radius 9 | 243 → 207 | 243 → 207 |
| Actor and view pairs with no visible actor pixels on the delayed frame | 492 → 496 | 415 → 417 |

The last line counts partial occlusion differently from total visibility. Extra branch and leaf geometry can cover actors seen through holes in the earlier proxy. In the independent depth replay, the changed actor samples had nearer geometry in the way. One Standard view had one extra full-scene miss at radius 5. Exact agreement with the fully loaded scene remains open.
## Moving roster

[The full roster study](motion.json) used the same game build `295f174ecd074271e8cd` in Standard, Compact and a separate public diagnostic query. Each 268-tick run measured 10,720 rider and mount pairs, 10,720 stirrup pairs and four banner views. Both profiles allocated 272 palettes. The opening visibility test found pixels for 197 soldiers, 40 mounts, eight carts and 24 banners. Palette submission includes actors hidden by nearer objects. The camera and state remained unchanged during the diagnostic query at tick 188. Human review of readability and movement remains separate.
