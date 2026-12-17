# PsychoEngine development kit 219

[Verified kit](receipt.json) · [Camera evidence](camera.json) · [Runtime camera API](../../camera-collision.md)

Two standalone projects were reauthored from existing licensed sources. All three Four Banners native routes and both Witchlight routes passed. Separate [object mask checks](../../../tests/camera_collision.mjs) used matching input, ticks and original requested lenses at 768 × 450 on each profile. The camera only changes presentation. All 81 pinned ride digests per profile were unchanged.

| Camera test | Standard | Compact |
|---|---:|---:|
| Four Banners tree, mean area before correction over 29 crossing frames | 41.1167% | 41.1291% |
| Same tree after correction and widening | 0.0180% | 0.0180% |
| Witchlight gate, mean area for five intersecting lenses before correction | 73.8464% | 73.8464% |
| Same gate after correction | 0% | 0% |
| Live follow frames observed through tick 570 | 502 | 522 |
| Warm worker camera solve p95 | 0.540 ms | 0.415 ms |
| Peak consecutive inward step, separate live runs | 1.473 m | 1.527 m |

The [live route](../../../tests/camera_follow.mjs) clicks the portable interface and follows the selected unit in the ordinary player. Every observed request fit the designated subject sphere, agreed with its presented frame and tick, and used exact geometry. Returning to the overview released the arm. The two live runs used different sample times, so their motion and solve costs are descriptive. The full camera framing protects the designated subject, with some peripheral riders cropped sooner. On Standard, visible rider-tag observations in the crossing decreased from 231 to 204 and border contacts increased from 26 to 45.

The version 6 startup manifest is first present in this kit. The plain static representation of this battle exceeds the Compact transfer target. Delivery work continues separately. For instrumented GPU product variants use [220](../sdk220/README.md) or later.
