# Synchronous physics and navigation from gameplay

With `game.play.sdk.version` set to `1`, call `f.scene` inside a live gameplay hook. A script can probe a controller move, identify a blocker and choose an action in the same tick. A single request returns one result. A nonempty list returns one result per item in the same order. The world script and every behavior hook share this method. `f.ray` and `f.ray_first` are shorter and faster for rays. With a `radius` above 0 a ball flies along the ray, as for a camera that must not come too near a wall. `distance` is then how far the middle of the ball gets, and `point` is where it touches.

The query is a value with a `type`. The answer comes as a type of the script that derives `std.Json` and names the fields it needs, as `f.scene<Query, Answer>(query)`. It is `.None` if nothing is there. The method is in [`asks.blood`](../packages/pe-play/src/asks.blood).

## Walk a bound actor

Declare `read:["Transform","Body"]` and `write:["Body"]` in the behavior. Attach its binding to a solid kinematic capsule. Configure a matching navigation profile as shown in [Navigation](navigation.md).

```venom
@derive(std.Json)
pub struct State { pub obstacle: str = "", pub stopped: u32 = 0u32 }

@derive(std.Json)
struct Displacement { displacement: [f32; 3] }

@derive(std.Json)
struct Preview { r#type: str, actor: str, value: Displacement }

@derive(std.Json)
struct Trial { blocked: bool, translation: [f32; 3] }

@derive(std.Json)
struct Goal { to: [f32; 3], speed: f32 }

pub fn on_tick(mut me: pe.Own<State, pe.Plain>, mut f: pe.Frame) {
    let who = f.me()
    let ahead = f.ray_first(pe.Ray {
        origin: f.translation(who), direction: [1.0f32, 0.0f32, 0.0f32], distance: 1.0f32, ignore: .Some(who)
    })
    let ask = Preview { r#type: "previewMove", actor: f.name(who), value: Displacement { displacement: [0.3f32, 0.0f32, 0.0f32] } }
    if f.scene<Preview, Trial>(ask) is .Some(trial) && trial.blocked && ahead is .Some(hit) {
        me.state.obstacle = f.name(hit.id())
        me.state.stopped += 1u32
    }
    f.set_field(who, "navigate", Goal { to: [4.25f32, 0.0f32, 0.25f32], speed: 3.0f32 })
}
```

`navigate.to` is a feet position in world metres. Repeat the goal each tick to retain the search and follow it at the requested metres per second. For direct control, set `actions` to a list with a `moveAndSlide` action in place of `navigate`, as shown in [Physics](physics.md). A movement displacement is for one 60 Hz tick.

`movement` in the `Body` component reports actual support and contact normals after the last movement. Read it with `f.read(who, "Body")` and a type that has the field `movement`. The current goal, waypoints, phase, plan count, status and the latest `blocked` and `invalidated` reasons of a follower are in [its navigation report](navigation.md#inspection-and-runtime-control). A block can include `body` and `link`.

## Requests

`SceneShape` accepts a sphere, box, capsule, [cylinder, cone](collision-shapes.md#cylinders-and-cones), [filled convex polyhedron](convex.md) or [compound body](compound.md) in 3D. The same shape format works for `geometry.query`, `physics.query` and `f.scene`. A static or kinematic triangle mesh can be a query target.

| Type | Inputs | Result |
| --- | --- | --- |
| `ray` | `origin`, nonzero `direction`, `distance` | One nearest hit per matching collider |
| `sweep` | Convex or compound `shape`, `translation`, optional `rotation`, `displacement` | Hits during translation at a fixed orientation |
| `overlap` | Convex or compound `shape`, `translation`, optional `rotation` | Intersections in place, with penetration |
| `terrain` | `point:[x,z]` | `height`, `normal`, `road` and `ground`. A void has `ground:false`. Sample mesh floors with a ray or a controller preview. |
| `atmosphere` | `point:[x,y,z]`, optional `to:[x,y,z]` | [Atmosphere sample](atmosphere.md) with field owner, weather, optics, sunlight, moonlight and sight transmission |
| `water` | `point:[x,y,z]` | [Water sample](water.md), or `null` outside the footprint |
| `previewMove` | `actor`, `value` with controller parameters | Proposed `translation`, `displacement`, `grounded`, `support`, `normal`, `stepped`, `blocked` and `hits`. The actor stays in place. |
| `route` | `actor` or `from`, `to`, optional `profile`, `budget` and `polygons` | `ready` with `ticket`, `blocked` with obstruction, or `budget` with `reachable:null` |
| `routeCheck` | `ticket`, optional `fromIndex` | `valid`, `changed`, `reason` and the affected body or link when known. A change elsewhere can leave this route valid. |
| `spots` | `from` (`navRing`, `navGrid`, `spots`, `actors`), `criteria` (`reachable`, `pathCost`, `coverFrom`, `lineOfSight`, `exposure`, `distance`, `facing`/`dot`, `spacing`), optional `actor`, `origin`, `limit`, `maxCandidates`, `navBudget`, `eyeHeight`, `includeRejected` | Top-K deterministically ranked candidates with total `score`, per-criterion `breakdown`, `expansions`, `rays` and `budgetExhausted`. Works in `f.scene`, `f.request`, `f.queries` of the world script and CLI/MCP `npc.spots`. See [NPC](npc.md#scored-spatial-queries-type-spots). |
| `bone` | `actor`, `bone` | World-space `{translation, rotation, matrix, visible, socket}` for a bound rig bone or socket (`plugin.animation.bind`), or `null` if unbound or missing. Requires only `Transform` read access. See [Animated hit regions](hit-regions.md). |
| `hitRegions` | `actor` | Array of `{name, bone, surface?, layer, translation, rotation, shape}` for the actor's configured hit regions in current world space (`[]` if none). See [Animated hit regions](hit-regions.md). |

Use metres and XYZW unit quaternions. `actor` and `filter.ignore` accept an ID. `f.name(who)` gives the ID of a handle. The three physical casts accept `filter:{layer,mask,ignore,sensors,terrain,limit,hitRegions}`. Both collision masks must agree. Defaults include terrain, exclude sensors and hit regions (`hitRegions:false`), match every layer and return up to 64 hits per item. Set `filter.hitRegions:true` to test against active [animated hit regions](hit-regions.md) (skipping coarse bodies for links with `replaceBody:true`). A result records `id`, `sensor`, `point`, `normal`, `distance`, `fraction`, `penetration` and optional surface/geometry metadata:

- `surface`: physical surface identifier resolved from hit region (`region.surface` → `link.surface` → `Body.surface`), mesh triangle palette (`Body.triangleSurfaces` → `Body.surfaces`), compound part override (`Body.partSurfaces`), `Body.surface`, or terrain surface role (`terrain.surfaces` `rock`/`shore`/`trail`/`ground` material ID, or `game.play.physics.terrainSurface` fallback). Omitted when unset.
- `triangle`: zero-based hit triangle index on mesh targets.
- `part`: zero-based hit part index on compound targets.
- `section`: zero-based piece/section index on mesh targets when `Body.triangleSections` is present.
- `uv`: barycentric-interpolated `[u, v]` coordinates on mesh targets when `Body.uvs` is present (clamped to the hit triangle for sweeps and overlaps).
- `region`: hit region name when `filter.hitRegions` is enabled and the query hits an animated hit region (e.g. `"head"`, `"torso"`).
- `bone`: rig bone/node name carrying that hit region (e.g. `"mixamorig:Head"`).

Ties sort by decreasing penetration, then stable ID, region and bone. Terrain hits use `@terrain`. Sphere radius, box half extents and the capsule radius and half-height follow the [Body shape convention](physics.md).

## Tick and resource limits

All reads see the same committed poses throughout dispatch. A pending command to move or disable a platform takes effect during commit. A preview accounts for the kinematic motion already present in the read view. Another command issued this tick can still change the eventual result. Check `movement` on the next tick. A route search shares the navigation expansion budget with the followers. Use `routeCheck` to check a saved corridor or hold `navigate` to continue a search. A ticket is a plan. Actual traversal also depends on moving supports and controllers.

- Behaviors need `Transform` and `Body` read permissions. Terrain, atmosphere and `bone` samples require only `Transform`. The world script has access to both. Calls outside live gameplay hooks fail.
- `f.queries(…)` of the world script takes a value with one query in each field. All types of the table work. The next tick has the answer of each in `f.result<T>("field")`, and the hits of the rays, sweeps and overlaps in [`f.hits<T>()`](physics.md#queries-and-movement).
- `f.request("key", query)` delivers its result as `f.result<T>("key")` on the following tick. Use it for asynchronous game systems such as level changes. `f.query` retains its own actor selection, aggregate and visit limits.
- Neither `f.scene` nor `f.request` has a limit on the number of items. The instruction budget of the script applies to the caller. Route searches also stop at the expansions of the tick, `expansionsPerTick` in [the navigation settings](navigation.md#configure-a-level), and then report `budget`.

## Reproduce the crossing

[The authoring program](../tests/fixtures/navigation_sdk.venom) runs through `script.run` on a blank project. From the engine directory:

```sh
pe --session "$SID" script.run tests/fixtures/navigation_sdk.venom --key crossing
```

It links an irregular collision mesh and a landing with a moving platform. A sensor closes a gate. The bound controller waits until its saved route, ray, sphere sweep and speculative capsule motion agree about the obstruction. The world receives the behavior's verification message, reopens the gate and rechecks the route. The result is the route that `navigation.route` finds over the platform.

In the 360-tick fixture the courier climbed 0.60 m with a short downhill section. It spent 57 ticks riding and missed support on zero ticks. The sensor fired at tick 225, the obstructed route appeared on tick 226, the route cleared on tick 252 and arrival was observed on tick 350.

The behavior also probed 64 remote sensors' layer. With an earlier version of its scripts, its 2,160 immediate items triggered 3,020 physical scans, including controller subqueries. A lazily built tree reduced candidate visits from a full-scan baseline of 211,400 to 4,661, with 40,792 bounds checks. These are counts of work in this fixture. Construction cost, shape complexity and the density of nearby candidates affect actual frame times.


## Spatial Audits (`scene.audit`) and Causal Inspection (`play.why`)

Outside gameplay scripts, agents and CLI/MCP callers can run higher-level semantic queries without writing ray loops or guessing from screenshots:

- **`scene.audit`** (authored revision or live `run`): checks enabled solid bodies for `floating` gaps above support, collider `overlaps` (including static-static intersections), `clearance` sweeps along paths or doorways, `sightlines` between entities/points, and batch navigation `reachability`. Returns `ok: boolean`, per-check findings, summary counts, and plain-English `issues`.
- **`play.why`** (live `run` + actor `id`): synthesizes one causal explanation for why an actor stopped, collided, failed to navigate, missed a target, or made an NPC decision — combining physics `grounded`/`support`/`frame`/`movement` blockers, active `contacts`, `navigation` follower status, `npc` perception `probes`/`facts`/`policy`/decision `traces`, and optional explicit `target`/`targets` sightline probes.
