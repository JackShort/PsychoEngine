# Navigation on physical surfaces

A scripted level can bake walkable polygons from terrain and static Body geometry. Each agent profile sets its footprint, step height, grade, headroom and collision filters. The engine tracks moving obstacles separately. Planning proposes a corridor. A held `navigate` intent walks it through the same capsule controller, contact resolution and moving support logic as gameplay.

Followers also [steer round each other](#followers-that-share-space), use [jumps, drops, climbs and ladders](#jumps-drops-climbs-and-ladders), keep their routes when [baked geometry moves](#when-baked-geometry-moves), [fly or swim through a volume](#flying-and-swimming) and follow a goal [into another level](#destinations-in-another-level). For a crowd that walks with its own legs, [one search serves everybody](#many-walkers-one-goal).

For a same-tick controller preview and route checks inside a binding, see [Synchronous gameplay queries](scene-queries.md).

## A crossing with a moving obstacle

This is the `scene()` of `recipes/main.scene.venom` in a blank project, [written in code](scene-recipes.md). The module `game` is below. A courier steps onto a low curb and turns between columns. A crate enters the first route on tick 41. The next tick invalidates the affected corridor and starts a new search. The script records the first arrival.

```venom
pub fn scene() needs { Scene } {
    game("Courier", script: "game", state: "{}")
    environment(weather(vegetation: 0.0))
    terrain(land("flat", water: "dry"))
    place("courier", shape(box([0.5, 1.8, 0.5]), color: "#F7C149"), [-4.25, 0.9, 0.25], with: [steered(capsule(0.3, 1.8)), driver()])
    place("curb", shape(box([0.9, 0.16, 5.8]), color: "#AA9168"), [-2.9, 0.08, 0.0], with: [solid(box([0.9, 0.16, 5.8]))])
    place("crate", shape(box([0.8, 1.3, 1.44]), color: "#C96042"), [0.0, 0.65, 2.5], with: [steered(box([0.8, 1.3, 1.44]))])
    place("stairwell", shape(box([0.8, 2.0, 2.1]), color: "#4C7E8D"), [1.75, 1.0, -1.45], with: [solid(box([0.8, 2.0, 2.1]))])
    place("column", shape(box([0.7, 2.0, 2.5]), color: "#4C7E8D"), [3.25, 1.0, 1.8], with: [solid(box([0.7, 2.0, 2.5]))])
    navigation([-6.0, -3.0], [6.0, 3.0], searches: 5.0)
}
```

```venom
@derive(std.Json)
pub struct State { pub short: str = "", pub stepped: bool = false, pub arrival: u32 = 0u32 }

@derive(std.Json)
struct Goal { to: [f32; 3], speed: f32 }

@derive(std.Json)
struct Route { r#type: str, actor: str, to: [f32; 3], budget: u32 }

@derive(std.Json)
struct Planned { status: str }

@derive(std.Json)
struct Place { translation: [f32; 3], rotation: [f32; 4] }

@derive(std.Json)
struct Teleport { r#type: str, value: Place }

@derive(std.Json)
struct Movement { stepped: bool }

@derive(std.Json)
struct Walker { movement: Option<Movement> = .None }

pub fn step(mut s: State, mut f: pe.Frame) {
    let goal = Goal { to: [4.25f32, 0.0f32, 0.25f32], speed: 3.0f32 }
    f.set_field("courier", "navigate", goal)
    if f.tick == 1u32 {
        f.request("short", Route { r#type: "route", actor: "courier", to: goal.to, budget: 1u32 })
    }
    if f.result<Planned>("short") is .Some(plan) { s.short = plan.status }
    if f.read<str, Walker>("courier", "Body") is .Some(who) && who.movement is .Some(last) && last.stepped { s.stepped = true }

    let at = f.translation("courier")
    let dx = goal.to[0] - at[0]
    let dz = goal.to[2] - at[2]
    if s.arrival == 0u32 && dx * dx + dz * dz <= 0.0016f32 { s.arrival = f.tick }
    if f.tick == 41u32 {
        let block: Vec<Teleport> = [Teleport { r#type: "teleport", value: Place {
            translation: [0.0f32, 0.65f32, 0.25f32], rotation: [0.0f32, 0.0f32, 0.0f32, 1.0f32]
        } }]
        f.set_field("crate", "actions", block)
    }
    f.ui(s)
}
```

Run the following commands after the build. The fourth one schedules the same physical change as the script in a private copy of the scene. The real run still begins on tick zero.

```sh
GOAL='{"to":[4.25,0,0.25],"speed":3}'
pe --session "$SID" navigation.inspect '{"actor":"courier","table":"regions"}'
pe --session "$SID" navigation.route '{"actor":"courier","to":[4.25,0,0.25]}'
pe --session "$SID" navigation.check "{\"ticket\":$TICKET}"
pe --session "$SID" navigation.prove '{"actor":"courier","goal":'"$GOAL"',"ticks":300,"changes":[
  {"tick":41,"id":"crate","action":{"teleport":{
    "translation":[0,0.65,0.25],"rotation":[0,0,0,1]}}}]}'
```

`TICKET` holds the JSON of the field `ticket` in the answer of `navigation.route`. Give `actor` in the JSON, because the flag `--actor` names the caller of the command.

The example produces 200 walkable floor samples in 11 coplanar polygons, 46 connecting portals and one moving obstacle. The first proposal crosses a space that will close. The private proof steps on the curb, makes two plans, crosses without losing support and finishes on step 242. The script sees the courier at its goal on tick 242.

## Configure a level

The word `navigation` says where NPCs can go, between two corners of the land. The words of this page write `play.navigation`.

```venom
navigation([-12.0, -8.0], [12.0, 8.0], cell: 0.35)
walker("walk", 0.3, 1.8, step: 0.35)
walker("troll", 0.8, 3.0, slope: 35.0)
blocker("barrel")
```

`walker` names who walks there, with radius and height, and `blocker` a body that may move. Without any walker there is one with the name `walk`, 0.3 m wide to each side and 1.8 m high. As soon as you name one, a flyer or a swimmer, write `walk` too if somebody uses it.

Every one of these words takes `level: "cellar"`. What is said for a [level](levels.md) is used there in place of all that holds for the game, so give it its own `navigation`, walkers and ways. A level without any has those of the game.

Use a new revision or load a level to replace the static bake. In a run the bake is immutable and shared. Snapshots store follower state, including incomplete searches. A [level transition](levels.md) creates a new follower set for the destination. A carried actor retains its physical pose or takes an explicit arrival placement. Submit a destination goal in the new room. See the transition test for a transfer during an unfinished search.

Coordinates are world metres, Y up. `from` and `to` use `[x,y,z]` at the feet, including the surface elevation. The actor transform is at its physical centre. A capsule standing on a level floor has centre Y equal to foot Y plus `radius + halfHeight`. Use the destination floor elevation to distinguish overlapping walkways.

The fields as they are stored, with the option of `navigation` in brackets where it differs:

| Field | Default and constraints |
| --- | --- |
| `bounds` | Required `[minX,minZ,maxX,maxZ]` in metres. Any finite values with room for at least one cell on each axis. The grid fits these bounds exactly. |
| `cell` | 0.5 m. Range 0.05–64. Use smaller cells for narrow turns or stairs. |
| `profiles` (`walker`, `flier`, `swimmer`) | A map of one or more agent configurations. The default profile is `walk`. |
| `blockers` (`blocker`) | IDs of additional live bodies. Declare static solids that may move or toggle here. |
| `links` ([words below](#doors-and-moving-platforms)) | Named passages, doors, platform connections, jumps, drops, climbs or ladders. |
| `expansionsPerTick` (`searches`) | 768. At least 1, with no upper limit. A larger value finds long routes sooner and can make single ticks slower. All gameplay route queries and followers share this expansion budget. |
| `avoidance` (`no_avoidance`, `ahead`, `reach`, `neighbors`) | `{enabled:true, horizon:1, range:3, neighbors:8}`. Steering among followers. `horizon` is 0.1–5 s, `range` 0.25–20 m, `neighbors` 1–16. |
| `rebakePerTick` (`rebakes`) | 32. Zero or more. Grid columns repaired each tick after a baked body moves. Zero turns the repair off. |

Each walker has a radius (up to 30 m) and a full height (up to 100 m). `step` is the highest step that it takes (0.3 m), `slope` the steepest ground in degrees (45) and `padding` the gap that it keeps (0.015 m). `layer` is 1, `mask` all bits and [`overlaps`](physics.md#pass-through-some-layers) no layer if not given, and `no_ground: true` leaves the terrain out. `wade` is how deep it goes into water. It defaults to the terrain setting and uses still water, independent of passing waves. `footing` defaults to half the body radius and sets an eight-point footing check on static solids. Use the full body radius for wider footing or zero to permit balancing on a rail. A walker can also [jump, drop and climb](#jumps-drops-climbs-and-ladders) where it fits, and others [fly or swim](#flying-and-swimming).

An actor must be an enabled solid kinematic upright capsule or sphere. Dimensions, `layer`, `mask` and whether it touches the terrain must match the chosen profile. The mesh has no walls where the profile overlaps a static body, or that body the profile, so the actor's body must overlap at least the layers that the profile overlaps. Shape clearance uses a capsule swept above the step band. The bake samples intervening supports, slope and clearance, rejects unsupported corners and merges connected coplanar cells on the same support. A column holds up to eight stacked walkable floors, and up to 128 surfaces may overlap in it. The number of columns and floors is not limited, so bake time and memory grow with the area divided by the square of `cell`. Floors may come from different triangles of one static mesh or exposed parts of one static [compound body](compound.md). The bake retains separated levels of the same body. Specify a physical connection or an explicit link to travel between levels. A route takes a step under a ceiling if the body, its `padding` and 3 mm fit over both floors. Where a ceiling or a lintel near a step is lower than the head of a body one step higher, the bake sends the character controller through, once each way, because the body rises in front of the step and not halfway between two cells. Such a step can be open one way only, most often down, and the route up then leads around it. This also holds where a [streamed world](streaming.md) joins two tiles.

Kinematic and dynamic bodies, explicitly declared blockers, initially disabled solids, doors and platforms remain in a live obstacle index. Sensors never block routes. A baked fixed body that moves or is disabled during a run is [repaired in place](#when-baked-geometry-moves). For an object that moves often, make it kinematic or name it with `blocker`. A live blocker costs a sweep on each edge it is near but never changes the mesh. An actor is not blocked by what its body does not collide with: the bodies that it or they pass through with `overlaps`, and those of its `group`, such as its own ragdoll. It does not step aside for them either. The mesh is shared by all actors and knows no groups. If it hangs low over a step, the character controller tries that step among all solid bodies, in the direction of the route. So a lift or a gate above a step can shut the way up and leave the way down open.

## Doors and moving platforms

```venom
passage("gap", [-2.0, 0.0, -2.0], [-1.0, 0.0, -2.0], width: 1.0)
doorway("entry", "gate", [-0.75, 0.0, 0.25], [0.75, 0.0, 0.25], width: 2.0, one_way: true)
bridge("moat", "drawbridge", [-2.5, 0.0, 2.5], [2.5, 0.0, 2.5])
ride("cross", "ferry", [-1.25, 0.0, 3.25], [1.25, 0.0, 3.25], [-0.5, 0.0, 3.25], [0.5, 0.0, 3.25], tolerance: 0.02)
```

Each has a name, the thing that it is about, and the foot positions on the two stationary landings. Each aperture reserves its width against ordinary grid crossings. Provide enough width to cover the actual opening and both sides of the agent's footprint. `width` is 1.5 m if not given. `one_way: true` opens it from the first landing to the second only, and `cost` adds metres to the way, so that others are preferred. A `passage` needs ordinary support between the landings. A `doorway` checks the current gap at its body, so a gate pushed aside or disabled opens the passage. An unavailable or too-narrow link reports its cause in `navigation.inspect.links`.

A `bridge` and a `ride` name a solid kinematic deck. The deck of a `bridge` must cover the gap at the current tick. A `ride` also has two points after the landings, where one boards and where one leaves. They are world-space positions of the same marker on the deck, and `tolerance` is how near it must be. A follower waits for the boarding position, walks aboard and tracks the marker relative to the moving deck. Once aboard, it inherits platform translation and rotation. At the far dock it waits on deck while the landing is blocked. See the moving platform test for boarding, departure, an obstructed landing and checkpoint restore. Author the platform motion separately. The planner assumes an enabled ride can return. It does not schedule the platform or promise a wait time. Include the platform's motion in the proof when validating a ferry or lift.

## Inspection and runtime control

| Operation | Result |
| --- | --- |
| `navigation.inspect` | Bake and profile counts, bounds, rejections, available links, the profile's `medium`, the count of generated `traversals`, the `avoidance` settings and limits. In a level of a cell grid, `exits` names the level beyond each side. Include `source:true` to read the configuration. |
| `navigation.inspect {table}` | Page `polygons`, `portals`, `cells`, `blockers`, `traversals` or `regions`. `blockers` lists the live bodies that the body of the `actor` collides with, or the profile without an `actor`. Each row has the pose, velocity, `layer`, `mask`, `overlaps` and `group` of a body. Use `offset` and `limit` (1–256) and send `expectedRevision` with the previous page's `navigationRevision`. |
| `navigation.route` | Supply `actor` or `from`, `to`, optional `profile` and `budget` (search expansions, at least 1, unlimited by default). A ready result includes a compressed path, links, estimated cost, expansion counts and a ticket. With `polygons:true` it also lists the polygons on the way by their number in `navigation.inspect`. In a streamed world that takes long after the live cells have changed, because the polygons of all of them are then made anew. With `toLevel` the result is `partial` and carries a `handoff`. |
| `navigation.check` | Supply the complete ticket and optional zero-based `fromIndex`. Read `valid`, `changed`, `invalidatedAt`, `reason` and `blocked`. |
| `navigation.prove` | Supply `actor` and `goal`. Step a private physical copy for up to `ticks` (360 by default, maximum 1,200) at 60 Hz. The maximum is 400,000 body steps. |
| `navigation.query` | Supply `run` and `query` with `type` set to `inspect`, `route`, `routeCheck` or `prove` and the corresponding fields. Reads the committed level and tick. |

`regions` computes strongly connected components of the current obstacle-filtered graph. Every cell of a region can reach every other one. Separate regions may still connect in one direction. Read `incoming` and `outgoing`, bounds, an example foot position, the sampled horizontal area and cell count. The region ID is its lowest cell ID. Supply `actor` or `from` for `startRegion` and directional reachability. A missing or blocked start yields null reachability. Specifying an actor excludes its own body from obstacle checks. A free-space origin sees every matching body. IDs are meaningful only within the corresponding mesh and live navigation revisions.

Paths use integer millimetre edge costs with stable ties and refine the chosen corridor at individual portals. `status` is `ready`, `blocked` or `budget`. In the last case reachability is unknown. A result is a candidate and carries `controllerVerified:false`. The static `meshRevision` covers the level geometry and profile configuration. The `navigationRevision` also includes the profile, querying actor and live obstacles. A changed revision can leave a ticket valid if the remaining corridor is still open.

In a proof, `changes` accepts up to 512 scheduled actions on other live bodies. Each relative tick begins at 1. The `action` is an object with one of the fields `enabled`, `velocity`, `angularVelocity`, `rotation`, `teleport` and `kinematicTarget`. Physical changes occur after the controller reads its start-of-tick scene. A proof runs no gameplay scripts. Inspect `agent`, `phases`, support IDs, unsupported ticks, steps, penetration, travelled 3D distance, horizontal `remaining` and `verticalError`. The trace samples every `stride` ticks and includes transitions and exceptional steps, up to 256 rows. `controllerVerified` requires arrival with continuous ground support. Run the actual game separately to verify its scripted motion.

In a game, submit `navigate:{to,speed,acceptance,profile}` on every tick the goal remains active, with `f.set_field(who, "navigate", goal)`. A behavior needs Body write permission. Defaults are 3 m/s, a 0.04 m horizontal acceptance radius and profile `walk`. Y is checked against the selected floor. Facing may be set alongside navigation. Keep other movement commands separate. Omitting the goal releases it. Followers get a rotating deterministic turn order. Their number, search size and path length are not limited. The expansion budget bounds planning work. It excludes obstacle checks, physics and scripted decision cost.

Two more fields suit bodies that do not turn on the spot, and goals that somebody stands on.

- `lookAhead` is a distance in metres, 0 by default. At 0 a follower walks from cell centre to cell centre and each one has to be under its feet. Above 0 it steers for the furthest point of the route within that distance which the body reaches on a straight line, over joined floor and past baked and live bodies. Corners are rounded where there is room, and a route point the body passes at a distance counts as passed. Set it when your own code adds acceleration or a turning rate to the reported motion, or when a diagonal walk over open ground should be straight. About one second of travel is a good start. Links still take exact steps. A body pushed off its corridor with no straight way back plans again as `displaced`.
- `partial:true` goes as near as possible. If the goal is off the mesh or a body rests on it, the follower heads for the closest free cell within 64 cells of it, on its own side where there is a choice. If no route leads there, it goes to the reachable cell nearest the goal. `actor.navigation.partial` is then true and the status still ends as `arrived`. The follower plans again when the goal moves. A spent `budget` still gives no route.

A search for a goal that cannot be reached visits every cell connected to the follower. Set `navigate.budget` to the most expansions one follower may spend looking for a route. It is unset by default, so the search runs until it has an answer. A follower that runs out stops with status `blocked` and reason `expansionLimit`, which only says that no route was found in time. A closed-off goal keeps the reason `disconnected` or names its obstacle.

- The count adds up over ticks. It carries on when the goal moves or a change in the world cuts a search short, and restarts once a search has an answer. A follower that runs out on what a cut-short search or an earlier goal left over gets one try with a whole budget after the wait.
- After running out, the follower waits 60 ticks. It then searches again only if the goal, the follower or an obstacle has moved. `actor.navigation.search` gives `budget`, `spent` and `retryIn`.
- Followers that keep running out still spend up to `budget` a second each. Keep that total well below 60 times `expansionsPerTick`.
- Too small a budget also refuses long detours that exist. Compare `totalExpansions` on routes that must work before choosing one.
- No partial route is followed when the budget runs out. In a streamed world, running out does not mark a seam as impassable.

Read `actor.navigation` for current status, target, next point, active link, plan and invalidation counts and the last blocker. A world script with `step(state: str, input: str)` finds it in its input as `actors.<id>.navigation`. The [script below](#destinations-in-another-level) reads it that way. A script with `pe.Frame` gets the same with `f.plugin("navigation").query<Asked, Option<T>>(mut f, "agent", Asked { actor: "courier" })`, for the fields that `T` has. A behavior needs `"plugins":["navigation"]` for it. An actor without a goal answers `null`. `status` is one of `planning`, `moving`, `waiting`, `boarding`, `riding`, `departing`, `jumping`, `dropping`, `climbing`, `falling`, `handoff`, `arrived` or `blocked`. The live inspect query with `actor` also returns the current `follower.path`, ticket and search counts. Its `runtime` block lists every follower and, after a repair, the `rebake` state. Use `f.request` or `f.scene` with `type:"route"` or `type:"routeCheck"` for one-shot queries. These consume the shared expansion budget before held goals.

## Followers that share space

Followers plan against the static mesh and against bodies at rest. Two followers that are both under way do not block each other's routes. They resolve the meeting by steering. Each tick, after every follower has chosen the velocity its route wants, a second pass over that frozen frame gives each one the closest velocity that keeps it clear of its neighbours for `horizon` seconds. The result does not depend on the order followers are visited in.

- A pair shares the correction, so two walkers that meet head on each step aside. A goal can set `priority` from 0.01 to 100, default 1. The follower with the larger value takes the smaller share. `avoid:false` makes a follower hold its route. Others still steer round it.
- A steered step never leaves the cell the follower stands in or a cell joined to it by a plain edge, so steering cannot push anyone off a ledge or through a wall. It also never closes more than half the remaining gap to a neighbour in one tick, so bodies do not overlap.
- Where two followers stall against each other, as in a doorway that admits one body, the one of lower rank backs off for a moment and lets the other through. Rank is the larger `priority`, and between equals the earlier ID, so two runs of the same scene resolve a doorway the same way.
- A follower that has arrived, holds for a hand-off or is blocked by the world is an obstacle again, and routes plan round it. Two followers blocked only by each other stay mobile and steer.
- A resting follower blocks cells like any other body. A gap between two of them, or between one and a wall, is open to the planner only where cell centres keep `radius` plus `padding` clear of both sides, so it needs roughly twice that plus one `cell` of width, about 1.13 m for a 0.3 m walker on the default 0.5 m cell. Followers that arrive in a tight row can close a passage the body would fit through, and a follower beyond it reports `blocked` with that follower as `body` until something moves. Use a smaller `cell` where that matters.
- A follower pushed off its corridor with no joined cell leading back plans again. Its `invalidated.reason` is `displaced`.

`actor.navigation.avoidance` reports `neighbors`, the `nearest` one, whether the tick was `steering` or `yielding`, and `stalled` ticks. Steering runs on links only while walking. A follower on a ride, a jump or a ladder keeps its course.

The arithmetic is single-precision addition, subtraction, multiplication, division and square root, each of which rounds the same way on every target. The same scene and inputs give the same positions and digests natively and in WebAssembly, and a snapshot restore in the middle of a crossing changes nothing.

The engine has another crowd system, and this one works beside it instead of replacing it. The [`crowds` plugin](../PLUGINS.md) moves its own kinematic bodies through the controller interface. Navigation treats any solid kinematic capsule or sphere it does not drive as a neighbour that will not cooperate: a follower takes the whole correction against it. A moving plugin body is steered round, and one at rest blocks cells like any other body.

## Jumps, drops, climbs and ladders

Four more ways join floors that no walk connects. Write them like a passage, with foot positions on the two landings.

```venom
jump_over("gap", [-1.25, 0.0, 0.25], [1.25, 0.0, 0.25])
drop_down("ledge", [3.25, 2.0, 0.25], [4.25, 0.0, 0.25])
climb_up("rungs", [-3.25, 0.0, 2.25], [-3.25, 3.0, 2.75], ladder: true)
```

| Word | Course | Constraints |
| --- | --- | --- |
| `jump_over` | A ballistic arc at `jump_speed`, clearing at least 0.05 m. | Either direction unless it has `one_way: true`. |
| `drop_down` | Off the edge, then straight down under `gravity`. | One way. The second point must be lower. |
| `climb_up` | Up the face at `climb_speed`, then onto the top. | One way up when generated. An authored one also climbs down, unless it has `one_way: true`. |
| `climb_up` with `ladder: true` | The same course as a climb, authored for a fixed place. | Needs a height difference. |

They name no body and have no width. `cost` adds to the cost in metres. A link that cannot be made reports its reason in `navigation.inspect.links`: `dropRises`, `levelClimb`, a blocked course or a landing off the mesh.

The bake can also find them by itself. Say how far a walker jumps, drops or climbs: `walker("walk", 0.3, 1.8, drops: 2.5)`. None of the first four is given to begin with, and nothing is generated.

| Option of `walker` | Default | Meaning |
| --- | --- | --- |
| `jumps` | 0 | Longest horizontal gap to jump, 0–12 m. |
| `jump_height` | 0 | Largest rise or fall between the two landings of a jump, 0–4 m. |
| `drops` | 0 | Tallest ledge to drop from, 0–8 m. |
| `climbs` | 0 | Tallest face to climb, 0–8 m. |
| `jump_speed`, `climb_speed`, `gravity` | 4 m/s, 1.5 m/s, 9.81 m/s² | Shape and timing of the course. |
| `jump_cost`, `drop_cost`, `climb_cost` | 1, 0.5, 2 | Metres added to the link's length, so a walk of similar length is preferred. |

The bake looks outward from every floor cell that has no walkable neighbour on one of the four grid axes. It offers the nearest landing on that axis within reach and keeps the link only if the whole capsule sweeps the course without touching static geometry or terrain. `stats.traversals` counts kept links, `stats.rejected` the ones that failed the sweep and `stats.truncated` any past the limit of 4,096 per profile. Page them with `navigation.inspect {table:"traversals"}` for IDs such as `jump-812-840`, both landings, cost and whether the course is open now.

A follower runs a link as a fixed function of the tick count through the same character controller, with no step-up, no ground snap and no carry. Before it leaves the ground it checks the course against live bodies and waits while one is in the way. Status is `jumping`, `dropping` or `climbing`. If something stops the body in the air, the route is invalidated with reason `missedLanding`, status becomes `falling`, and the follower plans again from where it lands. A goal that is withdrawn in the middle of a course leaves the body where it is. The controller applies no gravity of its own, so the script must bring it down or keep the goal held.

Generated links run along the four grid axes only. Authored hop links apply to every profile.

## When baked geometry moves

A static body that the bake included can move, be disabled or come back during a run. The engine notices on the next navigation tick and repairs the affected part of the mesh instead of baking again.

1. Every grid column the body touched, at its old and its new pose, is emptied at once. No route can use floor that may be gone. A mesh with `triangle_sections`, such as a breakable building, that only lost or changed sections in place empties just the columns under those sections.
2. Each tick rebuilds up to `rebakePerTick` (`rebakes`) of those columns: floors, clearance, edges and links to the columns around them. Generated traversal links near the change are offered again in the same budget.
3. Polygons and portals are merged again when something next asks for them.

A world is repaired once. The followers of a plugin that has its own walk on the same repaired mesh as those of the scripts: whichever pass comes first in a tick does the work, and the other takes it over. Only where a plugin moves the water does each do its own.

The repaired mesh is equal to a fresh bake of the scene as it now stands: the same floors, edges, links, polygons and portals. `meshRevision` changes at each step that changes the mesh. A follower whose corridor avoids every repaired cell keeps its route, restamped to the new revision. Any other route is invalidated with reason `meshChanged` and planned again. A search in progress restarts only if it had explored a repaired cell.

`navigation.query {query:{type:"inspect"}}` reports the repair under `runtime.rebake`: `moved` bodies, `pending` columns, `busy`, total `columns` rebuilt and `jobs`. The patch is part of the snapshot, so a replay or a seek reproduces the repair tick for tick. The repaired mesh itself is rebuilt from the bake and the patch after a restore.

Limits to know about:

- Detection runs inside the navigation pass. A query made from outside a tick in the one tick between the change and the first pass reports `static navigation input changed`.
- Polygons, portals and the polygon overlay are unavailable while a repair is `busy`. Routes, followers and cell pages keep working.
- A static body that was not in the bake, such as one enabled for the first time during the run, stays a live blocker. It closes routes but adds no floor.
- With `rebakes: 0.0` a moved baked body is an error, as it was before this feature.

## Many walkers, one goal

A hundred enemies that follow one player need no route each. `flow` runs one search outward from the goal and tells every walker where to go from it. It takes foot points, not actors, so it suits fighters that walk with their own legs. A walker needs no body, no follower and no state of its own.

```venom
@derive(std.Json)
struct Chase { to: [f32; 3], feet: Vec<[f32; 3]>, lookAhead: f32, profile: str }
@derive(Copy, std.Pod)
@repr(C)
struct Step { next: [f32; 3], remaining: f32, status: u32 }

pub fn step(mut s: State, mut f: pe.Frame) {
    let ask = Chase { to: s.player, feet: s.feet.clone(), lookAhead: 3.0f32, profile: "walk" }
    let steps = f.plugin("navigation").rows<Chase, Step>(mut f, "flow", ask)
    for i in 0u64..steps.len() {
        if steps[i].status == 0u32 { s.walk_towards(i, steps[i].next, steps[i].remaining) }
    }
}
```

Ask once in a tick with all feet. The answers come in the same order.

| Field | Meaning |
| --- | --- |
| `to`, `feet` | The goal and the foot points, in metres. A point up to 0.6 m beside the floor and on its height belongs to the nearest cell. |
| `profile` | A walking profile, `walk` by default. |
| `lookAhead` | `next` is the furthest point of the way within this distance that is reached on a straight line over joined floor. 3 m by default. |
| `budget` | Cells that the search settles in a tick at most, 2,048 by default. It is apart from `expansionsPerTick`. |
| `name` | Tells two goals of one profile apart. Up to 8 fields are kept. Another one replaces the field that was asked longest ago. |

| `status` | In rows | Meaning |
| --- | --- | --- |
| `ready` | 0 | Walk to `next`. `remaining` is the distance to the goal along the floor. |
| `planning` | 1 | The search has not come this far yet. |
| `disconnected` | 2 | No floor leads from here to the goal. |
| `offMesh` | 3 | The foot is not on the floor, or the goal never was. |

`query` answers the same as text: `{"steps":[{"status":"ready","next":[x,y,z],"remaining":4.2},{"status":"planning"}]}`. Rows are cheaper. Without a way, `next` in a row is the foot itself.

- A goal within one cell costs no new search. When it enters another cell, a new search grows from there, while the old one goes on answering with the way to where the goal was. Each walker changes over as soon as the new search has reached it, the nearest first. A walker that sees the goal within `lookAhead` walks straight at it.
- A search ends when it has reached everybody who asked, so a crowd near its goal costs little in a large level. Only a walker that no floor connects makes it go through all the floor that leads to the goal. That is done once and remembered until the floor changes.
- Floor that a [repair](#when-baked-geometry-moves) touches is forgotten at once and a new search begins.
- The field knows the baked floor with its steps and one-way drops in height. It does not know live bodies, other walkers, doors, platforms and generated jumps. Keep walkers apart in their own steering, or use [followers](#followers-that-share-space).
- It reads the bake of a level. It is not made for streamed worlds.
- The same questions give the same answers on every machine. A snapshot keeps where each search stood and runs it again after a restore. Only a search on floor that was repaired before the snapshot may come back with slightly different distances.

Measured in a release build on an Apple M3 Max that was busy with other work, as the shortest of five equal runs for each tick. 100 walkers follow a goal that moves at 5 m/s through a castle with several floors, 60 by 60 m and 50 by 110 m, with `cell:0.35`, `lookAhead:3` and the default `budget`. The times include the copy that a run keeps of the last tick.

| Level | Floor cells | Walkers | Mean | Worst tick |
| --- | --- | --- | --- | --- |
| Four floors and a pool | 66,000 | on all floors | 0.20 ms | 0.38 ms |
| Four floors and a pool | 66,000 | on the floor of the goal | 0.24 ms | 0.41 ms |
| Long halls | 70,000 | everywhere | 0.25 ms | 0.37 ms |

About 0.05 ms of it is the 100 answers. To read the question from the script and hand back the rows takes another 0.02 ms. A new search reaches the farthest walkers after 26 ticks there. The first search of a level also reads the floor from the mesh, so they wait 90 ticks for it. A larger `budget` in the first tick does all of that at once, in 10 to 15 ms.

Whether floors are joined depends on `cell` and `stepHeight`. The stairs of the first level have steps 0.20 m high and 0.28 to 0.46 m deep. A cell of 0.35 m joined all its floors, and one of 0.4 or 0.5 m did not. The table `regions` of `navigation.inspect` shows it.

## Flying and swimming

`flier` and `swimmer` name who moves through a volume. Its layer is a lattice of open cells in place of floors. Every cell is a pose the whole body fits in, joined to its neighbours across faces and edges.

```venom
navigation([-6.0, -4.0], [6.0, 4.0])
walker("walk", 0.3, 1.8)
flier("fly", 0.3, 0.6, low: 0.5, high: 6.0)
```

| Option | Default | Meaning |
| --- | --- | --- |
| `cell` | 1 m | Horizontal spacing of the lattice, 0.25–8 m. Independent of the walk grid. |
| `low`, `high` | 0, 8 | Lowest and highest height of the body's centre. Up to 64 levels of at most `cell` each. |
| `clearance` | 0.1 m | Gap kept above terrain or the bed. |

A flyer keeps above the ground and above any water surface. A swimmer keeps between the bed and the still-water surface, with its centre at or below the surface. Static geometry blocks cells and passages exactly as it does for a walker, with the full capsule or sphere. The actor is the same kind of body as any follower: an enabled solid kinematic capsule or sphere that matches the profile.

`from`, `to` and reported points are still foot positions: the centre minus half the height. Routes, tickets, live blockers, avoidance, the runtime repair and travel into another level work unchanged. A volume follower steers in three dimensions, arrives when it is within `acceptance` of the target in space and needs no ground. Two flyers avoid each other in plan where their heights overlap.

A volume layer has cells but no polygons or portals, and authored links do not apply to it. A layer has at most 64 height levels and no limit on its total number of cells. Memory and bake time grow with that number, so choose `cell` and the height range to fit the space. A guest sees the profile flagged `NAV_VOLUME`.

## Destinations in another level

Only one [level](levels.md) is loaded at a time. A goal can still name a place in another one with `toLevel`. `to` is then a foot position in that level's own frame.

```venom
@deterministic
pub fn step(state: str, input: str) -> Result<str, str> {
    let now = std.json.Cursor.new(input)
    let nav = now.field("actors").field("scout").field("navigation")
    let status = nav.str_or("status", "") catch { _ => "" }
    let next = nav.field("handoff").str_or("level", "") catch { _ => "" }
    let level = now.field("level")
    let here = level.str_or("id", "") catch { _ => "" }
    let going = level.field("pending").str_or("to", "") catch { _ => "" }
    let travel = if status == "handoff" && next != here && going == "" {
        ",\"level\":{\"to\":\"${next}\",\"carry\":{\"entities\":[\"scout\"],\"rebase\":true}}"
    } else { "" }
    .Ok("{\"state\":${state},\"actors\":{\"scout\":{\"navigate\":{\"to\":[3,0,-4],\"toLevel\":\"east\"}}}${travel}}")
}
```

While another level is loaded, the route runs as far as loaded space goes. In a [cell grid](cells.md) it ends at the first cell past the side of the grid cell that faces the destination. The follower walks there, holds with status `handoff` and reports `handoff:{level,exit,remaining}`: the adjoining level to load, where it stands, and the straight distance still to go. The script requests the level change and carries the actor with `rebase:true`. In the new level the same held goal is planned again from the carried pose. It either ends at the next boundary or, once `toLevel` is the loaded level, at `to` with status `arrived`. The engine never changes level on its own.

The exit is chosen by one bounded search: the cell past the boundary with the smallest walked cost plus twice its straight distance to the destination. Only sides that lead towards the destination's cell and have a level beyond them count. With no such side, or with every such side walled off, the follower is `blocked` with reason `noExit`.

For the hand-off to be seamless the two levels must agree on the ground near their shared side:

- Let each level's `navigation` reach past the cell by at least the agent radius plus two navigation cells, so there is floor on the far side of the boundary and the carried pose lands on the next level's mesh. Where it stops at the cell edge, the follower holds in the last row inside it and the next level must cover that pose.
- Use [`cells.terrain`](cells.md#ground) and [`cells.collision`](cell-collision.md) so both levels see the same ground and the same solids near the side.

Levels that share no grid have no common frame. There the goal names where to leave: `navigate:{to:[1,0,1], toLevel:"cellar", exit:[4.25,0,2.25]}`. The follower walks to `exit`, holds with `handoff.level` set to `toLevel`, and the script chooses the arrival `place`. `exit` also overrides the boundary choice in a grid. It is ignored once `toLevel` is loaded.

`navigation.route` and the in-game `route` request accept `toLevel` and `exit` too. The result is the part inside the queried level, with `partial:true` and the same `handoff`. `navigation.prove` drives one level and refuses a goal with `toLevel` or `exit`. Only the four horizontal neighbours take a hand-off. A destination directly above or below has no side to leave by and needs an `exit`.

## Cost per tick

Measured on an Apple M3 Max in a release build, timing the navigation pass alone (planning, live checks and steering, not physics or scripts).

| Scene | Followers | Mean | 99th percentile | Worst tick |
| --- | --- | --- | --- | --- |
| Ring crossing, steering on | 32 | 96 µs | 334 µs | 753 µs |
| Ring crossing, steering on | 128 | 434 µs | 934 µs | 1.7 ms |

In the ring every follower crosses to the opposite side through the centre. All of them arrive, the 32 by tick 847 and the 128 by tick 2,044, and the smallest gap between two bodies never falls below zero. With steering off none arrive in 2,400 ticks, because each one blocks the others' routes, and repeated planning raises the mean to 355 µs and 5.2 ms.

For the repair, a 12 m wall is moved across a room while followers cross it. "Repair alone" times an idle scene, so it is the cost of the rebuilt columns only.

| Followers | Floor cells | Columns repaired | `rebakePerTick` | Ticks to finish | Repair alone, mean and worst | Repair ticks with followers, mean and worst |
| --- | --- | --- | --- | --- | --- | --- |
| 32 | 2,066 | 540 | 8 | 68 | 36 µs, 0.53 ms | 0.72 ms, 0.82 ms |
| 32 | 2,066 | 540 | 32 | 17 | 85 µs, 0.47 ms | 0.74 ms, 0.89 ms |
| 32 | 2,066 | 540 | 128 | 5 | 271 µs, 0.47 ms | 0.86 ms, 0.91 ms |
| 128 | 15,850 | 1,500 | 8 | 188 | 124 µs, 1.7 ms | 0.87 ms, 2.6 ms |
| 128 | 15,850 | 1,500 | 32 | 47 | 172 µs, 1.3 ms | 0.79 ms, 2.1 ms |
| 128 | 15,850 | 1,500 | 128 | 12 | 377 µs, 1.5 ms | 1.2 ms, 2.6 ms |

Outside the repair the same scenes cost 64–95 µs a tick with 32 followers and 0.41–0.44 ms with 128. The worst single tick outside a repair was 5.1 ms, in the 128-follower scene. Every follower arrived within 2,400 ticks except in the small room at `rebakePerTick:128`, where 30 of 32 did. The other two never arrive: followers that had already arrived stand 1.57 m apart round the ring, and with the 0.5 m cell no cell centre fits between them and the end of the moved wall, so both report `blocked` by a resting follower (see [Followers that share space](#followers-that-share-space)). With `cell:0.25` all 32 arrive by tick 835. A second run of both measurements on the same machine while other builds were running reproduced every tick count and arrival exactly and every mean within 10%. The worst single ticks varied more, up to 7.4 ms outside a repair.

`rebakePerTick` bounds the column work, not the whole repair tick. Every tick of a repair also copies and re-indexes each changed layer, which grows with the size of the layer whatever the budget, and builds a scene query index over the baked bodies near its columns. When these readings were taken, that index held every baked body and the last tick merged the polygons of the whole layer as well, which is why the worst repair tick on the 15,850-cell floor is 1.3–1.7 ms at every setting.

The larger share of a repair tick is followers planning again through the changed area, which the shared `expansionsPerTick` budget bounds. These are wall-clock readings from one machine, not guarantees.

### Large landscapes

The cost of a bake follows the number of cells. These are one `navigation.inspect` each, bake included, on the fixture `highland` when it still was a landscape of 4,096 m with almost every cell walkable. Processor time was read on a busy machine.

| Side of `bounds` | `cell` | Cells | Processor time | Peak memory |
| --- | --- | --- | --- | --- |
| 256 m | 0.5 m | 0.26 million | 0.9 s | 0.17 GB |
| 512 m | 0.5 m | 1.0 million | 3.5 s | 0.6 GB |
| 1,024 m | 0.5 m | 4.2 million | 14 s | 2.1 GB |
| 4,096 m | 4 m | 1.0 million | 13 s | 0.8 GB |
| 4,096 m | 2 m | 4.2 million | 29 s | 2.6 GB |

At the default cell of 0.5 m the whole landscape would have 67 million cells, or more than 30 GB at this rate, so it was not tried. Set `bounds` to the part that agents walk on, choose larger cells for open country, or use a streamed world, which bakes one cell at a time.

## Streamed worlds

In a [streamed world](streaming.md), each cell bakes its own walk tile in its own frame. The bake covers the cell plus a margin of `radius + padding` and two columns, with the ground and static bodies of the eight neighbouring cells, and keeps the spans inside the cell. An edge that leaves the cell keeps its target column and floor height. A live region holds the tiles of its cells by reference, with an offset for each, and resolves each seam edge against the neighbouring tile within 2 cm of height. When cells come or go, only the seams of these cells and of the ones around them are resolved again, so the cost depends on how many cells change and hardly on the size of the region. Everything else is shared with the region before, which also makes the old one cheap to free. Merging, which waits until something asks for polygons, then builds polygons and portals across the whole region, so a path crosses cell boundaries without a break. The `cell` of `navigation` must divide the cell size into 4–256 columns. Tiles are pure functions of the catalogue, cached per cell and warmed with cell content. The two corners of `navigation` are ignored. Authored links and live blockers work across cells. Generated jumps, drops and climbs, and fly or swim profiles are not supported yet. Validation rejects them. Runtime repair has nothing to do in a tiled region, because tiles keep no baked body poses.

`navigate:{to,cell:[x,y,z]}` gives a destination in the frame of any cell, live or not. `toLevel` with the name of a named or implicit cell, such as `"c9_0_-2"`, means the same thing. No script swap or `exit` is involved. Once that cell is live, the destination snaps to the nearest walk floor at that point. Before then, the follower plans a coarse route over the cell grid. Unloaded cells count as passable. Two live cells are adjacent only where a seam edge of their tiles leads from one to the other. A seam the follower failed to cross is remembered and avoided. The follower walks to the seam at the end of the live prefix of the route. When the live set changes, the route is planned again. A route is limited to 16,384 cell expansions. Every input is committed state, so a delayed load never changes the result. `actor.navigation.longRange` reports the goal cell, route length, next cell, current seam, remembered blocked seams, status (`local`, `seam`, `outside` or `noRoute`) and the number of replans. A rebase shifts stored targets with the frame. A follower replans when the region mesh changes.

In the engine, `NavMesh.is_tiled` tells a tiled region from an ordinary bake. In a tiled region, a `toLevel` goal becomes a `cell` goal before the follower steps. `NavAgents` keeps coarse plans in `long_plans`, which a snapshot omits when empty, and has `shift` and `forget` for rebases and released actors. Snapshots and replays of games without streaming are unchanged.

## Visual verification

For a sealed build, call `view.diagnose` with `overlays:["navigation"]` and `navigation:{profile:"walk",actor:"courier",to:[4.25,0,0.25]}`. The player projects the level polygons in green, portals in cyan, live blockers or closed links in red, available links in violet and the proposed path in gold. Use `ceiling` to hide upper floors. Read `view.records` on the returned `evidence` ID with table `navigation` for per-row occupancy and `path` for the XYZ waypoints. Each column contains `1` if any visible floor is free, `0` if its floors are all blocked and `-` if no floor is sampled. Omit the profile to request the legacy XZ ground overlay. `navigation.path` also retains its planar terrain estimator for existing games.

Run `./scripts/with-env venom test --release plugins/navigation/src/world_plugin_tests.blood packages/pe-walk/src/walk_tests.blood packages/pe-walk/src/repair_tests.blood packages/pe-walk/src/field_tests.blood`. The first file covers a follower round a pier, route and ticket checks, a proof and a restored snapshot. `walk_tests.blood` has a directional door, jumps, drops and climbs, a flyer over a wall and two walkers that meet. `repair_tests.blood` has a wall that is removed and one that arrives, also across the seams of a tiled mesh. `field_tests.blood` has walkers that share a field over open floor, round walls, on stairs and through a gate that shuts. Stairs, looking ahead and a crowded yard are in `packages/world/src/walk_steps_tests.blood`.
