# Streamed worlds

A streamed world keeps a set of cells live around one or more focus actors and loads and releases cells by distance as they move. All live cells share one physics world, one navigation mesh and one gameplay state in a single floating frame. An actor that walks across a cell boundary keeps its body, controller, handle and script state. No script requests a transition.

Enable streaming with `cells.stream` on a [cell grid](cells.md). Scripted [level transitions](levels.md) still work in a streamed world. `level:{to:"c12_0_-3"}` opens a fresh region at that cell with the usual carry rules. The renderer [keeps what it has loaded](levels.md#streamed-worlds), so a game can pick one of several starting places without a pause. A named cell opens with its own scene's `state` over `play.state`, and an implicit cell with `play.state` alone. Walking into a cell changes no state.

```json
"cells": {
  "size": 32,
  "origins": {"start": [0, 0, 0], "harbour": [18, 0, -4]},
  "focus": "hero",
  "terrain": {"segments": 16, "seed": 9, "relief": 1.2, "ridges": 10},
  "stream": {
    "extent": {"min": [-32, 0, -32], "max": [31, 0, 31]},
    "assign": true,
    "load": 32, "release": 40, "recenter": 1,
    "focus": ["courier"],
    "stamps": [{"id": "crate", "prefab": "crate", "count": 3, "seed": 4, "margin": 2, "spacing": 3, "yaw": true}],
    "budget": {"maxLive": 25, "loadsPerTick": 4, "maxEntities": 4096, "maxParked": 64},
    "far": {"cells": 24, "standins": 2048}
  }
}
```

## Cells and catalogue

Named cells come from `cells.origins` and `scenes`, up to 4,096. `extent` adds implicit cells over an inclusive box of up to 2²⁰ cells. An implicit cell's name is `c{x}_{y}_{z}`, for example `c-3_0_12`. A named cell inside the extent keeps its own name. Implicit cells use the project's terrain, so an extent needs flat base terrain. Shape it with `cells.terrain` relief and ridges.

With `assign:true`, a root without an owner tag belongs to the cell that contains its authored position, measured in the frame of the opening cell. Roots listed in `shared` stay shared. A stamp places copies of a prefab in every cell of its `cells` box, or the whole world. The [code of the scene](scene-recipes.md) makes the prefab, with one thing in it that the others hang `on`:

```venom
prefab("crate", { => place("crate", shape(box([1.2, 1.2, 1.2]), color: "#A0703C"), [0.0, 0.6, 0.0], with: [solid(box([1.2, 1.2, 1.2]))]) })
```

 `count` of 1–64 copies are kept with probability `chance`, at least `margin` metres inside the cell and `spacing` apart. Six attempts are made per copy. `scale` gives a uniform range, `yaw` a random heading and `lift` a height above ground. `skipInitial` leaves the opening cell clear. Placement is a pure hash of the cell address, `seed` and stamp ID, so the same cell always gets the same copies. A copy's ID is `{stamp}.{cell}.{n}`. Authored IDs may not take this form. Stamped content adds no rows to `world.json`.

A shared root belongs to no cell. It is always loaded and stands where it was authored, in the frame of the opening cell and on its ground. It keeps that place in the world when the [frame](#floating-frame) moves, together with its children and their models, bodies, colliders, lights, emitters, decals, bend volumes and NPC spots. For this the engine gives every shared root with something visible, a light or a spot in its tree a pose, as if it had a `Driver` with `receive:false`, so each takes one of the `simulation.sdkSlots` in a project with `play.sdk`. A shared body lies on the ground of the place it is at, also far from the live cells and wherever the origin is. The walk mesh is made from cells alone. Name a shared static body in `play.navigation.blockers`, so that routes lead around it. Leave still scenery to the cells unless it has to be seen or heard from anywhere. The export refuses a shared `Prop`, which is part of the level's fixed mesh and can't move. Use a `Visual` for it.

## Live set

At the end of every committed tick, the engine reads the focus positions: `cells.focus` (or the camera eye) first, then each `stream.focus` actor. A cell qualifies if its box lies within `load` metres of a focus. A live cell stays live until it is more than `release` metres from every focus. `load` defaults to one cell size and `release` to `load` plus a quarter cell. Distances run to the nearest point of the cell box in three dimensions. So a focus high above the ground can have no live cell. The game then goes on with its shared scene, and the cells load again when the focus comes back down. To keep them live in flight, raise `load`, which may be up to four cell sizes.

Qualifying cells are taken nearest first. A live cell keeps its place over a new one. A new cell must fit `maxLive` (1–121), the per-tick `loadsPerTick` (1–64) and the `maxEntities` budget counted over live cells. The rest wait as `pending` with the budget that held them back. The live set at a tick depends only on committed poses and the stream record. Network, disk and decode timing never enter it.

Loading a cell inserts its actors (and Scene Graph subtrees when `play.sdk.sceneGraph` is enabled) at their authored poses on the cell's ground, with strictly monotonic handle generations derived from the load tick. Both classic script actors and `play.sdk` component storage, behaviors, timers, handles and Scene Graph parent/child hierarchies are supported in streamed worlds, including authored and stamped prefabs. Releasing a cell removes its static bodies, props and retired SDK members/timers in a single batch pass. A moving actor (a Driver or non-static Body) belongs to the cell it stands in. If that cell is not live, the actor parks (along with its Scene Graph subtree). A parked actor keeps its address and rotation if it moved, up to `maxParked`, oldest dropped first. It returns when its cell becomes live again. An unmoved actor simply respawns with its home cell. An actor standing in a live cell other than its home is a visitor and stays present—preserving its SDK state and children—while its home is released.

Live-set changes update physics, stage/SDK metadata and the joined navigation mesh incrementally, inserting/removing only the changed cells and shifting coordinates on rebase while remaining bit-identical to a fresh region build across seek and snapshot restore. The navigation mesh shares the tiles of the cells that stay and joins only the seams around the changed ones again. This holds for every streamed world, also for one with characters, ragdolls, hit regions or animated models. What was read of a model stays in memory while no live cell shows it.

Events: `level.cellLoaded` and `level.cellReleased` name each cell. `level.parked` reports a parked actor and whether its pose was kept. `level.rebased` gives the old and new origin and the shift in metres. When the game also cut a camera in that tick, `cuts` names it: `camera`, places in `views`, and ids of render `targets`.

## Floating frame

The simulation runs in metres relative to the frame origin cell. When the primary focus is more than `recenter` cells (Chebyshev, 1–8) from the origin, the origin moves to the focus cell. Every pose, previous pose, body, kinematic target, controller contact, wheel contact, contact event, camera, camera arm subject, `RenderTarget` camera and navigation follower moves by the same whole number of cells in one step. The state marks the camera as cut in that tick, but the picture goes on: particles, cloth, clouds, gusts, patterns and what the renderer keeps of the last frame move along. Only a camera that itself leaps more than 8 m or turns by more than 30 degrees in that tick is cut. The shift is an integer multiple of the cell size, so positions keep their sub-millimetre fraction. Addresses use `i32` cell coordinates and local metres, so the frame works anywhere in the cell range. A focus can drift at most `(recenter + 1.5) × size + release` metres from the origin, which must stay below 9,000 m.

Places that a plugin keeps move too, such as a fluid region, the destination of a crowd, a weather region or a zone of the `audio` plugin. A plugin of your own has to [move its places itself](../PLUGINS.md#floating-origin-rebasing-world_coord--shift_frame). Places in `pluginConfigs` are in the frame the level opened in and stay there in the world.

The settings of `game.environment` and `play.npc` count from where the level opened as well: fog volumes, the heights of haze and altitude, still water, and lamps and spots with a fixed place. They stay there when the origin moves: in the picture, in `atmosphere` and `terrain` queries, for what characters see, and for whatever floats or drives through water.

Sounds, their listener and the [zones of `graphMix`](audio.md) count from where the level opened. A script gives `at` in frame coordinates as for everything else, and the simulation converts it when it issues the sound. So a sound that plays, waits or moves while the origin moves stays where it is, without a gap, a jump or a change of pitch, live, in films and in `audio.render`. The `at` of `audio` events in `run.events` is in those coordinates too. Sounds work up to 10,000 km from there. Positions have a resolution of 8 mm at 100 km and 6 cm at 1,000 km, so Doppler gets rougher on very long journeys.

Scripts see frame coordinates. Hold far destinations as a cell and local position, such as a [navigation](navigation.md) `cell` goal, rather than as frame metres, which change at a rebase.

## Determinism and loading

Authoritative content comes only from `world.json`. A cell's content, its ground patch, its navigation tile and the bodies of its entities are pure functions of the catalogue, derived on first use and cached. The bodies are kept only for the cells nearby, since their meshes take much memory. Natively, including in the desktop player, a worker thread warms the cells around the focus between ticks. A Wasm host warms them in `prepareLevel`. A tick whose cells are not warm derives them itself. A cold, delayed or trimmed cache changes wall time only. The test `delayed_and_cold_cell_loads_leave_every_tick_digest_unchanged` drives a recorded route with a 40 ms delay per cell and a cache emptied every seven ticks, and compares every tick's digest with a warm run, a seek and a restored recording.

Visuals come from separate packages and may arrive late. They never touch the simulation.

## Inspection

`level.inspect` on a streamed world returns the catalogue size, stamps, the live-set parameters and budgets, the opening live set with each cell's reason, and a paged `catalog` of cells with entity and actor counts. Pass `id` for one cell's content, package and page names, and `at:[x,y,z]` in that cell's frame for the live set a focus there would open. `level.members` with `id` pages through a cell's entities.

During play, `play.inspect` and `f.level.stream` report `origin`, `focus`, every live cell with its load tick, distance and reason, `pending` with the blocking budget, the last 16 `released` cells with tick and reason, `parked`, `absent` and `visitors`, and the counts of rebases and changes.

## Packages

The exporter cooks one shell foundation holding the shared roots, the small [models that cells place](#models-in-cells), and no ground. Each larger one gets a file of its own. It writes a catalogue page for each 16 × 16 block of cells to `stream/pages/` and a per-page manifest to `stream/manifests/{page}.json` carrying SHA-256 digests, byte sizes, entity/model counts and asset lists for every cell in that page. Worlds up to 4,096 cells write individual cell packages to `stream/cells/`; larger worlds switch automatically to **paged manifest mode**, writing per-page cell bundles to `stream/bundles/{page}.json` so startup manifests stay small and bounded instead of listing thousands of individual cell packages inline. A page holds the far ground on a lattice of four samples per cell edge, colours, up to six stand-in boxes per cell and compact per-cell HLOD bounds. A cell package lists every visual both as backward-compatible primitive proxies in cell-local metres and as structured `visuals`, resolved `assets` (formats, digests, instance counts) and spatial `hlod` quadrant clusters (for GPU model/HLOD rendering), along with the cell's full-detail ground heights, authored root poses for moving trees and its navigation tile digest. Visuals of a moving tree follow that root's interpolated pose while it is present. Static visuals stay where they were authored. The exporter keeps the prefabs that stamps use in `world.json`, and keeps every page, manifest, bundle and package out of the startup set. `levels.json` lists the pages, manifest mode and stream parameters. `build.verify` checks the index, every page manifest and every cell's digest (inline or bundled) outside the startup budget.

In the browser, the worker asks the renderer which pages, manifests, bundles and cell packages it would draw, fetches up to four at a time and installs them between frames. Those for the picture come first. During a [cutscene](cutscenes.md) the ones for the next shot and for the return to the game follow. The [desktop player](native-player.md) does the same with the files in its `content` folder on background threads, checking each file's size and SHA-256 digest against the manifest. In paged manifest mode (`> 4,096` cells), both players fetch and verify each needed `stream/manifests/{page}.json` first, then fetch and SHA-256-verify `stream/bundles/{page}.json` into a bounded per-page LRU bundle cache and verify each unpacked cell's exact bytes against the page manifest before installing it into the renderer. Worlds up to 4,096 cells continue to load inline `stream/cells/*.json` packages directly with full backward compatibility. A missing file leaves an empty cell or a hole in the far ground until it arrives. A file or bundled cell that fails its digest check is tried three times and then left out without stalling gameplay.

Pages are chosen by where the world has cells within `far.cells` of the camera, and not by the camera's height. In a world with several layers of cells, each column shows the highest layer whose ground lies below the camera, because that ground hides the ones under it. A column without a cell on that layer shows the next one down, or else the lowest above. A camera below the whole world sees its lowest layer.

`levels.json` of a streamed world lists only the opening scene. Every cell, named or implicit, maps to the one shell, so the index never grows with the world. Both players use the same rule, so the 32-scene limit of the index applies only to worlds without streaming.

## Models in cells

A `Visual` in a cell draws with the same pipeline as one in the shared scene. It keeps every material slot, alpha cutouts, wind motion, foliage bending, clustered detail, sections, sun and lamp shadows, and motion vectors.

The export packs each distinct mesh once, whatever the number of cells and stamps that place it. `visuals.cells` in `scenery.json` maps a mesh to its model and to `places`, the most copies that can be live together. That bound comes from the live-set rule: how many cells `release` can hold around each focus, up to `maxLive`, the fullest of them, the copies stamps can add, and room for actors away from home. The player reserves room for the poses of that many when the level opens. The tables for [clusters](clustered-geometry.md#copies-in-live-cells) follow the live cells instead. The packages of the cells hold no geometry.

A model that only cells place and that takes 16 KiB or more is a file of its own, `scenery/{name}.mesh`, with a page number in `scenery.json`. The first download leaves it out. Both players load the files of the cells around the player before the first picture. After that they load a file when a cell that uses it goes live, or when distant models need it for their pictures, and they look a little ahead of the live cells. Smaller models, and models that the shared scene places too, stay in the foundation.

The files share one pool of graphics memory with the pages of [clustered models](clustered-geometry.md). When it is full, a file that no live cell uses makes room. `game.budgets.geometry` is the limit of that pool together with the foundation, so a world may hold more distinct models than fit at once. The export fails if the foundation and the largest file do not fit together. If the live cells need more than fits, the models left out draw as boxes.

A placement comes from the catalogue the simulation already holds. It is there on the tick its cell goes live and it needs no package. Collision and navigation never read what was drawn. If the file of a model is still on its way, the cell keeps its distant form and changes over once all its models are in. After two seconds it shows the models it has and boxes for the rest, until they come. The placement keeps its identity, motion history and detail level through a rebase. A moving actor keeps them while it visits another cell. For 24 ticks after a cell shows its models, its [distant pictures](#distant-models) dissolve over the models. After a release, the models of still actors stay for the same time while the pictures return.

Some content still draws as a stand-in from the cell package:

- `Prop` components, and a `Visual` with a plugin deformation.
- Copies past `places`. Posed models share fixed pools of joints and morph rows, so the export lowers their `places` until the pools fit. `graphics.geometry.visuals.cells` reports `placements`, `standIns` and the room left as `free`, and `waiting` counts the live cells whose models are on their way. `graphics.geometry.residency.models` counts the files of models as `pages`, `resident` and `missing`.
- Exports from before this format. Their `scenery.json` has no `visuals.cells`. They play as they did. Export again to get the models.

Traced indirect light sees a cell's models as boxes. Presentation cloth and hair simulation run in the shared scene only. The textures of all cell models load with the level. A jump to a place far away can show distant forms for a moment, because its files are requested on arrival. Captures and films wait for them.

### Distant models

Models in cells that are not live draw too, out to `far.cells`. A forest reaches the horizon without a file that lists its trees, because both players work out where they stand from the catalogue they already hold.

- Each different look gets pictures from 8 × 8 directions above its horizon when it first comes into reach. All stamps of one prefab have one look. The pictures hold color, cover, normals, depth and roughness, at 32 to 256 texels along an edge. The sun, the sky, lamps and haze light them as they light a live model.
- A distant model is one card that blends the three nearest pictures. It leans from the near foot of the model to its far top, so the ground hides nothing of a wall. Up to 65,536 are drawn at once, nearest cells first.
- Where the eye is so near that a texel would cover more than two pixels, the model itself stands, with its shadow, although its cell is not live. That is limited to 1.5 million triangles and to the room for placements that the live cells leave. The rest stay pictures.
- All pictures share 64 MiB. When there are too many looks, the largest pictures shrink first. The looks that still find no room keep their boxes.
- Live play spreads the work over several frames, so a forest fills in from near to far in the first seconds after the level opens. Films, captures and sweeps finish it before they draw.

Models that can move, because their root has a `Driver` or a body that is not static, don't show past the live cells. These draw as boxes there: models with a skeleton or blend shapes, plain shapes of one color without a material, `Prop` components, and exports without `visuals.cells`. Set `far.standins` to 0 to draw neither boxes nor pictures.

Streamed ground and the grass on it read the light probes at every pixel, as models do, so a shadow is as dark on them as on a model beside it.

Distant models and boxes take their bounce light from the edge of the widest probe grid, as live models past the grids do. So the light of the sky and of sunlit ground stays the same when a cell turns live. The tint that something close by gives is missing until then: a wall beside a sunlit red one is less red, and can be darker.

Distant models cast sun shadows on the ground and on each other, as far as the [sun's shadow maps](lighting-depth.md#sun-shadow-cascades) reach: 512 m from the focus in the standard profile, 192 m in the compact one. The shadow is drawn from the pictures that are nearest to the sun's direction. A model casts it once its picture has faded in completely. Until then, and as soon as its cell goes live, the model itself casts, so no shadow is missing or there twice. Past the shadow maps the ground is sunlit, and models are as dark as the others in their cell make it on average.

The leaves of a distant tree also shade each other. The pictures from around the sun's direction show how far each leaf lies behind the first one there, and the gaps between leaves get less light from the sky. In a made-up forest at 1280 × 720 on an M2 Max, this costs 0.05 to 0.1 ms of graphics time per frame. Crowns there are between 18 % darker and 15 % brighter than in a path-traced picture, depending on the sun and the kind of tree. The brightest are the ones that the sun lights from behind the camera.

Boxes cast no shadow. In play the shadow of a picture doesn't sway in the wind. The lit foot of a wide model, such as the wall of a house, can show a thin dark strip, because the picture that casts lies across the model there.

These shadows are drawn only when a shadow map takes a new view, when a cell comes or goes, or when new pictures are ready. In a forest with 24 models in each 32 m cell, of which up to 24,000 are in the widest map, they cost this much at 1280 × 720 on an M2 Max in Chrome, in milliseconds per frame:

| | Standard, graphics | Compact, graphics | Processor |
| --- | --- | --- | --- |
| Camera and sun still | up to 0.05 | up to 0.05 | 0.1 to 0.2 |
| Walking at 6 m/s | 0.05 to 0.15 | up to 0.05 | up to 0.3 |
| Sun that turns in every frame | 0.3 | 0.1 | 0.2 to 0.4 |

One redraw of the 384 m map takes 0.5 ms instead of 0.1, and one of the 1,024 m map 0.8 ms instead of 0.1. `farModels.shadows` in the report counts the models in each map: near, far, the two distant ones and the detail map.

In the wind, the pictures lean with the same gust as a live model in the same place, so a tree keeps its movement when its cell turns live. The flutter of single leaves is left out, and so is sway that moves a tree by less than about a pixel.

## Lamps in cells

A `Light` on an entity in a cell, or in a prefab that a stamp places, shines as far as [distant models](#distant-models) are drawn, whether its cell is live or not. It lights the ground, models and stand-ins of near and far cells like a shared lamp, with the same shadows, shapes and [profiles](light-profiles.md). It needs no `Driver`. With one, scripts can move it and change it, and it goes along with an actor that visits another cell. An actor can also carry it as a child.

Past the live cells a lamp has no shadow map. The walls and models of live cells still block its light there. In its own cell a small table does: how far the light goes in each of 256 directions, and how much of it goes on from there. So a lamp inside a distant house shines out of its windows and doors and not through its walls. The table is worked out once, when live play or a film finds out what the cell holds, from the boxes that also block [bounced light](bounce-light.md) and from the plain opaque shapes of the cell. It leaves out leaves and other cut-out materials, glass, everything that casts no shadow, anything that can move, and what holds the lamp: a box around it, or a part smaller than 1 m within 0.3 m of it. A direction is about 11 degrees wide, so the edge of a lit patch is soft and can be off by a metre or two at 10 m. What stands in a neighbouring cell that is not live either does not block. A lamp with `shadow: "none"` has no table. Effects that a plugin lights with its own shaders, such as smoke, still take a distant lamp's light through the walls. Lamps shine up to one cell before `far.cells` ends, and at most 960 m from the camera (240 m on Compact and Mobile). They fade out over the last 15 percent. While you move in live play, lamps that fade with distance change in small steps, by about 3 percent of their light, so that the scene is not lit anew in every frame. Films, captures and sweeps measure from the exact camera. Live play finds out what far cells hold in the first seconds after the level opens, and the light spreads outwards with it. Films, captures and sweeps have it at once.

A lamp shines only while its cell is live if it, or anything it is attached to, has a `Driver` or a body that is not static, because a script may have changed it. Such a lamp is lit from the first frame in the opening cells. When its cell goes live later, it brightens over 24 ticks. When its cell is released or its actor parks, it dims over 24 ticks from what it last gave, also if a script had changed it.

A film dims a placed lamp in a cell by its ID like any other. While the lamp does not shine, that does nothing.

The 1,024 [local lights](lighting-depth.md#light-clusters) of a frame hold the shared lamps first. Eight places stay free for the lamps of a film, and the lamps in cells take the rest. When there are more, the ones nearest to a camera shine, and the last 15 percent of their distance dims to nothing, so none appears at once as the camera moves. The lamps of cells that are not live yet already have their place in that order, so a cell that goes live does not dim the others. `graphics.cellLights` in the renderer's report gives `lamps`, how many of them are `distant`, how many are `enclosed` by such a table, the `room` for them and how many are `withoutRoom`. `localLights` lists only those of live cells.

A lamp keeps its place in the list for as long as it shines, so its shadow maps stay valid. A move of the frame origin leaves them valid too, for shared lamps as well. New shadow maps are drawn within the [budget of each frame](local-shadows.md#shadow-atlas), and lamps wait for theirs with proxy shadows while they are still dim. If any cell holds a lamp, the pipelines for lit ground compile behind the loading screen.

## Near and far drawing

The cell renderer draws inside the forward pass, before the sky. Live cells with a package get ground at full lattice detail. Visuals without a packed model render across seven built-in procedural shapes (box, geodesic sphere, cylinder/pillar, capsule, cone/tree canopy, plane/slab and 3-blade grass tufts) plus imported model meshes stored in a bounded LRU streamed-asset mesh cache (evicting least-recently-used and released-cell meshes automatically). Visuals carry per-instance PBR-like shading attributes (albedo, roughness, metallic, emission and opacity) and fall back cleanly to legacy `proxies` on older packages. Moving cell actors follow their interpolated `roots` poses.

Mid-range cells render their per-cell `hlod` quadrant clusters between full-detail live cells and distant page stand-ins using a complementary 4×4 Bayer screen-door cross-fade over both the `live → HLOD` and `HLOD → stand-in` transition bands so cells never hard-pop when loading or releasing. Catalogue pages within `far.cells` give coarse ground: full page detail within one page of the focus, half beyond. Skirts under every page and cell edge hide joins between detail levels. Ground and stand-ins past the 490 m far plane are drawn a second time in a thin band at the back of the depth range, ordered by distance, so terrain continues to the horizon and hills still hide stand-ins behind them. Stand-ins for cells outside the live and HLOD-covered sets are taken nearest first, up to `far.standins`. In a cell that shows its [distant models](#distant-models), boxes and clusters stand only for what has no picture.

Streamed terrain evaluates procedural layered materials (meadow/turf on flats, valley/shoreline sediment in low or concave terrain, stratified rock on steep slopes, plus distance-faded micro-normals and local curvature ambient occlusion) using rebase-invariant modular world coordinates (1,024 m integer period) so floating-origin shifts produce zero texture swimming even hundreds of kilometres from the world origin. Each terrain vertex encodes 4-cardinal heightfield horizon elevation angles for dynamic analytic sun self-shadowing and sky visibility occlusion alongside GGX sun specular and the sun shadow cascades that the scene drew. The sky lights the ground, mirrors in it and takes it up with distance by the same formulas as the models of distant cells, so ground and models fade into the sky together. Live cells also spawn deterministic GPU-instanced vegetation tufts (hashed purely from integer cell coordinates and lattice index, culled by slope, static obstacle footprints and distance with smooth fade and rebase-invariant wind sway) within a strict instance budget and with zero simulation state impact.

A `RenderTarget` with `every: 0` draws when it first shows and when a script asks with `refresh`. In a streamed world either can come before the ground and models around the player have loaded. Such a picture draws again once everything has arrived, or two seconds later at the latest while the world goes on loading. A picture that was complete when it was drawn stays as it is, whatever loads later. Films, captures and sweeps have everything before they draw.

With several views (split screen or a headset), each view draws the far field from its own camera. Telemetry reports `pages`, `packs`, `manifests`, `bundles`, `groundVertices`, `groundTriangles`, `groundBytes`, `hlodClusters`, `modelVisuals`, `vegetationInstances`, `assetCacheBytes`, `assetCacheEntries`, the `instances` tuple (`[total, standins, statics]`) and `farModels`, with the number of `models`, `cells` and `looks` that draw as pictures and their `pictureBytes`. `graphics.geometry.visuals.cells.beyond` counts the models that stand past the live cells. The renderer drops pages and manifests more than one page beyond reach, packages more than three cells from the focus, and cached asset meshes no longer referenced by resident cells.

## Navigation

With `play.navigation`, each cell bakes its own packed walk tile (~35 kB for a 32 × 32 1 m cell) and joins incrementally across all live cells and strata, including authored navigation links (`door`, `passage`, `ladder`, `platform`, etc.) and live `blockers`. Coarse long-range routing searches live and unloaded cells in three dimensions across strata. See [streamed navigation](navigation.md#streamed-worlds).

### Precomputing named cells

Set `game.play.levels.cells.stream.budget.navigationCacheKib` to a positive integer to move the immutable part of navigation baking to package export. The default of zero adds no file. For example, `32768` allows up to 32 MiB of compressed data in `navigation.tiles`. This file is part of the initial download. Its bytes stay resident, but the player expands tiles only when needed. The usual cell trim frees expanded copies. Budget for the download, the largest individual uncompressed tile and the live navigation region.

Export visits named cells in increasing distance from the initial cell, breaking ties by grid address. It skips tiles that individually need more scratch bytes than the budget and stops before exceeding the package allowance. Implicit cells outside that selection still derive navigation on demand. Scenes with only a few named cells may have a small speedup.

The standard desktop and web players and the peers of a [network game](network.md) use the archive automatically. Its version, payload, tile indices and the simulation ID of its project are checked. Missing, obsolete or invalid cached tiles are rebuilt from the catalogue. As with all packaged assets, file delivery and integrity checks still apply. Standalone `Game::new`, replay and CLI simulation do not require a cache. The setting is excluded from the simulation ID, so an identical recording works at any budget.

## Restrictions

These are not supported in a streamed world yet and are rejected by validation: `cells.collision`, `cells.prefetch`, `cells.visibility`, per-scene navigation or environment, generated jumps, drops and climbs, and fly or swim profiles. Joints may only join shared bodies. Each stratum keeps its own ground. Streamed ground takes sun shadows from the scene's cascades with a fixed filter, and its own analytic horizon. Lamps, shared or [in a cell](#lamps-in-cells), light it and the stand-ins of distant models as they light the models in a cell, with the same shadows. It does not use virtual-texture material splats.

## Not done yet

- Only focus actors load cells. Another follower with a distant goal stops at the seam of the last live cell until a focus brings the next cell in.
- Generated jumps, drops and climbs, and fly or swim profiles are not yet supported in streamed navigation.
- Surf, shoaling waves, wakes and the thin water on a beach exist in squares that reach 64 m from their middle. One lies around the actor in `cells.focus`. Up to three more open for what is too far from it: first for the actors of `stream.focus`, in their order, then for moving hulls, the nearest first. Anywhere else the sea has its open waves only, in the picture as for what floats, and a hull leaves no wake. Without a focus actor the first square lies around the frame origin, so the shore there changes when that moves.
- The sea belongs to the layer in which the level opens. Its shore follows the ground of that layer, also of cells that aren't live, and also while the origin is in another layer.
- The textures of cell models load with the level. They do not yet follow the cells that use them.

## Measurements

Measured on the development machine with a release build. The world is 64 × 64 cells of 32 m, 1 m navigation columns. One follower walks to a cell 26 cells away (`measure_a_long_streamed_route`):

| Quantity | Value |
| --- | --- |
| Route | 5,311 ticks, 16 rebases, 188 live-set changes, at most 11 live cells (1.30 s total) |
| Tick, no live-set change | 0.13 ms median |
| Tick, all | 0.22 ms mean, 3.99 ms p99, 7.76 ms max |
| Warm incremental region update (9 cells) | 0.64 ms |
| Live-set change build (unthrottled loop, incl. cold tile bakes) | 2.21 ms mean, 7.49 ms max |
| Cold cell content | 0.04–0.06 ms for three stamped crates |
| Cold navigation tile bake | 3.5–4.5 ms, 1,021 spans |
| Navigation tile memory (packed) | 34.6 kB per cell (down from ~512 kB; 14.8× reduction) |
| Cache after the route | 45 cells: 55.2 kB of content, 1.56 MB of tiles (down from 23.0 MB) |

A warm live-set change incrementally updates only changed cells in ~0.64 ms (down from 10.1 ms mean / 16.6 ms max full-region rebuilds), reusing retained navigation spans, terrain patches and invariant stage subsystems. In the unthrottled headless benchmark (running ~125× faster than 60 Hz), cold tile bakes occasionally run on the tick; during real-time play, warm background workers keep tile bakes off the tick.

The agent test's 4,096-cell world (`tests/e2e/levels_stream.py`) gives these figures:

| Quantity | Value |
| --- | --- |
| Through the engine API | 0.59 ms per simulated tick |
| Native and Wasm replay | 5,701 identical states |
| Export | 4,096 cell packages, 8.7 MB. 16 pages, 3.4 MB. `level.inspect` 16 ms |
| Browser, headless Chromium | 60 ticks per second. Frame interval 16.7 ms at p50 and p95 (vsync) |
| Browser, after eight cells | 49 files fetched (3.5 MB). 16 pages and 15 packages resident |
| Browser draw | 100,488 ground triangles (2.5 MB of buffers), 2,048 stand-ins, 35 live static visuals |
| Desktop player, Apple silicon, after about five cells | 43 files read (3.5 MB). 16 pages and 15 packages resident. 99,888 ground triangles, 2,048 stand-ins |
| Desktop route of 1,500 ticks | Same digest as the headless runner. 0.66 s to simulate in the exported player |

A forest of 64 × 64 cells of 32 m, with up to 14 trees and rocks of five models in each, compared with the boxes that it drew before (desktop player, Apple silicon, 1280 × 720 at twice the pixel density, four views):

| Quantity | Boxes | Pictures |
| --- | --- | --- |
| Models past the live cells | up to 2,048 boxes | 33,586 in 2,392 cells, to the horizon |
| Extra download | none | none |
| Memory for pictures | none | 49 MB. 65 MB in a browser |
| Processor time to record a frame | 2.2–2.7 ms | 2.1–2.3 ms |
| Graphics time, 90th percentile | 5.6–9.8 ms | 6.8–10.2 ms |
| Browser frame interval at p50 | 8.3 ms (vsync) | 8.3 ms (vsync). 17–18 ms at p95 in the first seconds |

Each engine call replays the saved recording before it steps, so a call's wall time grows with the run's length. Per simulated tick, the cost matches the native figure.

## Tests

```sh
./scripts/with-env venom test --release packages/world/src/world_parity_tests.blood
./scripts/with-env venom test --release packages/world/src/level_plan_tests.blood
python3 -B tests/e2e/levels_stream.py --engine target/release/engine --client target/client
./scripts/with-env python3 -B tests/e2e/desktop_stream.py --engine target/release/engine --client target/client
CHROMIUM=/usr/bin/chromium python3 -B tests/e2e/levels_stream.py --engine target/release/engine --client target/client --browser
```

The agent test needs the release engine and the Wasm client (`./scripts/build.sh`). It makes the world, inspects it, walks the route headless, exports it, replays the recording natively and under WebAssembly, and films two frames at its end. With `--browser` it plays the export in Chromium, with no scripted transitions, and checks that far ground and stand-ins appear. `STREAM_REPORT` names a folder for the report and screenshots.

`tests/e2e/desktop_stream.py` plays the same world in the desktop player. It needs the player from `scripts/native.sh`. See [checking parity](native-player.md#checking-parity).

### Previews

`render.capture` and `render.sweep` load every page and cell a view needs before they draw it, and do the same for each frame of a clip. The first picture is therefore as complete as the next, with either backend. The result's `streamedCells` has one entry per view with `missing` and `settled`, and a sweep has it on each tile. `settled:false` means that ground or objects are missing from the picture, because a file can't be used or because loading took longer than a minute.

### Offline film capture

A streamed film resolves every region against the shared scenery graph. Its
named visits still define camera cuts and history boundaries. For each sample
the film worker queries the replay's live set and the **sample camera** before
drawing, installs the requested catalog pages and cells from the verified
export, then checks residency again. Missing, damaged or incomplete packages
stop the job. No simulation tick or extra rendered frame is needed to warm
the cell feed. Normal real-time streaming remains asynchronous.

A shot runs on when the [frame](#floating-frame) moves. A scene camera, such as
`camera:"overlook"`, keeps its place in the world. Fixed `eye` and `target`
tracks, and the `position` and `target` of a film light, count in the frame
that the shot begins in, or the level visit if that began later. So write the
coordinates that scripts see at the shot's first tick. A `translation` track of
an actor and the live sequence player use the frame of the current tick
instead. There, avoid fixed places in a shot that spans a `level.rebased` event.

Use the current film renderer (with `cellWantsAt`) when rendering an older
streamed release. An incompatible embedded renderer falls back to the local
film client. The plan pins that client and the stream loader. Regenerate a plan
after a renderer change. Ordinary non-streamed level catalogs retain their
per-level asset paths and their original loader.
