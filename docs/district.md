# Districts and planting plans

[The Psychoscript library](../examples/programs/lib/district.psy) turns one versioned recipe into streets, parcels, houses, entrances, bridge spans, walls and planting slots. It runs during authoring. The player receives ordinary engine meshes, models, transforms, collision and terrain layers. No editor, generator VM or agent is required in the exported game.

## Try it on a blank 3D project

Pass the text of the library followed by this line to `script.run` over CLI or MCP. Use a unique `requestKey` for each new operation. [The short entry point](../tests/fixtures/district.psy) already includes the library when loaded with `scripts/author.py`’s `with_libraries`.

```js
return await district(ctx.input)
```

A small `input` follows. Coordinates use metres on XZ. Front doors face positive Z at zero yaw. Positive yaw rotates toward positive X. The first call only plans.

```json
{
  "mode":"preview",
  "map":true,
  "recipe":{
    "version":1, "id":"hollow", "bounds":[-24,-18,24,18], "seed":490, "season":"summer",
    "roads":[{"id":"way","points":[[-21,0],[1,0],[21,4]],"width":3.6,"segments":36}],
    "blocks":[{"id":"cottages","lots":2,"region":[-20,-13,-4,-3],"storeys":[1,2]}],
    "blocked":[[5,-9,12,-4]],
    "biomes":[{"id":"grove","spacing":2.7,"count":14,"species":[
      {"id":"ash","height":6,"spread":3.3,"age":[8,52]},
      {"id":"yew","height":4,"form":"cypress"}
    ]}]
  }
}
```

Read `result` from the script response. The example fits two houses and 14 trees. Inspect `result.svg` as a plan, `lots` for clipped regions, `houses[].door` for measured access, `trees` for each living or suppressed slot, `rejected` for infeasible parcels and planting attempts, and `cost` for geometry and collision counts. `warnings` reports conditions requiring judgment, including existing bodies in the travel lane. `result.tree` is the engine’s checked content digest. `result.revision` is the resulting head.

| Mode | Effect |
|---|---|
| `preview` | Default. Survey the immutable base and run `scene.plan` without changing the scene. |
| `stage` | Store that same plan in an isolated transaction. Call `tx.commit` separately with the returned `base` and `stageId`. |
| `apply` | Commit one checked `scene.patch` if anything changed. A refresh with identical output leaves the revision intact. |
| `inspect` | Read the persisted `source` and native `overrides` and `suppressed` lists by district ID. |

For a reviewed change, repeat the recipe with `mode:"apply"` or `mode:"stage"` and pass the preview’s `base` and `expectedTree` set to its `tree`. A changed head or plan fails before mutation. After committing, `{"id":"hollow","mode":"preview","map":true}` evaluates again from the saved source against current terrain and assets. Supply a replacement recipe with the same ID to change the design. Add `operations:true` to inspect the underlying operations on small plans.

## Plan the site

IDs begin with an ASCII letter followed by up to 19 letters, digits, underscores or hyphens. The seed is an unsigned 32-bit integer. Regions accept a rectangle `[minX,minZ,maxX,maxZ]`, a ring of XZ pairs, or `{outer,holes}` as in [Geometry](geometry.md). A top-level `keep` or `blocked` is an array of regions reserved from development. Use `keep` for retained ground and `blocked` for exclusions. They have separate plan colors.

* **Roads** use `points` and `kind`, defaulting to Catmull–Rom. Use native curve widths as multipliers in `widths`. `width`, `tile`, `lift` and `crown` are in metres. `segments` is 4–120. Each road stamps a named terrain path. The ribbon follows terrain at both edges and centre. Interior diagonal samples check for bank and pavement intersections. `maxGrade` and `maxCrossGrade` are rise over run. Positive `curb` adds visual edging. Capsule casts check the centre corridor for existing bodies. Set `requireClear:true` on the district to reject a blocked route or `clearance:false` on a road to disable that observation.
* **Junctions** join trimmed road ends with a collision surface. Supply `{id,ends:[{road,at:"start"},{road,at:"end"},...]}`. Shared mouths retain the exact road elevation and profile. Intersecting road interiors fail planning.
* **Bridges** belong to a road. Supply `bridges:[{id,range:[0.4,0.6],rise:0.24,freeboard:0.36}]` with ordered fractions of length. Span ends snap to full profile stations on dry banks. A continuous arched collider and texture coordinates join both roads. Rails stop lateral motion. Boards, posts and piers use the surveyed span and river bed. Freeboard is sampled clearance below the 18 cm deck.
* **Walls** follow `points`. Use `closed:true` to include the last edge back to the start. `bay` bounds the panel length. `height` and `thickness` set the wall section. `gates:[{id,edge:0,at:0.5,width:4,clearance:3.1}]` means a four-metre clear opening halfway along the first edge. Posts stand outside that opening. The top beam seats at the same elevation on both sides. Panels and piers check for protected ground, road intersections, water and pre-existing bodies.
* **Blocks** use `region`, `yaw` in degrees and `lots`. A seeded `variation` controls frontage widths. The planner clips each strip, subtracts obstacles and tests the full rectangle including setbacks, roof and approach. The largest fitting candidate wins. `width`, `depth`, `setback`, `storeys:[min,max]`, `storeyHeight`, `foundation` for maximum grade span, `doorWidth` and `maxRampGrade` control the result. The foundation survey covers nine footprint stations and three apron stations. The physical shell has a real opening, a ramp, floors, solid side walls and a lintel. Upper storeys in the district shell are massing and floor plates without stairs; for 1:1 walkable multi-storey interiors with connected staircases, stairwell floor cutouts, doorway/window cutouts, and fixture/prefab slots packaged as reusable nested Scene Graph prefabs, use [`geometry.interior`](geometry.md#2d-floorplans-to-11-walkable-3d-interiors-geometryinterior) (and scatter them across lots with [`geometry.pcg`](geometry.md#composable-pcg-graphs-geometrypcg)).

## Plant and age a biome

Inside a biome, `keep` is an **inclusion** list. Without it the biome uses `region` or the whole site. Local `blocked` regions exclude additional ground. Streets, gate posts, walls, homes, apertures and protected masks are removed before insetting the remaining polygons by a mature crown radius plus `clearance`. The default clearance is 24 cm. Native scattering samples terrain and water, tests centre spacing and uses a stable random stream per biome. A second check accounts for the actual grown crowns of every species across biomes.

Choose `count` or `density` in stems per hectare of eligible ground. Set `spacing`, `attempts` per candidate, `maxSlopeDegrees`, `heightRange`, `maxWaterDepth` and optional `surfaces` for soil. Each species supports `weight`, `age:[min,max]`, `maturity` in years, mature `height`, `trunk` diameter and `spread`. Procedural forms are `broadleaf`, `pine` and `cypress`. A seeded light field of scale `patchSize` varies age in patches.

Preview an older stand by changing `years` on the biome. Change `season` on the district to `spring`, `summer`, `autumn` or `winter`. Broadleaf crowns lose their leaves in winter by default. A species can specify `seasons:{autumn:{leaves:"#B56C34"},winter:{asset:"bareOak"}}`. The placement envelope includes the largest supplied seasonal model. A change in age can leave fewer trees where growing crowns meet. Compare previews by `entity` and read per-biome accepted species, attempts and rejection reasons. A growth preview does not advance simulation time.

## Fit project assets

Supply species `asset` or a nonempty `variants` list of model IDs. The kit measures bind-pose geometry with `geometry.collision`, accounts for an off-centre pivot and fits the model uniformly to mature height. It generates an independent trunk collision proxy. Project-wide `models` accepts `window`, `wall`, `roof`, `gatePost`, `post`, `plank`, `pier`, `panel` and `curb`. These sockets fit along each local axis. Panel width runs along local X, height along Y and thickness along Z. Socket models replace individual visual components. Collision still follows the structural dimensions of the kit.

`colors` accepts six-digit RGB strings. `materials` accepts project surface IDs on the same channels. Available channels are `road`, `bridge`, `stone`, `mortar`, `lime`, `timber`, `roof`, `slate`, `edge`, `shutter`, `glass`, `metal`, `trunk`, `plank` and `leaves`. Preview reports measured bounds, triangle counts and content digests for model dependencies. Replacing the content behind an ID raises `changedAsset` at the next refresh. Asset acquisition, licensing and distribution remain with the existing asset service. This library uses only assets already present in the project.

## Edit safely

The district owns IDs under `district.<id>.`. Stable keys name roads, bridge cuts, buildings by lot, walls and trees by slot. Native geometry recipes retain edited fields and suppress removed entities on regeneration. The script inspects those edits first, reserves manually moved tree centres and tracks deleted slots. When a slot disappears, `orphans` reports the retained override and the nearest remaining tree candidate when available. Unchanged stale geometry is removed. Reintroducing a slot restores its edit or deletion. A missing native recipe or a conflicting owner stops planning.

The source record includes the seed, bounds, inputs, dependency digests, layer IDs, output mapping and prior planting envelopes. It occupies numbered, unplaced `district.<id>.record-*` prefab records under the optional `optional.district` namespace. Keep these records intact. They create no marker entities. Use `geometry.inspect` for source and overrides on an output. `geometry.layers` reports the native layer stack. `revision.revert` undoes a checked edit.

* Refresh after a terrain or asset change. The terrain stack updates native outputs immediately. The script must run again to recompute parcel choices, bridge profiles, architectural dimensions and aged canopy competition.
* The plan draws surveyed development and approximate river and lake footprints in XZ. Use an exported frame to review the actual result. Road checks sample a finite set of positions and the gate headroom is measured above the surveyed grade. Confirm gameplay clearance with `navigation.prove` for the relevant character.
* Each 3D authoring tile supports up to 16 lots, 68 active or retained native outputs and `maxTrees` up to 60, default 48. The host’s call, step and data budgets also apply. Split large or highly detailed plans into separately named sites. For dense woodland, use native batched scatter instances. Create a district before configuring multi-level play.

## Reproduce the acceptance check

The [test](../tests/district.py) uses the [recipe](../tests/fixtures/district.json) with an authored channel, height brush, local test surface and two deliberately off-centre models in an isolated blank project. It compares seasons and seeds, stages and commits one reviewed plan, measures mesh seams and real colliders, changes the grade, preserves a hand-moved and a deleted tree, retires a biome and restores it. It tests the exported player with ordinary controls in headless Chromium.

```sh
DISTRICT_REPORT=target/district-proof python3 -B tests/district.py \
  --engine target/release/engine --client target/client --browser
```

Omit `--client target/client --browser` for native checks only. The report directory contains `map.svg`, `winter.svg`, `report.json` and the exported player capture `district.png` after browser verification. The reference plan places five homes across six clipped parcels, three roads, one junction, a gated wall, a bridge and 25 trees. A 1.8 m capsule traverses 35 m across five connected supports with no unsupported tick. Separate trips reach the interior of all five houses from outside the gate.

