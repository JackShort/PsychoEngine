# Core 212 on Apple Silicon

[Verified SDK inventory](receipt.json) · [Eleven-package results](harbour.json) · [Profiler attribution](profiler.json) · [Fixed-tick film history](../../cinema-plugin-history.md)

This local development kit has 597 entries. Its `sdk.json` SHA-256 is `e7fd186612eab12d09385a65fae03b64e606287e0659bf48be9b3452aab39fcc`. These results apply to the recorded host and player.

## Harbour

[Reproduction](../../../tests/harbour/README.md#eleven-active-packages) uses a blank game, public package calls, two small Psychoscript additions and synthetic content. The same nine independently developed packages run with Audio 0.1.0 and VFX 0.4.0. The active scene reserves 15,920,000 out of 16,000,000 execution units per simulation tick. Its GPU graph reserves 43,890,424 bytes. This is a composition check. It does not establish throughput for crowded scenes.

| Check | Result |
|---|---|
| Two independent exports | All 60 files identical, including the manifest and player |
| Standard and Compact | 21 of 21 native checkpoints on each profile, seven captures each at 1152 × 648 |
| Final GPU frame | 41 executed extension passes in each profile |
| Save at tick 18 | Five matching checkpoints through tick 120 |
| Waterfall | 134 impacts, 396 children and 216 active spray particles in the final gameplay sample, zero reported losses at the checkpoints |
| Continuous sound | One start, two parameter changes and one stop, no dropped events |
| Audio replay | 96,000 stereo frames at 48 kHz matched the native 16-bit samples exactly across seven Wasm block sizes |

The two authorship sessions have different revision IDs. The [verifier](../../../tests/harbour/effects_report.py) checks the package locks, all recorded checkpoints and the entire exported file set before accepting their results together. Audio is mixed after restoring the game. The sound comparison does not measure a physical speaker.

## Correct profiler attribution

The measured 40-tick guest alternates scalar and batched reads. Both charge the recorded host time to `exchangeMs`. The sample medians were 0.04258 ms for scalar reads and 0.03833 ms for batches. The grouped case made 129 host calls and transferred 14,340 bytes, compared with 513 calls and 2,052 bytes. The extra descriptor traffic matters. Profile the intended workload before choosing a strategy.

## Seeking through persistent GPU effects

A separate local [two-plugin film check](film.json) used Ocean and Atmosphere on the same 240-tick recording. The in-engine preview rendered fourteen selected frames at 640 × 360 with one temporal sample and the explicit seed 6201726. Four independent one-frame jobs requested frames 167, 74, 31 and 128, in that order. Each PNG matched its counterpart in the fourteen-frame job byte for byte.

A fifth job requested frame 74 with the default presentation clock. It differed from the fixed-tick reference at 57,918 out of 230,400 pixels. Of those, 21,029 changed by at least two 8-bit levels on at least one channel. This measures the effect of changing the history policy while keeping the camera and sample seed fixed.

The fourteen-frame job evaluated 241 source ticks. The history cache peaked at 185,856,000 bytes, with 1,486,848,000 bytes of cumulative copies. Measure long shots with [the history counters](../../cinema-plugin-history.md) before choosing an offline policy. This test does not imply cross-device image identity or real-time performance.
