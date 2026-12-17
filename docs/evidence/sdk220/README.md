# PsychoEngine development kit 220

[Verified kit](receipt.json) · [Draw and coverage measurements](products.json) · [GPU contract](../../extension-gpu.md)

The coverage probe now resolves its shader, entry point and bindings using the same product selection as the ordinary draw. A mismatch aborts the probe. Existing graphs continue to target GPU ABI 1.

The [package test](../../../tests/gpu-products.py) refused eight invalid variant definitions and exported two games. The [WebGPU test](../../../tests/gpu-products.mjs) ran each with fixed and mutable inputs on Standard, Compact and film, using Apple Metal and Chromium. All 12 runs passed at startup, after a resize and after restore. The 36 observations matched gameplay and linear RGB across the corresponding modes. Each of 16 instrumented draws counted exactly one fragment per pixel, including the selected alternate branch. Film and restore samples used ordinary draws.

In a fixed export with no second reader, the material identifier image disappeared, saving 942,080 bytes at 640 × 368 and 522,240 bytes at 480 × 272. When a second pass read the same image, the engine kept a single shared allocation. Mutable inputs stayed conservative in both games. These numbers cover the measured target allocation only. They do not establish a frame-time improvement.

The [VFX 0.11.0 comparison](vfx.json) uses the actual package, including a live swap, rollback, standalone entry pages and a second reader. See the [reproduction steps](../../../plugins/vfx/tests/materials/README.md) for the controlled frame measurements and the [SDK 221 follow-up](../sdk221/vfx-recook.json) for required-input upgrades.

With `ENGINE_HOME` set to the verified kit, use a fresh project folder.

```sh
python3 -B tests/gpu-products.py target/optional-products --engine "$ENGINE_HOME/pe"
node tests/gpu-products.mjs target/optional-products
```
## Official package inventory

The [local registry test](registry.json) indexed 21 release locks, checked 14 current entries and their examples, ran 14 individual targets and four compositions, and staged 14 archives locally. The other seven locks identify earlier versions. No archive was uploaded.
