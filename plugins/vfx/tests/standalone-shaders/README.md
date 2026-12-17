# Standalone VFX WGSL replay

The test consumes the public shader text produced by VFX 0.8.0. It calls each exported function directly on a WebGPU compute device and reads back its results. It requires no engine to replay a recorded export. This is a separate consumer of an optional shader export. The installed package continues to run simulation modules in its fixed-tick CPU guest.

## Replay a capture

Use a trusted capture, Node, Playwright and a browser with hardware WebGPU. Point `CHROMIUM` at a full Chrome or Chromium executable. Point `PSYCHOENGINE_PLAYWRIGHT` at Playwright's `index.mjs` or use normal Node module resolution. On a shared workstation run the command under the site's GPU scheduler.

```sh
node consume.mjs exports.json results.json
```

The browser gets a loopback page fulfilled from memory. The test checks the bundled WGSL digests, compiles the exports without changing them, appends a compute entry point and compares every measured row with an absolute tolerance of 0.00001 per scalar. The consumer writes exact values and differences in `results.json`. It fails on unsupported devices, detected software adapters, shader errors, nonfinite results, a different answer after reversing rows, or a comparison above the tolerance. This threshold describes the recorded inputs. It does not guarantee general cross-device identity, particularly for transcendental functions and large arguments.

## Recapture using a sealed SDK

Set `VFX_SDK` to the kit directory and `VFX_SDK_SHA256` to the reviewed SHA-256 of its sdk.json. Supply a VFX package directory, the package source's `tests` helpers and a fresh output directory. These Python helpers are used for capture only. They install a reviewed local package into each isolated project and call public engine methods.

```sh
python3 -B capture.py "$VFX_PACKAGE" new-capture --helpers "$VFX_TESTS"
node consume.mjs new-capture/exports.json new-capture/results.json
```

`capture.py` reads the installed birth and impact examples through `describe`, runs them via `script.run`, and uses `plugin.cook`, `plugin.apply` and `plugin.run`. It also captures the cooling-sparks preset. Each WGSL file is `report.modules[i].wgslTypes`, one line break and `report.modules[i].wgsl`. The input bundle includes the package and SDK hashes, original shader text, typed particle inputs, parameter slots, event rows, trace outputs and corresponding guest values. Capture projects and raw reports remain in the output directory.

## What the checks mean

* **Spawn** uses both rosette bindings at ordinals 0, 1, 6, 7, 22, 23, 58, 59, 118, 119, 122 and 123. Radius is 0.84 or 0.46.
* **Event** runs all eight siblings for the default impact at spreads 0.58 and 0.14. A second authored response reads event count, parent ID, kind, tick and group ordinal alongside position, normal, velocity and tint. Capture uses `queuedEvent` before delivery and `particle` after delivery.
* **Update** evaluates the cooling parent when its heat reaches 0.5 at the two rates. There is no update trace cook. The independent timed report supplies event lanes, tint and velocity for these cases. The guest supplies all committed fields, including size. The comparison sets age and previous before the function, then integrates the returned velocity once in f32 for the guest comparison. This is valid for the preset's single ordered parent update.
* The `bound_` form receives the exact ordinal and sixteen parameter vectors. For births it also receives `birthRandom`. For event calls it additionally receives six rows of `eventData`. Compare that raw result to `previewBirth.trace[0].after`. The scheduler sets previous to the final birth position after the last initializer. Compare the completed value to the actual guest. Each tested birth has one initializer and no appearance overrides.
* The two-argument shorthand supplies defaults, ordinal zero and any extra arguments zeroed. Compare it with an explicit bound call using those values. It cannot replay a seeded or event-driven birth. The consumer repeats all dispatches with reversed row order and new GPU buffers to detect accidental cross-row dependencies.
