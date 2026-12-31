# Virtual material textures

A material can keep a source of 4096 or 8192 pixels. The importer cuts every level finer than 512 into small tiles. At run time the renderer streams only the tiles the camera needs into one cache of fixed size. Close-ups show the source's detail, and memory stays bounded however many large materials a level holds. The 512 array of every material stays resident as the fallback, so a stalled download never shows a hole.

Model materials, their relief and emissive maps, cutouts, terrain layers, fixed surfaces and textured decals all stream this way. Standard uses this path. Compact and Mobile keep their 256 arrays and compile the same shader as before. Builds cooked before this feature load unchanged.

## Authoring

Request `textureEdge: 4096` or `8192` on a model import, globally or per named material, as for [1K and 2K detail](material-detail.md):

```json
{
  "kind": "model", "id": "cliff", "path": "assets/cliff.glb",
  "settings": {"visual": true, "textureEdge": 512, "materials": {"Rock": {"textureEdge": 4096}}}
}
```

* A pair takes the largest of 1024, 2048, 4096 and 8192 that is no greater than the request or its largest source image. A 3000-pixel source streams at 2048.
* `textureEdge: 4096` and `8192` always stream tiles. Add `"virtual": true` to a 1024 or 2048 request to stream tiles instead of whole [detail pyramids](material-detail.md).
* A `surface` import takes the same settings. Its tiles stream wherever the surface is drawn: on a terrain layer, a primitive's `material`, or a textured decal.
* A cutout streams tiles. Each tiled level is cut from the finest level as its mips are, so every level keeps the covered area at the material's cutoff, as [materials](materials.md) describes.
* A blended material keeps the whole-pyramid path, at most 2048, because transparent surfaces write no feedback.
* A separate emissive map streams tiles whenever its colour map does, at the colour's edge.
* A [relief map](materials.md) streams tiles beside its colour map at the same edge, when its largest source is at least that large. The sources are height, occlusion, the anisotropy direction and a [second layer's](materials.md#two-layer-blend) mask. Each relief tile lies under the colour tile of the same texels. Smaller sources keep the relief in its 512 array.
* A second layer's mask counts because where the layer ends is close-up detail, as height is. Under a streamed colour map the mask streams in the relief tiles. The layer's own colour and response maps stay in their 512 array.
* Each level is resampled from the source with the same filter as the 512 and 256 packets.

The import report adds `virtualTexture` with one entry per streamed layer: `layer`, `edge`, `pages` and `bytes`, plus `tile` and `border`. Each layer also appears in `textureDetail.layers` with `virtual: true` and `gpuBytes: 0`, because tiles take no space of their own outside the shared cache. A `surface` import reports `virtualTexture` with `edge`, `pages`, `tiles`, `bytes`, `tile` and `border`.

A cooked model is stored like any source. Its size is not limited by default. With `game.budgets.assets.maxFileBytes`, which the `web` profile sets to 24 MiB, its tiles count toward that limit. Over the limit, the import fails with a message that gives the cooked size and the bytes its tiles take, and suggests 2048 for some materials. Measured tile bytes:

| Source maps | Edge | Tile bytes |
| --- | ---: | ---: |
| Grid fixture colour, one-texel lines every 16 texels | 4096 | 15,690,785 |
| Smooth gradient colour and normal map | 4096 | 5,091,420 |
| Synthetic fractal noise, colour only | 4096 | about 3.7 MB |
| Synthetic fractal noise, colour and normal map | 4096 | about 12.3 MB |
| Noisy brick relief, height only | 4096 | 6.75 MB |
| Noisy brick relief, height and occlusion | 4096 | 7.9 MB |
| Fixture bricks, colour | 2048 | 1,431,794 |
| Fixture bricks, relief with a 20 mm height map | 2048 | 1,392,386 |
| Fixture leaf card, cutout colour | 2048 | 1,312,704 |
| Fixture leaf card, emissive map | 2048 | 1,974,784 |

The noise rows come from a cook whose two coarser levels still used a box filter. The finest level is three quarters of the bytes and is unchanged. A photographed 4K colour and normal pair should be closer to the fourth row than the third, so one or two such materials fit in a model. Height stored without loss took 19.2 MB at 4096, and 20.4 MB with occlusion, which left no room under the cap. It is now a greyscale JPEG at quality 90.

## Cooked format

* A tile holds 128 × 128 texels and a 4-texel border copied from its neighbours. The copy wraps at the edges, as the repeating sampler does. A tile with its border is 136 texels square.
* Levels finer than 512 are tiled. An 8192 source has four: 64², 32², 16² and 8² tiles, 5,440 in all. A 4096 source has three, 1,344 tiles. A 2048 source has two, 320 tiles. The 512 array holds the rest.
* A page file holds up to 4 × 4 tiles of one level: `materials/<slot>-v<level>-<x>-<y>.mat`. An 8192 source has 340, a 4096 source 84 and a 2048 source 20. Every file is sealed by the build manifest's length and SHA-256 like any other asset. Streaming needs no HTTP range requests.
* A page starts `MVP1` with its edge, level, position, flags, tiles per side and plane count. A colour tile has three planes: colour as JPEG, normal XY and roughness as JPEG, and alpha with metalness deflated. A relief tile has a fourth: height as a greyscale JPEG, which takes the place of the colour's alpha. Its third plane then holds only the response map's alpha. The image library's JPEG encoder halves colour resolution horizontally, so height gets a plane of its own at full resolution. A reader refuses a plane count it does not know, and every page of a layer must use the same layout.
* In the cooked model, pages follow the ordinary `MAT1` tiles. Readers that predate them stop at `MVP1`, and the 64, 256 and 512 packets are byte-identical to a cook without tiles.

## How tiles stream

**Feedback.** The coverage prepass already writes every pixel once. It also writes one tile request per pixel, an R32Uint code of slot, level, row and column, to an attachment `virtual.feedback`. The level follows the array's mip rule, shortened by up to eight anisotropic taps. A compute pass reads one pixel of every 2 × 2 block, a different one each frame, and sets one bit per tile. The bits come back through a three-deep ring of asynchronous readbacks, as the [clustered geometry's](clustered-geometry.md) page requests do. The renderer merges the last four readbacks, one full rotation, so a tile seen by any pixel stays wanted.

**What each pixel asks for.** A pixel can read several layers, and its request names one. The pixel's place in its 2 × 2 block, its role, picks which, so a full rotation asks for each:

| Surface | Role 0 | Role 1 | Role 2 | Role 3 |
| --- | --- | --- | --- | --- |
| Model material | Colour where the pixel lies | Colour at the far end of the parallax shift | A textured decal over the pixel, else as role 1 | Emissive map, else as role 0 |
| Terrain | Main ground layer | Variation layer | Trail layer | Rock on slopes, else shore |
| Fixed surface | Its surface | Its surface | A textured decal, else its surface | Its surface |

A solid [custom material](custom-materials.md) can read several surfaces with `oe_sample`, each at a place of its own. In a block of 4 × 2 pixels each one asks for a read of its own, up to eight, in the order in which the code reads them. Pixels left over ask as above. A material that the engine cannot draw from notes, such as one with holes in the ordinary path, asks for its `baseSurface` alone, and other surfaces stay at 512.

Parallax moves a relief material's reads by up to the height divided by the cosine of the view angle, at most five times the height. Asking for both ends of that shift covers what the forward pass reads while the shift is shorter than a tile. Every colour tile also brings the relief tile under it, so a material's relief needs no requests of its own. A decal is found as the forward pass finds it: the topmost textured decal whose box holds the pixel and whose surface streams. Terrain layers are asked for where the blend can show them. The forward pass warps the main ground layers by up to a tenth of their repeat, which the requests leave out.

**Several views.** Every view of a frame adds its requests to the same bits: the first view clears them, each view gathers its own pixels with the same rotation, and the last view starts the readback. A split screen therefore asks for what every view sees.

**A level that brings tiles later.** A level commit or live model replacement whose materials stream tiles adds the feedback attachment if the renderer has none, and relinks the surface programs, as a scene that gains skin adds skin light. The old level's attachments are kept, so this happens at most once a session. Relinking takes up to a minute, so it happens behind the running game: the new level draws from the 512 array until every pipeline is ready, then all of them change between two frames, and tiles stream in. `reason` says so meanwhile. Films, captures and previews wait instead. `tests/e2e/virtual_texturing.py --levels` covers this path. Its game opens in a hall with no streamed material and changes level to a vault whose two walls stream 4096 tiles. A live material swap that brings in tiles adds the attachment the same way. `tests/e2e/virtual_texturing.py --swap` covers both live paths. Both tests fail if a running game shows no new frame for 5 s. The development host passes page requests through, and a swap drops the pages of the build it leaves.

**Requests.** Every wanted tile brings its coarser ancestors. The missing ones are ordered coarsest first, since a coarse tile also stands in for every finer one below it. `Renderer.virtualRequests()` lists up to eight pages, each with a mask of the tiles it should deliver.

**Transfer.** Once the base maps of everything on screen have been requested, and without waiting for offscreen ones, the browser worker fetches at most four pages at once and checks each against the manifest. Its decoder workers, two on Standard and one on Compact and Mobile, take a page each, decode only the masked tiles and encode them in the device's block format: BC7, ASTC 4×4 or ETC2, or RGBA8 without one. `Renderer.virtualTiles` takes the result. The worker keeps the latest 32 MiB of compressed pages for a camera that turns back. A failed page is not requested again until the next level. The desktop player keeps 16 MiB. It reads and prepares two pages at a time, each on a thread of its own, and up to six (half the processor's threads) while more than two are wanted, as after a jump of the camera.

**Upload and eviction.** At most 2 MiB of tiles upload per frame, the same allowance as a detail slice. That is about 56 tiles in a block format and 14 in RGBA8. Prepared pages are handed over until the next upload is full (`Renderer.virtualRoom()`), and at most 96 tiles wait. A tile takes a free slot first. Otherwise it takes the least recently wanted tile that the latest feedback does not need. A tile nobody needs now never evicts another. When a view needs more tiles than there are slots, the layers that cover least of the screen [ask for coarser ones](graphics-memory.md#when-textures-do-not-fit) until everything fits.

**After a restore.** Loading a save or a replay can show a place whose tiles were never read. The player then keeps the picture before it on screen, draws the new view without shading it and streams what it asks for. It shows the view once every tile is there, or after 400 ms. In a game that has just opened, the pipelines that ask for tiles may still be compiling, and the player gives them up to two seconds first. Play stands still meanwhile, so no tick is lost. A headset, a menu and a cutscene never wait. A cut of the camera during play doesn't either, so its surfaces sharpen over a few frames.

**Sampling.** A page table holds, for every tile of every tiled level, the cache slot of the finest resident tile at or above it. Zero means none is resident and the array answers. The forward shader blends trilinearly between the two levels around its footprint. The coarser can be the array, so the blend continues into the array's mips. Within a level the cache is read with `textureSampleGrad` and an 8× anisotropic sampler. Gradients are clamped so that the longest footprint stays within 6 texels, inside the 4-texel border on each side, so filtering never reaches a neighbouring slot. Opacity reads blend two colour levels, as the array's mips do, and never read the response map.

The tiles add four bindings, 40 to 43: the page table, the cache, the layer table and the sampler. The page table is a storage buffer that starts with its width in entries, so the cache is the only texture the tiles add. The coverage passes that write requests also read the cluster words, binding 29, to find decals. The surface shader samples 10 textures, or 12 with 1K and 2K detail, within WebGPU's 16 per stage: see [binding budget](binding-budget.md). A test checks that linking the tiles adds those bindings and no other to every entry point that reads materials.

## Profiles and memory

The cache is part of the [texture pool](graphics-memory.md). High allows it 256 MiB and Ultra 512 MiB. It is never larger than the level's virtual layers need.

| | Standard | Compact | Mobile |
| --- | --- | --- | --- |
| Tile cache, at most | 64 MiB | None | None |
| Slots with BC7, ASTC or ETC2 | 42 × 42 = 1,764 | | |
| Slots with RGBA8 | 21 × 21 = 441 | | |
| Feedback attachment | 4 bytes per internal pixel | None | None |

The cache is allocated with the first tile, so a level that never streams one uses no cache. `renderer.report().tier.virtualCacheBytes` gives the profile's budget. The feedback attachment takes four bytes of the forward pass's 32-byte colour budget after the plugin signals and skin light. WebGPU counts 16 bytes for colour and motion, eight each for `@normals` and skin light, and four each for `@ids` and `@materialIds`. When they leave no room, as all three plugin signals or skin with `@normals` do, the attachment is left out and virtual layers draw from their arrays. The report then gives the reason.

**Compact was weighed and left without a cache.** One close-up needs 128 to 272 tiles in the fixture, and a desktop window of 1690 × 950 internal pixels needed 205. The smallest cache that holds that with room to turn is 21 × 21 BC7 slots, 16.3 MB. Compact's whole material set measured 16.8 MB, so that cache would double it and add about 17% to the 98.2 MB the profile measured in [the mobile tiers](mobile.md). On a device with no block format the same bytes give 100 RGBA8 slots, fewer than one close-up needs. Compact already turns down the optional 1K and 2K detail layers. Its arrays stop at 256, so the 512 level a 4096 layer leaves to the array would be missing too, and the shader would need a level offset.

`renderer.report().virtualTexture` reports:

| Field | Meaning |
| --- | --- |
| `enabled`, `feedback`, `reason` | Whether layers stream, whether the feedback attachment exists, and why not |
| `format`, `budgetBytes`, `cacheBytes`, `allocated`, `slots`, `tableBytes` | Cache format, budget, current allocation and the page table, feedback and readback bytes |
| `residentTiles`, `requestedTiles`, `missingTiles` | Tiles in the cache, and wanted and missing in the latest feedback |
| `blurredLayers`, `layers[].bias` | Layers on screen that draw coarser tiles than they ask for, and by how many levels |
| `misses`, `evictions`, `uploads`, `uploadedBytes`, `pagesReceived` | Running totals |
| `staged`, `dropped`, `cacheFull`, `uploadBudget` | Prepared tiles waiting, tiles discarded, uploads refused because every slot was needed, and bytes per frame |
| `feedbackFrame`, `feedbackSamples`, `feedbackSkipped`, `feedbackErrors`, `stride` | Readback health |
| `layers` | Per layer: `slot`, `edge`, `levels`, `tiles`, `resident` and `residentLevels` |
| `timing.gatherMs` | GPU time of the feedback pass, from timestamp queries |

The worker's `statistics` message carries the same object, without `layers`, under `virtualTexture`, with the worker's `transfer` counts: pages fetched and their bytes, decodes, cache hits, failures and cached bytes. The desktop player's inspection carries it under `metrics.graphics.virtualTexture`. In both, `restored` tells how the last wait after a restore went: `found` when every tile was there in time, the hidden `draws` and the `ms`.

## Measured behaviour

The fixture builds three projects. The first holds one GLB with two 4 m walls and a floor, and a second GLB with a brick panel and a leaf card. The grid wall and floor share a 4096 grid: one-texel dark lines every 16 texels over a different hue in each 64-texel cell. The other wall has a smooth periodic gradient with a rolling normal map. The brick panel is 2048 with a 20 mm height map. The leaf card is a 2048 cutout of magenta discs at cutoff 0.5 with a cyan emissive map. The second project cooks the walls at 512 for comparison. The third imports the grid and the gradient as 4096 surfaces and lays the grid on the terrain and the gradient on a fixed plane. Browser runs used Chromium 147 with WebGPU on Apple Metal, BC7, at 960 × 540 internal pixels unless noted. The wall cameras stand 0.9 m from a wall, where one texel of the finest level covers about 0.6 pixel.

**Memory.** The cache took 65,253,888 bytes. Tables, feedback words and readbacks for the six streamed layers took 33,216 bytes and the feedback attachment 2,073,600. `memoryEstimate` was 158,791,752 bytes against 91,431,048 for the 512 build. The difference, 67,360,704 bytes, is exactly those three. Forcing RGBA8 gives 441 slots in the same 65,253,888 bytes.

**GPU time.** Medians over four alternating sessions, 512 build, tiles, tiles, 512 build. Each session ran 256 frames per view after the tiles settled. Timestamps resolve in steps of about 0.066 ms, so the feedback pass is close to the timer's resolution. These sessions ran before the requests for relief, decals, emissive maps and terrain were added. The fixture's single timing pass afterwards measured the feedback pass at 0.13 to 0.20 ms on the grid close-up.

| View | Frame, 512 | Frame, tiles | Forward, 512 | Forward, tiles | Feedback pass |
| --- | ---: | ---: | ---: | ---: | ---: |
| Grid close-up | 3.28 ms | 3.74 ms | 1.64 ms | 1.93 ms | 0.13 ms |
| Smooth close-up | 3.47 ms | 3.93 ms | 1.87 ms | 2.16 ms | 0.16 ms |
| Oblique floor | 3.67 ms | 3.90 ms | 2.06 ms | 2.23 ms | 0.10 ms |

The forward pass costs 0.2 to 0.3 ms more and the whole frame 0.2 to 0.5 ms more, the feedback pass included.

**Detail.** Contrast is the mean luminance difference between horizontal neighbours divided by the mean, over the centre of the image. On the grid close-up it was 0.0063 from the array alone, 0.108 with only the two coarser tile levels, and 0.145 with every tile. On the floor's near rows it rose from 0.0071 to 0.134. In the distance the floor's luminance spread was 0.0131 with tiles against 0.0127 from the array, and the means were within 1%, so the anisotropic filter adds no shimmer.

**Parallax.** A camera 0.5 m from the brick panel looks along it toward its far end, where the view is about 80° from the normal and parallax moves reads by up to 100 mm, two fifths of a finest-level tile. Feedback settled with 272 tiles wanted and 129 resident in each of the colour and relief layers, levels 0 and 1. Serving every tile of both layers, 382 tile deliveries, then changed the wall's image by at most 4.9 to 6.3% of its mean luminance at any pixel and 2.3 to 3.0% in any column, over three runs. Two images of the all-tiles state 120 frames apart differed by up to 6.1 to 6.4% and 2.7 to 3.9%, from lighting that keeps settling. Drawn from the arrays alone the same view differed by 41% and 14%. Whatever the shifted reads sample has been asked for.

**Cutouts and emissive maps.** On the leaf card the share of the centre that reads as leaf was 36.12% from the arrays and 36.02% with tiles, while contrast rose from 0.024 to 0.032. The importer test measures the covered share of each tiled level against the finest within 0.5 percentage points. The card's emissive map settled 32 tiles of its own.

**Terrain and fixed surfaces.** Over the terrain the grid's ground layer asked for 108 tiles, which settled in 19 frames, 344 ms, at all three levels. Contrast rose from 0.017 to 0.094. The plane with the gradient settled 246 tiles in 23 frames.

**Seams.** At the 18 tile borders crossing the smooth close-up, the second difference across each border line was at most 1.57 times the image's typical value across columns and 2.48 across rows. The array image measured 2.22 and 6.68 at the same lines, so the borders add nothing measurable. Against the array, the tiled image's per-column difference was at most 3.7 to 4.3% of the mean across runs. Its largest single-pixel difference, 15 to 18%, comes from 8-bit contour steps in the 4096 gradient that the 512 resample smooths away.

**Transfer.** With pages fetched and prepared on the page's own thread, the grid close-up went from its 32 coarser tiles to all 128 in 16 frames. Each tile pair is 36,992 bytes in BC7, and no frame uploaded more than 2 MiB. Preparing a page's masked tiles in BC7 took about 1.6 ms per tile and 31.9 ms at most for a page. Through the shipped worker at 640 × 360, from start-up, the same view fetched 16 pages, 2,893,402 bytes, and was complete after 0.5 to 0.7 s across runs. Its decoder worker spent 228 ms on the 16 pages, including queueing.

**A held download.** Without pages the close-up drew from the arrays with no missing pixels while feedback asked for 128 tiles. Serving only the two coarser levels drew those for the finest.

**Eviction.** With RGBA8, 441 slots, the camera swept 48 close-ups over both walls at three heights. That needed 2,048 tile uploads and 1,607 evictions. Residency never exceeded 441, and every view settled with no missing tile, so no tile still needed was evicted. Returning to the first view settled again with contrast 0.14470 against 0.14461 at the start.

**A second layer's mask.** A 1024 colour map with a mask-only second layer cooks three maps, and the layer has no pages of its own. The relief pages lie on the colour's grid. On eight decoded tiles of the finest level, the mask channel matched the square root of the source's cover within 14 codes.

**A level change.** In the browser the hall reported no virtual texturing and fetched no page. The vault was entered at tick 62. Its first tiles were resident by tick 94 to 114 over two runs. It settled at 16 and 31 tiles wanted, with 23 and 31 resident and none missing, from 4 page deliveries of 2 fetched pages. Every page came from the vault's level package. In the desktop player the hall reported texturing disabled with no cache allocated. The vault then settled at 205 tiles wanted and 205 resident, none missing, from 16 pages, with the 65,253,888-byte cache allocated at the change. The browser drew 960 × 540 internal pixels and the desktop 1690 × 950, so the desktop's view needed finer levels.

**Desktop player.** `tests/e2e/virtual_texturing.py --desktop` exports the first project natively and plays it in a 960 × 540 window on an Apple M3 Max with Metal: Standard, BC7, 1690 × 950 internal pixels at a 1920 × 1080 surface. Forty frames into play the starting view, both walls 6 m away, wanted 205 tiles and held all 205, from 16 pages and 7,583,360 uploaded bytes, with no eviction. The feedback pass took 0.094 and 0.118 ms by timestamp query in two runs. Frames held the display's 16.7 ms. The renderer's memory estimate was 266,396,024 bytes.

**Live swaps.** `tests/e2e/virtual_texturing.py --swap` builds two projects in the development host and swaps each live in a Chromium session.

* **Model swap.** The walls GLB cooked at 512 is replaced by the same GLB at 4096 with `models.swap`.
* **Material swap.** A grid surface on a plate is replaced by the same surface at 4096 with `runtime.apply`, which plans it as a material swap.

Each swap goes forward, back and forward again. The resolution is held at full scale, 960 × 540, because at a scale of 0.72 the 512 array is enough for this view and no tile is wanted:

| Swap | 512 | 4096 | 512 again | 4096 again |
| --- | --- | --- | --- | --- |
| Model | disabled, no feedback | 31 tiles resident of 31 wanted, from 2 page deliveries | disabled, cache emptied, attachment kept | 31 of 31, 2 deliveries |
| Material | disabled, no feedback | 24 of 24, 2 deliveries | disabled, cache emptied, attachment kept | 24 of 24, 2 deliveries |

No tile was missing once settled, and no page failed. The cache was 65,253,888 bytes whenever it was allocated.

Before this round both swaps were broken. The development host refused page names, so a model swap asked for 31 tiles and received none. A material swap rebound the old surface programs, so it reported the 512 array with no feedback.

## Captures

`render.capture`, `render.sweep`, `view.capture`, `view.diagnose`, `view.visibility` and `gi.inspect` hold the camera and stream until it wants no more tiles, then start their warmup from a cut. Their pictures therefore show the detail the player shows once it has settled. The loop is `settleTiles` in `tests/runtime/harness.mjs`. It stops after 256 draws even if tiles are still missing. A view that needs more tiles than the cache holds settles on [coarser ones](graphics-memory.md#when-textures-do-not-fit), as in the player. The 1K and 2K arrays are always whole there, even when the player's texture pool would be full.

`fork.compare` streams its view's tiles before the timed frames and again before its picture.

The result's `virtualTiles` gives the extra `frames`, the `pages` served, `residentTiles`, `missingTiles`, `blurredLayers` and `settled`. A capture has one entry per view, a sweep has it on each tile, and `view.capture` has it in `summary`. It is absent when nothing streams, as on Compact.

A film finds the tiles of each exposure first. The worker draws every shutter sample once without shading it, reads all their requests back together and loads what is missing. The exposure then shows exactly the tiles it asked for. Others may stay in the cache for the next frame, but the page table hides them, and the blur of a full cache starts afresh. A frame therefore never depends on the frame before it or on a resumed worker, even where a surface reads a tile that no pixel asked for. Cutouts are tested at their 512 array while the worker looks for tiles, so a pixel that only a finer hole uncovers can show a coarser tile. Passes of one frame share the tiles, and films without them make no extra draws. Each pass lists `virtualTiles` in its receipt, with the extra draws as `frames`. A frame whose tiles do not arrive fails, as it does for missing geometry. The live player and captures show every tile in the cache.

## Limits

* Blended materials keep whole pyramids at 2048 or below. An opaque streamed material drawn see-through, for example while it fades, writes no feedback either. It samples tiles that other surfaces asked for and otherwise its array.
* A pixel asks for one tile per frame. A surface that reads several streamed layers at one pixel, such as a decal over a parallax material, gets each over the four-frame rotation, and a layer read only by a small feature can take longer to arrive.
* A parallax shift longer than a tile asks for its two ends and nothing between. The largest height, 63.75 mm, can move reads by about 320 mm at a grazing view, which crosses two finest tiles of a 4096 map spread over 4 m. Reads between take the nearest coarser resident tile unless neighbouring pixels asked for theirs.
* Terrain requests leave out the forward pass's warp of the main ground layers, up to a tenth of their repeat. The tiles around a warped read are usually wanted by neighbouring pixels.
* Compact and Mobile have no cache. Their 256 arrays hold every material whole.
* A level change, live model swap or material swap that first brings tiles relinks the surface programs once, behind the running game. Rolling back keeps the feedback attachment and empties the cache. Swaps were tested in Chromium only, not in the desktop player.
* When plugin signals and skin light fill the forward attachments, feedback is left out and virtual layers draw their arrays.
* A cooked model, tiles included, must fit in `game.budgets.assets.maxFileBytes` when the project sets it. The `web` profile sets 24 MiB.
* The arrays are resampled from sRGB values, the tiles' finest level is the source itself. On high-contrast fine detail the two differ in mean brightness: the grid's mean luminance was 0.0328 from the array and 0.0342 from the tiles.
* Feedback runs three frames behind and covers the screen in four, so new tiles appear over a few frames. The fallback is always a coarser tile or the array.
* Decoding is the slowest step: about 1.6 ms per tile for BC7 in WebAssembly on this Mac. Phones were not measured.
* A clip's frames after the first are drawn once each and take tiles as the player does, so a new surface sharpens over a few frames. Every clip starts with an empty cache and loads only what its first view needs, so its frames don't depend on what the preview worker showed before. A clip of a diagnostic `pass` keeps the tiles of its first frame, because only beauty draws ask for more.
* Diagnostic views, including the ID view, sample tiles but write no feedback.

## Tests

```sh
cargo test --locked -p art material::tiled
cargo test --locked -p engine virtual_
cargo test --locked -p render --lib materials::tiles
cargo test --locked -p render --test material_detail
cargo test --locked -p render --lib tile_feedback
node --test tests/unit/virtual-pages.test.mjs
python3 -B tests/e2e/virtual_texturing.py
python3 -B tests/e2e/virtual_texturing.py --desktop
python3 -B tests/e2e/virtual_texturing.py --levels --desktop
python3 -B tests/e2e/virtual_texturing.py --swap
```

The Rust tests cover the layouts and page validation, relief pages, wrapped borders, cutout coverage across tiled levels, emissive and relief pages beside colour, ancestor and relief requests, the page table, eviction, budgets, the feedback attachment's place and the shader's bindings. The Node test runs the worker's page streamer without a GPU. `tests/e2e/virtual_texturing.py` builds the three fixture projects with `target/release/engine`, then runs `tests/e2e/virtual-texturing.mjs` in Chromium. Pass `--prepare` to build only. `--desktop` needs the player from `scripts/native.sh` and writes `desktop.json`. `--levels` builds the level-change game instead, plays it in Chromium with `tests/e2e/virtual-levels.mjs` and, with `--desktop`, in the desktop player, and writes `levels.json`. `--swap` builds the two swap projects and swaps them live in Chromium through the development host, and writes `swap.json`. Run `node tests/e2e/virtual-texturing.mjs <out> --timing` for the alternating GPU sessions. Results, images and difference images are written to the output folder.
