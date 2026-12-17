# Sealed WebGPU lighting cost and feature acceptance

Four Banners ran through the public command runner. The Standard overview used its complete roster at tick 0 with the pinned 1920×1080 viewport and 1690×950 internal frame. All tests used the same game build, scale, camera, counts, 6,656 probes, ray schedule and GPU timer harness. Each result includes all 192 forward pairs in 96 balanced blocks. For every pair, the measured indirect cost includes probe refresh and the matched full/direct shading difference. The gate remains p95 ≤3 ms. Hardware was an Apple M2 Max on AC power. This was a cost-only study. It supplies no cold-start or 60-second pacing verdict.

* Module SHA-256 `f674a4485a14128e9a44f883c0f3fc30bcbe8f9941bdd503b4a9f311e5f83d8c`
* Sealed build `27c8693fe3ab82a98442`
* Manifest SHA-256 `c851ec02491f957e78a30b212ef74fc5cdd30fb598bd9b471163a99ab0a85a46`

The raw public reports in `standard-*.json.gz` contain all pair timings, validation checks and module hashes. The table includes every trial in order. Other engine jobs were paused but the machine had unrelated activity. First-run load averages were 26.30, 43.95 and 65.52.

| Run | GI p95 ms | Probe p95 ms | Integration p95 ms | Integration block median ms | Full GPU p95 ms | Gate |
|---|---:|---:|---:|---:|---:|---|
| [A1](standard-A1.json.gz) | 3.194 | 0.479 | 2.725 | 1.103 | 12.494 | fail |
| [A2](standard-A2.json.gz) | 2.648 | 0.463 | 2.298 | 1.119 | 9.266 | pass |
| [A3](standard-A3.json.gz) | 2.454 | 0.464 | 2.040 | 1.066 | 9.341 | pass |
| [B1](standard-B1.json.gz) | 2.563 | 0.466 | 2.258 | 1.094 | 8.994 | pass |
| [B2](standard-B2.json.gz) | 2.982 | 0.462 | 2.635 | 1.116 | 10.740 | pass |
| [B3](standard-B3.json.gz) | 2.621 | 0.453 | 2.254 | 1.096 | 11.185 | pass |
| [C1](standard-C1.json.gz) | 3.441 | 0.523 | 2.897 | 1.139 | 12.037 | fail |
| [C2](standard-C2.json.gz) | 2.371 | 0.416 | 2.035 | 1.101 | 8.783 | pass |
| [C3](standard-C3.json.gz) | 2.950 | 0.520 | 2.413 | 1.050 | 12.896 | pass |

**7 of 9 passed** with a median trial p95 of 2.648 ms. Two trials exceeded budget. These measurements show real improvement potential with variable host load. They do not establish a uniform pass. Repeat on a quiet machine before qualification. See the [reproduction recipe](../../forward-lighting.md) and [raw data hashes](index.json).

The [independent correctness records](features.json) include the same Wasm in two fresh public exports, each running Standard and Compact through five camera and weather states. All twenty readbacks passed. The records include the full linear HDR and irradiance field digests, simulation state digests, branch declarations and actual GPU-normal and object ID sample counts. Tests assert live weather release, light and camera overrides, restored shadow maps and dynamic sky changes. They also assert that presentation does not mutate the gameplay state.
