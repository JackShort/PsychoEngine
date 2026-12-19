# Shadows and shapes of local lights

Use `Light.shadow` to select a visibility method in a scene edit or project program. Omitting the field selects `"proxy"`, the same occlusion hierarchy used by indirect lighting. Choose `"map"` when a source casts a recognizable silhouette, especially from an animated character, an opening or alpha-tested foliage. Use `"none"` for an unshadowed fill. `Light.source` gives the light a size and shape. A size softens mapped shadows with distance from the caster, and a rectangle or tube also lights as an area light.

```js
entity("window", [2, 3, 1], {
  Driver: {},
  Light: {
    shadow: "map", color: "#ffdeb4", lumens: 390, radius: 7,
    source: {kind: "sphere", radius: 0.05},
    spot: {direction: [-2, -3, -1], inner: 21, outer: 35}
  }
})
```

The [complete project](../tests/fixtures/shadows.psy) uses the `scene` helper, a small game program, a moving caster and both kinds of light. A spot uses one perspective view. A point light uses up to six. The direct surface and participating medium shaders compare receiver depth to the same cached depth images. Diffuse bounce and reflection-probe transport retain the proxy hierarchy. The selection and the source are part of project data and its build identity. They stay out of script observations and driven state hashes.

## Light sources

| `source` | Members and ranges | Diffuse light | Highlight | Soft shadow disk |
| --- | --- | --- | --- | --- |
| omitted | none | point | point | none: the fixed comparison |
| `{kind: "sphere", radius}` | 0.001–2 m | point | widened by the ball | the radius |
| `{kind: "rect", width, height}` | 0.01–20 m each | exact for the panel, one-sided | the panel's nearest point to the reflected ray | a disk of the panel's area |
| `{kind: "tube", length, radius}` | 0.01–20 m long, radius 0–1 m, default 0 | exact for the line | the line's nearest point to the reflected ray | half the length plus the radius |

A rectangle faces along the entity's local −Z, with its width along local X and its height along local Y. Only its front lights anything. Its lit side carries the flux of a point light of the same lumens, so straight below it the floor receives about four times what a point gives there, and nothing behind it. A tube lies along local X and sends the light of a point of the same lumens evenly from its length. The light's `radius` must exceed the source's reach (a sphere's radius, half a rectangle's diagonal, or half a tube's length plus its radius), and a rectangle or tube cannot also be a `spot`. Validation reports a `light.source` issue. In an edit, `source: null` removes the source. Interpolation blends two sources of the same kind and steps between kinds.

Every lamp, area lights included, is found through the same [light clusters](lighting-depth.md#light-clusters) and shades in the same walk, so area shapes reach plain surfaces, skin, hair, clear coats and glass alike. A mapped rectangle draws the five faces in front of it and skips the one behind its back.

## Shadow atlas

Every mapped face is a square tile of one depth atlas. A face's tile follows its projected coverage. The wanted size is about the light's radius in screen pixels at its distance, times the profile's detail, rounded to a power of two between the smallest and largest tile. When the wanted tiles exceed three quarters of the atlas, the least important large ones shrink first. The importance is the earlier score: source power, coverage, orientation and the previous selection. A tile keeps its size while it is at most one level too large, and grows only into free space, so a moving camera does not reshuffle the atlas.

| Profile | Atlas edge at most | Tiles | Detail | Static views drawn per frame | Actor compositions per frame | Plugin layers | Memory at most |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Standard | 4096 | 64–1024 | 1.0 | 4 | 24 | 12 × 256 × 256 | 131 MiB |
| Compact | 2048 | 64–512 | 0.6 | 2 | 8 | 6 × 128 × 128 | 32.4 MiB |
| Mobile | 1024 | 32–256 | 0.4 | 1 | 4 | 6 × 128 × 128 | 8.4 MiB |

The memory limit is the atlas at its largest edge, an equal static cache and every plugin layer, all 32-bit depth. The atlas is sized once, when the project loads: the power-of-two edge that holds half of the project's mapped faces at the profile's preferred tile (512, 256 or 128 texels), at least the largest tile and at most the profile's edge. The [shadow fixture](../tests/fixtures/shadows.psy) has 13 faces and takes a 2048 atlas (16 MiB) in the standard profile and a 1024 atlas (4 MiB) in the compact one. Up to 512 views are drawn in a frame, for the first 256 lamps. The earlier array held 12 views of 256 texels (6 of 128 in the compact profile) and sent the rest to the proxy hierarchy.

A face that lies outside the camera's view is culled and draws nothing. A face that is no longer requested is parked: it keeps its tile and depth, so it returns without being drawn again, until its space is needed. Allocation falls back to a smaller tile, then evicts the parked face seen longest ago, then takes the tile of the least important request. A face without a tile uses proxy visibility.

### Static casters and actors

Reuse requires the same projection and the same caster data within the face's range. Changing a light's colour alone leaves its depth valid. Moving a caster redraws only the faces it reaches. Wind on terrain cards redraws every face that holds them.

Rigged actors of the human and horse cast move every frame. When one reaches a requested face, the renderer allocates a second atlas of the same size for static casters. Static depth is drawn into it once. Each frame, every face with an actor restores its static depth into the main atlas and draws only the actors over it, so scenery is not drawn again for an actor walking past a lamp. A project without actors allocates no cache. `staticCache`, `staticBytes`, `composed` and `compositionBudget` report it.

### Plugin layers

[GPU extensions](extension-gpu.md#read-scene-lighting) keep their interface: the same twelve matrices, four-bit layer slots for the first 64 lamps and a depth array of fixed layers. Each frame in which a face changes, the renderer copies the most important valid faces into those layers, nearest texel. It copies only while an extension reads local lights. A plugin therefore sees at most 256 texels per face in the standard profile and 128 in the compact one, and the hard comparison.

## Soft local shadows

A mapped light with a source casts shadows that are sharp where the caster meets the receiver and widen with distance from the caster. The filter searches the light's view around each shaded point for blockers. It reaches twice the source's radius at the receiver, which covers a blocker a third of the way from the source, and at most 16 texels. The mean blocker distance `b` and the receiver distance `d` set the penumbra radius `radius × (d − b) / b`, and comparison taps cover a disk of that radius. Each tap compares against the depth where its ray meets the plane of the receiving surface, so a wide disk on a slope does not shadow the slope itself. The pattern rotates per pixel, and live frames turn it with the temporal jitter.

| | Compact and mobile | Standard | Film |
| --- | --- | --- | --- |
| With a source | single comparison | 8 blocker taps, 12 comparison taps | 16 blocker taps, 24 comparison taps |
| Without a source, or `localSoftShadows: false` | single comparison | rotated four-tap comparison | rotated four-tap comparison |

The penumbra fixture places a spot with a 12 cm sphere source 4 m up, beside a fin 2.5 m tall. Across the fin's shadow edge the light rises from 10 to 90 percent over these widths in the standard profile. The reference casts rays from each floor point to the source past the fin.

| Distance from the fin | Edge where it meets the fin's side | Soft | Fixed comparison | Ray-cast reference |
| --- | --- | ---: | ---: | ---: |
| 0.3 m | 0.56 m up | 4.5 cm | 4.5 cm | 3.8 cm |
| 1.2 m | 1.5 m up | 12.8 cm | 3.8 cm | 12.0 cm |
| 2.4 m | 2.2 m up | 21.8 cm | 6.8 cm | 23.3 cm |

The key spot's tile was 1024 texels at this view, against the earlier 256. The edge widths include about 3 cm from the map texels and the 3 × 3 pixel mean of the measurement.

## Area lights

Diffuse light from a rectangle is the exact irradiance of its polygon, clipped to the receiver's horizon. Light from a tube is the exact line integral of its axis. A highlight moves to the source's point nearest the reflected ray, with the lobe normalized for the source's angular size along each extent, after Karis (2013). The light sent along that direction is the whole source's radiance times solid angle, the same value as the diffuse term. Taking the nearest point's radiance alone gave the fixture's long sources up to 35 percent too much highlight energy. Linearly transformed cosines would match the lobe more closely. They need lookup textures and two more bindings in every forward shader, so they are not used.

The area fixture hangs a 1.6 m × 0.2 m rectangle 1.16 m above a smooth floor (roughness 0.08) and a rough one (0.6), and a 1.6 m tube above another rough floor. The control draws each as a point at its centre with the same intensity.

| Diffuse, area over point, at the floor | Measured | Quadrature |
| --- | ---: | ---: |
| Rectangle, straight below | 3.092 | 3.093 |
| Rectangle, 0.6 m along | 3.512 | 3.520 |
| Rectangle, 1.2 m along, past its end | 3.54 | 3.61 |
| Rectangle, 0.4 m across | 2.996 | 2.997 |
| Tube, straight below | 0.823 | 0.823 |
| Tube, 1.2 m along | 1.164 | 1.164 |

The remaining 2 percent past the rectangle's end comes from the Fresnel weight of the diffuse term, which follows the light's mean direction. Highlights were read in the specular view. A highlight's region is the pixels of at least half its peak joined to the peak.

| Highlight, 960 × 540 | Region, area | Region, point | Energy, area over point | Quadrature of the engine's lobe |
| --- | ---: | ---: | ---: | ---: |
| Rectangle, smooth floor | 396 × 109 px | 70 × 118 px | 1.05 | no reference |
| Rectangle, rough floor | 506 × 145 px | 202 × 178 px | 2.75 | 2.40 |
| Tube, rough floor | 536 × 199 px | 202 × 178 px | 1.18 | 0.99 |

On the smooth floor the rectangle's mirror image is 321 pixels wide.

## Switch a feature off for one draw

Draw requests accept these members of [`shading`](lighting-depth.md#switch-a-feature-off-for-one-draw). Each can only remove work.

| Member | Effect of `false` | Report |
| --- | --- | --- |
| `localShadowMaps` | Every mapped light uses proxy visibility. Tiles are kept for the next draw. | `shading.localShadowMaps` |
| `localSoftShadows` | Lights with a source keep the fixed comparison. | `shading.localSoftShadows`: blocker and comparison taps |
| `areaLights` | Rectangles and tubes light as points at their centres. Spheres keep a point highlight. | `shading.areaLights` |

## Inspect the result

Open a [development session](live.md) and query `renderer.localShadows`.

* `atlas`, `largestTile`, `smallestTile`, `capacity`, `updateBudget` and `compositionBudget` give the profile's settings.
* `requests`, `views`, `cached`, `updated`, `composed`, `fallback`, `parked`, `culled` and `evicted` count this frame's faces.
* `bytes`, `depthBytes`, `staticBytes`, `pluginBytes`, `bookBytes`, `budgetBytes`, `usedTexels` and `freeTexels` give the memory.
* Each entry of `assignments` names its light, face, tile and texels, the wanted texels, range, world-space texel size at one metre, score, age, whether actors reach it, and its state: `cached`, `updated`, `composed`, `proxy` or `parked`. Faces 0 through 5 look along +X, −X, +Y, −Y, +Z and −Z. A cone uses 0 along its own axis.
* `timings` holds one entry per stage measured in the latest resolved batch: `static`, `composition` or `plugin`, with its frame number. A missing measurement has an explanation.

## Costs

Measured on an Apple M3 Max in Chromium 151 (Metal) at 960 × 540. Forward times are medians of six alternating blocks of 64 frames per variant, with the median of the paired differences. This GPU changes its clock under load, and the same frame's forward pass varied by up to 0.4 ms between blocks, so smaller differences are not resolved.

| | Standard | Compact |
| --- | --- | --- |
| Soft shadows, penumbra view, against the fixed comparison | +0.14 ms on a 2.7 ms forward pass | none: the profile keeps the single comparison |
| Area lights, three in view, against points | +0.41 ms on 1.3 ms | +0.39 ms on 1.6 ms |
| 24 mapped lights, against proxy visibility | not resolved: 2.10 against 1.83 ms, paired +0.27 ms | not resolved: 1.44 against 1.46 ms |
| One batch of static depth, while the atlas fills | 0.10 to 0.35 ms for four 64-texel faces | 0.15 ms for two |

The clock keeps one local shadow measurement per 32 frames, so the batch times rest on one to three samples. Each face draws every shadow caster of the scene, as the earlier layers did. A frame that reuses every face draws no local shadow pass at all.

| Memory, `bytes` | Standard | Compact | Earlier layers |
| --- | ---: | ---: | ---: |
| Shadow fixture, 13 faces | 19.2 MiB (2048 atlas, 3 MiB plugin layers) | 4.5 MiB (1024 atlas) | 3 MiB, 384 KiB |
| Local depth fixture, 145 faces | 67.2 MiB (4096 atlas) | 16.5 MiB (2048 atlas) | 3 MiB, 384 KiB |

Neither fixture has a rigged actor, so neither allocated a static cache. The plugin layers are allocated whether or not an extension reads them.

## Verification

```sh
cargo test --locked -p player shadows
cargo test --locked -p player quality
cargo test --locked -p player --test wgsl
cargo test --locked -p world illumination
cargo test --locked -p art scene
python3 scripts/author.py tests/fixtures/shadows.psy --out target/shadow-study --browser
node tests/shadows.mjs target/shadow-study
python3 scripts/author.py tests/fixtures/local-depth.psy --out target/local-depth --browser
node tests/local-depth.mjs target/local-depth
```

The Rust checks cover the allocator's splits and merges, coverage sizing and culling, reuse, actor composition over the static cache, priority under pressure, spot, override and parking cases, rectangle faces, plugin layers, source validation, editing, interpolation and packing, and shader validation. The shadow fixture measures linear light at the centre of a panel. Its moving mesh has `gi: false`, so the transport hierarchy cannot supply its silhouette. It checks reuse after a colour change, updates after moves, and that all 13 faces hold tiles larger than the earlier layers.

The [local depth fixture](../tests/fixtures/local-depth.psy) runs in both profiles against controls with one feature switched off. Twenty-four mapped point lights each stand beside a post with `gi: false`. Every post must cast its own shadow with maps and none without them, every face must hold a tile, and the atlas must fill at its update budget. The penumbra and area rows are described above. They require a soft edge within 35 percent of the ray-cast reference plus the fixed comparison's width, diffuse light within 5 percent of quadrature, and highlight energy within 25 percent of quadrature on the rough floors. It writes `local-depth.json` and screenshots to `local-depth-standard` and `local-depth-compact` in the output directory. Use a fresh output directory on each run.

## Rotated supports and thin panels

The default proxy path first tests axis-aligned bounds. For an opaque rigid piece at least 90 cm long with a longest dimension at least twice its shortest, the renderer can perform a second test against the six transformed faces of its local box. The normals account for reflection, nonuniform scale and shear. This keeps an inclined support from casting a large rectangle through empty space. Mapped lights falling back to proxies, shared plugin lighting, irradiance rays, probe relocation and reflections use the same representation.

When at least 16 dynamic leaves need a plane test, the renderer evaluates eight spatial bins along each axis before partitioning the hierarchy. It favors splits with less projected surface area and falls back to the median for groups with fewer than four leaves or no useful split. Rays skip a whole group on a miss. A ray reaching a rotated leaf first tests its world bounds, then clips against the transformed planes. The same occluder data feeds indirect probes and the [public lighting functions](extension-gpu.md#read-scene-lighting).

Each qualifying leaf may use one spare 48-byte row in the existing 8,192-row hierarchy allocation. Ordinary nodes take priority. Compare `geometry.visuals.orientedCandidates` with `lighting.orientedLeaves` and `lighting.orientedFallbacks`. Under pressure, the remaining leaves still provide their original world bounds. Skinned, masked, blended and deformed shapes continue through the existing proxy paths. Individual boxes approximate the original surface. Choose a depth map when the silhouette inside a box is important.

```sh
python3 scripts/author.py tests/fixtures/beam.psy --out target/tilted-support
node tests/beam.mjs target/tilted-support
```

The fixture compares an inclined beam with a clear light path, a distant control, a real obstruction and a return to the first pose. It samples the direct term in both graphics profiles.

## Limits

* The atlas is sized when the project loads and does not grow or shrink with the view. A camera that sees only distant lights keeps the whole allocation: the fixture's 145 faces take a 4096 atlas (64 MiB) for 64-texel tiles that use 2.4 MiB of it.
* A scene with many mapped lights fills over several frames at the update budget, and faces wait on proxies until drawn. The fixture's 144 faces took 36 frames in the standard profile and 72 in the compact one.
* An angled bias and bilinear depth comparison reduce acne. Fine contacts can detach, sub-texel details can be lost and point-light face seams can be visible. Small tiles make the fixed comparison and the soft filter coarser.
* The penumbra follows the mean blocker distance, so where a near and a distant caster overlap the edge takes a width between the two. The search stops at 16 texels, so a large source seen through a small tile gives a narrower penumbra than its size implies. A rectangle or tube casts a round penumbra of one radius: a 1.6 m tube softens its shadows by 0.8 m in every direction, not only along its axis.
* Highlight energy on the rough floors exceeded quadrature by 14 percent for the rectangle and 20 percent for the tube. On the smooth floor the specular lobe's clamp at its peak keeps the rectangle's highlight under its mirror image's radiance.
* The participating medium and the plugin interface treat rectangles and tubes as points at their centres. Plugins read the hard comparison at the earlier resolution.
* Composition over the static cache is covered by the Rust tests but by no browser fixture, since none of the fixtures has a rigged actor. `tests/illumination.py` stops at authoring on the current main branch, because the plugin's linked shader exceeds the statement cost limit, so the plugin layer copy was not exercised in a browser either.
* The priority system has no guarantee of eventual assignment for every requested view. The shadow mesh follows the normal caster distance and material rules. Camera experiments that replace the light list or inject extra proxy geometry bypass cached visibility for that frame.
