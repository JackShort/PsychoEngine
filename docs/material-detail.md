# Optional 1K and 2K material streaming

Use `settings.textureEdge` to keep the source detail of a hero model, one named material, or a terrain surface. This is a cooking option on the material source. Multiple scene instances share the result. Previously cooked assets continue loading as before. Reimport an existing authorized local source to add detail.

## Authoring

For a licensed model already present in the project's Fab cache, pass the original digest and preserve the import settings that establish its scale, pivot and animation. A minimal `fab.import` example follows. Supply a fresh request key and current revision.

```json
{
  "kind": "model",
  "id": "cliff",
  "digest": "<existing local Fab source digest>",
  "base": "<revision>",
  "requestKey": "cliff-detail-v1",
  "settings": {
    "fitWidth": 24,
    "pivot": "center",
    "triangles": 9000,
    "coarseTriangles": 1080,
    "mergeStatic": true,
    "textureEdge": 1024
  }
}
```

For a multi-material FBX, glTF or GLB, prefer individual overrides keyed by the exact imported material name from the import report. For example, to stream only the leaf map for close branch shots, include these settings in the model import.

```json
{
  "textureEdge": 512,
  "materials": {
    "_Beech_Leaves_": {"textureEdge": 2048}
  }
}
```

Named overrides take precedence. Allowed edges are 512 (default), 1024, 2048, 4096 and 8192. A request for 4096 or 8192, or `"virtual": true` with 1024 or 2048, streams [virtual tiles](virtual-texturing.md) instead of a whole pyramid. A map pair takes the largest supported edge no greater than the requested size and the largest source image dimension in that pair. A 1K source therefore tops out at 1K. Smaller maps can still be resampled to match a paired map. Each separate emissive texture counts as another pair. Inspect `details.report.textureDetail.layers` to see the local layer index, selected edge, encoded bytes and GPU storage. The field is absent when a model has no optional layers.

## Load held items early

A held item that has not been raised yet covers no pixels, so on a cold start its maps wait behind everything on screen and can still be at the 64-pixel startup level when it first appears. Set `loadEarly` on the import to stream them as if the item already filled the screen. It is off by default, works at the top level or per named material, and can be carried in `extras.psychoengine.loadEarly`. A named `false` opts one material out.

```json
{
  "textureEdge": 512,
  "loadEarly": true,
  "materials": {
    "hand": {"textureEdge": 2048},
    "strap": {"loadEarly": false}
  }
}
```

Without the hint, visible materials already go first: their 512 maps, then their 1K and 2K packets, then the 512 maps of everything offscreen. Hinted 512 maps go ahead of all of these. Hinted 1K and 2K packets follow once every visible material has its 512 map, ahead of other high packets and all offscreen maps. Models that share a pooled texture layer share the hint, so one hinted model is enough. The order is the same in the browser and the desktop player, after a level change and after `retryDetail()`.

By itself, the hint only reorders downloads. It adds no bandwidth, and a player who raises the item before its files arrive still sees the lower level. Every hinted map delays the others, so keep it to a few materials. Virtual tiles still follow the camera; the hint covers only their 512 map. Reimport a model to change the setting. To hold the start until detail has loaded, use `readyWhen: 'detail-strict'` when [embedding](embed.md), at the cost of a longer cold start for the whole scene.

### Wait for selected materials in the opening screen

The portable desktop and web players can keep gameplay and menu input disabled until marked layers reach the GPU. Add the following to the portable interface configuration (`ui.set` source) and draw a screen for `u.game.phase === "loading"`. The browser player prepares the main graphics pipelines first and then shows the interface. The desktop player shows it while they [compile](native-player.md), with `ready` at 0, so keep the loading screen free of anything that needs the scene.

```json
{
  "presentation": {
    "startup": { "waitForEarlyMaterials": true, "timeoutMs": 12000 }
  }
}
```

```jsx
function view(u) {
  if (u.game.phase === "loading") {
    const p = u.game.loading
    return <screen id="loading"><text role="status">{'Loading '+p.ready+' / '+p.total}</text></screen>
  }
  return <Menu/>
}
```

While the desktop player compiles shaders, `u.game.loading.shaders` holds `ready` and `total` for its pipelines, and `slow`, which is true after 60 seconds. Use them to tell the player that a long first launch is still at work. The browser player leaves the field out.

Each marked layer counts once. Standard waits for its configured 1K or 2K pyramid if present, otherwise 512. Compact and mobile use 256. Virtual surfaces wait for their conventional base. Higher virtual tiles still depend on camera visibility. A decoded packet only counts as ready once all its rows have uploaded. Other scene detail resumes streaming after the opening wait.

Nobody plays during the wait, so it is not held to the one upload per frame that applies later. Each loading frame uploads for up to 12 ms, and up to four maps are read at once, within 64 MiB of decoded pixels. The order does not change: every marked base map comes before any marked 1K or 2K pyramid.

The marked layers go on loading while nobody can see the window or the browser tab. The wait starts at the first presented frame. It ends as soon as all requested layers are ready or have failed, or the timeout expires. The default is 12,000 ms and the allowed range is 100 to 60,000 integer milliseconds. Unavailable layers keep the best resident map. Omit the option, set it to false or mark no materials to retain immediate startup. Returning to the menu and changing levels do not repeat the wait.

Inspect `startup` in the desktop report or the web player's `inspect()` result for `ready`, `total`, `elapsedMs`, `timedOut` and an optional `failed` count. The elapsed time covers the material wait only. In the desktop report, [`startup.launch`](native-player.md) covers the time before it. Test both rendering profiles with cold caches before choosing which layers to mark.

### The settings that a game opens with

A player's own choices win. Until there are any, the engine picks settings for the machine, or those that the project names:

```json
{
  "presentation": {
    "display": { "quality": "compact", "frameLimit": 90, "resolution": 1, "shadows": "medium", "motionBlur": "off" }
  }
}
```

`quality`, `resolution`, `frameLimit`, `antiAliasing`, `outputResolution`, `output`, `vsync`, `shadowCacheMiB` and all options of `runtime.graphics` take the same values as there, with `on` and `off` written as text. The browser and the desktop player know them before they open the graphics card, so the first picture already has them. A menu that sends `quality` when its player starts opens the card a second time instead, which costs seconds. Phones keep their own choice.

### The first view

The browser player keeps its opening screen up until the first view is whole, so nobody watches models and textures sharpen in a menu. It draws the opening camera behind the screen all the same, because only a picture tells what is missing. The view is whole when

* no model in it shows coarser than its detail limit for want of a page,
* every texture in it has its base map (512 on Standard, 256 on Compact),
* bounced light has taken shape. Behind the screen it takes twelve times the usual rays. Lamps that flicker do not hold it up.

Finer 1K and 2K pyramids and virtual tiles come later, as always. Gameplay stands still and takes no input meanwhile. A slow connection does not hold the player up for long: the screen goes after 3,000 ms at the latest and the rest streams in as before. `presentation.startup.viewTimeoutMs` sets another limit from 0 to 60,000 ms. With 0 the first picture shows at once. A project that also waits for marked materials loads those first.

What stands on that screen can come from the project, see [a loading page of your own](delivery.md#a-loading-page-of-your-own).

`firstView` in the web player's `inspect()` result tells how long it took (`elapsedMs`), whether time ran out (`timedOut`) and what was still missing then (`pages`, `maps`, `light`).

### Warm the browser simulation during a long graphics start

If a linked browser game spends a long time on its first simulation ticks, set
`presentation.startup.prewarmSimulation` to `true` in the portable interface
configuration (`ui.set`). The default is `false`.

~~~json
{
  "presentation": {
    "startup": { "prewarmSimulation": true }
  }
}
~~~

After 2.4 seconds of graphics setup, a separate worker can run up to four
neutral ticks of the opening level. It receives private copies of the authored
inputs, creates its own WebAssembly memory and discards all state. It receives
no saves, player input or progress. Graphics readiness cancels any remaining
work. There is no extra loading gate.

This opt-in trades temporary memory and CPU time for an opportunity to reuse
compiled code. It applies only to threaded linked games with discrete levels,
no separate game module and no host imports other than linear memory. The
worker is skipped for source inputs above 32 MiB and for browsers reporting
fewer than four hardware threads or less than 4 GB of device memory. Compare
first-frame timing and peak memory on the intended device.

## Sharper scattering and cavity on skin

> This engine does not import scattering and cavity maps. `asset.import` refuses `skinMapEdge`, `scattering` and `cavity`.

Skin's `scattering` and `cavity` maps share a relief map beside its colour map, and `textureEdge` does not raise it: it stops at 512 however sharp the colour is. Set `skinMapEdge` to 1024 or 2048 to add one more packet to that relief map. The default is 512, which cooks exactly the bytes it did before. It works at the top level or per named material, like `textureEdge`, and other materials ignore a top-level value.

```json
{
  "materials": {
    "hand": {"textureEdge": 2048, "skinMapEdge": 1024}
  }
}
```

The packet takes the largest supported edge no greater than `skinMapEdge`, the material's own `textureEdge` and the larger of the two source maps. The report warns when `textureEdge` lowers it, and when a named material has neither map. `report.relief.materials.<name>.detail` gives its `edge`, the extra download in `bytes` and the extra texture memory as RGBA8 in `gpuBytes`; divide the memory by four where the player uses [block compression](mobile.md#material-block-compression). The same packet is listed in `textureDetail.layers`.

These maps only scale scattering and dim highlights, so the gain can be too small to see, even close up. Compare the same frame with and without the setting before paying for it.

It takes no extra material slot. It streams like any high packet, follows `loadEarly` and the [opening wait](#wait-for-selected-materials-in-the-opening-screen), and goes after its colour map's high packet when both are wanted equally. Compact and Mobile skip it. A virtual colour map keeps its tiles while the relief map streams this packet whole.

**Models that share a skin.** Several models can pool one skin colour map, such as the arms of different held weapons. A colour map lies under one relief map, so give every one of those models the same `skinMapEdge`. Otherwise the build stops with "lays two relief maps or heights under one colour map".

## Reuse an embedded material

A self-contained GLB can provide one surface without importing a second actor. Use the zero-based material index reported by the importer. Choose an exact member with `settings.file` when a ZIP contains several GLBs. An explicit file pins the selection across recooks. An individual GLB needs no member path. `settings.maps` and `settings.material` select different source layouts and cannot be combined.

```sh
pe --session "$SID" fab.import --base "$REV" --kind surface --id "$ID" --digest "$DIGEST" --slot "$SLOT" \
  --settings '{"material":2,"textureEdge":1024}' --dry-run true --key surface-preview
pe --session "$SID" fab.import --base "$REV" --kind surface --id "$ID" --digest "$DIGEST" --slot "$SLOT" \
  --settings '{"material":2,"textureEdge":1024}' --key surface-commit
```

The first command only shows the result, in `details.asset.settings`. The second one imports it. `REV` is the `revision` of `session.attach`. `settings` also takes `flags` and `file`.

Use the original authorized digest. Retain any explicit flags when specifying a fixed slot. Inspect `file`, `material`, `levels` and, when a color texture is present, `sourceSize` in the preview. A material can have source images of several sizes. The requested edge is a ceiling. For a local file, `asset.import` accepts `settings.kind: "surface"` with the same material selector. A GLB actor import can use `settings.textureEdge` for all of its selected materials.

## Streaming and memory

The startup map remains 64 pixels, or 256 for priority costume and vegetation maps. The conventional 256 and 512 packets remain in the build. An upgraded slot adds one independent `materials/<slot>-<edge>.mat` file sealed by the build manifest. The profile controls the request path.

* Compact stays on the conventional path. The browser requests no high packets and allocates no high-resolution textures.
* Standard starts with the normal arrays. The worker requests each optional map after its normal material queue, checks the manifest length and SHA-256, decodes a complete mip pyramid, encodes it in the graphics card's [block format](mobile.md#material-block-compression), then copies whole rows with a 2 MiB budget per turn. The [opening wait](#load-held-items-early) takes several such turns in a frame. During play a frame takes one turn, and more for up to 2 ms while the next packet is already in blocks. Ready mesh pages can run between turns. The previous level stays active until both color and response pyramids are complete. Replacing a map or switching profiles invalidates the partial transfer. A raw packet used as a compatibility fallback still uploads synchronously. A failed transfer keeps the current maps. Requests are ordered by what the camera shows: visible normal maps, visible high packets, offscreen normal maps, then offscreen high packets, each by projected area. Three maps are read at once, at most two of them high packets, and none starts beside one at 2048. A high packet waits for the normal map of its own slot. On a graphics card without a block format a packet is four times as large. Then two maps are read at once, a frame starts and uploads one, and a high packet starts only while no other download is active. The browser decodes on two workers in Standard and on one in Compact and Mobile. The whole level still streams. [`loadEarly`](#load-held-items-early) moves chosen materials forward.
* Offline frames load the highest declared Standard packet before accumulation. The worker fingerprint is part of the plan. Repeat a film using its sealed build and matching worker files.

Each edge has its own lazily allocated array. An array uses two RGBA8 slices per declared pair for color with opacity and tangent normals with roughness and metalness. Allocation occurs on the first valid upload at that edge. Small slots consume no space in these arrays. The existing base arrays remain resident. The arrays share the [texture pool](graphics-memory.md) with virtual tiles. When a level declares more than it holds, the materials that cover least of the screen draw smaller maps, and sharpen when there is room.

| Edge | One pair with all mips, RGBA8 | Block compressed | Compressed pairs in Standard's 600 MiB |
| --- | ---: | ---: | ---: |
| 1024 | 11,184,808 bytes | 2.8 MB | 224 |
| 2048 | 44,739,240 bytes | 11.2 MB | 56 |

The pool applies to texture residency beyond the ordinary maps. It excludes compressed downloads, decoder memory, transient upload buffers and overlap between worlds during a transition. To avoid double counting use `Renderer.report().materialBytes` for the total. `materialDetail` breaks out planned and allocated bytes plus places, wanted and resident count per edge. `materials[slot]` reports the currently sampled resolution.

The ordinary forward shader uses eight sampled textures. The opt-in shader uses ten. The current shader test checks every material-reading entry point, including shadow and diagnostic variants, against the WebGPU baseline of sixteen sampled textures per stage. The additional arrays need no block compression, texture binding arrays, custom sampler or nonstandard limits. Compact uses the ordinary shader even with optional packets in the manifest. After a Standard scene activates the extra bindings, a subsequent scene can keep the compiled programs while releasing the large arrays.

Levels can reuse a complete pyramid at another slot. The transfer requires matching cooked digest and flags, and a destination with the right profile and edge. This includes both physical slices and all lower mips. Layers without a digest stream normally. Changing a resolution, even while preserving low pixels, changes the stack digest. `inheritedMaterials` lists the source slot, new slot and retained edge.

## Measured behavior

The private December 16 glen test used existing licensed Fab originals in a scratch project. It rebuilt the cliff in two sealed exports with the same importer, mesh, camera, VFX package, lighting and player. The cliff is the tier 3 Quixel Massive Nordic Coastal Cliff with 3,100 input triangles. The image headers contain 1024-pixel source maps. The 24 m fitted model has roughly 730 m² of surface and summed UV triangle area 0.721. The area-based average is about 16 texels per meter at 512 and 32 at 1024, before instance scale. Local density varies with UV distortion and placement.

* The cliff's extra packet was 1,541,150 bytes. Its startup and 256 and 512 packets were byte-identical. In the browser the Standard player reported 67,110,848 bytes of material residency for the whole scene at 512 and 78,295,656 after the upgrade. A held download left the scene drawable at 512. A second test supplied two truncated responses. The player reported the failed transfer and kept 512.
* The four matched viewpoints used the same simulation digest at tick 183. The left cliff cracks and the close right bank resolved more grain. Mean luminance gradient magnitude in the 960×540 opening view's left bank rectangle (162,175) to (236,356) rose from 12.30 to 17.45 on the 8-bit image, measured using opposite neighbors. This describes local contrast. Resolution alone cannot correct stretched UVs, a faceted silhouette or missing source detail.
* Compact used 16,779,200 material bytes in both builds, requested no optional packet and allocated no extra array. Four matched frames differed by at most one RGB unit. Tests ran in Chromium 147 with BrowserWebGpu on Apple Metal, including the Compact profile with a touch viewport. Performance on a physical phone remains unmeasured.
* The offline comparison used the same 1280×720 lens, three temporal samples, two spatial samples and two warm-up frames. Both sealed recordings matched replay and frame schedules. The worker SHA-256 was `5bd1ce8bbd81dc6e9eb00341dda009df989e824be9314f47972611fa158bddf2`. The conventional plan was `film_9e618597cf24ef03126a82a1e6834119db3baf561be5bdaa38a6d1c29d3b6c1b`, and the upgraded plan was `film_b7577b6a9eac7f059a37d7f7db5e741cdce3e751ed41b4d1cb8ad000101ea1ff`.
* Adding a separate 1K stone texture and the 2K masked beech leaves reached 67,108,856 optional bytes. The cliff and stone benefit was substantial in the opening shot. The leaves carried little extra detail at that distance. A three-scene test entered the fully populated scene on tick 6, copied all three pairs to shifted slots at tick 16 without another download, and returned to zero extra allocation on tick 27. Compact used 256 throughout.

### GPU frame measurements

The same view was rendered in the order conventional, upgraded, upgraded, conventional. Each session warmed for 32 frames, then collected 128 WebGPU timestamp rows. The Compact check also ran the reversed order. Results below pool all samples. A host compilation was running in parallel, so treat small differences as noise.

| Profile and rendered size | Build | GPU samples | Median frame | P95 frame | Median sky and forward pass |
| --- | --- | ---: | ---: | ---: | ---: |
| Standard 960×540 | Conventional | 256 | 8.65 ms | 12.22 ms | 2.73 ms |
| Standard 960×540 | Upgraded | 256 | 8.57 ms | 11.84 ms | 2.78 ms |
| Compact 640×360 | Conventional | 512 | 6.08 ms | 7.02 ms | 1.94 ms |
| Compact 640×360 | Upgraded | 512 | 6.25 ms | 9.18 ms | 1.97 ms |

Both Compact runs used the same shader, memory and texture resolutions. Compact's first pass was noisier than its reverse. These figures measure GPU work on resident assets, excluding app startup, transfer time, CPU simulation, decoder costs and first-use shader compilation.

### Large transfers

A six-run alternating test of a 2K pair in Chromium at 640 × 360 measured a median peak synchronous call of 39.1 ms for the previous path and 0.8 ms across the three runs using bounded copies. Total median CPU time per pair changed from 39.1 to 9.4 ms. The final optional map was ready about 0.11 s later. This trades completion latency for smaller interruptions to play. It does not reduce the size of the decoded source. The fixture checked all 44,739,240 bytes across the two layers and 12 mip levels, replacement during an upload and an interrupted profile switch.

### Regression tests

```sh
./scripts/with-env venom test --release packages/art/src/worker_detail_tests.blood
./scripts/with-env venom test --release packages/engine/src/build_textures.blood
./scripts/with-env venom test --release packages/render/src/texture_tests.blood
```

The tests check the mip layout and the size of a packet, that a build counts each distinct detail map once, and that the maps before stay until the last copy of an upload. The authorized glen sources and rendered captures stay outside the source tree.
