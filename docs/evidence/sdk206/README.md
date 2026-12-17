# Core 206 local SDK

[Receipt](receipt.json) · [General light publisher](../../plugin-lights.md) · [Model preparation](../../models.md)

The independently verified local kit has 568 entries. Its `sdk.json` SHA-256 is `2694b002c0424d1f629d746977a3993d5a5065a5f2c30f6ab1ec61c8207824e6`. This is a local Apple Silicon build. It has no renderer changes from the subsequent woodland occlusion investigation.

## Light sources produced by simulation

[Native setup](../../../tests/lamp_publish.py) compiles the documented guest for two packages, exercises it on a blank scene and exports build `174e8e438134dc866180`. [Browser assertions](../../../tests/lamp_publish.mjs) and [measurements](lamps.json) cover interpolation, hold, clearing a channel, camera overrides, contention and rewind. The light changes the linear receiver patch and indirect probe field. Both profiles published 18 lights across two sources in the saturated frame. The renderer admitted 16 and selected 8 for the overlapping tiles.

| Test | Warm linear RGB | Blue linear RGB |
| --- | --- | --- |
| Standard | 0.7243, 0.1231, 0.0362 | 0.0244, 0.1521, 0.6079 |
| Compact | 0.7198, 0.1224, 0.0360 | 0.0241, 0.1504, 0.6016 |
| Film | 0.2391, 0.0413, 0.0128 | 0.0104, 0.0603, 0.2388 |

The film measurement at tick 1 used interpolation 0.5. Returning from tick 5 reproduced both the warm receiver reading and the three probe sums exactly. The numbers refer to these specific cameras and exposures. No plugin acquires this permission automatically.

## Import and export

[The proxy fixture](../../../tests/mesh_proxy.py) verified [all six extremal faces](proxies.json) through the agent API. The exporter previously rejected some bounds after calculating a cell edge using floating-point multiplication. The cooker now snaps outer edges to the authored limits and clamps internal boundaries. [New validation](../../../crates/art/src/visual/validation.rs) reports the model part, node and offending field. The independent package developer repeated the five zero-plugin regressions at 1, 2, 5, 10 and 20 models with unchanged mesh digests and summaries. The 20-model build was `c84233b3205a47b1e9c3`.

A second, isolated GLB test reproduced a failure with five valid parts on Core 191. The original model exports on 206 with a coarse target of 65, 2,900 or the default. Both controls also passed. [Export receipts](models.json) include hashes and part counts. The private source models and the original projects are excluded from this evidence.
