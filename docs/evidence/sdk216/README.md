# Development kit 216

[630-entry receipt](receipt.json) · [All 26 measurements](measurement.json) · [Nine scale controls and a fixed route](controls.json)

Build `c547a26b3f0ac45b85e4` ran on a Mac14,5 with an M2 Max, 64 GiB RAM and Chromium 147.0.7727.15 using WebGPU over Metal 3. The host ran macOS 27.2.1, build 26B131. The test started and ended on AC power with low power mode off and nominal thermal status. Heavy development jobs paused for the exercise. These two profiles ran on one device. Compact performance on lower-power hardware remains unverified.

## Protocol result

Standard cleared 11 of 13 measurements. Compact cleared 13 of 13. The two misses keep the combined result open.

| Quantity | Standard | Compact |
|---|---:|---:|
| Output | 1920 × 1080 | 1280 × 720 |
| Cold startup budget met | 5 of 5 | 5 of 5 |
| Cold transfer in bytes | 5,921,548 | 5,921,548 |
| Median first input in ms | 3,560.70 | 6,224.83 |
| Slowest first input in ms | 3,728.67 | 6,291.88 |
| Sustained runs meeting all limits | 4 of 5 | 5 of 5 |
| Worst warm frame p95 in ms | 18.070 | 26.770 |
| Worst warm frame p99 in ms | 24.660 | 33.670 |
| Worst warm CPU tick p95 in ms | 0.220 | 0.225 |
| Worst warm script p95 in ms | 0.100 | 0.110 |
| Worst warm GPU p95 in ms | 11.665 | 23.265 |
| Peak estimated GPU memory in MiB | 294.223 | 119.026 |
| Peak Wasm memory in MiB | 117 | 69 |
| Combined GI p95 in ms, overview | 3.277 | 2.163 |
| Combined GI p95 in ms, clash | 2.753 | 2.425 |
| Combined GI p95 in ms, rider | 1.966 | 1.638 |

The second Standard warm route exceeded the 18 ms p95 target by 0.07 ms. One of three Standard lighting trials exceeded the 3 ms target by 0.277 ms. All five Standard cold trials also missed a secondary pacing check. The cold protocol evaluates startup, player errors, roster and progress. Each sustained test runs for 60 seconds. Each lighting test alternates direct and full shading for 96 measurement pairs at the highest scale reached in the warm routes. It keeps the camera, world, clock and roster fixed. The warm `gi` counter measures the probe update alone. The paired test includes indirect shading.

## Fixed scale controls

Nine additional overview trials used 160 pairs apiece, with identical sampling on either side of a 98% reference. Lowering resolution alone was unreliable. At 80%, the first trial measured 2.621 ms and the repeat measured 3.604 ms. A separate fixed 80% route met the frame limits with p95 17.935 ms and p99 18.365 ms. The default scale policy remains adaptive. All measurements, including failed and secondary checks, are retained. The controls cannot replace the full protocol.

The [previous run on 213](../sdk213/measurement.json) used another game build on the shared host. On 216, the player Wasm is identical to 215. The new cadence and scale promotion rules run in the browser. Rebuilding with optional canopy support also reuses coincident vertices while preparing the coarse geometry. See [profiling](../../profiling.md) for the policy and sampling procedure.

## Repeat the checks

Use the original local authoring project and its pinned session, or substitute a newly prepared project with the same shot names. Use a fresh output folder.

```sh
python3 -B scripts/benchmark.py "$PROJECT" --engine "$ENGINE" --out "$OUT" \
  --pairs 96 --shot overview --shot clash --shot rider
python3 -B scripts/benchmark-audit.py "$OUT" --out "$OUT/measurement.json"
```

The audit checks the journal against each compressed sample, its SHA-256, request and recording conditions. It reconstructs the scale used for each lighting trial and recomputes the aggregate verdict. A successful audit can describe a failed benchmark.
