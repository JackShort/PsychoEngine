# Lighting depth

The player renderer adds depth cues on top of [forward lighting](forward-lighting.md): ambient occlusion traced from the depth buffer, light clusters, sun shadow cascades, refraction through glass and projected decals. Each one follows the graphics profile, can be switched off for a single draw and reports its own GPU time.

## Switch a feature off for one draw

A draw request accepts an optional `shading` object. An omitted member keeps the profile default. A member can only remove work: a feature that the profile lacks cannot be forced on, and an unknown member rejects the request.

```js
r.draw(game, JSON.stringify({eye, target, fov, shading: {ambientOcclusion: false}}))
```

`renderer.report().shading` holds the settings that the last draw resolved, one object per feature. Where the device supports timestamp queries, each object carries a `timing` member measured on a completed earlier frame, with that frame's number. A missing measurement has an explanation instead.

| Member | Feature | Timed passes |
| --- | --- | --- |
| `ambientOcclusion` | Horizon ambient occlusion | `traceMs` (shared with the sun contact shadow), `filterMs` |

## Ambient occlusion

Ambient occlusion replaces the earlier three-direction depth comparison, which darkened the whole pixel by at most 14 percent. The new pass integrates the visible part of the hemisphere above each opaque surface from the depth buffer and applies the result to ambient light only.

The trace runs at half resolution in the `contactTrace` compute stage. For each texel it takes a few screen directions, rotated per pixel, and walks outward on both sides in world-space steps up to 1.1 m. Each side keeps the highest horizon it finds. A sample loses influence as it nears the radius, so a distant wall does not darken an open floor. The visible arc between the two horizons is weighted by the cosine to the surface normal, which comes from depth differences. A flat open surface returns exactly one.

The `contactFilter` stage then averages a 5 × 5 neighbourhood. It compares each neighbour with the depth plane of the centre texel, so a wall seen at a grazing angle filters as one surface while a silhouette stops the kernel. The composite upsamples the result with depth weights.

The forward pass stores, in the alpha of the opaque color target, the share of each pixel's light that came from indirect diffuse and ambient specular terms after aerial perspective. The composite scales the occlusion by that share. A crease in direct sun or lamp light therefore keeps its direct light, and emissive surfaces are unaffected. Transparent surfaces, particles and water draw after the opaque share is written and receive no occlusion.

| | Compact | Standard | Film |
| --- | --- | --- | --- |
| Directions × steps per side | 2 × 3 | 3 × 4 | 6 × 6 |
| Depth samples per texel | 12 | 24 | 72 |
| Largest screen reach | 12% of height | 18% of height | 20% of height |
| Resolution | half | half | full, inline |

Occlusion fades out between 80 and 112 m from the camera and where the radius covers fewer than two pixels. Live frames change the direction pattern with the temporal jitter so that the temporal resolve integrates more directions. With `jitter: false` the pattern is fixed and the result is deterministic. Film frames have no temporal history, so they trace more directions at full resolution inside the composite.

The pass also carries the existing short sun contact shadow in the same texture, so `traceMs` with occlusion off is the cost of that shadow alone. On an integrated Radeon 890M at 1280 × 720 the standard profile traced occlusion in about 0.45 ms and filtered it in about 0.07 ms. The compact profile traced it in about 0.29 ms at the same size.

### Limits

Occlusion sees only what the depth buffer holds. Geometry behind the camera, outside the frame or hidden behind a nearer surface casts none, so occlusion can change at screen edges and as an occluder leaves the view. Thin objects occlude like thick ones. Skinned and animated meshes take part through depth like any other opaque surface. Normals come from depth, so a normal map does not change the occlusion.

## Verification

```sh
cargo test --locked -p player quality
cargo test --locked -p player --test wgsl
python3 scripts/author.py tests/fixtures/lighting-depth.psy --out target/lighting-depth
node tests/lighting-depth.mjs target/lighting-depth
```

The Rust checks cover profile settings, per-draw overrides and shader validation. The browser fixture draws each feature against a control with that feature switched off, in both profiles, and compares resolved linear light. For occlusion it requires a darker wall crease and box base, an unchanged open floor and wall, and less darkening at a box base that a lamp lights directly. It writes `lighting-depth.json` and one screenshot per feature under the output directory. Use a fresh output directory on each run.
