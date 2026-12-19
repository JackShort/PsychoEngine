# Physics for scripted worlds

Set `game.play` to an object to enable scripted play. Place a `Body` on a scene root to give it a collision shape and an authoritative pose. A `Visual` supplies geometry independently. This lets a detailed imported model use a simple collider. The same 60 Hz simulation runs headlessly and in the scripted player.

Positions use right-handed metres with Y up and local forward along −Z. Rotations are unit quaternions in XYZW order. An authored root’s Y coordinate is relative to the local terrain height at spawn. From then on, poses, actions and queries use world coordinates. Shape dimensions are absolute metres, independent of visual scale.

Use [two-dimensional physics](physics-planar.md) for side-view or top-down motion. In a 3D world, [navigation](navigation.md) can drive the same character controller through a route and report contact and support at every step.

Use [synchronous gameplay queries](scene-queries.md) for read-only casts and movement previews inside Psychoscript callbacks.

## Try a crossing, a wall and a bouncing ball

Start with a blank project and its opening camera. Include the following operations in a `scene.patch` batch. Add a `script.set` operation to the same batch with `id` set to the project’s `game.rules` and `source` set to the Psychoscript module below.

```json
[
  {"op":"terrain.configure","value":{"form":"flat"}},
  {"op":"game.set","field":"play","value":{"physics":{"gravity":[0,-9.81,0]}}},
  {"op":"create","id":"runner","at":[0,0.75,0],"components":{
    "Body":{"kind":"kinematic","ccd":true,"shape":{"type":"capsule","radius":0.25,"halfHeight":0.5}},
    "Visual":{"kind":"capsule","size":[0.5,1.5,0.5],"color":"#166b99"}}},
  {"op":"create","id":"wall","at":[2,1,0],"components":{
    "Body":{"kind":"static","shape":{"type":"box","halfExtents":[0.1,1,1]}},
    "Visual":{"kind":"box","size":[0.2,2,2],"color":"#75533d"}}},
  {"op":"create","id":"gate","at":[0.8,1,0],"components":{
    "Body":{"kind":"static","sensor":true,"shape":{"type":"box","halfExtents":[0.03,1,1]}}}},
  {"op":"create","id":"ball","at":[0,1,3],"components":{
    "Body":{"shape":{"type":"sphere","radius":0.12},"ccd":true,"restitution":0.7},
    "Visual":{"kind":"sphere","size":[0.24,0.24,0.24],"color":"#df592f"}}}
]
```

```js
function step(f) {
  const runner = f.actors.runner
  const dx = (f.input.moveX || 0) * 3 * f.dt
  const move = {type:"moveAndSlide", value:{displacement:[dx,0,0]}}
  const ahead = {type:"ray", origin:runner.translation, direction:[1,0,0], distance:5,
                 filter:{ignore:"runner", limit:1}}
  const barriers = f.hits.ahead || []
  const entries = f.contacts.filter(c => c.sensor && c.phase === "begin")
  return {
    actors:{runner:{actions:[move]}, ball:f.tick === 1 ? {impulse:[0,3,0]} : {}},
    queries:{ahead},
    state:{entries:(f.state.entries || 0) + entries.length,
           barrier:barriers.length ? barriers[0].id : "",
           blocked:runner.movement ? runner.movement.blocked : false}
  }
}
return {step}
```

Start the revision with `run.start` and seat 0. Submit `{"action":"input","id":"right","input":{"moveX":1}}` as the `command` in `run.input`. Step 60 ticks. The sensor records one crossing. The capsule stops with its centre at approximately X = 1.65 m, one radius from the near face of the wall. `play.inspect` reports `entries`, `barrier` and `blocked` under `state`. The ball receives one upward impulse and bounces under gravity.

```sh
engine --session "$SESSION" play.actors --run "$RUN" --id runner --fields translation,grounded,support,movement
engine --session "$SESSION" physics.query --run "$RUN" --query '{"type":"ray","origin":[0,0.75,0],"direction":[1,0,0],"distance":5,"filter":{"ignore":"runner","limit":1}}'
```

The MCP `call` tool takes these arguments for the same ray. Replace the session and run placeholders with their IDs.

```json
{
  "name": "physics.query",
  "session": "SESSION_ID",
  "args": {
    "run": "RUN_ID",
    "query": {
      "type": "ray", "origin": [0,0.75,0], "direction": [1,0,0], "distance": 5,
      "filter": {"ignore":"runner","limit":1}
    }
  }
}
```

## Bodies and layers

Omitted `Body` fields take defaults. Unknown fields fail validation. At most 4,096 bodies can be inserted.

| Field | Default | Meaning |
| --- | --- | --- |
| `kind` | `"dynamic"` | A dynamic body responds to forces. A kinematic body follows commanded motion and transfers impulses to dynamics. A static body stays fixed. |
| `shape` | Sphere of radius 0.5 | Local geometry. Mesh, convex and compound shapes can have offset vertices |
| `enabled`, `sensor` | true, false | Disabled bodies disappear from collision and queries. Sensors generate contact events with zero impulse. |
| `layer`, `mask` | 1, 4294967295 | Membership bits and accepted bits. Both `a.layer & b.mask` and `b.layer & a.mask` must be nonzero. Layer zero is invalid. |
| `terrain` | true | Include the terrain layer if accepted by the mask. The `void` landform has no ground. |
| `mass` | 1 | Kilograms, 0.001 to 1,000,000 |
| `inertia` | Automatic | Principal moments about the center in kg·m². A dynamic body can specify a positive triple. |
| `inertiaOrientation` | Derived | Unit XYZW from principal axes into local body axes. Primitives default to identity. [Explicit axes](mass-frames.md) require explicit moments. |
| `centerOfMass` | [0,0,0] | Offset from the transform origin in local metres. Dynamic bodies only. |
| `friction`, `restitution` | 0.6, 0 | Coulomb coefficient 0–8 and bounce factor 0–1. Pairs combine friction by geometric mean and restitution by maximum. |
| `velocity`, `angularVelocity` | [0,0,0] | Metres per second and radians per second, both in world axes |
| `gravityScale` | 1 | Multiply world gravity by a value in [−100,100]. Zero enables free flight. |
| `linearDamping`, `angularDamping` | 0, 0 | Per-second damping rates, 0–1,000 |
| `lockRotation` | false | Suppress spin and torque response. Explicit orientation edits still work. |
| `ccd` | false | Sweep fast motion, including relative motion against other bodies. Enabling it on either body covers the pair. |
| `canSleep` | true | A connected group of quiet dynamic bodies can sleep together after 36 ticks. |
| `buoyancy` | 0 | Lift at full immersion as a multiple of effective gravity, 0–100 |

| Shape | Example | Dimensions |
| --- | --- | --- |
| Sphere | `{"type":"sphere","radius":0.12}` | Radius |
| Oriented box | `{"type":"box","halfExtents":[1,0.1,2]}` | Half of each local side length |
| Capsule | `{"type":"capsule","radius":0.25,"halfHeight":0.5}` | Local Y segment swept by a sphere. Total height is twice the sum of the two values. |
| [Cylinder](collision-shapes.md#cylinders-and-cones) | `{"type":"cylinder","radius":0.3,"halfHeight":0.5}` | Exact curved solid with flat caps. Optional local `center` and unit `axis` default to the origin and +Y. |
| [Cone](collision-shapes.md#cylinders-and-cones) | `{"type":"cone","radius":0.4,"halfHeight":0.6}` | Exact curved solid with its base disc `halfHeight` below `center` and its apex `halfHeight` above, along `axis` |
| [Convex solid](convex.md) | `{"type":"convex","vertices":[[0,0,0],[1,0,0],[0,1,0],[0,0,1]],"triangles":[[0,2,1],[0,1,3],[0,3,2],[1,2,3]]}` | Closed outward-wound polyhedron, 4–64 vertices and 4–124 triangles. Supports static, dynamic and kinematic bodies. |
| [Compound body](compound.md) | [Two-part example](compound.md#inspect-the-geometry-before-placing-it) | Use `type:"compound"` and `parts` with 1–16 convex, cylinder or cone solids in the same local frame. Shared boundaries are allowed. Openings remain clear. |
| Mesh | `{"type":"mesh","vertices":[[0,0,0],[1,0,0],[0,0,1]],"triangles":[[0,1,2]]}` | Two-sided triangles with zero-based indices on a static or kinematic body. Use 3–65,536 vertices and 1–131,072 nondegenerate triangles. A [triangle tree](collision-shapes.md#large-meshes) keeps contacts, sweeps and queries near the triangles they touch. A kinematic mesh can move and turn. Meshes do not collide with each other. |

Primitive dimensions range from 0.001 to 1,000 m. A capsule may have zero `halfHeight`. Mesh and solid coordinates stay within ±1,000 m. Measure solid volume, centroid and automatic inertia with `geometry.convex` or `geometry.compound`. The mesh index is built in local space, shared across cloned snapshots and rebuilt on restore.

## Motion and contacts

A gameplay tick reads the last committed actors, searches and contacts. It returns an `actors` map keyed by stable ID. Direct changes include `velocity`, `angularVelocity`, `impulse`, `force`, `torque` and `enabled`. A kinematic `translation` or `rotation` requests one tick of continuous motion unless `snap:true` is set. A dynamic `translation` teleports the body. Velocity and accumulated forces persist through an explicit teleport. Setting `visible` changes rendering independently of `enabled`.

For precise ordering, supply an `actions` array. The host applies explicit transforms, a single optional [mass property change](mass-properties.md), remaining array entries in order, then the direct physical changes. A later velocity, teleport or target replaces a pending motion request. A change can include up to 32 physical actions.

| Action `type` | `value` | Effect |
| --- | --- | --- |
| `velocity`, `angularVelocity` | Three numbers | Replace world velocity or spin. Static bodies require zero. |
| `impulse`, `angularImpulse` | Three numbers | Change momentum immediately, in N·s or N·m·s |
| `force`, `torque` | Three numbers | Accumulate N or N·m for the next tick, then clear |
| `impulseAt`, `forceAt` | `{"point":[1,1,0],"impulse":[0,2,0]}` or the equivalent with `force` | Apply linear and angular effects at the supplied world point |
| `rotation` | XYZW array | Set absolute orientation while preserving velocity |
| `teleport`, `kinematicTarget` | `{"translation":[0,1,0],"rotation":[0,0,0,1]}` | Jump immediately or drive a kinematic body to the endpoint, then hold there |
| `moveAndSlide` | Character request below | Sweep a solid kinematic body through the scene |
| `wheel` | Suspension request below | Apply one wheel’s forces to a solid dynamic chassis |
| `enabled` | Boolean | Disable or re-enable the body. Disabling clears pending drives and forces. |
| `wake` | Omit `value` | Clear the sleep timer |

`play.actors` exposes the authoritative position, rotation, velocities, `enabled`, `sleeping`, `grounded` and `support`. Static bodies participate in contacts and queries but default to exclusion from the gameplay input map. Set `Driver.receive` to true to read one every tick.

`play.inspect.contacts` and the next script frame’s `contacts` contain one observation per pair touched during the tick. Each carries `a`, `b`, `phase`, `sensor`, `point`, `normal`, `penetration` and `impulse`. Body IDs are sorted. Ground is always `b = "@terrain"`. The normal points from B toward A. The point lies midway between the deepest contact witnesses. Impulse sums normal response across the tick.

`begin` means newly touched, `stay` means also touched during the preceding tick, and `end` means the first tick with no touch. A fast sensor traversal can therefore begin and end on consecutive ticks. `run.events` records `contact.begin`, `contact.end`, `trigger.begin` and `trigger.end`. Static pairs are skipped. Resting contacts have a 0.25 mm tolerance. The solver suppresses bounce below a closing speed of 0.5 m/s.

## Queries and movement

For repeated native queries against one snapshot, build a borrowed `Physics::query_index()` once. It caches enabled body bounds in a tree and shares the same narrow phase, filtering and result order as `Physics::query`. Terrain sampling, placement and perception can reuse this path.

`physics.query` reads committed state immediately. A gameplay `queries` map runs before applying that tick’s actor changes. Read the results by key in `f.hits` on the next call. Rays normalize the direction and use a distance in metres. A sweep uses a world displacement and holds its supplied orientation fixed. An overlap needs only a shape and pose. Both accept convex or compound shapes and default to identity rotation.

```json
{
  "corridor": {
    "type":"sweep", "shape":{"type":"capsule","radius":0.25,"halfHeight":0.5},
    "translation":[0,0.76,0], "displacement":[4,0,0],
    "filter":{"ignore":"runner","terrain":false}
  },
  "nearby": {
    "type":"overlap", "shape":{"type":"sphere","radius":1},
    "translation":[0,0.75,0], "filter":{"sensors":true}
  }
}
```

A hit has `id`, `sensor`, `point` on the hit surface, outward `normal`, `distance`, `fraction` along the path and `penetration` at the start. Results contain one hit per collider, ordered by distance, then descending penetration and stable ID. `filter` accepts `layer` and `mask` (all bits), `ignore` (one ID), `terrain` (true), `sensors` (false) and `limit` (64, up to 4,097). Starting inside or touching a collider returns distance zero. A horizontal clearance test should ignore or clear the supporting surface.

`moveAndSlide` uses world displacement for one tick. Its defaults are `stepHeight: 0.3` m, `snapDistance: 0.08` m, `maxSlopeDegrees: 50`, `carry: true` and `maxSlides: 5`. Supply vertical displacement for jumping or falling. Combining a kinematic `rotation` with `moveAndSlide` sets the facing for the entire sweep and lets the controller determine the position. The controller probes for support, inherits a moving platform’s translation and rotation, resolves initial overlap, checks step headroom and landing grade, slides along blocking planes and probes for ground again. The actor’s `movement` report includes the achieved displacement, hits, `normal`, `support`, `grounded`, `blocked` and `stepped`. Rust callers can preview the same request with `Physics::move_and_slide`. Simultaneous character requests read a shared pre-step state with pending platform targets.

## Joints, suspension and water

Configure `game.play.physics` with `gravity` (default [0, −9.81, 0]), `substeps` (2, range 1–8), `iterations` (8, range 1–32), `terrainLayer` (1), `terrainFriction` (0.7), `terrainRestitution` (0) and `joints` (empty). Each joint references two body IDs, at least one dynamic. Its local `anchorA` and `anchorB` default to zero. The connected bodies ignore each other unless `contacts` is true. Disabling either endpoint suspends the constraint.

```json
{
  "joints": [{
    "a":"wheelHub", "b":"frame", "anchorB":[0.8,0,0],
    "kind":{"type":"hinge","axisA":[1,0,0],"axisB":[1,0,0],"motorSpeed":4,"maxTorque":12}
  }]
}
```

The default `ball` joint holds both anchors at one point while allowing free rotation. `distance` holds a specified `distance` in metres. `rope` limits separation to `length`. `fixed` adds a rest `rotation` giving B in A’s local frame. `hinge` aligns unit local axes. A torque-limited motor targets the spin of A relative to B in radians per second.

For a simple vehicle, send one `wheel` action per wheel each tick, up to 16. Local `mount`, `axis` and `forward` define the suspension attachment, travel and steering. The two directions must be perpendicular unit vectors. The defaults use negative Y and negative Z. Wheel forces combine a sphere cast, spring compression, damping, forward drive, braking and lateral grip. A dynamic support receives the opposite force. Read `actor.wheels` in submission order for centre positions, hits, compression, forward and lateral speeds and applied forces.

```json
{
  "type":"wheel",
  "value":{
    "mount":[0.7,0,1.3], "radius":0.3, "restLength":0.35,
    "stiffness":30000, "damping":3500, "friction":1, "drive":1000, "brake":0
  }
}
```

Stiffness is in N/m, damping in N·s/m and drive and brake in N. Whole-vehicle handling and wheel visuals remain under game control. The legacy sea and river modes use their waterline and terrain footprint. Authored [water surfaces](water.md) add moving waves, currents, dry regions and local density. Spheres displace a spherical cap. Boxes and capsules use weighted samples for buoyancy, drag and restoring torque. Convex and compound bodies use the clipped volume of each part. Shading ripples have no physical force.

## Replays and limits

The current Rust backend uses double-precision intermediate calculations with `glam` scalar math and portable `libm` trigonometry. A sweep-and-prune broad phase feeds contact manifolds in stable ID order. An iterative impulse solver treats friction, restitution and joints together. Separate position corrections prevent penetration cleanup from adding bounce. The integrator transports angular momentum as the body rotates. Tick outputs use a 2⁻²⁰ grid for position and velocity and 2⁻²³ for quaternion components, subject to f32 precision. Explicit targets preserve the submitted endpoints.

A checked `Physics` snapshot contains authored bodies, poses, sleep counters, pending actions and contacts used to initialize the next solve. The fixed-step API publishes only after every substep succeeds. A bad action leaves its target unchanged. A failed gameplay tick discards the staged script, physics and event changes together.

- Positions are bounded to ±100 km, velocity components to ±10,000 m/s and spin components to ±1,000 rad/s. Terrain is sampled at shape support points. Nonplanar casts bracket crossings at roughly 10 cm horizontal intervals up to 16,384 samples. Use a simplified mesh for sharp ledges or overhangs.
- Continuous collision detection uses bounded conservative advancement, with up to 48 iterations per 3D convex cast, 128 when a solid polyhedron is present and a body rotates, or 96 per planar cast. Compound shapes apply the cap separately to each candidate part pair. Angular motion is estimated over each free-flight interval. Increase substeps for thin, rapidly tumbling objects. The solver allows 32 impact barriers per substep, 32,768 broad-phase candidates per pass, 8,192 touched pairs per tick and 1,024 joints. Exceeding these scene budgets rejects the tick.
- Script frames allow 512 receiving actors, 1,024 contact records, 64 queries and 512 returned hits per tick. Use layers, `Driver.receive` and query limits to control these costs.
- Run `cargo test -p world --lib physics` from the engine workspace for the native suite. It covers 10,000 ticks with checkpoint restores and reversed insertion order, Psychoscript movement and rollback, thin obstacles, sleep and wake, transformed meshes, joints, suspension and water. The [verification map](physics-navigation-evidence.md) lists fixtures that also compare native and WebAssembly state at every tick. These checks cover the tested builds and scenarios. Other architectures, browser families and a comparison with Rapier remain unverified.

