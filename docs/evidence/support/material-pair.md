# Paired material sampling on the Four Banners overview

The paired sampler chose the texture bank once for base color and surface response. Both lookups retained the same coordinates, explicit mip level, sampler and textures. Opacity-only passes still sampled color alone. The renderer kept the same resolution, effects, probes, rays and history policy.

**The Standard forward pass got faster in four longer comparisons. Combined GI still exceeded 3 ms in every Standard trial.** The change also affects the direct control, so a faster forward pass does not imply a smaller cost for indirect light.

## Scope and controls

The [redacted timing record](material-pair.json) contains 1,632 matched pairs across 21 runs. Each run used a fresh page and device with the Four Banners Core 219 export `525b1d827b657e66b80e` on Chromium 147.0.7727.15, Apple Metal 3. The candidate replaced only the material sampling fragment in memory. Both profiles ran on this one adapter under shared host load. The measured candidate still contained an unused `surface_response` declaration. Later cleanup and compiled release performance require separate verification.

The fixed overview used tick 0, time 1.2 s, eye (0, 54, 54), target (0, 0, 6.8), 52° field of view and no jitter. All six geometry pages and 30 materials were resident. The simulation digest stayed fixed with 200 soldiers, 40 mounts, eight vehicles and 24 banners.

| Profile | Internal → output | Resident texture edges | Probes | Rays at full / direct checkpoints |
|---|---|---|---:|---:|
| Standard | 1690×950 → 1920×1080 | 26 at 512, 4 at 1024 | 6,656 | 27,492 / 27,504 |
| Compact | 1280×720 → 1280×720 | 30 at 256 | 2,796 | 5,958 / 5,958 |

The [matched GI harness](../../../tests/gi-cost.mjs) warmed up for 32 draws, then alternated ABBA and BAAB blocks. A used full shading and B used direct plus sky with live probe updates. A settling draw preceded **each** timed draw. Adjacent A and B measurements formed a pair. All requested pairs had timestamps. For each pair, combined GI was `fullUpdate + (fullForward - directForward)`, retaining negative differences. Each quantile uses ascending rank `ceil(n × p)`. Whole GPU timing is from the full draw alone.

## Matched results

Each cell gives milliseconds for **stock before / paired / stock after**. Each row uses the closest stock controls on either side in its sequence. The first two rows were short exploratory screens. The longer Standard 3 comparisons share one stock run. Positions are one-based and preserve gaps for unrelated shader experiments excluded from this material study. The JSON also retains the initial stock run from Standard 3.

| Sequence and positions | Pairs per run | Full forward p50 | Full forward p95 | Whole GPU p95 | Combined GI p95 |
|---|---:|---|---|---|---|
| Screen 1 · 1/3/6 | 32 | 6.498 / 5.721 / 6.998 | 7.574 / 7.818 / 8.325 | 10.777 / 10.008 / 10.800 | 3.158 / 3.053 / 3.448 |
| Screen 2 · 1/2/6 | 32 | 6.275 / 6.525 / 6.977 | 7.940 / 8.265 / 8.222 | 10.597 / 11.027 / 11.573 | 3.131 / 3.306 / 3.299 |
| Standard 1 · 1/2/5 | 96 | 6.460 / 6.101 / 6.345 | 7.967 / 7.823 / 8.051 | 10.833 / 10.663 / 10.614 | 3.335 / 3.210 / 3.301 |
| Standard 2 · 1/2/6 | 96 | 6.860 / 6.422 / 7.128 | 8.750 / 8.165 / 9.082 | 11.646 / 10.846 / 12.071 | 3.610 / 3.551 / 3.478 |
| Standard 3 · 2/3/4 | 96 | 6.915 / 6.586 / 6.868 | 8.783 / 8.398 / 8.802 | 11.848 / 11.521 / 11.478 | 3.518 / 3.675 / 3.676 |
| Standard 3 · 4/5/6 | 96 | 6.868 / 6.305 / 6.821 | 8.802 / 7.824 / 8.810 | 11.478 / 10.527 / 11.926 | 3.676 / 3.314 / 3.844 |
| Compact 1 · 1/2/5 | 96 | 3.193 / 3.240 / 3.205 | 4.608 / 4.527 / 4.583 | 6.048 / 5.952 / 6.178 | 2.231 / 2.166 / 2.266 |

Against the faster of its two controls for each metric, the paired sampler saved 0.244–0.516 ms at Standard forward p50 and 0.144–0.977 ms at p95 in the longer runs. Whole GPU p95 and combined GI p95 each improved against both controls in two of four comparisons. Compact forward p50 rose slightly. Compact combined GI p95 remained below its 5 ms limit.

## Image checks and limits

After timing, full-frame opaque HDR and complete probe field hashes matched within each profile and pair count. Each of the fifteen 96-pair runs also recorded fifteen matching buffer hashes per profile. These cover opaque and resolved output at the overview and next draw, indirect light, object IDs and their decoded integer array, normals, material response, and opaque and resolved output at three tick-6 views of riders, trees and water. Matching hashes apply only to the sampled frames. The JSON gives the camera settings, field packing and SHA-256 values.

No 2048 texture was resident. This comparison did not test a slower adapter, cold loading, sustained pacing or release qualification. Host clocks and thermals were uncontrolled. The short screens show how much the timings can move.

## Recheck the recorded p95 values

Run from the engine root with Python 3. No browser, assets or network are required.

```python
import json, math
from pathlib import Path

record = json.loads(Path("docs/evidence/support/material-pair.json").read_bytes())
for series in record["sequences"]:
    for run in series["arms"]:
        rows = run["rows"]
        assert len(rows) == series["pairsPerArm"]
        combined = sorted(u + (f - d) for _, _, f, d, u, _, _ in rows)
        p95 = combined[math.ceil(len(rows) * .95) - 1]
        limit = record["profiles"][series["profile"]]["combinedLimitMs"]
        assert round(p95, 6) == run["ms"]["combinedP95"]
        assert (p95 <= limit) == run["combinedPassed"]
        print(series["sequence"], run["position"], run["shader"], round(p95, 3))
```

