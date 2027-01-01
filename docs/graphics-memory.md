# Graphics memory

Textures, detailed geometry and shadows are the largest users of graphics memory. Each has a pool of its own with its own limit, its own count and its own eviction. A full pool never takes memory from another. The [quality tier](#the-tier) sets the sizes, and the graphics card caps them.

## The pools

| Pool | Holds | When it is full |
| --- | --- | --- |
| Textures | [Virtual tiles](virtual-texturing.md) and the 1K and 2K [material detail](material-detail.md) arrays | [Blurrier textures](#when-textures-do-not-fit), starting with what covers least of the screen |
| Detailed geometry | [Model hierarchy pages](clustered-geometry.md#bounded-residency) | Pages that no recent cut needed leave, and their parents draw. When what is on screen needs more than the pool, [everything gets a little coarser](#when-geometry-does-not-fit) |
| Shadows | Sun and local light depth, and saved copies of it for casters that stand still | Saved copies leave, the least useful first. Live maps stay, and the cascade is redrawn each frame |

Everything else is counted and not limited. That covers the frame's own buffers, which follow the output resolution, and the base 512 material arrays, the sky, probes, ray tracing structures, particles, plugins, and live cloth and hair. These are fixed by the scene or the resolution, so an eviction could not make them smaller. Only [automatic resolution](profiling.md) can, and it looks at this part alone. Full pools never lower the resolution.

[Live cloth and hair](cloth.md#live-renderer-wiring-presentationsim) count under `other`, also the buffers with which a fine cloth mesh follows its simulation. Most of it is one store of at most 256 MiB for a scene, less where the device binds smaller buffers, made at load. `geometry.presentationSim.bytes` in the report gives their share. None of it comes from the detailed geometry pool.

[Partitioned 3D Mesh Terrain](terrain.md) chunks cook into ordinary `VMD1` models and deduplicated triplanar `MaterialInstance`s, so their vertices and textures share the standard geometry and texture residency pools without a separate terrain GPU pool.

## When textures do not fit

Every material always holds its base maps at 512, outside the pool. The pool holds what is finer, so a texture that loses its place is blurrier and never missing. Two kinds share it. The tile cache gets what the level's virtual layers need, up to the tier's tile budget. The 1K and 2K arrays get the rest, and at least half. When both fit whole, nothing below applies and every layer simply loads once.

**Arrays.** The renderer ranks the materials each frame by the part of the screen they cover. The largest get the 2K places, the next the 1K places, and the rest draw their base maps. What left the screen longest ago is worth least. A material already in place counts double, so two of about the same size do not swap back and forth. One that must give up 2K keeps its own 1K levels when there is room, copied on the GPU without a new load. A material's maps leave only when another needs the room.

**Virtual tiles.** When one view needs more tiles than the cache holds, layers move to coarser tiles one level at a time, starting with the layer that covers least of the screen. No layer gives up a second level before all have given up one. The player asks only for tiles that fit, so nothing loads and leaves again. A layer sharpens by one level after 60 calm feedback readings, and only if the result leaves 15% of the cache free. Between those two points nothing changes, which prevents flicker.

The bias is separate for each layer, so a close-up stays sharp while its surroundings blur.

A film keeps every texture at full detail whatever the pool, because it waits for them and has no frame rate to hold. So do `render.capture`, `render.sweep`, `view.capture` and `view.diagnose`. Their pictures do not show what a full pool looks like in the player. Use a live capture (`source: "live"`) for that. Only the tile cache keeps a limit there, the tier's own or the project's `virtualCacheMiB`, and `virtualTiles.blurredLayers` counts what did not fit. Measurements such as `gi.measure`, `profile.forward` and `fork.compare` keep the player's pool.

## When geometry does not fit

The root of every model stays loaded, outside the pool, so a full pool never leaves a hole. While the pages that the views use and ask for exceed the pool, the renderer raises the pixel error that models may show, by a quarter at a time and up to 16 times. Fewer pages are then needed everywhere, instead of detail going to whatever loaded first. The pool has to be too small for 16 frames in a row, or for shorter spans that keep coming back: a far shadow cascade asks for its pages only on the frames that draw it. The error comes down again in steps of a tenth while the views need less than 75% of the pool. A step that overfilled the pool is not tried again for 600 frames, unless the pool grows, so a still view does not swing between two levels. `geometry.errorScale` is the current factor.

## Sizes

| MiB | Mobile | Compact | Standard | High | Ultra |
| --- | --- | --- | --- | --- | --- |
| Textures | 0 | 0 | 600 | 1000 | 3000 |
| Detailed geometry | 24 | 48 | 128 | 512 | 1024 |
| Shadows | 31 | 72 | 288 | 1152 | 1152 |

The shadow pool holds the live sun and local maps at the tier's resolution and one saved copy of each.

### What a web build may use

The sizes above are the most that each pool may take on a card with room for it. They are not what a web build should use. [`profile.measure`](profiling.md) holds the whole renderer, with everything that is only counted, to 384 MiB on Standard and 192 MiB on Compact, and this is the limit that decides. A Standard game that fills its three pools takes 1,016 MiB in them alone, so it plays, but fails `gpuBytes`.

`gpuBudgetMiB` is the setting for this. At 384 the pools together stay within 269 MiB. The frame's own buffers follow the resolution and are not made smaller by it, so read `gpuBytes` in the report as well.

### The card's share

The three pools together may take 70% of the graphics memory the program can use, or 35% where the graphics share the computer's memory. When the tier asks for more, all three shrink by the same factor. The rest is for the frame, the driver and what is only counted.

The desktop player reads the memory from the driver:

| Backend | Source |
| --- | --- |
| Vulkan | Device-local heaps, and [`VK_EXT_memory_budget`](https://docs.vulkan.org/refpages/latest/refpages/source/VkPhysicalDeviceMemoryBudgetPropertiesEXT.html) where the driver has it |
| Direct3D 12 | [`QueryVideoMemoryInfo`](https://learn.microsoft.com/en-us/windows/win32/api/dxgi1_4/ns-dxgi1_4-dxgi_query_video_memory_info) of the adapter |
| Metal | [`recommendedMaxWorkingSetSize`](https://developer.apple.com/documentation/metal/mtldevice/recommendedmaxworkingsetsize) and `currentAllocatedSize` |

The operating system lowers a program's budget when another one needs memory. The player reads it once a second. The pools shrink at once when their share falls by more than 3%, because Windows moves a program over its budget out of graphics memory and it then stutters. They grow back after ten calm readings. The tier stays the same. Textures and tiles that still fit move to the smaller arrays on the GPU.

The geometry pool changes size while the game plays:

1. Pages that no recent cut needed leave until the rest fits. If the views need more than that, their [error rises](#when-geometry-does-not-fit) until it does.
2. The remaining pages slide to the front of the buffers, at most 8 pages or 8 MiB per frame. A pool that grows skips this.
3. New buffers of the right size take a copy on the GPU, and the old ones go when the last frame that reads them is done. For that moment the card holds both. If it has no room, the old buffers stay until the budget changes again.

No page loads again, so a view that fits the smaller pool does not change. Emptying the pool and loading it again would be simpler, but every model would show its coarse root until its pages came back.

A browser does not say how much memory a card has. There the pools keep the tier's sizes. A page on a device without block compression needs four times the memory for the same textures, so its pool fills sooner.

## The tier

A browser page normally chooses between [Mobile, Compact and Standard](mobile.md#choosing-a-tier).
Set `presentation.startup.desktopWebQuality` in `ui/config.json` to choose the initial tier on browsers that would start at Standard. Valid values are `mobile`, `compact`, `standard`, `high` and `ultra`. This leaves Mobile and Compact detection intact. The worker and the page apply the choice before the first picture, without saving it. A player's own saved choice, including Auto, always takes priority. Render scale and output resolution are independent.

The desktop player chooses from the graphics card:

| Graphics card | Tier |
| --- | --- |
| 12 GB or more of its own | Ultra |
| 6 GB or more | High |
| 3 GB or more | Standard |
| Less | Compact |
| Apple silicon with a working set of 40 GB, 20 GB or 3 GB | Ultra, High or Standard |
| Integrated, 3 GB or more to share | Standard |
| Integrated with less, or a software renderer | Compact |
| Unknown memory | Standard |

The choice goes by the size of the card and not by what is free, so another program does not change the quality from one start to the next. It does not measure speed. Automatic resolution answers for a card with much memory and little speed.

In order, the tier comes from:

1. `--profile` on the player's [command line](native-player.md#command-line).
2. The player's own choice, kept as `game.renderer.profile`. A game's interface sets it with `command("quality", {mode:"high"})` and reads `u.game.display.quality`. `auto` returns to the choice below.
3. A tier the project names in `game.budgets.rendering.tier`, or the profile `desktop`, `native` or `ultra`.
4. The graphics card. A project that sets `gpuBudgetMiB` and no tier gets the largest tier whose pools fit 70% of that number.

A change of tier while the game runs connects a new renderer, like a change of Compact and Standard always has.

A `--script` run without `--profile` uses the project's tier or Standard, so its captures are the same on every computer.

`render.capture`, `render.sweep` and `view.diagnose` go by the same rule. `profile` asks for another tier, and the report names the tier that was drawn. Films and path traces need the full renderer, which Mobile and Compact do not have. Without `profile` they show a Mobile or Compact project at Standard. With one of these two the command is refused before anything is drawn.

## Project settings

All are optional fields of `game.budgets.rendering`:

| Field | Meaning |
| --- | --- |
| `tier` | Fixes the tier. The player can still choose another |
| `texturePoolMiB` | Limit of the texture pool |
| `virtualCacheMiB` | The part of the texture pool that virtual tiles may take. A value above the tier's raises the texture pool by the difference, unless `texturePoolMiB` is set too |
| `geometryPoolMiB` | Limit of the detailed geometry pool |
| `sunShadow` | Side of the sun's shadow maps in texels, a power of two. Compact and Mobile keep their own |
| `localShadowAtlas` | Longest side of the atlas for lamp shadows. Compact and Mobile keep their own |
| `shadowPoolMiB` | Limit of the shadow pool. `sunShadow` and `localShadowAtlas` change the default with the size of the maps |
| `gpuBudgetMiB` | A total for the whole renderer. The pools together stay within 70% of it, and automatic resolution counts them against it |

Projects written before the pools existed keep working. `gpuBudgetMiB` used to be the number that saved shadows were taken from after everything else. A large value there was the way to get them above 1080p. That is no longer needed, because the shadow pool has its own room. The value now only limits, and can be removed.

## Build ceilings

A project with `game.budgets.target = "web"` keeps to what every browser takes. All others, also with the default `"any"`, have the ceilings of desktop games. The players accept the same as the cooker. What a graphics card can hold is checked when a level loads, and the message names the size.

| Build ceiling | `"web"` | `"any"`, `"native"` |
| --- | --- | --- |
| Detail pages per level | 1,024 (IDs `32..1055`) | 1,048,576 (IDs `32..1048607`) |
| Clustered placed nodes / groups | 1,048,576 / 16,384 | 4,194,304 / 65,535 |
| Shared cut output ceiling | 16,777,216 indices | 67,108,864 indices |
| Blend-shape records / placed parts | 4,194,304 / 65,536 | 16,777,216 / 262,144 |
| Animation keys per level | 1,000,000 | 16,777,216 |
| Interface package, images unpacked / atlas side | 32 MiB / 4,096 px | 256 MiB / 8,192 px |
| Scenery & clustering vertex/index stream | Follows `game.budgets.geometry` (2.4M / 5.4M on `"web"`) | Follows `game.budgets.geometry` (unconstrained up to 32-bit addressable geometry) |

At load time, the vertices and the triangles of the clustered geometry pool each fit within the active GPU's `maxStorageBufferBindingSize`, beside the models that always stay loaded. The pool as a whole may be larger. Both are [packed](packed-geometry.md). `export.web` refuses builds targeting `"native"`. So such a build holds each file once, without the gzip and Brotli copies that a web server would send, and `export.native` shares the blocks of the build's files where the disk can (APFS, Btrfs, XFS). `build.plan` reports the active build ceilings under `limits`.

## Reading the pools

`renderer.report().memoryPools`, also in `inspect().metrics.graphics.memoryPools`, gives bytes:

| Field | Meaning |
| --- | --- |
| `textures`, `geometry`, `shadows` | `limit` and `used` of each pool, and its `evictions` |
| `textures.belowWanted` | Materials on screen that draw coarser maps than they ask for |
| `textures.tiles`, `textures.arrays`, `textures.base` | The tile cache, the detail arrays, and the base arrays outside the pool |
| `geometry.pagesRefused` | Pages deferred because the pool had no room |
| `geometry.allocated` | Size of the pool's buffers |
| `geometry.resizes`, `geometry.resizing`, `geometry.resizedFrame` | Times the buffers changed size, whether a change is under way, and the first frame with the present size |
| `geometry.errorScale` | How much coarser than usual models may be, 1 when everything fits |
| `shadows.live`, `shadows.copies` | Depth in use, and saved copies |
| `other` | What is outside the pools, with the `limit` at which automatic resolution reacts |
| `total`, `asked` | Everything together, and the pool sizes before the card's share |
| `card` | What the driver said: `kind`, `totalBytes`, `budgetBytes`, `usedBytes` and its `source` |
| `systemCuts`, `systemRaises` | Times the pools followed the operating system's budget |

`renderer.report().materialDetail` has the places, residents and evictions of each array, and `virtualTexture.layers` the bias of each virtual layer.

`build.plan` returns the resolved limits in `budgets.rendering`. With `usage:true`, `usage.textures.memory` compares the block-compressed detail of the fullest level with the texture pool: `detailArrayBytes`, `virtualTileBytes`, `texturePoolBytes` and `fits`. A scene that does not fit still plays, with blurrier textures where it matters least.

`renderer.report().tier` names the tier with its `source` and `reason`.

To see how a game behaves on a smaller card, start the player with `--graphics-memory 4096`. A script can also change it during a run with the command `graphicsMemory` and a number of MiB. It can only lower the real numbers.
