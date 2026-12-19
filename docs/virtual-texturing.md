# Virtual material textures

A model material can keep a 4096-pixel source. The importer cuts every level finer than 512 into small tiles. At run time the renderer streams only the tiles the camera needs into one cache of fixed size. Close-ups show the source's detail, and memory stays bounded however many 4K materials a level holds. The 512 array of every material stays resident as the fallback, so a stalled download never shows a hole.

Standard uses this path. Compact and Mobile keep their 256 arrays and compile the same shader as before. Builds cooked before this feature load unchanged.

## Authoring

Request `textureEdge: 4096` on a model import, globally or per named material, as for [1K and 2K detail](material-detail.md):

```json
{
  "kind": "model", "id": "cliff", "path": "assets/cliff.glb",
  "settings": {"visual": true, "textureEdge": 512, "materials": {"Rock": {"textureEdge": 4096}}}
}
```

* A pair takes the largest of 1024, 2048 and 4096 that is no greater than the request or its largest source image. A 3000-pixel source streams at 2048.
* `textureEdge: 4096` always streams tiles. Add `"virtual": true` to a 1024 or 2048 request to stream tiles instead of whole [detail pyramids](material-detail.md).
* A cutout (alpha-tested) material keeps the whole-pyramid path, at most 2048. Its coverage test reads one alpha level that tiles do not hold.
* A separate emissive map under a 4096 request stays at 512. Under 1024 and 2048 it keeps its detail packet.
* Each level is resampled from the source with the same filter as the 512 and 256 packets.

The import report adds `virtualTexture` with one entry per streamed layer: `layer`, `edge`, `pages` and `bytes`, plus `tile` and `border`. Each layer also appears in `textureDetail.layers` with `virtual: true` and `gpuBytes: 0`, because tiles take no space of their own outside the shared cache. A `surface` import reports `virtualTexture` with `edge`, `pages`, `tiles`, `bytes`, `tile` and `border`.

A cooked model is stored like any source, at most 24 MiB, and its tiles count toward that. Over the limit, the import fails with a message that gives the cooked size and the bytes its tiles take, and suggests 2048 for some materials. Measured tile bytes for one 4096 material:

| Source maps | Tile bytes |
| --- | ---: |
| Grid fixture colour, one-texel lines every 16 texels | 15,690,785 |
| Smooth gradient colour and normal map | 5,091,420 |
| Synthetic fractal noise, colour only | about 3.7 MB |
| Synthetic fractal noise, colour and normal map | about 12.3 MB |

The noise rows come from a cook whose two coarser levels still used a box filter. The finest level is three quarters of the bytes and is unchanged. A photographed 4K colour and normal pair should be closer to the last row than the third, so one or two such materials fit in a model.

## Cooked format

* A tile holds 128 × 128 texels and a 4-texel border copied from its neighbours. The copy wraps at the edges, as the repeating sampler does. A tile with its border is 136 texels square.
* Levels finer than 512 are tiled. A 4096 source has three: 32², 16² and 8² tiles, 1,344 in all. The 512 array holds the rest.
* A page file holds up to 4 × 4 tiles of one level: `materials/<slot>-v<level>-<x>-<y>.mat`. A 4096 source has 84. Every file is sealed by the build manifest's length and SHA-256 like any other asset. Streaming needs no HTTP range requests.
* A page starts `MVP1` with its edge, level, position, flags, tiles per side and plane count. Each tile has three planes: colour as JPEG, normal XY and roughness as JPEG, and alpha with metalness deflated. A reader refuses a plane count it does not know, so additional maps such as height can be added later as a new layout.
* In the cooked model, pages follow the ordinary `MAT1` tiles. Readers that predate them stop at `MVP1`, and the 64, 256 and 512 packets are byte-identical to a cook without tiles.

## How tiles stream

**Feedback.** The coverage prepass already writes every pixel once. It also writes the tile each pixel needs, an R32Uint code of slot, level, row and column, to an attachment `virtual.feedback`. The level follows the array's mip rule, shortened by up to eight anisotropic taps. A compute pass reads one pixel of every 2 × 2 block, a different one each frame, and sets one bit per tile. The bits come back through a three-deep ring of asynchronous readbacks, as the [clustered geometry's](clustered-geometry.md) page requests do. The renderer merges the last four readbacks, one full rotation, so a tile seen by any pixel stays wanted.

**Requests.** Every wanted tile brings its coarser ancestors. The missing ones are ordered coarsest first, since a coarse tile also stands in for every finer one below it. `Renderer.virtualRequests()` lists up to eight pages, each with a mask of the tiles it should deliver.

**Transfer.** After a level's base maps are in, the browser worker fetches at most two pages at once and checks each against the manifest. Its decoder worker decodes only the masked tiles and encodes them in the device's block format: BC7, ASTC 4×4 or ETC2, or RGBA8 without one. `Renderer.virtualTiles` takes the result. The worker keeps the latest 32 MiB of compressed pages for a camera that turns back. A failed page is not requested again until the next level. The desktop player reads and decodes pages on its loader threads, two at a time, without a page cache.

**Upload and eviction.** At most 2 MiB of tiles upload per frame, the same allowance as a detail slice, and at most 96 prepared tiles wait. A tile takes a free slot first. Otherwise it takes the least recently wanted tile that the latest feedback does not need. A tile nobody needs now never evicts another, and when every slot holds a needed tile the newcomer waits.

**Sampling.** A page table holds, for every tile of every tiled level, the cache slot of the finest resident tile at or above it. Zero means none is resident and the array answers. The forward shader blends trilinearly between the two levels around its footprint. The coarser can be the array, so the blend continues into the array's mips. Within a level the cache is read with `textureSampleGrad` and an 8× anisotropic sampler. Gradients are clamped so that the longest footprint stays within 6 texels, inside the 4-texel border on each side, so filtering never reaches a neighbouring slot. Opacity reads take one colour level and never the response map.

The tiles add four bindings, 40 to 43: the page table, the cache, the layer table and the sampler. The surface shader samples 11 textures, or 13 with 1K and 2K detail, within WebGPU's 16 per stage. A test checks that linking the tiles adds those four bindings and no other to every entry point that reads materials.

## Profiles and memory

| | Standard | Compact | Mobile |
| --- | --- | --- | --- |
| Tile cache | 64 MiB | None | None |
| Slots with BC7, ASTC or ETC2 | 42 × 42 = 1,764 | | |
| Slots with RGBA8 | 21 × 21 = 441 | | |
| Feedback attachment | 4 bytes per internal pixel | None | None |

The cache is allocated with the first tile, so a level that never streams one uses no cache. `renderer.report().tier.virtualCacheBytes` gives the profile's budget. The feedback attachment takes a slot in the forward pass's 32-byte colour budget after the plugin signals and skin light. When skin and all three plugin signals leave no room, the attachment is left out and virtual layers draw from their arrays. The report then gives the reason.

`renderer.report().virtualTexture` reports:

| Field | Meaning |
| --- | --- |
| `enabled`, `feedback`, `reason` | Whether layers stream, whether the feedback attachment exists, and why not |
| `format`, `budgetBytes`, `cacheBytes`, `allocated`, `slots`, `tableBytes` | Cache format, budget, current allocation and the page table, feedback and readback bytes |
| `residentTiles`, `requestedTiles`, `missingTiles` | Tiles in the cache, and wanted and missing in the latest feedback |
| `misses`, `evictions`, `uploads`, `uploadedBytes`, `pagesReceived` | Running totals |
| `staged`, `dropped`, `cacheFull`, `uploadBudget` | Prepared tiles waiting, tiles discarded, uploads refused because every slot was needed, and bytes per frame |
| `feedbackFrame`, `feedbackSamples`, `feedbackSkipped`, `feedbackErrors`, `stride` | Readback health |
| `layers` | Per layer: `slot`, `edge`, `levels`, `tiles`, `resident` and `residentLevels` |
| `timing.gatherMs` | GPU time of the feedback pass, from timestamp queries |

The worker's `statistics` message carries the same object, without `layers`, under `virtualTexture`, with the worker's `transfer` counts: pages fetched and their bytes, decodes, cache hits, failures and cached bytes.

## Measured behaviour

The fixture builds one GLB with two 4 m walls and a floor. The grid wall and floor share a 4096 grid: one-texel dark lines every 16 texels over a different hue in each 64-texel cell. The other wall has a smooth periodic gradient with a rolling normal map. A second export cooks the same file at 512. All runs used Chromium 147 with WebGPU on Apple Metal, BC7, at 960 × 540 internal pixels unless noted. The cameras stand 0.9 m from a wall, where one texel of the finest level covers about 0.6 pixel.

**Memory.** The cache took 65,253,888 bytes. Tables, feedback words and readbacks for the two 4096 layers took 17,728 bytes and the feedback attachment 2,073,600. `memoryEstimate` was 155,658,184 bytes against 88,312,968 for the 512 build. The difference, 67,345,216 bytes, is exactly those three. Forcing RGBA8 gives 441 slots in the same 65,253,888 bytes.

**GPU time.** Medians over four alternating sessions, 512 build, tiles, tiles, 512 build. Each session ran 256 frames per view after the tiles settled. Timestamps resolve in steps of about 0.066 ms, so the feedback pass is close to the timer's resolution.

| View | Frame, 512 | Frame, tiles | Forward, 512 | Forward, tiles | Feedback pass |
| --- | ---: | ---: | ---: | ---: | ---: |
| Grid close-up | 3.28 ms | 3.74 ms | 1.64 ms | 1.93 ms | 0.13 ms |
| Smooth close-up | 3.47 ms | 3.93 ms | 1.87 ms | 2.16 ms | 0.16 ms |
| Oblique floor | 3.67 ms | 3.90 ms | 2.06 ms | 2.23 ms | 0.10 ms |

The forward pass costs 0.2 to 0.3 ms more and the whole frame 0.2 to 0.5 ms more, the feedback pass included.

**Detail.** Contrast is the mean luminance difference between horizontal neighbours divided by the mean, over the centre of the image. On the grid close-up it was 0.0063 from the array alone, 0.109 with only the two coarser tile levels, and 0.146 with every tile. On the floor's near rows it rose from 0.0071 to 0.134. In the distance the floor's luminance spread was 0.0157 with tiles against 0.0152 from the array, and the means were within 1.2%, so the anisotropic filter adds no shimmer.

The centre of the grid close-up, from the array alone and with every tile:

![Grid close-up drawn from the 512 array](evidence/virtual-texturing/grid-array.png) ![The same view with virtual tiles](evidence/virtual-texturing/grid-tiles.png)

**Seams.** At the 18 tile borders crossing the smooth close-up, the second difference across each border line was at most 1.68 times the image's typical value across columns and 2.44 across rows. The array image measured 2.07 and 6.71 at the same lines, so the borders add nothing measurable. Against the array, the tiled image's per-column difference was at most 3.7% of the mean. Its largest single-pixel difference, 18%, comes from 8-bit contour steps in the 4096 gradient that the 512 resample smooths away.

**Transfer.** With pages fetched and prepared on the page's own thread, the grid close-up went from its 32 coarser tiles to all 128 in 16 frames, 281 ms. The smooth close-up went from none to 128 in 19 frames, 412 ms. Each tile pair is 36,992 bytes in BC7, and no frame uploaded more than 2 MiB. Preparing a page's masked tiles in BC7 took 14.8 ms on average, about 1.8 ms per tile, and 31.8 ms at most. Through the shipped worker at 640 × 360, from start-up, the same view fetched 16 pages, 2,893,402 bytes, and was complete after 457 ms. It had 4 tiles at 124 ms, 32 at 207 ms, 72 at 290 ms and 104 at 373 ms. Its decoder worker spent 241 ms on the 16 pages, including queueing.

**A held download.** Without pages the close-up drew from the arrays with no missing pixels while feedback asked for 128 tiles. Serving only the two coarser levels drew those for the finest.

**Eviction.** With RGBA8, 441 slots, the camera swept 48 close-ups over both walls at three heights. That needed 2,048 tile uploads and 1,607 evictions. Residency never exceeded 441, and every view settled with no missing tile, so no tile still needed was evicted. Returning to the first view settled again with contrast 0.14516 against 0.14514 at the start.

## Limits

* Only model materials request tiles. Terrain layers and fixed surfaces draw their 512 arrays even when cooked at 4096. A surface import does cook pages, which only Rust tests have read.
* Separate emissive maps stay at 512 under a 4096 request, and cutouts stay on the whole-pyramid path at 2048 or below.
* Compact and Mobile have no cache. Their 256 arrays hold every material whole.
* Transparent surfaces write no feedback. They sample tiles that opaque surfaces requested and otherwise draw the array.
* With several views in one frame, the last observed view's feedback is used. Others draw what it requested.
* The feedback attachment exists only if the first level's program was built with virtual layers. A level or live model replacement that first introduces them later draws their arrays.
* When skin light and all three plugin signals fill the forward attachments, feedback is left out and virtual layers draw their arrays.
* A cooked model, tiles included, must fit in 24 MiB.
* The arrays are resampled from sRGB values, the tiles' finest level is the source itself. On high-contrast fine detail the two differ in mean brightness: the grid's mean luminance was 0.0371 from the array and 0.0429 from the tiles.
* Feedback runs three frames behind and covers the screen in four, so new tiles appear over a few frames. The fallback is always a coarser tile or the array.
* Decoding is the slowest step: about 1.8 ms per tile for BC7 in WebAssembly on this Mac. Phones were not measured.
* Offline frames and the film path were not tested with tiles. They draw whatever is resident.
* Diagnostic views sample tiles but write no feedback.

## Tests

```sh
cargo test --locked -p art material::tiled
cargo test --locked -p engine virtual_pair
cargo test --locked -p player --lib materials::tiles
cargo test --locked -p player --test material_detail
cargo test --locked -p player --lib tile_feedback
node --test tests/virtual-pages.test.mjs
python3 -B tests/virtual_texturing.py
```

The Rust tests cover the layout and page validation, wrapped borders, ancestor requests, the page table, eviction, budgets, the feedback attachment's place and the shader's bindings. The Node test runs the worker's page streamer without a GPU. `tests/virtual_texturing.py` builds the fixture and its 512 twin with `target/release/engine`, then runs `tests/virtual-texturing.mjs` in Chromium. Pass `--prepare` to build only. Run `node tests/virtual-texturing.mjs <out> --timing` for the alternating GPU sessions. Results, images and difference images are written to the output folder.
