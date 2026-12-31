# Districts and planting plans

[The district library](../examples/programs/lib/district.venom) checks a versioned recipe for a site and plans it: the lots of its blocks, the bays, posts and gates of its walls and a map of both with the streets. It is a planner. It places nothing in the scene. The operations in [Geometry](geometry.md) build what the plan shows.

## Try it on a blank 3D project

`run` in the library also asks for a `scene.plan` without edits, so `script.run` refuses the file as it is. To read only the plan, copy the file to `site-plan.venom` and change the last line of `run`:

```venom
    .Ok("{\"return\":${std.json.encode(plan)}}")
```

A small `hollow.json` follows. Coordinates use metres on XZ.

```json
{
  "mode":"preview",
  "map":true,
  "recipe":{
    "version":1, "id":"hollow", "bounds":[-24,-18,24,18], "seed":490, "season":"summer",
    "roads":[{"id":"way","points":[[-21,0],[1,0],[21,4]],"width":3.6,"segments":36}],
    "blocks":[{"id":"cottages","lots":2,"region":[-20,-13,-4,-3]}],
    "biomes":[{"id":"grove","spacing":2.7,"count":14,"species":[
      {"id":"ash","height":6,"spread":3.3},
      {"id":"yew","height":4,"form":"cypress"}
    ]}]
  }
}
```

```sh
pe --session "$SID" script.run site-plan.venom --input "$(cat hollow.json)" --key plan-hollow
```

Read `result` from the response. The example fits two lots. `lots` has the centre, width and depth of each building, `wallPlans` the walls, and `svg` the map if `map` is true. The planner doesn't read the terrain or the scene.

Then build it. `REV` is the `revision` of `session.attach`, and later the `revision` that the edit before returned. These commands define a cottage, put one on each lot and lay the street on the ground:

```sh
pe --session "$SID" geometry.interior --base "$REV" --id cottage --prefab cottage --key cottage-1 --blueprint '{
  "storeyHeight":3, "floors":[{
    "rooms":[{"id":"hall","bounds":[-3,-3,3,3]}],
    "walls":[
      {"id":"north","from":[-3,-3],"to":[3,-3]},
      {"id":"south","from":[-3,3],"to":[3,3],"openings":[{"kind":"door","at":3,"width":1.2,"height":2.2}]},
      {"id":"west","from":[-3,-3],"to":[-3,3]}, {"id":"east","from":[3,-3],"to":[3,3]}]}]}'
pe --session "$SID" geometry.instance --base "$REV" --id cottages --key cottages-1 --recipe '{
  "prefab":"cottage", "transforms":[{"translation":[-16,0,-8]},{"translation":[-8,0,-8]}]}'
pe --session "$SID" geometry.layer --base "$REV" --id way --key way-1 --input '{"type":"curvePath","value":{
  "curve":{"kind":"catmullRom","points":[[-21,0,0],[1,0,0],[21,0,4]]}, "width":3.6, "segments":36}}'
```

## Plan the site

IDs begin with an ASCII letter followed by up to 19 letters, digits, underscores or hyphens. `bounds` is a rectangle `[minX,minZ,maxX,maxZ]`.

* **Roads** use `points`. `width`, `lift`, `crown` and `curb` are in metres. `segments` is 4–120. `maxGrade` and `maxCrossGrade` are rise over run. The planner checks their ranges and draws the street.
* **Walls** follow `points`. Use `closed:true` to include the last edge back to the start. `bay` bounds the panel length. `height` and `thickness` set the wall section. `gates:[{id,edge:0,at:0.5,width:4,clearance:3.1}]` means a four-metre clear opening halfway along the first edge. Posts stand outside that opening. A gate too close to a corner or to another gate fails.
* **Blocks** use a rectangle as `region` and `lots`. The planner cuts it into strips of equal frontage. `width`, `depth` and `setback` limit the building in each. A strip that is too small for a building of 3.4 by 3.4 metres gets none. For 1:1 walkable multi-storey interiors with connected staircases, stairwell floor cutouts, doorway/window cutouts, and fixture/prefab slots packaged as reusable nested Scene Graph prefabs, use [`geometry.interior`](geometry.md#2d-floorplans-to-11-walkable-3d-interiors-geometryinterior) (and scatter them across lots with [`geometry.pcg`](geometry.md#composable-pcg-graphs-geometrypcg)).

## Plant and age a biome

The planner checks a biome and its species but places no trees. Use [`geometry.instance`](geometry.md#reproducible-scatter-and-instancing) with a `scatter` for them. `regions`, `spacing`, `maxSlopeDegrees`, `heightRange`, `maxWaterDepth` and `clearPaths` keep them off streets, water and steep ground.

## Edit safely

The geometry operations keep their recipes. A second edit with the same ID replaces the output, keeps fields that were edited by hand and leaves removed entities out. `geometry.inspect` shows the recipe, `overrides` and `suppressed`. `revision.revert` undoes an edit.

* The map draws the plan in XZ. Use an exported frame to review the actual result. Confirm gameplay clearance with `navigation.prove` for the relevant character.
* A plan has up to 16 lots, and `maxTrees` is 1–60, default 48.
