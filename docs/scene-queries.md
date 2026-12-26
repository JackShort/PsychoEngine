# Synchronous physics and navigation from gameplay

With `game.play.sdk.version` set to `1`, call `c.scene` inside a live gameplay hook. An agent can probe a controller move, identify a blocker and choose an action in the same tick. A single request returns one result. A nonempty array returns one result per item in the same order. World `step(f)`, behavior contexts and the first argument of `onBatch` and `onDecideBatch` share this method.

Use `search` with `{"kind":"gameplay","query":"scene"}`, then `describe` on `gameplay.scene`. The generated `sdk.types` include `SceneQuery`, `SceneReply`, `BodySnapshot`, `CharacterMove`, `Movement`, `BodyAction` and route ticket types.

## Walk a bound actor

Declare `read:["Transform","Body"]` and `write:["Body"]` in the behavior. Attach its binding to a solid kinematic capsule. Configure a matching navigation profile as shown in [Navigation](navigation.md).

```js
function onTick(c) {
  const body = c.read(c.me, "Body")
  const p = c.read(c.me, "Transform").translation
  const [ahead, trial] = c.scene([
    {type:"ray", origin:p, direction:[1,0,0], distance:1, filter:{ignore:c.me}},
    {type:"previewMove", actor:c.me, value:{displacement:[.3,0,0]}}
  ])
  if (trial.blocked && ahead.length) c.track("obstacle", ahead[0].id)
  if (body.navigation?.invalidated?.body) c.track("changed", body.navigation.invalidated.body)
  c.change(c.me, {navigate:{to:[6.75,0,.25], speed:3}})
}
return {onTick}
```

`navigate.to` is a feet position in world metres. Repeat the goal each tick to retain the search and follow it at the requested metres per second. For direct control, submit `c.change(c.me,{actions:[{type:"moveAndSlide",value:{displacement:[.05,0,0]}}]})` in place of `navigate`. A movement displacement is for one 60 Hz tick.

`Body.navigation` exposes the current goal, waypoints, phase, plan count, status and the latest `blocked` and `invalidated` reasons. A block can include `body` and `link`. `Body.movement` reports actual support and contact normals after the last movement. The root module can read both reports directly on `f.actors[id]`. A behavior sees the navigation report only with both component permissions.

## Requests

`SceneShape` accepts a sphere, box, capsule, [cylinder, cone](collision-shapes.md#cylinders-and-cones), [filled convex polyhedron](convex.md) or [compound body](compound.md) in 3D. The same shape format works for `geometry.query`, `physics.query`, `c.scene` and `f.scene`. A static or kinematic triangle mesh can be a query target.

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
| `spots` | `from` (`navRing`, `navGrid`, `spots`, `actors`), `criteria` (`reachable`, `pathCost`, `coverFrom`, `lineOfSight`, `exposure`, `distance`, `facing`/`dot`, `spacing`), optional `actor`, `origin`, `limit`, `maxCandidates`, `navBudget`, `eyeHeight`, `includeRejected` | Top-K deterministically ranked candidates with total `score`, per-criterion `breakdown`, `expansions`, `rays` and `budgetExhausted`. Works in `c.scene`, `c.request`/`f.request`, world `queries` and CLI/MCP `npc.spots`. See [NPC](npc.md#scored-spatial-queries-type-spots). |
| `bone` | `actor`, `bone` | World-space `{translation, rotation, matrix, visible, socket}` for a bound rig bone or socket (`plugin.animation.bind`), or `null` if unbound or missing. Requires only `Transform` read access. See [Animated hit regions](hit-regions.md). |
| `hitRegions` | `actor` | Array of `{name, bone, surface?, layer, translation, rotation, shape}` for the actor's configured hit regions in current world space (`[]` if none). See [Animated hit regions](hit-regions.md). |

Use metres and XYZW unit quaternions. `actor` and `filter.ignore` accept an ID or a live SDK handle. The three physical casts accept `filter:{layer,mask,ignore,sensors,terrain,limit,hitRegions}`. Both collision masks must agree. Defaults include terrain, exclude sensors and hit regions (`hitRegions:false`), match every layer and return up to 64 hits per item. Set `filter.hitRegions:true` to test against active [animated hit regions](hit-regions.md) (skipping coarse bodies for links with `replaceBody:true`). A result records `id`, `sensor`, `point`, `normal`, `distance`, `fraction`, `penetration` and optional surface/geometry metadata:

- `surface`: physical surface identifier resolved from hit region (`region.surface` → `link.surface` → `Body.surface`), mesh triangle palette (`Body.triangleSurfaces` → `Body.surfaces`), compound part override (`Body.partSurfaces`), `Body.surface`, or terrain surface role (`terrain.surfaces` `rock`/`shore`/`trail`/`ground` material ID, or `game.play.physics.terrainSurface` fallback). Omitted when unset.
- `triangle`: zero-based hit triangle index on `Shape::Mesh` targets.
- `part`: zero-based hit part index on `Shape::Compound` targets.
- `section`: zero-based piece/section index on `Shape::Mesh` targets when `Body.triangleSections` is present.
- `uv`: barycentric-interpolated `[u, v]` coordinates on `Shape::Mesh` targets when `Body.uvs` is present (clamped to the hit triangle for sweeps and overlaps).
- `region`: hit region name when `filter.hitRegions` is enabled and the query hits an animated hit region (e.g. `"head"`, `"torso"`).
- `bone`: rig bone/node name carrying that hit region (e.g. `"mixamorig:Head"`).

Ties sort by decreasing penetration, then stable ID, region and bone. Terrain hits use `@terrain`. Sphere radius, box half extents and the capsule radius and half-height follow the [Body shape convention](physics.md).

## Tick and resource limits

All reads see the same committed poses throughout dispatch. A pending command to move or disable a platform takes effect during commit. A preview accounts for the kinematic motion already present in the read view. Another command issued this tick can still change the eventual result. Check `Body.movement` on the next tick. A route search shares the navigation expansion budget with the followers. Use `routeCheck` to check a saved corridor or hold `navigate` to continue a search. A ticket is a plan. Actual traversal also depends on moving supports and controllers.

- Behaviors need `Transform` and `Body` read permissions. Terrain, atmosphere and `bone` samples require only `Transform`. The world module has access to both. Calls outside live gameplay dispatch, including migration and final destruction hooks, fail.
- `c.scene` and `c.request` share a 64-item SDK allowance across the whole tick. Each array entry costs one. `c.request("key", query)` delivers its result as `c.results.key` on the following tick. Use it for asynchronous game systems such as level changes. `c.query` retains its own actor selection, aggregate and visit limits.
- Immediate requests allow 8 controller previews, 512 physical hits including controller hits, 64 KiB of input units per call and 256 KiB of combined input units and encoded reply bytes per tick. Input accounting charges 8 units per JSON node plus UTF-8 string and field-name bytes. Navigation allows 16 route or ticket checks per tick and a 32 KiB route result. Invalid host requests or overruns abort the staged tick.
- `run.profile.rows[].scene` shows calls, items, hits, previews, routes, transfer, scans, index builds, bounds tests, candidate visits and equivalent full-scan entries for immediate calls. The VM instruction budget still applies to the caller. Counters and the query index stay outside snapshots and gameplay state.

## Reproduce the crossing

From the engine directory, use a native host, trace executable and exported client built from matching sources.

```sh
cargo build --locked -p pe --bin engine
cargo build --locked -p player --example trace
```

[The authoring program](../tests/fixtures/navigation_sdk.psy) runs through `script.run` on a blank project. It links an irregular collision mesh and a landing with a moving platform. A sensor closes a gate. The bound controller waits until its saved route, ray, sphere sweep and speculative capsule motion agree about the obstruction. The world receives the behavior's verification message, reopens the gate and rechecks the route.

The test inspects committed navigation through MCP, restores native checkpoints on the platform and at the gate, then compares every native and exported Wasm ledger. The player check replays both saves and seeks across the route. The player runs in Node without rendering.

In the 360-tick fixture the courier climbed 0.60 m with a short downhill section. It spent 57 ticks riding and missed support on zero ticks. The sensor fired at tick 225, the obstructed route appeared on tick 226, the route cleared on tick 252 and arrival was observed on tick 356.

The behavior also probed 64 remote sensors' layer. Its 2,160 immediate items triggered 3,020 physical scans, including controller subqueries. A lazily built tree reduced candidate visits from a full-scan baseline of 211,400 to 4,661, with 40,792 bounds checks. These are counts of work in this fixture. Construction cost, shape complexity and the density of nearby candidates affect actual frame times.


## Spatial Audits (`scene.audit`) and Causal Inspection (`play.why`)

Outside gameplay scripts, agents and CLI/MCP callers can run higher-level semantic queries without writing ray loops or guessing from screenshots:

- **`scene.audit`** looks at a revision, or with `run` at a running game at its tick. It checks solid bodies for gaps above what should carry them (`floating`) and for bodies in each other, two fixed ones included (`overlaps`). It also answers questions: whether a solid gets through (`clearance`), whether one place can be seen from another (`sightlines`) and whether somebody can walk there (`reachability`). The answer has `ok`, the findings of each check, their counts and `issues` with a sentence for each.
- **`play.why`** takes a `run` and the `id` of an actor and tells why it stands still, falls or hits something: what carries it, what stopped its last `moveAndSlide`, its contacts, and with `target` or `targets` what blocks its view of them. `summary` says it in sentences.

```sh
pe scene.audit '{"session":"...","clearance":[{"name":"door","id":"player","to":[4,0.9,0]}],"reachability":{"from":"player","targets":["exit"]}}'
pe play.why '{"session":"...","run":"run_1","id":"guard","target":"player"}'
```

- Without `checks` an audit looks for `floating` and `overlaps`, and it answers every question that comes with it. `ids` limits both to these bodies. An ID without a body is an error, since it would look like a scene without faults.
- A lamp or a picture on a wall is a fixed body above the floor, so `floating` names it. Use `ids`, or a smaller `maxDrop` (4 m).
- An audit of a revision starts no game. What the project says about bodies or the ground and this version cannot read stands under `issues` as `unread`, and then `ok` is false.
- Nobody walks or decides on behalf of a script yet, so `navigation` and `npc` in `play.why` are `null`. The check `terrain` is refused.
