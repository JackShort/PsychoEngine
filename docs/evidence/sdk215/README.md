# PsychoEngine development kit 215

The [verified SDK](receipt.json) contains 625 entries for macOS arm64 and the browser. Pin `sdk.json` to `a3ec54e3b5c217646f0d3d81f37c7cab2d0475d8439a0ff1395e6c03439bd49f`. The receipts distinguish the `pe` launcher digest from the native executable. This is a local development kit.

## Independent scene attachments

All eight combinations of normals, object identifiers and material identifiers were built from the same recipe. The [authoring results](signals.json) include 15 invalid declarations or denied grants. Each refusal preserved the prior project revision. The [WebGPU observations](signals-browser.json) contain 104 observations in 24 runs across Standard, Compact and offline film. The record keeps the input and output sizes, allocations, sample IDs and source report hash. All runs used Chromium 147 on Apple Metal 3. No product gets a material buffer until a pass requests one. The allocation is `4 × internal width × internal height` bytes.

The [live observations](live.json) used the three inputs together on build `009c67307ec11b2df3cc`. Psychoscript read the guest output on frame 30 at tick 21. MCP requested a later frame with a PNG capture, on frame 51 at tick 42. The eight object tags, eight material values and marked RGB triple agreed. Six terrain normals differed as the scene advanced. The foreground and uncovered samples stayed fixed. These observations are from separate frames.

Run from a source checkout with `ENGINE_HOME` set to the supplied kit and an empty evidence directory.

```sh
export ENGINE="$ENGINE_HOME/pe"
python3 -B tests/gpu-signals.py target/scene-products --engine "$ENGINE"
node tests/gpu-signals.mjs target/scene-products
python3 -B tests/gpu-live.py target/scene-products --engine "$ENGINE"
```

See [the public binding contract](../../gpu-signals.md) and [GPU ABI](../../extension-gpu.md).
## Decals and package composition

The [registry check](registry.json) includes VFX 0.10.0. In the [two-material fixture](decal.json) the unfiltered projection covered 45,026 pixels at Standard. Including the ground selected 22,468 pixels. Excluding it left 22,558 on the raised plate. The report retains the development run and a separate `sealed` record for the pinned host. Six restorations matched. The package requests a four-byte attachment per internal pixel even without an active material policy.

The [eleven-package Harbour scene](harbour.json) combines the nine simulation packages with Audio and VFX. The native route and both WebGPU profiles agreed at 21 checkpoints through tick 120. Restoring tick 18 recovered five later checks. Each profile supplied seven images and executed 41 passes at the final check. The engine reserved 15,920,000 of the allowed 16,000,000 units of fuel, with 44,020,024 bytes declared for the plugin graph. The run verifies composition and restoration. Its resource reservations leave little room for another simulation hook.

## Complete VFX qualification

The [0.10.0 runtime and authoring suite](vfx.json) completed all 67 steps and verified 81 archived artifacts. Both graphics profiles replayed the portal. The waterfall compared 25 shared frame centers and 75 temporal samples at 24 and 60 fps, all with matching world records. The maximum mean pixel difference between corresponding frames was 2.576 on the eight-bit scale. See the [test scope and reproduction guide](../../../plugins/vfx/verification.md).

## Zero-plugin motion

[Matched controls](motion.json) cover the same path and transition on both profiles. The installed model, 20 Fab source records from 16 listings and exported credit bytes remained identical. The game program changes how clips are chosen during travel. The revised build completed its ascent at tick 539 with a checkpoint at tick 269. The 44 local screenshots and their corresponding pose traces stay outside the distributable tree.

The separate [vertex test](mesh.json) samples the imported model on a flat plane. Four runs were repeated against each export and produced identical reports. The remaining maximum penetration in the full-detail mesh with toe correction enabled is 3.01 mm. See [what each test measures](../../locomotion.md#checking-two-movement-policies).
