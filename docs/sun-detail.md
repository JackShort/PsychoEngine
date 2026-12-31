# Sun detail cascade

The near sun cascade is sized to the view, at least 18 m across. At 2,048 texels its texel is 8.8 mm, several pixels wide on a surface a metre or two from the camera. The detail cascade adds a finer map for that part of the view: a square 8 m across. It is drawn again when the camera has moved by 6 cm, the sun has [turned far enough](lighting-depth.md#near-and-far-views) or a caster in it changed. It closes most of the gap to virtual shadow maps at close range, without their page tables.

| Profile | Sun map side | Near cascade texel, at its smallest | Detail cascade texel |
| --- | --- | --- | --- |
| Standard | 2,048 | 8.8 mm | 3.9 mm |
| Compact | 1,024 | 17.6 mm | 7.8 mm |
| Mobile | 768 | 23.4 mm | 10.4 mm |

## How it works

The square sits half its width ahead of the camera along the view, or on the focus when the focus is nearer. A camera looking down at the ground close by therefore keeps that ground inside it. It snaps to its own texel grid like the other cascades, so static shadows do not shimmer as the camera moves.

The detail depth is the third layer of the distant cascades' depth array, at binding 37, so it adds no binding. It draws casters frustum-culled to the 8 m square's light-space orthographic bounds through the near depth pipelines, with the near cascade's depth reach of 118 m towards the sun. When the snapped light matrix, sun direction and intersecting casters are unchanged, the pass is skipped; when only dynamic casters change over a stationary background, static depth is restored from a lazily allocated cache before drawing only the dynamic casters.

A sunlit surface inside the square reads the detail cascade first. It blends into the near cascade and the ones beyond across the square's outer 12 percent. Probe updates, traced hits and the far side of skin skip it.

With soft shadows, the blocker search and the largest disk keep the near cascade's limits in metres: a 0.5 m search, or 24 near texels where that is less. A wide penumbra therefore keeps its width across the square's border, and only the smallest disk, 1.15 texels, shrinks with the texel. The compact profile takes four fixed taps unless `softShadows` is asked for.

## Measured at close range

The [fixture](../tests/fixtures/sun-detail.venom) stands a thin wall 0.5 m tall on a white floor under a sun 50° up. A camera 1.16 m over the floor looks straight down through a 30° view at 960 × 540, where one pixel covers 1.15 mm of floor. Edges are 10 to 90 percent widths along lines of floor points 1 mm apart.

| | Standard, near cascade | Standard, detail | Compact, near cascade | Compact, detail |
| --- | --- | --- | --- | --- |
| Texel on the floor | 8.8 mm | 3.9 mm | 17.6 mm | 7.8 mm |
| Pixels across one texel | 7.6 | 3.4 | 15.3 | 6.8 |
| Hard edge (fixed comparison) | 26 mm, 22.6 px | 11 mm, 9.6 px | 19 mm, 16.5 px | 8 mm, 6.9 px |
| Edge at the wall's foot, soft shadows | 16 mm, 13.9 px | 10 mm, 8.7 px | 14 mm, 12.2 px | 6 mm, 5.2 px |
| Penumbra half a metre below the caster, soft shadows | 38 mm | 38 mm | | |

The compact rows were measured without the soft filter, when that profile still compared once per pixel. In each profile the open floor and the inside of the shadow stay within 2 percent of the near cascade's.

## Costs

The layer takes 16 MiB in the standard profile, 4 MiB in the compact one and 2.25 MiB in the mobile one. Only casters intersecting the 8 m detail cascade's light-space frustum are submitted, and unchanged frames skip the pass altogether.

In the fixture's one-wall scene on an Apple M3 Max, the median reading was 0.13 ms. Single readings rose to 0.6 ms as the GPU changed its clock. Reading the extra cascade changed the forward pass by +0.04 ms in both profiles, inside the clock's noise.

## Switch it off for one draw

`shading: {sunDetail: false}` shades from the near cascade as before and skips the detail pass.

- `renderer.report().shading.sunDetail` says whether the switch was on.
- `shading.sunShadows.detail` gives the width, the texel, whether this frame drew it (`drawn`) or reused cached depth (`cached`), its bytes and its timing when timestamps are available.

## Verification

```bash
./scripts/with-env venom test --release packages/render/src/cascades_tests.blood
./scripts/with-env venom test --release packages/render/src/scalability_tests.blood
python3 scripts/author.py tests/fixtures/sun-detail.venom --out target/sun-detail --browser
node tests/e2e/sun-detail.mjs target/sun-detail
```

The Venom tests place the square and check the casters in it, and check that the switch can be turned on and off. The fixture runs in both profiles and requires:

- the detail texel under half the near texel on screen;
- hard edges, and the edge at the wall's foot, narrower than 0.65 times the near cascade's;
- the wide penumbra within 20 percent of the near cascade's width;
- light and shadow away from the edges unchanged within 2 percent;
- no renderer errors.

## Limits

- One square of fixed width, not a virtual shadow map. Beyond 4 m from its centre a surface gets the near cascade's texel. The square follows the first view only. Other views of a split screen get it where they overlap that view, and the near cascade elsewhere.
- Turning the camera moves the square, and with it the band where the detail fades into the near cascade. A surface crossing that band can show a slight change in edge sharpness.
- The detail cascade holds casters frustum-culled to the 8 m square and its 118 m reach towards the sun.
- With soft shadows the smallest penumbra is 1.15 detail texels, 4.5 mm in the standard profile, whatever the gap to the caster.
