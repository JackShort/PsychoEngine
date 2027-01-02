# Districts and planting plans

[The district library](../examples/programs/lib/district.venom) checks a versioned recipe for a site and plans it: the lots of its blocks, the bays, posts and gates of its walls and a map of both with the streets. It is a planner. It places nothing in the scene. The [code of the scene](scene-recipes.md) builds what the plan shows.

## Try it on a blank 3D project

A small `hollow.json` follows. Coordinates use metres on XZ.

```json
{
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
pe --session "$SID" script.run examples/programs/lib/district.venom --input "$(cat hollow.json)" --key plan-hollow
```

Read `result` from the response. The example fits two lots. `lots` has the centre, width and depth of each building, `wallPlans` the walls, and `svg` the map if `map` is true. The planner doesn't read the terrain or the scene.

Then write it into the code of the scene. This puts a cottage on each lot and lays the street on the ground:

```venom
fn cottage(id: str, at: [f64; 3]) needs { Scene } {
    building(id, [storey([chamber("hall", [-3.0, -3.0, 3.0, 3.0])], walls: [
        house_wall("north", [-3.0, -3.0], [3.0, -3.0])
        house_wall("south", [-3.0, 3.0], [3.0, 3.0], gaps: [door_gap(3.0, width: 1.2, height: 2.2)])
        house_wall("west", [-3.0, -3.0], [-3.0, 3.0]), house_wall("east", [3.0, -3.0], [3.0, 3.0])
    ])], at)
}

pub fn scene() needs { Scene } {
    terrain(land("flat", water: "dry", paths: [path(3.6, [[p[0], p[2]] for p in curve([[-21.0, 0.0, 0.0], [1.0, 0.0, 0.0], [21.0, 0.0, 4.0]], 12u64)])]))
    cottage("cottage_1", [-16.0, 0.0, -8.0])
    cottage("cottage_2", [-8.0, 0.0, -8.0])
}
```

## Plan the site

IDs begin with an ASCII letter followed by up to 19 letters, digits, underscores or hyphens. `bounds` is a rectangle `[minX,minZ,maxX,maxZ]`.

* **Roads** use `points`. `width`, `lift`, `crown` and `curb` are in metres. `segments` is 4–120. `maxGrade` and `maxCrossGrade` are rise over run. The planner checks their ranges and draws the street.
* **Walls** follow `points`. Use `closed:true` to include the last edge back to the start. `bay` bounds the panel length. `height` and `thickness` set the wall section. `gates:[{id,edge:0,at:0.5,width:4,clearance:3.1}]` means a four-metre clear opening halfway along the first edge. Posts stand outside that opening. A gate too close to a corner or to another gate fails.
* **Blocks** use a rectangle as `region` and `lots`. The planner cuts it into strips of equal frontage. `width`, `depth` and `setback` limit the building in each. A strip that is too small for a building of 3.4 by 3.4 metres gets none. `building` makes a [house that one can walk through](geometry.md#buildings-that-one-can-walk-through) from its floor plans.

## Plant and age a biome

The planner checks a biome and its species but places no trees. `scattered` in the code of the scene [places them](geometry.md#random-numbers-scatter-and-copies). `inside`, `spacing`, `steepest`, `heights`, `deepest` and `off_paths` keep them off streets, water and steep ground.

## Change it

Change the code, and the next build makes the houses and trees anew. What somebody moved or took away by hand stays so, and `revision.revert` undoes an edit.

* The map draws the plan in XZ. Use an exported frame to review the actual result. Confirm gameplay clearance with `navigation.prove` for the relevant character.
* A plan has up to 16 lots, and `maxTrees` is 1–60, default 48.
