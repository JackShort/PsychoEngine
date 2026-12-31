# World cells and distant activity

Use the optional `cells` block in [a level catalog](levels.md) for worlds whose places need precise local coordinates, scheduled progress while unloaded or early loading based on movement. The active level owns its scene, physics, controllers, navigation and interactions. Small, declared mission tracks continue to run across changes of level. Only a recorded transition changes the active scene.

For large worlds, add `cells.stream` to keep every cell near the focus live at once in one physics world, with no transition between them. See [streamed worlds](streaming.md). That mode lifts the 32-scene limit to 4,096 named cells plus up to 2²⁰ implicit cells, draws ground and stand-ins to the horizon and tiles navigation per cell.

## Configure a grid

The following `level.configure` value assumes shared roots `camera` and `hero`. Mark one root with the tag `ridge` and give it ID `gate`. Give another root ID `cart` and tag `kiln`. The hero needs a Driver or Body. Unassigned roots belong to the opening level.

```json
{
  "version":1, "initial":"shore", "leadTicks":4,
  "shared":["camera","hero"], "references":["hero","gate","cart"],
  "scenes":{"shore":{},"ridge":{"tags":["ridge"]},"kiln":{"tags":["kiln"]}},
  "cells":{
    "size":32,
    "origins":{
      "shore":[2000000000,0,-1900000000],
      "ridge":[2000000001,0,-1900000000],
      "kiln":[-1700000000,0,1200000000]
    },
    "focus":"hero",
    "prefetch":{"distance":3,"release":5,"lingerTicks":8,"maxBytes":8388608},
    "rates":{"neighborTicks":10,"distantTicks":90},
    "tracks":{
      "delivery":{"entity":"cart","from":0,"to":19,"step":1,"everyTicks":3},
      "power":{"entity":"gate","from":0,"to":20,"step":1,"everyTicks":7,"scope":"unloaded"}
    }
  }
}
```

Agents can issue `level.configure` through the CLI, MCP or an authoring script. For CLI usage pass the catalog as `value` alongside the session, current `base` and a new `requestKey`. To change the list of cells, update the scene definitions and origin table together in one call. The [authoring fixture](../tests/fixtures/levels_cells.venom) constructs a complete project on a blank template.

## Preserve position across a boundary

Every scene has one distinct XYZ cell address of signed 32-bit integers. `size` is an integer from 8 to 2048 metres. Each centre defines the local origin. Actors, cameras and authored geometry continue to use local metres. An address has the form `{cell:[i,j,k],local:[x,y,z]}` with each local coordinate in the half-open interval `[-size/2,size/2)`. The canonical cell of an actor can differ from the loaded origin while a crossing is pending.

At runtime the `cell.focus` of `f.level<T>()` has the address of the tracked actor or camera. In the engine, `CellGrid` in [`levels.blood`](../packages/world/src/levels.blood) has `find_origin` and `rebase_point`. Subtract integer cell indices before converting to local metres. This preserves small steps even at very large addresses.

A script can wait for a mission condition and transfer a moving character across the next boundary.

```venom
@derive(std.Json)
struct Address { local: [f32; 3] }

@derive(std.Json)
struct Focus { focus: Address }

@derive(std.Json)
struct Track { completedAt: Option<u32> = .None }

@derive(std.Json)
struct Tracks { delivery: Track }

@derive(std.Json)
struct Pending { to: str }

@derive(std.Json)
struct Level { id: str, pending: Option<Pending> = .None, distant: Tracks, cell: Focus }

@derive(std.Json)
struct Carry { entities: Vec<str>, camera: bool, rebase: bool }

@derive(std.Json)
struct Travel { to: str, carry: Carry }

@derive(std.Json)
pub struct State {}

pub fn step(mut _s: State, mut f: pe.Frame) {
    let .Some(level) = f.level<Level>() else { return }
    let ready = level.pending is .None && level.distant.delivery.completedAt is .Some(_)
    if level.id == "shore" && ready && level.cell.focus.local[0] > 15.0f32 {
        f.level_to(Travel { to: "ridge", carry: Carry { entities: ["hero"], camera: true, rebase: true } })
    }
}
```

`carry.rebase:true` changes the coordinate basis of carried actors and a carried camera. The actor retains velocity, handle and rotation. Explicit `place[id].translation` wins over rebasing for that actor. Use a local placement for a distant jump and select the destination camera. A rebased point outside the 10,000 m local working range fails the transition. The outgoing world remains available. Ordinary carried state fields are game data. Convert any local points they contain explicitly. The engine never guesses which arrays are positions.

## Stream a local landscape

Enable either or both of the following optional settings inside `cells`. Give a group of static roots the `landmark` tag and place those roots in their owning levels. The [authoring fixture](../tests/fixtures/levels_cells.venom) uses existing level tags as the selection.

```json
{
  "terrain":{"segments":64,"seed":597,"relief":0.19,"maxSeam":0.01},
  "visibility":{"tags":["landmark"],"limit":128}
}
```

### Ground

With `cells.terrain`, the active cell and its eight horizontal neighbors use one 3 × 3 patch of signed centimetre heights. A one-sample border supplies ground normals. The patch follows **level activation**. The browser prepares the destination's lattice in the game worker and reuses it when staging and publishing the new view. The native loader can build it on a background thread. Only source terrain definitions travel in `world.json`. A run keeps the active and at most one candidate level in its loader.

Use flat, hills or island ground. Define local elevation, fields, brushes, palettes and paths on individual levels or inherit the project's terrain. For each shared lattice vertex, the engine compares authored heights, rejects discrepancies above `maxSeam` and averages accepted heights in stable spatial order. This includes diagonal corners. A mismatch identifies both owners and a point along the seam. Set `maxSeam` from 0 to 10 metres. It defaults to 0.02. Omitted cells use the project's base elevation and colors. Align terrain heights to this base at the edge of an authored region to avoid steep banks.

The optional `relief` adds 0–32 metres of procedural variation after sampling the authored ground. `ridges` adds 0–64 metres of broad hills on periods of two, four and eight cells, for landscapes that read from a distance. It defaults to 0. The noise uses signed integer lattice coordinates and `seed`, which defaults to 83. Both continue across cells even at extreme cell addresses. Use `relief:0` to keep hand-shaped surfaces exact at lattice vertices. Elevation remains within ±80 m. Each rendered quad uses the same diagonal and triangle interpolation as collision, navigation and `geometry.sample`. Terrain queries beyond the patch's outer border clamp to the last sample. For distant ground checks, choose the corresponding `level`.

Choose 8, 16, 32, 64 or 128 `segments` per edge. The default is 32. Spacing equals `size / segments` and must be 0.25–128 m. Select a sufficiently fine spacing for narrow trails and sharp height changes. In a 32 m cell with 64 segments the ground spans 96 m, at 0.5 m intervals. The active mesh uses 73,728 triangles and 144 culling clusters.

Water bodies, weather, detailed surface bindings and lights still belong to the active level. Coordinate them across matching exits. Use tagged static visuals for individual plants and landmarks. This mode replaces the fixed landscape generator, including its automatic vegetation. Navigation bounds remain explicit. A navigation goal can name a place in another cell with `toLevel`. The follower walks to the boundary and reports which level to load. See [destinations in another level](navigation.md#destinations-in-another-level).

### Static neighbors and authority

`cells.visibility.tags` matches any of 1–32 tags on level-owned roots in the 26 neighboring cells. With tiled ground enabled, only the eight horizontal neighbors share the same terrain layer. A root and its descendants stay together. Selection favors the nearest root to the active cell center, then stable ID. The total entity `limit` defaults to 256 and accepts 1–1024. A hierarchy that would exceed it is skipped whole. Drivers, moving bodies, player objects, formations and explicitly animated visuals disqualify the group. The renderer receives only transforms, Visual and Prop data. The ordinary detail system can refine meshes once their pages arrive.

Their visual assets and placements enter the viewing cell's visual dependencies. Changing one tagged gate therefore invalidates the visual digest in both the owner and its viewing neighbor. A stand-in never adds a collider, light, live handle or interaction. `level.members`, geometry origin selection and `play.actors` continue to use authoritative membership. The exported Wasm `levelHeader()` separates `ids` from `standins`.

For an elevated road or wall near a boundary, enable [static collision across cells](cell-collision.md) with `cells.collision`. The active physics world then includes a bounded selection of neighboring solids. Casts, contact events, controller support and walk surfaces use these bodies. Their actor references remain unloaded until their owner activates. The physical selection is independent of the visual budget.

Use `carry:{entities:["hero"],camera:true,rebase:true}` for a continuous adjacent crossing. The engine expresses the previous camera in the destination frame before interpolating toward the new eye and target. An explicit `camera.cut:true` still cuts the shot. A nonadjacent jump or a camera reset cuts automatically. Renderer histories restart after a swap because their previous coordinates belong to the outgoing level.

### Inspect a segment

The following command measures a path from the origin of `shore` along its local X axis.

```sh
pe --session "$SID" level.inspect '{"id":"shore","segment":{"from":[0,1,0],"to":[80,1,0]}}'
```

`from` and `to` are XYZ points in the named frame. The scene's row has a `segment` with the `length` in metres and `cells`, the intersected cells in traversal order with index and name. A point exactly on a boundary belongs to the cell that begins there. The query uses the resident directory and never requests another level or advances gameplay.

## Advance a distant mission

A track belongs to one entity in one nonshared scene. The engine stores up to 64 such clocks in the run and saves them with the replay. A track carries only its declared integer activity. An unloaded actor has no active Body, behavior or navigation agent. The entry in `refs` continues to report `unloaded` while a track associated with that entity can progress.

| Field | Meaning |
|---|---|
| `from`, `to`, `step` | Signed 32-bit integer endpoints and increment. Defaults are 0 and +1 for `from` and `step`. Steps must approach the target. The last one clamps to it. |
| `everyTicks` | One increment every 1–86,400 eligible simulation ticks at 60 Hz. |
| `scope` | `always` by default, `resident` for the owner’s active level only or `unloaded` for time away. |
| `paused` | Start paused. The default is false. |

The resident schedule runs each tick. Neighbors settle in batches of `neighborTicks`, default 15. Distant cells use `distantTicks`, default 120. Both must be positive, ordered and at most 3600. `neighborRadius` measures the largest cell-index difference across the three axes. It defaults to one, including diagonals, and can be 1–128.

At a batch boundary the engine applies all earned increments together. It retains partial periods. A terminal deadline always gets its own exact tick. A level switch settles all partial batches through the last outgoing tick before the new script frame runs. The visible value of an unfinished distant track can lag by up to one batch between updates. Gameplay input on a tick reads the last committed state. For example, a delivery completing on tick 57 is available to the script at tick 58.

Read `distant` of `f.level<T>()` or the same path under `play.inspect.level`. Each row identifies the entity, owning level, mode, cadence, value, target, phase, last settled tick, next due tick, update count, paused and running status, and `completedAt`. Use `level.trackCompleted` in event assertions. The world script controls a track with `f.distant(…)`, a value that has the track as a field and `"pause"`, `"resume"` or `"restart"` in it. The current tick settles first. Resume keeps accumulated progress. Restart starts an active clock at its original value. Controls emit separate recorded events. An unknown track rejects the whole tick. Game rules decide whether an earned reward unlocks a route, changes a visual or updates a quest.

## Prefetch and unload

`focus` names a shared, active Driver or Body. Omit it to use the camera eye. With a `prefetch` block, the engine projects the last committed direction of travel into neighboring cell boxes and chooses the first intersected neighbor. Equal distances resolve by stable level ID. Merely crossing a coordinate boundary never changes the scene. The script retains control of `level.to`, cancellation, mission gates and the activation tick.

* `distance` starts a hint up to that many metres from the incoming edge. It defaults to 8 and ranges from 0.01 to the cell size.
* `release` adds hysteresis. A warmed neighbor can stay resident until the focus exceeds the release threshold or moves away for more than `lingerTicks`. Defaults are 14 m and 24 ticks. A stationary focus near the edge retains the hint. A different destination or an explicit transition takes precedence.
* `maxBytes` bounds speculative browser transfers from 1 KiB to 64 MiB, with a 16 MiB default. The browser checks names and byte totals against the sealed manifest before fetching. An oversized or unverifiable package is deferred to an actual request. An early rejection never chooses a fallback destination.

Only one candidate is warmed. Native code can prepare its gameplay and navigation on a background thread. The browser keeps the current renderer active and requests the neighboring scenery manifest, foundation mesh and optional coarse materials and sky. An explicit matching request promotes the same pending or completed transfer. The renderer stages resources before activation and swaps the foundation at the declared tick. Finer pages load under the player's ordinary detail policy. A late file holds the old frame and simulation clock. See [level recovery](levels.md#loading-cancellation-and-recovery).

The deterministic `cell.warm` field is a **hint**. Actual residency and timing are separate observations in the exported player's `inspect().metrics.levels`. Look for `prefetching`, `prefetched`, `prefetchSkipped`, `prefetchFailed` and `evicted`. A promoted request reports `reused` and verified `bytes`. Inspect the following wall-clock observations independently. Work can overlap, and none of these measurements choose the next gameplay state.

| Field | Interval |
|---|---|
| `elapsedMs` | Time since the hint or explicit request |
| `waitMs` | Time since the activation boundary first had to hold, including recovery |
| `fetchMs` | Retrieval and integrity checks for the completed foundation transfer |
| `decodeMs` | Decoding and parsing the scenery manifest |
| `cpuMs` | Worker preparation of gameplay, ground and navigation |
| `prepareMs` | Renderer staging and GPU validation |
| `activateMs` | Advancing the simulation through the activation tick |
| `commitMs` | Renderer handoff and publication of the new level |

## Trace dependencies

`level.inspect` exposes the grid with its origins, scheduling policy and track definitions under `cells`. Each scene row counts entities, roots, actors and bodies and lists assets and scripts. `level.members` pages through exact membership and owner IDs.

The sealed `levels.json` contains `cells.shared` and `cells.packages`. Shared dependencies include `world.json` for authoritative definitions, `orders.venom` for gameplay and any declared audio files. Each cell lists its foundation files, byte cost, optional detail pages and track IDs. `build.verify` reconstructs the index and verifies that referenced packages and shared files exist.

Cell worlds retain the [level limit](levels.md) of 32 named scenes and one active collision and navigation space. The optional terrain window validates sampled seams. Matching exits and cross-boundary controls are authored. Only explicitly declared clocks advance while away. Decorative page streaming inside an active scene remains independent of the mission schedule.

## Streamed grids

With `cells.stream`, the ground patch of the live region spans every live cell of the origin's stratum. Each cell's package carries its full-detail heights, and catalogue pages carry the same lattice at four samples per cell edge. Both read the global lattice, so near and far ground meet on shared vertices. See [streamed worlds](streaming.md#near-and-far-drawing).

`cells.stream.stamps` supports both flat prefabs and nested [Scene Graph prefabs](scene-graph.md) (including multi-storey buildings compiled by [`geometry.interior`](geometry.md#2d-floorplans-to-11-walkable-3d-interiors-geometryinterior)). Stamped roots keep their child subtrees grouped across coordinate rebasing, and static child `Body` colliders compose their full parent-child world poses automatically when streamed per-cell navigation tiles are baked.

## Reproduce the proof

Run the following command from the engine directory with an existing native CLI.

```sh
python3 tests/e2e/levels_cells.py
```

Supply `--engine` if using a different native binary. Add `--client target/client` to compare every state with the exported player. The fixture covers three cells. A delivery completes at tick 57 with its associated actor unloaded. The script permits travel at tick 60. At tick 64 a neighboring scene reuses its speculative package and rebases the actor exactly across the boundary. The test seeks back to tick 58 and compares the replay. It runs with a script in each form, `levels_cells.game.venom` and `levels_cells.typed.venom`.

The second run of each script enables tiled ground and reciprocal static landmarks.

For streamed grids, run `python3 tests/e2e/levels_stream.py` and see [streamed worlds](streaming.md#tests).
