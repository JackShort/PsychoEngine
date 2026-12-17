# PsychoEngine development kit 222

[655-file verification](receipt.json) · [Recorded checks](terrain.json) · [GPU extension contract](../../extension-gpu.md)

## Moving a terrain sample grid

On build `3a3a914a63eeb9059c5e` a Wasm guest published two whole-cell coordinates in its `sea` channel at byte 612. A GPU pass read a 256 × 256 grid of half-metre cells. Every height matched a clamped, sloping reference plane. The shader reported the expected origin and tick.

Standard and Compact each matched 1,048,576 samples. The profiles produced identical histories over 16 submissions including saved state, backward seeks, repeated ticks and a forward jump.

| Tick | Offset in cells | New CPU samples | GPU upload in bytes |
|---:|:---:|---:|---:|
| 0 | (0, 0) | 65,536 | 262,144 |
| 1 | (1, 0) | 256 | 262,144 |
| 2 | (2, −1) | 511 | 262,144 |
| 3 | Held from tick 2 | 0 | 0 |
| 4 | Same coordinates republished | 0 | 0 |
| 5 | (−260, 120) | 65,536 | 262,144 |
| 6 | Empty publication | 65,536 | 262,144 |
| 7 | (−1, 3) | 1,021 | 262,144 |

A change reuses overlapping samples and uploads the full grid. Unchanged coordinates skip both operations. A graph reset reconstructs the requested window. Each plugin still owns its simulation history.

Fixed-tick film visited ticks 7, 2, 5, 6, 2, 7, 1, 4 and 5. All nine linear results matched the expected centre height divided by 64 within 0.00000001. A fixed-origin test used `runtime.query` and `runtime.capture` on both profiles. Six points on empty terrain read −10,000 m with the explicit missing-height setting and zero under the legacy setting. Flat ground returned zero in both cases.

These checks cover correctness on one Mac running Chromium WebGPU. They do not measure frame rate or qualify a specific ocean solver.

## Repeat from matching sources

Use a verified development kit and fresh output paths.

```sh
export ENGINE="$ENGINE_HOME/pe"
"$ENGINE_HOME/scripts/with-env" python3 -B tests/terrain_window.py target/new-window --engine "$ENGINE" --film
"$ENGINE_HOME/scripts/with-env" node tests/terrain_window.mjs target/new-window
"$ENGINE_HOME/scripts/with-env" python3 -B tests/terrain_gpu.py target/new-fixed --engine "$ENGINE"
```
