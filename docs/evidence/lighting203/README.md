# Shared scene lighting and particle coverage

These are local development measurements. They use player SHA-256 `700331386e1972e3d5c6c54826f2452460899197d2c0efe7647a1db560c6ca08` and host SHA-256 `79e6438be761f4e928098b84e305fb1486353a14afa457b8dbd68a69994f1512`.

## Does a plugin see the lights on the frame it draws?

A [test draw](../../../tests/fixtures/illumination.wgsl) shades studs with the engine's shadow visibility and local light samples. The same shader writes known samples into a row of the linear attachment. The [WebGPU test](../../../tests/illumination.mjs) verifies those samples before display mapping. The [results](photometry.json) include the presented frame, simulation tick, graph reads, residency and readback for fourteen states per profile. They cover moving the caster and light, discolored and restored illumination, removing lights, partly obscured and fully opaque paths, spot cone boundaries and selecting eight sources when a ninth competes.

| Blocked | Open | Color changed |
| --- | --- | --- |
| ![Occluded studs](blocked.png) | ![Open silhouette](open.png) | ![Tinted light](tinted.png) |

The camera in these captures uses real-time shadows. Reallocating the sun maps for film exposed a separate stale binding in this build. Use [the film check](../../../tests/illumination-film.mjs) to test that transition on the corrected host.

## What did the waterfall optimization save?

The two [paired sweeps](waterfall.json) render the same effect at two distances, two times and two flow rates. The first package emits a fragment even where the source blend weight is exactly zero. The second discards those fragments. The full output image matched byte for byte in 16 of 16 comparisons. Within each variant, switching the measurement on also preserved color, tick and simulation digest. These runs isolate the discard change before adding local lighting to the effect.

| Per profile, across eight views | Original | With discard |
| --- | ---: | ---: |
| Sprite fragments written after depth | 706,990 | 496,650 |
| Writes avoided | 0 | 210,340 (29.8%) |

| Original coverage | After discard | Output |
| --- | --- | --- |
| ![Coverage with zero-weight writes](before.png) | ![Coverage after discard](after.png) | ![Waterfall](falls.png) |

The renderer counts writes. The 29.8% reduction alone cannot predict GPU time or fragment shader invocation count. The [independent coverage fixture](coverage-proof.json) checks known overlap, depth rejection, zero blend weight and [saturation](coverage-standard-saturated.png) on both profiles. A count of 2,048 flags a lower bound. No waterfall sample hit that ceiling.

See [scene lighting](../../extension-gpu.md#read-scene-lighting) and [overdraw](../../extension-gpu.md#measure-overdraw) for the public contracts. Reproduce with [the sweep](../../../plugins/vfx/tests/coverage.py), then [compare the two reports](../../../plugins/vfx/tests/compare_coverage.py) from packages that differ only in the discard.
