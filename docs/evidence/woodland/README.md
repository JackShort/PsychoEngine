# Sparse skinned occlusion and indirect light

[Core 206 image](seal.png) · [Development image](candidate.png) · [Fixture](../../../tests/woodland-light.mjs)

A woodland scene prepared by the independent plugin developer exposed a bright horizontal line through several trees. The export contains ordinary visuals with no active plugins. Replaying tick 8 of build `ffca51f4c86f5d58c203` at 1152 × 648 reproduced the discontinuity on Core 204 and 206. Changing the pitch and camera height moved the line relative to the screen. Switching off the local lights had little effect. The direct pass had no step at the reported trunk.

Three opaque joint envelopes enclosed that trunk sample. One spanned almost 18 m vertically. Probe relocation failed in most of the nearby grid. Fine-grid weights were zero on both sides of the seam and the coarse field changed abruptly as the sample passed a grid plane.

[The player](../../../crates/player/src/visual.rs) now sums projected triangle areas in bind space. The available projected area of the surrounding box sets the denominator. The ratio, capped at one, multiplies material coverage. Both split joint regions and the single-box fallback use this estimate. Skinning bounds still include every weight and both detail levels. The [gather shader](../../../crates/player/src/shaders/light.wgsl) also takes its early return at full fine-grid confidence. Previously it could jump from 10% fine light to 100%.

| Ground camera at tick 8 | Core 206 | Development player |
| --- | ---: | ---: |
| Standard valid near probes out of 3,200 | 1,138 | 2,962 |
| Compact valid near probes out of 1,176 | 552 | 1,109 |
| Standard resolved luma step at x 802, rows 320–321 | +0.061955 | +0.000306 |
| Standard display step at that point, levels out of 255 | +62.8 | +1.0 |
| Largest number of positive steps on one row, Standard | 158 | 39 |
| Largest number of positive steps on one row, Compact | 102 | 38 |

The row count includes every vertical pair with the same nonzero object ID, depth difference under 1 cm and positive scene-linear luminance step over 0.02. Material features can also produce such steps. The six tracked locations were chosen before the fix. All are below 0.003 absolute linear change on both profiles in original, pitched, elevated and sun-only tests. The comparison of raised views uses projected locations, without assuming identical object IDs after camera movement.

- [Standard before](seal-standard.json) and [after](candidate-standard.json)
- [Compact before](seal-compact.json) and [after](candidate-compact.json)
- [Standard arch](arch-candidate-standard.json) and [Compact arch](arch-candidate-compact.json)

The candidate passed the 13 existing Four Banners GI checks on each profile using the same player and the content of `974b3d97e470f6db0b6d`. Measured live leak was 0.49% and 0.88% of the open reference, below the 5% limit. This test uses the development player identified in each JSON. It does not change the sealed exports or establish sustained frame cost.

The estimator treats overlapping surfaces conservatively and a fractional box is still an approximation. The scene's authored branches and ground textures are unchanged. The developer test uses the frozen local woodland and the standard browser harness. Supply the server root, player and content subdirectories, profile and output directory to `node tests/woodland-light.mjs`. Use `--baseline` only when measuring a known failing player.
