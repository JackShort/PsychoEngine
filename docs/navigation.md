# Navigation on physical surfaces

A scripted level can bake walkable polygons from terrain and static Body geometry. Each agent profile sets its footprint, step height, grade, headroom and collision filters. The engine tracks moving obstacles separately. Planning proposes a corridor. A held `navigate` intent walks it through the same capsule controller, contact resolution and moving support logic as gameplay.

For a same-tick controller preview, route checks inside a binding and performance counters, see [Synchronous gameplay queries](scene-queries.md).

For paged access to the same walk surfaces from a portable simulation guest, see [walk surfaces and physical controllers](controller-extensions.md). Guests can submit their own kinematic intents and inspect the solver's actual movement, support and contacts after physics.

## A crossing with a moving obstacle

In a blank project, apply this `scene.patch` with a `script.set` for the `game` module below. A courier steps onto a low curb and turns between columns. A crate enters the first route on tick 41. The next tick invalidates the affected corridor and starts a new search. The script records the first arrival and counts the route changes.

```json
[
  {"op":"game.set","field":"play","value":{"state":{},"sdk":{"version":1}}},
  {"op":"game.set","field":"environment.vegetation","value":0},
  {"op":"terrain.configure","value":{"form":"flat","water":"dry"}},
  {"op":"create","id":"courier","at":[-4.25,0.9,0.25],"components":{
    "Driver":{},"Body":{"kind":"kinematic","shape":{"type":"capsule","radius":0.3,"halfHeight":0.6}},
    "Visual":{"kind":"box","size":[0.5,1.8,0.5],"bevel":0.1,"color":"#F7C149"}}},
  {"op":"create","id":"curb","at":[-2.9,0.08,0],"components":{
    "Body":{"kind":"static","shape":{"type":"box","halfExtents":[0.45,0.08,2.9]}},
    "Visual":{"kind":"box","size":[0.9,0.16,5.8],"color":"#AA9168"}}},
  {"op":"create","id":"crate","at":[0,0.65,2.5],"components":{
    "Body":{"kind":"kinematic","shape":{"type":"box","halfExtents":[0.4,0.65,0.72]}},
    "Visual":{"kind":"box","size":[0.8,1.3,1.44],"color":"#C96042"}}},
  {"op":"create","id":"stairwell","at":[1.75,1,-1.45],"components":{
    "Body":{"kind":"static","shape":{"type":"box","halfExtents":[0.4,1,1.05]}},
    "Visual":{"kind":"box","size":[0.8,2,2.1],"color":"#4C7E8D"}}},
  {"op":"create","id":"column","at":[3.25,1,1.8],"components":{
    "Body":{"kind":"static","shape":{"type":"box","halfExtents":[0.35,1,1.25]}},
    "Visual":{"kind":"box","size":[0.7,2,2.5],"color":"#4C7E8D"}}},
  {"op":"navigation.configure","value":{
    "bounds":[-6,-3,6,3],"cell":0.5,"expansionsPerTick":5
  }}
]
```

```js
function step(f) {
  const goal = {to:[4.25,0,0.25], speed:3}
  const who = f.actors.courier
  const nav = who.navigation
  if (f.tick === 1) f.request("short", {
    type:"route", actor:"courier", to:goal.to, budget:1
  })
  if (f.results.short) f.state.short = f.results.short.status
  if (who.movement?.stepped) f.state.stepped = true
  if (nav?.status === "arrived" && !f.state.arrival) f.state.arrival = f.tick
  f.state.phase = nav?.status || "start"
  f.state.replans = nav?.invalidations || 0
  const actors = {courier:{navigate:goal}}
  if (f.tick === 41) actors.crate = {actions:[
    {type:"teleport", value:{translation:[0,0.65,0.25], rotation:[0,0,0,1]}}
  ]}
  return {actors, ui:{...f.state}}
}
return {step}
```


Run the following authoring program after the patch. The fourth call schedules the same physical change as the script in a private copy of the scene. The real run still begins on tick zero.

```js
const goal={to:[4.25,0,0.25], speed:3}
const source={revision:ctx.revision, actor:"courier"}
const regions=await call("navigation.inspect",{...source,table:"regions"})
const route=await call("navigation.route",{...source,to:goal.to})
if(!route.reachable) return {regions,route}
const checked=await call("navigation.check",{revision:ctx.revision,ticket:route.ticket})
const proof=await call("navigation.prove",{...source,goal,ticks:300,changes:[
  {tick:41,id:"crate",action:{type:"teleport",value:{
    translation:[0,0.65,0.25],rotation:[0,0,0,1]
  }}}
]})
return {regions,route,checked,proof}
```

The example produces 200 walkable floor samples in ten coplanar polygons, 36 connecting portals and one moving obstacle. The first proposal crosses a space that will close. The private proof steps on the curb, makes two plans, crosses without losing support and finishes on step 242. The script sees the result on tick 243.

## Configure a level

`navigation.configure {base,value}` sets `play.navigation`. An optional `level` sets an override for a named scripted level. `navigation.clear` on a level restores inheritance. These edits also work within `scene.patch`. Use a new revision or load a level to replace the static bake. In a run the bake is immutable and shared. Snapshots store follower state, including incomplete searches. A [level transition](levels.md) creates a new follower set for the destination. A carried actor retains its physical pose or takes an explicit arrival placement. Submit a destination goal in the new room. See [the transition test](../tests/navigation_levels.py) for a transfer during an unfinished search.

Coordinates are world metres, Y up. `from` and `to` use `[x,y,z]` at the feet, including the surface elevation. The actor transform is at its physical centre. A capsule standing on a level floor has centre Y equal to foot Y plus `radius + halfHeight`. Use the destination floor elevation to distinguish overlapping walkways.

| Field | Default and constraints |
| --- | --- |
| `bounds` | Required `[minX,minZ,maxX,maxZ]` within ±10,000 metres. The grid fits these bounds exactly. |
| `cell` | 0.5 m. Range 0.125–4. Use smaller cells for narrow turns or stairs. |
| `profiles` | A map of 1–4 agent configurations. The default profile is `walk`. |
| `blockers` | IDs of up to 512 additional live bodies. Declare static solids that may move or toggle here. |
| `links` | Up to 64 named passages, doors or platform connections. |
| `expansionsPerTick` | 768. Range 1–4,096. All gameplay route queries and followers share this expansion budget. |

Each profile sets `radius` (0.3 m), full `height` (1.8 m), `stepHeight` (0.3 m), `maxSlopeDegrees` (45), clearance `padding` (0.015 m), `terrain` (true), `layer` (1) and `mask` (all bits). `wadeDepth` defaults to the terrain setting and uses still water, independent of passing waves. `supportRadius` defaults to half the body radius and sets an eight-point footing check on static solids. Use the full body radius for wider footing or zero to permit balancing on a rail.

An actor must be an enabled solid kinematic upright capsule or sphere. Dimensions, collision filters and `terrain` must match the chosen profile. Shape clearance uses a capsule swept above the step band. The bake samples intervening supports, slope and clearance, rejects unsupported corners and merges connected coplanar cells on the same support. The mesh covers up to 65,536 XZ samples across profiles, 1,024 columns per axis, eight stacked walkable floors per column and 65,536 total walkable floor spans. Floors may come from different triangles of one static mesh or exposed parts of one static [compound body](compound.md). The bake retains separated levels of the same body. Specify a physical connection or an explicit link to travel between levels.

Kinematic and dynamic bodies, explicitly declared blockers, initially disabled solids, doors and platforms remain in a live obstacle index. Sensors never block routes. Moving a baked fixed body requires a new bake. If the game needs a mobile object, make it kinematic or declare it in `blockers` before starting.

## Doors and moving platforms

```json
[
  {"id":"entry","kind":"door","body":"gate","from":[-0.75,0,0.25],
   "to":[0.75,0,0.25],"width":2,"bidirectional":false},
  {"id":"cross","kind":"platform","body":"ferry",
   "from":[-1.25,0,3.25],"to":[1.25,0,3.25],
   "ride":{"board":[-0.5,0,3.25],"exit":[0.5,0,3.25],"tolerance":0.02}}
]
```

Link coordinates are foot positions on the two stationary landings. Each aperture reserves its width against ordinary grid crossings. Provide enough width to cover the actual opening and both sides of the agent's footprint. `bidirectional` defaults to true, `width` to 1.5 m and `extraCost` to zero metres. A `passage` needs ordinary support between the landings. A `door` names a body and checks the current gap, so a gate pushed aside or disabled opens the passage. An unavailable or too-narrow link reports its cause in `navigation.inspect.links`.

A `platform` names a solid kinematic deck. Without `ride` the deck must bridge the gap at the current tick. A ride connects two world-space positions of the same marker on a deck. A follower waits for the boarding position, walks aboard and tracks the marker relative to the moving deck. Once aboard, it inherits platform translation and rotation. At the far dock it waits on deck while the landing is blocked. See the [moving platform test](../tests/navigation_platform.py) for boarding, departure, an obstructed landing and checkpoint restore. Author the platform motion separately. The planner assumes an enabled ride can return. It does not schedule the platform or promise a wait time. Include the platform's motion in the proof when validating a ferry or lift.

## Inspection and runtime control

| Operation | Result |
| --- | --- |
| `navigation.inspect` | Bake and profile counts, bounds, rejections, available links and limits. Include `source:true` to read the configuration. |
| `navigation.inspect {table}` | Page `polygons`, `portals`, `cells`, `blockers` or `regions`. Use `offset` and `limit` (1–256) and send `expectedRevision` with the previous page's `navigationRevision`. |
| `navigation.route` | Supply `actor` or `from`, `to`, optional `profile` and `budget` (1–65,536). A ready result includes a compressed path, polygon IDs, links, estimated cost, expansion counts and a ticket. |
| `navigation.check` | Supply the complete ticket and optional zero-based `fromIndex`. Read `valid`, `changed`, `invalidatedAt`, `reason` and `blocked`. |
| `navigation.prove` | Supply `actor` and `goal`. Step a private physical copy for up to `ticks` (360 by default, maximum 1,200) at 60 Hz. The maximum is 400,000 body steps. |
| `navigation.query` | Supply `run` and `query` with `type` set to `inspect`, `route`, `routeCheck` or `prove` and the corresponding fields. Reads the committed level and tick. |

`regions` computes strongly connected components of the current obstacle-filtered graph. Every cell of a region can reach every other one. Separate regions may still connect in one direction. Read `incoming` and `outgoing`, bounds, an example foot position, the sampled horizontal area and cell count. The region ID is its lowest cell ID. Supply `actor` or `from` for `startRegion` and directional reachability. A missing or blocked start yields null reachability. Specifying an actor excludes its own body from obstacle checks. A free-space origin sees every matching body. IDs are meaningful only within the corresponding mesh and live navigation revisions.

Paths use integer millimetre edge costs with stable ties and refine the chosen corridor at individual portals. `status` is `ready`, `blocked` or `budget`. In the last case reachability is unknown. A result is a candidate and carries `controllerVerified:false`. The static `meshRevision` covers the level geometry and profile configuration. The `navigationRevision` also includes the profile, querying actor and live obstacles. A changed revision can leave a ticket valid if the remaining corridor is still open.

In a proof, `changes` accepts up to 512 scheduled actions on other live bodies. Each relative tick begins at 1. Valid actions are `enabled`, `velocity`, `angularVelocity`, `rotation`, `teleport` and `kinematicTarget`. Physical changes occur after the controller reads its start-of-tick scene. A proof runs no gameplay scripts. Inspect `agent`, `phases`, support IDs, unsupported ticks, steps, penetration, travelled 3D distance, horizontal `remaining` and `verticalError`. The trace samples every `stride` ticks and includes transitions and exceptional steps, up to 256 rows. `controllerVerified` requires arrival with continuous ground support. Run the actual game separately to verify its scripted motion.

In a game, submit `navigate:{to,speed,acceptance,profile}` on every tick the goal remains active, either through the actor change or SDK `c.change` with Body write permission. Defaults are 3 m/s, a 0.04 m horizontal acceptance radius and profile `walk`. Y is checked against the selected floor. Facing may be set alongside navigation. Keep other movement commands separate. Omitting the goal releases it. Each active follower keeps up to 8,192 search labels and a path of up to 1,024 cells. Up to 32 followers get a rotating deterministic turn order. The expansion budget bounds planning work. It excludes obstacle checks, physics and scripted decision cost.

Read `actor.navigation` for current status, target, next point, active link, plan and invalidation counts and the last blocker. The live inspect query with `actor` also returns the current `follower.path`, ticket and search counts. Use `f.request` or SDK `c.request` with `type:"route"` or `type:"routeCheck"` for one-shot queries. These consume the shared expansion budget before held goals and have a 16-query per tick limit.

## Streamed worlds

In a [streamed world](streaming.md), each cell bakes its own walk tile in its own frame. The bake covers the cell plus a margin of `radius + padding` and two columns, with the ground and static bodies of the eight neighbouring cells, and keeps the spans inside the cell. An edge that leaves the cell keeps its target column and floor height. A live region joins the tiles of its cells into one layer, offsets them into the frame and resolves each seam edge against the neighbouring tile within 2 cm of height. Merging then builds polygons and portals across the whole region, so a path crosses cell boundaries without a break. `navigation.cell` must divide the cell size into 4–256 columns. A region may hold up to 262,144 spans. Tiles are pure functions of the catalogue, cached per cell and warmed with cell content. The `bounds` of `play.navigation` are ignored. Links and blockers are not supported yet.

`navigate:{to,cell:[x,y,z]}` gives a destination in the frame of any cell, live or not. Once that cell is live, the destination snaps to the nearest walk floor at that point. Before then, the follower plans a coarse route over the cell grid. Unloaded cells count as passable. Two live cells are adjacent only where their tiles share a seam edge. A seam the follower failed to cross is remembered and avoided. The follower walks to the seam at the end of the live prefix of the route. When the live set changes, the route is planned again. A route is limited to 16,384 cell expansions. Every input is committed state, so a delayed load never changes the result. `actor.navigation.longRange` reports the goal cell, route length, next cell, current seam, remembered blocked seams, status (`local`, `seam`, `outside` or `noRoute`) and the number of replans. A rebase shifts stored targets with the frame. A follower replans when the region mesh changes.

Changes to existing navigation code: `Mesh` gained an optional `tiled` field, `None` for every ordinary bake. `Goal` gained the optional `cell` field. `Agents` keeps coarse plans in a `long` map that is omitted when empty, and has `shift` and `forget` for rebases and released actors. Snapshots and replays of games without streaming are unchanged.

## Visual verification

For a sealed build, call `view.diagnose` with `overlays:["navigation"]` and `navigation:{profile:"walk",actor:"courier",to:[4.25,0,0.25]}`. The player projects the level polygons in green, portals in cyan, live blockers or closed links in red, available links in violet and the proposed path in gold. Use `ceiling` to hide upper floors. Read `view.records` on the returned evidence with table `navigation` for per-row occupancy and `path` for the XYZ waypoints. Each column contains `1` if any visible floor is free, `0` if its floors are all blocked and `-` if no floor is sampled. Omit the profile to request the legacy XZ ground overlay. `navigation.path` also retains its planar terrain estimator for existing games.

Run `cargo test --locked -p world --features compiler --lib navigation::walk`. With a host, trace example and browser client built, run `python3 -B tests/navigation.py --client target/client --browser` and `python3 -B tests/navigation_trail.py --client target/client`. The latter edits a [terrain layer](geometry.md), checks monotone UVs at all three levels of detail, verifies the regenerated collision surface and walks the physical trail without using underlying terrain support. For streamed navigation, run `./scripts/with-env cargo test --locked -p world --features compiler --lib levels::stream`.
