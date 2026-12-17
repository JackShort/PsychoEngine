# VFX WebGPU renderers

This directory builds the presentation graph for the VFX package. The public [GPU extension API](../../../docs/extension-gpu.md) supplies the camera, color and normals. There are no changes to the renderer for individual effects. The guest computes motion, publishes one immutable set of rows per committed tick and never receives GPU visibility as a simulation input.

## Try the portal

Run from the engine root with a matching host, web player and browser harness. Use a new scratch directory. The first step assembles the local package. Installation in the private project checks the package hash and exact grants in `tests/permissions.json`. Review those grants before running.

```sh
python3 -B plugins/vfx/render/test_render.py
python3 -B plugins/vfx/build.py --out target/vfx-local
p=target/portal-review
python3 -B plugins/vfx/tests/portal.py target/vfx-local "$p"
node plugins/vfx/tests/portal.mjs "$p" standard
node plugins/vfx/tests/portal.mjs "$p" compact
python3 -B plugins/vfx/tests/portal-film.py "$p"
node plugins/vfx/tests/portal-clock.mjs "$p"
```

The two Python portal tests accept `--engine PATH` for a pinned executable. Keep its matching SDK and worker scripts available. Use `--direct` on the first test to supply a JSON document instead of resolving the installed preset. Pass `--plan-only` to the film test to inspect the two clocks without launching the GPU. Use `--no-video` to keep PNGs and receipts if no MP4 encoder is available.

Open the exported game in `project/dist/<build>` over a local web server. Hold **Z** to narrow the portal or **X** to widen it. **C** changes the tint to amber. Keys **1–6** isolate sprite, mesh, ribbon, light, distortion and decal, respectively. **0** hides all layers and releasing restores the complete effect. The same instance keeps simulating while hidden. A held key sends typed parameter changes only at transitions. The guest smooths the changes. Radius scales displayed positions around the instance anchor and scales individual widths. The vortex and orbit forces in this preset run around the world origin.

`views-standard` and `views-compact` retain PNGs, PNG hashes, per-row run lengths, a labelled sheet and frame-tagged counters. Each sample restores tick 121, applies input at 122 and runs to 181. A changed display pixel means at least one postprocessed RGB8 channel differs by 8 or more from the all-hidden view. Postprocessing can extend a highlight beyond projected geometry.

The film fixture records 450 ticks and drives nine input cues. It renders a six-second, two-shot sequence at 24 fps and 24 selected frames from the corresponding 60 fps timeline. The movie is silent. The timelines use `startTick = 62 - 30 / fps` and `shutter = 3 * fps` degrees so that the first center and the 1/120 s exposure duration match. The 24 frame pairs occur every quarter second. `motion/clock.json` compares the three actual samples in each exposure. `motion/proof.json` checks the receipts, every committed stream in the exported player, individual GPU poses after both shutter schedules, a backward seek, a checkpoint restore and another camera at the same tick. It counts a new live ID when absent on the preceding tick. This measure omits births lost within a tick. Subpixel and pupil samples can vary with frame index, so the proof reports RGB differences separately from logical state equality.

## Graph and channels

Call `render.build({"slots":2048})` to get the GPU graph and `render.grants()` for its GPU permissions. The slot count accepts integers 1–2048 for smaller compatible guests. The shipped guest uses 2048. Aliases map to WGSL files inside this package. Only the package root and the public SDK are required at runtime.

The simulation publishes dense rows, grouped by emitter and ordered within a ribbon. Different instances of one emitter can interleave. The host clears unused tails. All vectors have four 32-bit floats. Bit fields are packed directly in the last two words of each particle.

| Channel | Maximum bytes | Row layout |
|---|---:|---|
| `particles` | 131,072 | Position XYZ and age in seconds, velocity XYZ and lifetime, linear RGBA, full width in metres and height/width, flags, birth ID. Lifetime zero marks inactivity. |
| `extras` | 32,768 | Previous XYZ in the same row order and rotation in radians. |
| `veils` | 24,576 | Sparse line records at emitter + 16 × instance. Each has start XYZ and effective rate, end XYZ and elapsed seconds, velocity and lifetime, acceleration and support Y, newest tint, count and lower/upper live age plus signed diameter. Negative diameter pauses time. A support of −1,000,000 disables the analytic contact projection. |

The six low bits select sprite, mesh, ribbon, decal, light and distortion in that order. Bit 6 selects additive blending where supported. Bit 7 enables emission. Bits 8–11 enable velocity alignment, soft intersections, axis alignment and a break before a knot. Bits 12–15 select the appearance. Bits 16–23 carry emitter index 0–15 and bits 24–27 select the instance. Bit 28 pauses interpolation.

[Native point lights](../README.md#native-point-lights) use bit 29 instead of the screen-light bit. Classification accepts a native-only particle without registering an unsupported renderer. Other selected renderers, such as a sprite on the same particle, still draw. The host reads `lamps` directly after simulation.

At each committed update `publish` copies the current dense state. No draw advances a birth timer. Per-view compute interpolates previous and current positions, culls candidates, counts visibility diagnostics, fills depth and light bins, computes stable ranks, finds predecessor and successor knots and integrates chord lengths through four radix-eight pointer jumps. Sorting divides log radial distance into 64 bins and keeps source order within a bin. Transparent layers use separate passes. Ribbons retain source order.

| Compositing order | Mechanism | Limits |
|---|---|---|
| Light | Rank luminous projected area and add directionally attenuated radiance to visible opaque surfaces | 16 Standard or 8 Compact. These screen-space lights do not contribute to the engine's GI or shadow passes. |
| Mesh | Instanced triangle bank with per-slot orientation, angular motion, lit or emissive facets and depth writes | The coarse stream is selected below 16 projected pixels on Standard or 24 on Compact. Alpha uses screen-door coverage. Motion uses a velocity and spin estimate. |
| Water veil | 12 × 16 ballistic grid per active velocity-aligned water line with rippled refraction and moving caustic streaks | Uses the real cohort, rate, timing and support plane. A terrain height field is unavailable to the analytic sheet. Individual droplets and contacts remain separate. |
| Distortion, projected decal, alpha sprite | A single scene snapshot supplies depth-guarded displacement, normal and plane constrained decals and soft particle edges | Displacement limited to 12 px per axis on Standard and 6 on Compact. Decals fade over the last 30% of life. They do not filter by material ID. |
| Additive sprite | Camera, axis or velocity alignment with the same lit and emissive styles as alpha sprites | Projected dimensions clamped to 1.45 px minimum and 0.5 × screen height by 1.15 × screen height maximum. |
| Alpha and additive trails | Three Hermite subsegments per chord, bounded tangents and tapered ends | One strip per emitter and instance, split at explicit breaks. No extra per-particle history allocation. |

The default graph submits 16 passes with upper bounds of 489,920 bytes including the frame uniform, 30,720 compute invocations and 516,192 vertices. Counts include inactive slots. Empty geometry clips before rasterization. Additional renderer-owned scene snapshots and normal buffers vary with viewport. The actual byte and vertex totals change with the optional prepared inputs. No adaptive timing feedback, global transparent pixel cap, per-material decal allowlist or autonomous reduced-flash policy is implemented here. Use authored opacity or visibility controls to lower intensity or suppress a layer.

## Prepared inputs

One optional geometry bank and one optional sprite sheet can be bound when assembling a custom package. Rebuild and verify the package after changing either input. The stock graph includes an original beveled crystal and an empty sheet. The optional input functions are build utilities, independent of the project guest.

```python
mesh = render.project_mesh(client, "spindle", revision=revision, piece=0)
graph = render.build({"slots": 2048}, geometry=mesh, atlas=atlas)
mesh_pin = render.geometry_buffer(mesh)
atlas_pin = render.atlas_buffer(atlas)
```

`client` is a session-bound public callable for [models.mesh](../../../docs/model-mesh.md). The helper verifies page pins, LOD, piece and stream indices. It copies one part's rest positions from each LOD, up to 256 triangles per LOD. Both streams share one fitted center and unit diameter. The caller supplies linear material RGB and roughness. Per-particle tint modulates this material. No material maps, bones or live deformation are copied. Keep `provenance` and the returned payload hashes with the build input. Verify redistribution rights separately.

Appearance values 0–5 select the generic sprite, water, flame, leaf, mist and flipbook. A flipbook with no bound sheet remains transparent and increments `missingAtlas`. For `atlas` provide exactly the following fields.

| Fields | Values |
|---|---|
| `columns`, `rows`, `frames`, `tileWidth`, `tileHeight`, `padding` | Integer row-major layout. Dimensions include padding on both sides. Content must remain after padding. At most 262,144 total pixels. |
| `rgba`, `colorSpace`, `sourceDigest` | Straight-alpha RGBA8 bytes or base64, `srgb` or `linear`, and a 64-character lowercase hex provenance digest. Callers validate the source identity. The packed payload has a separate computed SHA-256. |
| `fps`, `interpolate`, `loop` | Rate 0–480 and two booleans. Zero uses normalized particle lifetime. Bilinear and adjacent-frame sampling use premultiplied linear values internally. |

## Diagnostics

Read the `counters` resource at offset 0, size 384, as little-endian unsigned words through `runtime.query`, `runtime.capture` or `render.sweep`. Compare the tick and GPU frame with the requested stamp. Timing samples can describe older frames. The public query reports unavailable timers separately. No timestamp here includes snapshot copies.

| Word indices | Interpretation |
|---|---|
| 0–15 | `render.COUNTERS` starts with tick, frame, live, candidates, centers inside the viewport and centers passing the scene distance test. The remaining words explain sprite totals and rejected rows. |
| 16–79 | Four values per emitter in `render.EMITTER_COUNTERS` order, live rows, candidates, centers passing depth and estimated projected sprite pixels. |
| 80–95 | `render.RENDER_COUNTERS` covers meshes, knots, segments, breaks, decals, light and distortion candidates, selected and suppressed lights, rejected links, appearances and missing sheets. |

The center-depth test is informational. Off-center fragments can remain visible. Estimated quad area sums the clamped width × height for each sprite candidate, capped at one million pixels per row. It ignores overlap and opacity gradients and excludes veils and meshes. Hardware fragment overdraw is unavailable.

## Isolated renderer tests

The static fixtures use deterministic input rows in place of a running guest. These checks exercise WGSL, depth, projected size and camera transitions independently of the simulation. Run with a local SDK containing the browser harness. All geometry and sheet inputs are original test data.

```sh
sdk=../OuterEngineSDK/core-176
d=target/renderer-check
r=plugins/vfx/render
python3 -B "$r/project_fixture.py" "$sdk" "$d/mesh"
python3 -B "$r/fixture.py" "$sdk" "$d/empty" --portal --control
python3 -B "$r/fixture.py" "$sdk" "$d/full" --portal --geometry "$d/mesh/geometry.json"
python3 -B "$r/fixture.py" "$sdk" "$d/dry" --flow 0
python3 -B "$r/fixture.py" "$sdk" "$d/water" --flow 2
for group in empty full dry water
do
  node "$r/browser.mjs" "$sdk" "$d/$group"
done
node "$r/compare.mjs" "$d/empty" "$d/full"
node "$r/compare.mjs" "$d/dry" "$d/water"
```

The portal chambers include two interleaved strips per ribbon view, explicit breaks, both geometry LODs, all six rendering paths, a two-tile sheet, invisible and subpixel cases, and 19 lights competing for the profile cap. The water test repeats the near camera after a reversed view and after restoring a snapshot.
