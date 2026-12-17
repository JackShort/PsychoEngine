# Foliage during delayed detail requests

A masked prototype can contain hundreds of small leaves with real gaps. Counting the projected area of its rectangles overstates what a camera sees. Scattered placements can also share an object ID with imported masonry.

## What gets cooked

For every ordinary prototype whose parts explicitly declare `leaves: true`, the cooker considers only those material slots. It does the same for the procedural conifer's two needle atlases. The near fallback can draw a compact suffix of original triangles when the selected level is still in transit. The existing distant range, shadow range and finished detail page stay intact. The suffix has no new renderer path.

The cooker groups triangles on shared position and UV edges within each leaf material. This keeps a two-triangle leaf together even when its diagonal uses duplicate vertex indices. It skips islands already represented in the parent and those larger than 64 triangles. From 22 model-space directions it estimates where the parent has too few overlapping leaf layers, then chooses complete islands by marginal coverage per byte. Every stored vertex keeps the fine position, normal, UVs, atlas scale, tint and material class. The same wind and opacity shaders run on the copied faces. The estimate never changes a fragment's opacity.

The initial selection has a 52 KiB raw allowance per scenery package, charged in KiB units, with at most 32 KiB per prototype and six candidate evaluations. Dense crowns may use [one additional 20 KiB reserve](#extra-source-leaves-on-dense-crowns), for a 72 KiB raw maximum. Raster work, candidate sizes and projection records have hard limits. The parent remains usable if a limit precludes support. No new data ships for projects without eligible assets.

## Measure the same wait

Use `tests/foliage.mjs` on a private Four Banners build. The arguments below assume `build` holds its build ID and `root` points to the folder containing the `app-` directory.

```sh
node tests/foliage.mjs --root="$root" --client="app-$build" --content="app-$build" --out=target/foliage-check
node tests/foliage.mjs --root="$root" --client="app-$build" --content="app-$build" --compact=1 --out=target/foliage-check
```

The first probe reproduces the [motion sweep](motion-sweep.md#streaming-coverage). Four rotations, another time at wind 1.55 and a still-air control give 15 observations per subject. The test holds simulation at tick zero and reads GPU object and material IDs at 512 × 320. It loads imports first on one fresh player and canopy first on another. Both orders must converge. A pixel qualifies for the main count if its distance from the resident silhouette edge is greater than five pixels in the Chebyshev metric. The report includes two- and nine-pixel checks as well as the full silhouette, exterior pixels and submitted instance triangles.

For a paired comparison add `--reference=target/foliage-before` using the same web player, scene, gameplay bytecode and detail pages. The comparison requires identical fully loaded masks and triangle counts. Every view must have no increase at any interior threshold, in uncovered area or in excess pixels. At least one interior count must improve.

## Paired WebGPU evidence

The [paired measurements and page hashes](evidence/foliage.json) used the player and pages from sealed build `67bd8705644a44fe6b35`. The candidate was an offline replacement of just the foundation geometry and its index in a separate test copy. The shared-ID view named `coping` also sees the forest. On its original Standard bearing all 25 missing pixels were on needle materials 53 and 54. Loading only the imports page produced none of those holes.

| Subject | First bearing, Standard | All 15, Standard | First bearing, Compact | All 15, Compact |
|---|---:|---:|---:|---:|
| Spruce | 551 → 0 / 5,496 | 9,163 → 16 / 91,748 | 0 → 0 / 1,537 | 0 → 0 / 24,627 |
| Broadleaf | 15 → 2 / 498 | 377 → 221 / 12,799 | 15 → 2 / 498 | 377 → 221 / 12,776 |
| Shared ID 1003 | 25 → 0 / 57,357 | 128 → 6 / 787,720 | 0 → 0 / 50,369 | 39,201 → 342 / 936,554 |

The foundation gained 53,048 raw bytes and 28,586 bytes under the test's gzip level 6. The original Standard conifer approach submitted 167,782 instanced triangles while waiting, up from 166,548. Loaded submissions stayed at 285,266. Cameras close to overlapping vegetation are especially demanding in Compact. Under either profile, the added geometry left exterior counts unchanged across all tested views. Existing broadleaf excess and small gaps remain measurable. These counts describe that fixture and those camera paths.

## Extra source leaves on dense crowns

A large leaf triangle can cover almost no pixels once its texture cuts out the background. For one dense prototype per package, the cooker can spend **up to 20 KiB more** on leaves that cover remaining gaps. It preserves the original selection. The model must declare exactly one leaf slot with a single matching surface asset. Both assets must allow distribution, and the 256 px surface packet must carry the `ALPHA` and `LEAVES` flags. The detail mesh must contain at least 512 eligible UV islands and four times as many leaf faces as the parent. Cropped grass retains its existing support path. Neither the project name nor any placement, game camera or replay is an input.

The second pass uses 384 local projections. A Halton sequence varies azimuth, elevation, range, scale and wind. Each projection samples a 64-pixel strip through the center of a model scaled to a nominal diameter of 256 pixels. The opacity estimate follows the perspective UVs and mip pyramid. The lookup only skips trilinear filtering when the entire cell is on the same side of the cutoff. It has no effect on rendering or source alpha.

Pixels farther inside the silhouette get more weight. Each overlapping leaf gets a share, and height bands keep sparse branches represented. Covered pixels add no demand. The selector copies remaining complete islands by marginal coverage per byte, capped at the detail triangle count. It can consider 131,072 hits per view and project 131,072 vertices across both levels in a view. Unavailable textures or an exhausted projection budget leave the original selection intact.

### Measurements with the SDK 206 player

The [paired measurements](evidence/g10-crown-support.json) compare an isolated Four Banners scenery packet with a variant that changes only the foundation and scene index. The cooker kept all 134 existing beech support quads and copied 134 more from the same 7,010-quad source. An independent check matched every copied triangle to its resident vertices, including UVs, normal, tint, material and tag. It also compared 31,645 unchanged coarse and other support triangles. The resident canopy packet stayed byte-identical.

The counts below compare the waiting beech silhouette with the fully resident one. Silhouette XOR counts all missing and excess pixels. Each bearing contributes three observations with different wind or time settings. Repeated upload orders count once.

| Profile | Sectors | Missed over 2 px | Missed over 5 px | Missed over 9 px | Silhouette XOR |
| --- | ---: | ---: | ---: | ---: | ---: |
| Standard | 17 | 16,548 → 13,194 | 767 → 432 | 9 → 0 | 455,605 → 444,331 |
| Compact | 17 | 16,522 → 13,167 | 764 → 428 | 9 → 0 | 455,676 → 444,401 |
| Standard | 23 | 23,503 → 18,880 | 1,024 → 619 | 3 → 0 | 618,022 → 602,387 |
| Compact | 23 | 23,492 → 18,864 | 1,024 → 618 | 3 → 0 | 618,081 → 602,441 |
| Standard | 19 | 18,725 → 14,828 | 773 → 516 | 8 → 8 | 513,183 → 499,997 |

For every bearing and wind sample, the exterior count, loaded mask hash and loaded triangle count stayed the same. No interior count increased. The 19-sector check retained all 8 misses among 1,444 deep pixels. Its five-pixel count improved. The record identifies each bearing with a deep miss.

Each affected near tree submitted 268 more triangles while waiting for details. The original bearing had three such instances. The isolated foundation gained 20,368 raw bytes. Across the foundation and scene index the Rust packers measured 7,653 extra gzip bytes or 13,728 extra Brotli bytes. The Node probe uses a different gzip encoder. A separate full scenery cook included the opaque wall changes. Together the two changes added 31,129 raw bytes, 13,461 gzip bytes and 10,360 Brotli bytes across those two files. The figures exclude other startup resources. The comparison used matching compiler settings and kept all 24,950 ordinary triangles unchanged. An optimized single-threaded native replay under concurrent load took about two additional seconds of offline work on this crown.

These samples cannot guarantee coverage at arbitrary angles. A software check on 448 unseen synthetic views found 413 deep misses before and 252 after, normalized to a height of 320 px. A further test applied the chosen cards to all 16 placements at 24 views each. Deep misses fell from 68 to 47 on each profile. All 16 placements improved in aggregate over 5 px. The measurement record lists the software estimates separately.

Run `cargo test -j1 -p art --features cook refinement::foliage::` for eligibility, opacity, projection and budget checks. Use fresh output directories for each sweep with the commands above. Add `--sectors=17` for both upload orders, then `--sectors=23 --reverse=0 --material=0` for the one-order stress test. The independent check replaces 23 with 19. The geometry check below reads the two app directories directly.

```sh
node tests/foliage-source.mjs "$root/$before" "$root/$after" beech
```

Here `before` and `after` are app directories relative to `root`. The last argument selects a masked prototype by name. The source check verifies that the original UV islands remain complete and that every new triangle comes from the same detail page.

### Reusing the rounding remainder

The current selector can add a few upper leaves to the 268-card result above. It reuses **at most 1 KiB** left by rounding already allocated support to whole KiB and by the dense pass. Total leaf support remains capped at 72 KiB. The prospective expansion waits until every other mesh and support range has its allocation. If the scene would exceed either the vertex or index limit, the cooker discards the expansion. Existing projects with no eligible dense crown take the original path.

The extra 64 projections sample elevations from about 26° to 64°. The selector scores interior loss without favoring a vertical trunk. Conservative scanline spans reduce the number of raster samples. The two dense passes share the limit of 268,435,456 actual samples and 1.5 million hits. The first pass also retains its original bounding-box budget. If the upper pass exhausts a limit, its candidate leaves do not enter the packet.

The [upper-canopy measurements](evidence/g10-crown-upper.json) retain the earlier pair as controls. In this scene the existing three allocations left 88, 112 and 112 bytes unused. Two more complete source quads cost 304 bytes. Leaf support now totals **73,720 of 73,728 bytes**. Those last eight bytes represent unused capacity for this cook. Other projects can retain the full prior allocation. The change adds four triangles per affected waiting tree, up to twelve in a measured view. It changes neither ordinary distance ranges nor loaded pages.

| Check | Views | Profile | Missed over 5 px | Missed over 9 px |
| --- | ---: | --- | ---: | ---: |
| Software, 16 placements | 384 | Standard | 3,325 → 3,294 | 47 → 42 |
| Software, 16 placements | 384 | Compact | 3,309 → 3,278 | 47 → 42 |
| Software, unseen sequence | 384 | Standard | 3,645 → 3,636 | 109 → 108 |
| WebGPU, 19 sectors | 57 | Standard | 516 → 516 | 8 → 8 |
| WebGPU, 23 sectors | 69 | Standard | 619 → 617 | 0 → 0 |
| WebGPU, 23 sectors | 69 | Compact | 618 → 616 | 0 → 0 |

No measured view regressed. The unseen sequence retains 108 deep misses among 16,919 tested pixels. The WebGPU checks used the same SDK 206 player, camera, wind and code as above and one upload order. The new 17-sector check used the software projection only. No claim of perfect coverage extends beyond the sampled views.

The native replay used 165,427,777 raster samples for all 448 projections. Two interleaved runs per version measured about 0.25 additional CPU seconds on this crown during cooking. With the separate opaque changes, the foundation and index together gained 31,433 raw bytes, 13,586 gzip bytes or 10,861 Brotli bytes against the original scenery. The final two cards contributed 304 raw, 125 gzip or 501 Brotli bytes of that change. These figures cover just those two files.

## Ground cover and grazing views

The [paired surface study](evidence/g10-surfaces.json) uses an isolated Witchlight shrine, the summit's terrain and its HDR environment. The comparison keeps the same cooked materials and simulation state. The card geometry is generated by the player. These are ground plants that are always resident. They have their own object ID, 1002.

A named `terrain.surfaces.cover` rectangle can cut through the leaf artwork. One Wild Grass crop already had opaque texels on 93% of its right edge in the 512 px atlas. Changing only the mip level could never remove that edge. The player now aligns the foot of each spray with the terrain and narrows it in proportion to the tuft's aspect ratio. Wind bends the tips while roots remain anchored. The normal's spare byte encodes the card width coordinate. Vertex occlusion varies from 163 to 255 along its length. Those two coordinates feather the exposed sides and stagger the tips in every coverage test, including shadows. The vertex count, stride, index count, bindings and texture budget stay the same.

Measured silhouette lengths count horizontal and vertical runs of at least eight pixels with a continuous exposed side. This proxy includes real upright stems. It is useful alongside the remaining visible area.

| View | Straight edge pixels, prior → current | Ground cover pixels, prior → current |
|---|---:|---:|
| Standard shrine | 1,178 → 644 | 15,980 → 13,807 |
| Standard hillside | 2,845 → 1,696 | 53,337 → 47,392 |
| Compact shrine | 413 → 120 | 4,860 → 4,171 |
| Compact hillside | 1,087 → 561 | 18,274 → 16,120 |

At very close range the grass still shows disconnected fragments of the original atlas. Select a rectangle containing a complete rooted plant with transparent side gutters, or place a full model for a close shot. The nearest Compact view lost 34% of its visible grass area. A small part of that foreground was a solid cropped rectangle.

Two additional controls separate background artifacts from geometry. On a flat scene a hard angular cutoff in the light shafts produced a diagonal seam. A smooth fade reduced the largest red-channel step across that line from nine levels to one on both lenses. The sky also fades unresolved cloud noise before its horizon clamp. Looking over the [ocean](water.md), distant horizontal luminance variation fell from 3.89 to 0.83 levels on Standard. The nearby water measurement moved from 3.17 to 3.16. The tradeoff is softer distant detail.

GPU timestamps came from two 96-frame batches per player and camera, with other work running. Median Standard frame spans changed from 4.65 to 5.22 ms at the shrine, 3.31 to 3.42 ms over the hillside and 6.92 to 6.68 ms over the ocean. All Compact differences were below 0.1 ms. The releases also contain unrelated changes, so these measurements cannot assign a cost to one shader.

## Reading a shaded crown

Scanned leaves and conifer sprays can carry vertex tint and exposure as well as measured reflectance. The fixed tree path applies the tint as a linear multiplier. This avoids darkening a shaded needle twice. Regular grass and imported model material colors retain their original conversion. A low-frequency variation in leaf color uses an existing detail sample on fixed crowns.

Leaf materials and explicit foliage coatings see two diffuse lobes. The visible side reflects sunlight and the reverse side transmits a green-weighted share. Transmission peaks when the sun is behind the leaf. Both lobes use the same shadow lookup, with its offset facing the light. As a result an opaque roof can block the direct transmission. The effect also appears in the direct-light diagnostic.

The first-order irradiance stored by the probe grid is affine in the surface normal before clamping. This allows both hemispheres to share a single probe gather. For transmission weight `t`, the first-order identity is

```
I(n) + t I(−n) = (1 + t) I(n (1 − t) / (1 + t))
```

The approximation uses a shared weight of 0.56 for direction and a per-channel gain. This also broadens visibility weighting and reduces the position bias. Visibility, clamping and higher-order sky data prevent exact equivalence to two independent lookups. The model assumes a thin sheet and does not trace thickness or internal multiple scattering. Near local lights still use the ordinary reflected lobe.

### Repeat the camera comparison

Save the report from `tests/foliage.mjs`. The lighting probe uses its camera positions with every surrounding occluder visible. For a paired run, hold the scenery and camera file fixed, then specify the first result directory with `--baseline` on the second run.

If you have the two clients and scenery under the same test root, use the following from `engine/`.

```sh
node tests/foliage-light.mjs --root="$root" --content="$content" --client="$before" \
  --cameras=target/foliage-report/standard.json --out=target/leaf-before
node tests/foliage-light.mjs --root="$root" --content="$content" --client="$after" \
  --cameras=target/foliage-report/standard.json --out=target/leaf-after \
  --baseline=target/leaf-before
```

Use `--compact=1` in both runs and separate output paths for Compact. To select different shots pass `--ids=2,16,30`. An array in `--cameras` can also supply explicit `{name, tag, eye, target, fov, seconds, wind}` rows with unique names. `--zoom=0` keeps just those positions. The default adds a second pass 32% closer with the target raised 1.15 m. The probe records RGB means, sample counts and the standard deviation of display luma over visible material pixels. It checks matching lens, digest, IDs, visible material masks, direct triangle counts and resident geometry. The input scene and code must remain unchanged.

### Matched WebGPU measurements

The [48-pair report](evidence/g10-leaf-light.json) uses the same archived Four Banners scenery on players 188 and 192. The camera, simulation digest, visible target material masks and geometry counts matched for every pair. The second player also contains other code changes. An isolated run with the new leaf shader on player 188 gave the same aggregate luma figures to two decimal places. PNG hashes can vary across repeated captures, so the acceptance checks use the visible masks and report the measured brightness.

| Profile and surface | Visible samples | Mean display luma | Standard deviation |
| --- | ---: | ---: | ---: |
| Standard conifer | 313,275 | 35.81 → 43.92 | 18.21 → 22.77 |
| Standard broadleaf | 1,036,075 | 61.05 → 62.04 | 38.17 → 39.49 |
| Compact conifer | 340,780 | 35.01 → 42.99 | 17.05 → 21.53 |
| Compact broadleaf | 1,021,344 | 60.06 → 61.75 | 38.36 → 40.09 |

The increase in contrast helped separate branches previously lost in dark regions. Individual leaf cuts still alias against the sky. While the detail page is in transit, the original broadleaf fallback has much larger leaves.

An isolated ABBA timing study used player 188 and changed only its leaf shader. With 336 frames per variant on each profile, median forward GPU time rose by 0.215 ms in Standard and by 0.064 ms in Compact. The p95 total GPU time changed from 5.48 to 5.65 ms and from 6.05 to 5.37 ms respectively. These short 960 × 540 runs shared a busy machine. The sustained performance gate requires separate testing.

## Card UVs on uneven texture sheets

A branch can extend across a nominal atlas cell even when the source image has transparent space between neighboring branches. A regular UV grid then clips the tip. The surface cooker can recover disjoint, upright silhouettes from opacity and put the transparent gutters back between cards.

The procedural conifer uses this for its six crown cards on `spruce-tip` at surface slot 21 when `pine-spray` and `beech-bark` also exist. The other two sheets, imported meshes and their artist-assigned UVs stay unchanged. The reusable `art::material::cutouts::resolve::<N>` accepts a slot and column count. The public engine cooker passes the packaged surface reader. Geometry-only Rust callers of `cook` and `cook_with_models` retain their existing UVs.

Set `settings.cardAtlas` on `asset.import` or `fab.import`. The packaged top-level value in asset settings overrides either preserved recipe.

| Value | Result |
| --- | --- |
| Omitted | Fit only an alpha and leaf sheet with a complete, unambiguous layout where a silhouette crosses a nominal grid line. Regular or ambiguous sheets keep their old UVs. |
| `false` | Keep the legacy mapping, including the separate apex UVs. |
| `true` | Require the fit even on a regular grid. Require opacity at the expected slot. An ambiguous fit fails the build. |
| Array | Use the supplied regions in order. For this slot give six normalized `[left, top, right, bottom]` rectangles, with origin at top left and strictly positive area inside the unit square. Region zero is also the apex. |

The fitter reads the highest packaged tile up to 512 px at cook time. It groups eight-connected alpha values from 38/255 upward, ignores tiny components up to a total of 2% of qualifying pixels, then requires all six islands in two disjoint rows of three. A branch's lower strip estimates its stem. Crops leave side and top breathing room of roughly one twelfth, limited by the midpoint of each gap. A different layout or a rotated sheet should use authored rectangles. No texture pixels, runtime bindings or triangle counts change.

For example, this local material recipe maps uneven columns in a two-row sheet.

```json
{
  "kind": "surface",
  "slot": 21,
  "flags": 3,
  "cardAtlas": [
    [0.00, 0.00, 0.40, 0.50], [0.40, 0.00, 0.65, 0.50], [0.65, 0.00, 1.00, 0.50],
    [0.00, 0.50, 0.25, 1.00], [0.25, 0.50, 0.70, 1.00], [0.70, 0.50, 1.00, 1.00]
  ]
}
```

Run `python3 -B tests/foliage-atlas.py --engine target/release/engine --client target/client` to generate synthetic sheets, import them into a fresh project, build and verify seven web exports, compare all card UVs, and reject three invalid or ambiguous author choices. The test varies settings on identical image bytes and verifies that every other byte of the two geometry pages stays fixed.

### Atlas study

The [paired report](evidence/g10-cutout-atlas.json) uses the archived Four Banners geometry. A private cooker matched the staged UVs on all 512 foundation and 2,352 detail vertices in this material. At the near opacity threshold of 75, the total source samples included by the crops rose from 52,119 to all 54,472 on the 512 tile and from 14,172 to all 14,759 at 256. Side and top contacts in the outer two texels at 512 fell from 663 to zero. At 256 the one-texel contacts fell from 177 to zero. The bottom stem intentionally reaches the card foot.

The second measurement concerns switching geometry as pages arrive. Each delayed object-ID mask is compared with its **own** resident mask, which also changes with the new UVs. Each sector includes two wind times and a still-air control. The conifer has no delayed-detail change in Compact at the isolated camera, so the shared forest ID is also measured. The forest can include unrelated objects.

| Player and orbit | Subject | Changed pixels | Missing more than 5 px inside | Missing more than 9 px inside |
| --- | --- | ---: | ---: | ---: |
| 195, 24 sectors | Standard conifer | 37,395 → 36,153 | 51 → 64 | 10 → 13 |
| 195, 24 sectors | Standard forest | 12,984 → 12,981 | 175 → 176 | 1 → 2 |
| 195, 24 sectors | Compact forest | 17,855 → 16,749 | 362 → 327 | 129 → 169 |
| 198, 23 sectors | Standard conifer | 35,878 → 34,827 | 40 → 53 | 6 → 5 |
| 198, 23 sectors | Standard forest | 11,094 → 11,126 | 3 → 5 | 3 → 4 |
| 198, 23 sectors | Compact forest | 18,353 → 16,898 | 2,775 → 1,995 | 1,445 → 910 |

The default favors preserving complete silhouettes and fewer overall changes in the conifer and Compact forest. It has a small Standard interior penalty on both larger sweeps. Deep Compact misses also vary by angle. Use `false` when an existing composition depends on the original clipping or when matching a pinned build. Both original and fitted variants use the same placement seed, mesh counts, simulation, wind, lens and material bytes.

## Broadleaf scale on distant meshes

A reduced canopy can use one enlarged quad in place of several leaves. The original photograph then shows a single oversized blade with broad veins. The prototype cooker can shade each of those quads with a spray of smaller blades sampled from the same licensed surface. Four Banners uses the same 648 parent quads and 7,010 resident quads as before. The scene still uses the original leaf geometry and texture for material IDs, wind, visibility and shadow coverage.

With an [approved cached source](fab.md), pass `kind: "prototype"` to `fab.import`. The following is one entry in `settings.parts`. The material in slot 24 must already be present, with alpha and leaves enabled.

```json
{
  "node": 4, "slot": 24, "leaves": true,
  "triangles": [320, 3840], "expand": [3.6, 1.2],
  "leafClusters": true
}
```

Use `leafClusters: true` to require the bake when the project builds. Use `false` to keep the original shading. Omitting it permits automatic selection on parts declaring `leaves: true`. Both mesh and surface must have distribution permission and recorded uses. The original asset digests, attributions and license terms remain authoritative. A new source or grant is never inferred from a generated material.

Selection checks a single centered blade in the 512 px mask, a unique part on its slot and a pair of independent quad meshes with matching UV corners within each mesh. The parent needs at least 16 cards and the detail mesh at least five times as many. The mean parent card area must be 5.76 to 16 times the detail area. Separate islands, cropped atlases and unrelated surfaces normally skip the bake. An artist can disable it if a stylized sheet meets these tests.

Each level gets at most one additional material. An explicit request takes priority, then stable asset order and part order. Up to four distinct candidate masks can be decoded. Eligible meshes using the selected source share the same result. Multiple required sources fail with a build error. Slots below 24 stay reserved. A free slot must fit within one slice of the existing arrays, so very sparse or full projects keep their old materials in automatic mode. The initial packet must fit in 8 KiB and all three packets together in 256 KiB.

The derived material is named `<surface-id>/leaf-clusters` in `scenery.json`. Its digest covers the ordered 64, 256 and 512 px packets with their slot bytes normalized for transfer between levels. The cooker rotates tangent normals with the individual blades, shades overlaps and preserves the original opacity channel independently at every packaged resolution, including older independently resized masks. A signed marker in the fourth normal byte selects the shading layer on enlarged quads. Fine leaves and copied support triangles have no marker. The vertex stride, UVs, sampler count and fragment texture reads stay the same.

### Follow the generated texture back to its source

Use [`asset.inspect` with `variants:true`](fab.md#generated-material-identity) on the prepared surface. Compare its `leafClusters` entry to the bytes in each exported texture tier and to the part that references the generated slot. An available candidate can be absent from the exported game. This is useful when checking that a distant mesh uses the intended foliage texture after deduplication. Inspection does not cook a replacement into the live project.

### Paired broadleaf measurements

This earlier shading study used the original support geometry. The [dense crown study](#extra-source-leaves-on-dense-crowns) above keeps that shading and tests the extra leaves separately.

The [comparison record](evidence/g10-broadleaf-response.json) covers verified standalone packages of the existing Four Banners source. Both used the same archived client. At WebGPU shader creation the private test harness supplied the new material selection to the treatment. An older experiment that changed the coverage mask was rejected. On the 23-sector sweep it increased the deepest misses from three to four on each profile and increased the total silhouette differences.

For the selected shading-only bake, **all 2,052 pairs of GPU observations matched** across the broadleaf, conifer and shared forest ID. These include intermediate and final page sets. The table counts the final page set once per bearing and wind sample. Each number below applies equally to both builds.

| Profile and orbit | Broadleaf views | Delayed vs resident XOR | Misses over 5 px inside | Misses over 9 px inside |
| --- | ---: | ---: | ---: | ---: |
| Standard, 23 sectors | 69 | 618,022 | 1,024 / 54,030 | 3 / 1,483 |
| Compact, 23 sectors | 69 | 618,081 | 1,024 / 53,957 | 3 / 1,479 |
| Standard, 17 sectors | 51 | 455,605 | 767 / 39,372 | 9 / 1,544 |
| Compact, 17 sectors | 51 | 455,676 | 764 / 39,337 | 9 / 1,544 |

Eight lit views at 960 × 540 compared the waiting tree with its own resident image. With all materials loaded, mean absolute luma error fell from 19.595 to 19.498 on Standard and from 19.672 to 19.578 on Compact. With just the startup materials at the first exposure, the errors fell from 20.042 to 19.867 and from 19.951 to 19.772. The harness verified the 256 px original and 64 px derived layer before drawing. At one-pixel offsets Standard parent contrast rose from 9.88 to 10.18 against resident contrast of 11.74. The leaf material itself darkened by about two display levels. The large outer card shapes and holes listed above are still visible from some angles.

The package kept its original Fab credits and both upstream digests. The foundation changed only 2,592 marker bytes. It kept its size. The extra texture upload is 3,971 bytes initially and 24,958 or 83,999 bytes at 256 or 512 px. The pair of texture arrays gained 699,048 bytes on Compact and 2,796,200 bytes on Standard. Preferred compressed startup changed from 5,798,004 to 5,795,675 bytes. This small saving depended on better Brotli compression of the foundation. Gzip alone rose from 8,091,116 to 8,094,161 bytes, above both startup targets.

Interleaved GPU timestamps covered three lenses and 288 measured frames per side per profile, once with all pages and once on delayed closeups. The median paired change with all pages was −0.023 ms Standard and +0.079 ms Compact. The closeup changes were −0.012 and −0.004 ms. Concurrent work affected frame times. For example, the pooled Compact 95th percentile with all pages rose from 4.67 to 5.19 ms. Treat these as machine-specific observations.

### Reproduce the comparison

Run `cargo test -j1 -p engine surfaces::leaf_clusters::` to exercise eligibility, digest stability under slot remapping, independent alpha tiers and standalone packaging. The export test supplies synthetic frontend files. It checks source tampering and denied distribution for both the mesh and its surface.

For a browser comparison, cook the same project with the original part marked `leafClusters: false` and with automatic selection. Use both builds under one local test root with the same web player. The following commands assume `before`, `after` and `client` are relative to `root`. Run again with `profile=compact` and `small=1`.

```sh
profile=standard
small=0
d=target/crown-$profile
for side in before after
do
  content=$before
  if test "$side" = after
  then
    content=$after
  fi
  node tests/foliage.mjs --root="$root" --client="$client" --content="$content" \
    --compact="$small" --sectors=17 --out="$d/$side"
done
node tests/foliage-coverage.mjs "$d/before/$profile.json" "$d/after/$profile.json"

node tests/foliage.mjs --root="$root" --client="$client" --content="$before" \
  --compact="$small" --out="$d/cameras"
node tests/foliage-light.mjs --root="$root" --client="$client" --content="$before" \
  --compact="$small" --cameras="$d/cameras/$profile.json" --ids=15,16,17,18 --zoom=.32,0 --out="$d/lit-before"
node tests/foliage-light.mjs --root="$root" --client="$client" --content="$after" \
  --compact="$small" --cameras="$d/cameras/$profile.json" --ids=15,16,17,18 --zoom=.32,0 \
  --baseline="$d/lit-before" --out="$d/lit-after"
node tests/foliage-response.mjs "$d/lit-before" "$d/lit-after" 51
```

The coverage comparator requires every recorded row to match, including both page orders and every interior threshold. Use `--sectors=23 --reverse=0 --material=0` on both capture commands for the older one-order stress case. The light comparator checks camera, game digest, object and material mask, geometry counts and image hashes before computing display-referred luma statistics. The optional last argument selects the material ID for a separate mean and standard deviation. The other statistics include the entire frame, including buildings and sky.

