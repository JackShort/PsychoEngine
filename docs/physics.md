# Physics for scripted worlds

In the [code of the scene](scene-recipes.md), `solid`, `loose` and `steered` give a thing a `Body`: a collision shape and an authoritative pose. What is seen is independent of that. This lets a detailed imported model use a simple collider. The same 60 Hz simulation runs headlessly and in the scripted player.

Positions use right-handed metres with Y up and local forward along −Z. Rotations are unit quaternions in XYZW order. An authored root’s Y coordinate is relative to the local terrain height at spawn. From then on, poses, actions and queries use world coordinates. Shape dimensions are absolute metres, independent of visual scale.

Use [two-dimensional physics](physics-planar.md) for side-view or top-down motion. In a 3D world, [navigation](navigation.md) can drive the same character controller through a route and report contact and support at every step.

Use [synchronous gameplay queries](scene-queries.md) for read-only casts and movement previews inside gameplay callbacks.

## Try a crossing, a wall and a bouncing ball

Write this into `recipes/main.scene.venom` of a new project, and the script below it into `scripts/game.venom`.

```venom
pub fn scene() needs { Scene } {
    game("A crossing", state: "{}")
    terrain(land("flat"))
    physics(gravity: [0.0, -9.81, 0.0])
    camera([0.0, 3.0, 9.0], [0.5, 1.0, 0.0])
    place("runner", shape(capsule(0.25, 1.5), color: "#166b99"), [0.0, 0.75, 0.0], with: [steered(capsule(0.25, 1.5), fast: true)])
    place("wall", shape(box([0.2, 2.0, 2.0]), color: "#75533d"), [2.0, 1.0, 0.0], with: [solid(box([0.2, 2.0, 2.0]))])
    place("gate", solid(box([0.06, 2.0, 2.0])).with("{\"sensor\":true}"), [0.8, 1.0, 0.0])
    place("ball", shape(ball(0.12), color: "#df592f"), [0.0, 1.0, 3.0], with: [loose(ball(0.12), 1.0, restitution: 0.7).with("{\"ccd\":true}")])
}
```

```venom
@derive(std.Json)
pub struct State { pub entries: u32 = 0u32, pub barrier: str = "", pub blocked: bool = false }

@derive(std.Json)
struct Move { displacement: [f32; 3] }

@derive(std.Json)
struct Action { r#type: str, value: Move }

@derive(std.Json)
struct Movement { blocked: bool }

@derive(std.Json)
struct Mover { movement: Option<Movement> = .None }

pub fn step(mut s: State, mut f: pe.Frame) {
    let at = f.translation("runner")
    let dx = f.input("moveX") * 3.0f32 * f.dt
    let actions: Vec<Action> = [Action { r#type: "moveAndSlide", value: Move { displacement: [dx, 0.0f32, 0.0f32] } }]
    f.set_field("runner", "actions", actions)
    if f.tick == 1u32 { f.impulse("ball", [0.0f32, 3.0f32, 0.0f32]) }

    let ahead = pe.Ray { origin: at, direction: [1.0f32, 0.0f32, 0.0f32], distance: 5.0f32, ignore: .Some(f.ref("runner")), limit: 1u32 }
    s.barrier = match f.ray_first(ahead) { .Some(hit) => f.name(hit.id()), .None => "" }
    for hit in f.contacts() {
        if hit.sensor && hit.phase == pe.PHASE_BEGIN { s.entries += 1u32 }
    }
    if f.read<str, Mover>("runner", "Body") is .Some(body) && body.movement is .Some(way) { s.blocked = way.blocked }
}
```

Start the revision with `run.start` and seat 0. Submit `{"action":"input","id":"right","input":{"moveX":1}}` as the `command` in `run.input`. Step 60 ticks. The sensor records one crossing. The capsule stops with its centre at approximately X = 1.65 m, one radius from the near face of the wall. `play.inspect` reports `entries`, `barrier` and `blocked` under `state`. The ball receives one upward impulse and bounces under gravity.

```sh
pe --session "$SID" play.actors --run "$RUN" --id runner --fields translation,grounded,support,movement
pe --session "$SID" physics.query --run "$RUN" --query '{"type":"ray","origin":[0,0.75,0],"direction":[1,0,0],"distance":5,"filter":{"ignore":"runner","limit":1}}'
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

Omitted `Body` fields take defaults. Unknown fields fail validation. At most 8,192 bodies can be inserted.

| Field | Default | Meaning |
| --- | --- | --- |
| `kind` | `"dynamic"` | A dynamic body responds to forces. A kinematic body follows commanded motion and transfers impulses to dynamics. A static body stays fixed. |
| `shape` | Sphere of radius 0.5 | Local geometry. Mesh, convex and compound shapes can have offset vertices |
| `enabled`, `sensor` | true, false | Disabled bodies disappear from collision and queries. Sensors generate contact events with zero impulse. |
| `layer`, `mask` | 1, 4294967295 | Membership bits and accepted bits. Both `a.layer & b.mask` and `b.layer & a.mask` must be nonzero. Layer zero is invalid. |
| `overlaps` | 0 | Layers that the body [passes through](#pass-through-some-layers) while it still reports contacts there |
| `group` | 0 | Bodies sharing a nonzero group never collide with each other, whatever their layers. A ragdoll uses one group for its parts. `moveAndSlide`, wheels and a `Mover` heed the group of their body as well, and rays find every body. |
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
| `buoyancy` | 0 | Lift at full immersion as a multiple of effective gravity, 0–100. A sleeping body wakes when the water around it lifts it noticeably more or less than when it fell asleep |
| `surface` | None | Optional physical surface identifier (`1–64` ASCII alphanumeric/`-`/`_`/`.` characters, e.g. `"wood"`, `"stone"`, `"metal"`). Applies to all shapes on the body unless overridden per part or per triangle. |
| `partSurfaces` | Empty | Optional per-part surface overrides (`(string \| null)[]`) for `compound` shapes. When nonempty, length must equal `parts.length`; `null` falls back to `surface`. |
| `surfaces`, `triangleSurfaces` | Empty | Optional surface palette (`string[]`) and per-triangle palette indices (`u16[]`, matching `triangles.length`) for `mesh` shapes. Use `65535` (`NO_SURFACE`) for triangles that fall back to `surface`. |
| `triangleSections` | Empty | Optional per-triangle piece/section index (`u16[]`, matching `triangles.length`) for `mesh` shapes. `fitted("gate", kind: "mesh")` in the code of a scene fills them in. |
| `separateSections` | false | Each section of a `mesh` is a solid of its own, like the walls and floors of a building. The sections need rising numbers, and each needs its own vertices. |
| `uvs` | Empty | Optional per-vertex UV coordinates (`[u, v][]`, finite within ±10,000, matching `vertices.length`) for `mesh` shapes. Interpolated via exact barycentric coordinates on hits. |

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

Primitive dimensions range from 0.001 to 1,000 m. A capsule may have zero `halfHeight`. Mesh and solid coordinates stay within ±1,000 m. Measure solid volume, centroid and automatic inertia with `geometry.convex` or `geometry.compound`. The mesh index is built in local space. Bodies with the same mesh [share it](collision-shapes.md#large-meshes).

## Motion and contacts

A gameplay tick reads the last committed actors, searches and contacts. It changes actors by stable ID. Direct changes are `f.set_velocity`, `f.set_angular_velocity`, `f.impulse`, `f.force`, `f.torque`, `f.set_enabled` and `f.set_overlaps`. On a kinematic body `f.set_translation` or `f.set_rotation` requests one tick of continuous motion unless `f.set_snap(who, true)` is called too. On a dynamic body `f.set_translation` teleports. Velocity and accumulated forces persist through an explicit teleport. `f.set_visible` changes rendering independently of `f.set_enabled`.

For precise ordering, supply a list of actions with `f.set_field(who, "actions", list)`, as in the example above. The host applies explicit transforms, a single optional [mass property change](mass-properties.md), remaining array entries in order, then the direct physical changes. A later velocity, teleport or target replaces a pending motion request. A change can include up to 32 physical actions.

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
| `collisionFilter` | `{"layer":2,"mask":7,"group":4}` (all optional) | Update collision layer (nonzero), mask, and/or non-colliding group at runtime. |
| `overlaps` | A mask of layers | Set the layers that the body [passes through](#pass-through-some-layers). Zero makes it solid to all again. |
| `bodyScale` | Three positive numbers | Set absolute XYZ factors for a 3D collision shape about its local origin. |
| `collisionShape` | A solid shape or `null` | Replace the collision geometry of a dynamic 3D body or restore its original geometry. |
| `wake` | Omit `value` | Clear the sleep timer |

`play.actors` exposes the authoritative position, rotation, velocities, `enabled`, `sleeping`, `grounded` and `support`. Static bodies participate in contacts and queries but default to exclusion from the gameplay input map. Set `Driver.receive` to true to read one every tick.

`play.inspect.contacts` contains one observation per pair touched during the tick. Each carries `a`, `b`, `phase`, `sensor`, `point`, `normal`, `penetration` and `impulse`, plus optional rich impact metadata omitted when zero or absent: `tangentImpulse` (cumulative tangential friction impulse magnitude in N·s), `closingSpeed` (pre-solve closing speed along the normal in m/s), `tangentSpeed` (pre-solve tangential slip speed in m/s), `partA`/`partB` (zero-based compound part indices), and `surfaceA`/`surfaceB` (resolved physical surface identifiers on each body or `@terrain`). Body IDs are sorted. Ground is always `b = "@terrain"`. The normal points from B toward A. The point lies midway between the deepest contact witnesses. Impulse sums normal response across the tick. The next call of a script has the same contacts in `f.contacts()`, as a list of `pe.Contact`. There `me` is the actor of a behavior, or A in the world script, and `other` is the one it touches.

`begin` means newly touched, `stay` means also touched during the preceding tick, and `end` means the first tick with no touch. A fast sensor traversal can therefore begin and end on consecutive ticks. `run.events` records `contact.begin`, `contact.end`, `trigger.begin` and `trigger.end`. Static pairs are skipped. Resting contacts have a 0.25 mm tolerance. The solver suppresses bounce below a closing speed of 0.5 m/s.

### Pass through some layers

Everything passes through a sensor. `overlaps` does this for chosen layers only: it is a mask of the layers that a body passes through. Two bodies overlap when either of them names the layer of the other. Such a pair reports `begin`, `stay` and `end` with its point, normal, `closingSpeed` and `tangentSpeed`, with `sensor: true` and an impulse of zero. Nothing holds it apart, rubs on it or stops it on its way, and its contacts reach `on_trigger` instead of `on_contact`. All other pairs of the body stay solid. A blade can pass through bodies on one layer and report each of them, while it still stops at walls and at other blades. With `ccd` it also reports the bodies that it passes between two ticks.

`layer`, `mask` and `group` come first: a pair that they rule out reports nothing. Terrain is never overlapped. Use `terrain: false` for that. A character that moves with `moveAndSlide` and the wheels of a vehicle pass through the same bodies. Cloth does too: the `collisionGroup` of a `cloth.Surface` is its layer, 1 by default, and `collisionMask` is its mask. Give cloth a layer of its own if a body that passes through layer 1 should still hold it. Queries such as rays ignore `overlaps` and find the body.

An actor with a `Mover` heeds the `layer`, `mask`, `overlaps` and `group` of its own body too. What the body does not collide with is no wall, floor or ceiling to the mover. To stand on the terrain, the mask needs the `terrainLayer`. The mover climbs bodies on its `climbLayer` even if its mask leaves them out or it overlaps them, but never one of its own group.

Change the mask with `f.set_overlaps(who, layers)`, or with the action of the same name between other actions. The change holds until the next one, also when a pool gives the actor out again. Setting a new mask wakes the body and what rests with it. Setting the same mask again does nothing, so a script may call it every tick.

A pair that touches while it changes goes on with `stay`, and its `sensor` says what it is from that tick on. There is no extra `end` and `begin`. An `end` has the `sensor` of the last touch. A pair that becomes solid starts without stored impulses and is pushed apart if it is still deep inside. Wait for its `end` if that is not wanted.

### Locate a contact on a moving body

Give `physics(exact_contacts: 8.0)` the bit mask of the layers that need exact contact locations. The engine stores it as `play.physics.contactWitnessLayers`, and it defaults to zero. When either body matches, a solved contact can retain both local anchors and the orientations and relative velocity from contact preparation. This is useful for placing an effect on a limb that moved again before the next script frame.

For a pair in the current contact list, send `{"type":"contactWitness","a":"tool","b":"target"}` through the frame's scene query. Read `witness.localA` and `witness.localB` relative to the body origins. `rotationA` and `rotationB` are world-space XYZW quaternions. `relative` is the world velocity at A's contact point minus that at B's, including angular motion. Reversing the names swaps the anchors and orientations and negates the velocity.

The query returns `{"witness":null}` when the pair has no retained sample, including sensors, terrain, ended contacts and inactive layers. Use the ordinary event for aggregate impulse and maximum speeds. Those can come from other instants in the same step.

### Change a collider while retaining its joints

Send `{"type":"collisionShape","value":{"type":"box","halfExtents":[0.1,0.2,0.3]}}` in `actions`. Use a `compound` of closed convex solids for a concave boundary or an opening. Use unscaled body-local metres. The current `bodyScale` applies to the supplied shape and the original alike. Send `{"type":"collisionShape","value":null}` to restore the original at the current scale. Repeating an unchanged selection leaves the body asleep if it was asleep.

The action preserves the body ID, parent joints, local origin, mass, center of mass, inertia and motion. Automatic inertia follows the original solid through future mass and scale edits. Sweeps, contacts and scene queries use the selected solid. Checkpoints retain both shapes. Apply matching visual changes in the same tick.

The body must be a mutable dynamic 3D body. The usual solid shape checks apply, including outward closed triangles and disjoint interiors for compound parts. If the body specifies `partSurfaces`, every replacement must have the same number of parts in the same surface order. An unsupported shape or scale fails the edit before it changes the body.

### Resize a 3D body in Venom

Use `{"type":"bodyScale","value":[1,1,1.5]}` in `actions` to stretch a body along local Z. Repeating the value leaves it unchanged. Sending `[1,1,1]` restores its authored dimensions. Each factor must be between 0.0001 and 1,000, and all normal shape and mass limits still apply. Invalid edits fail the tick.

For matching visuals, send `f.set_scale(id, scale)` and the body action in the same tick on a root whose model and collision share the same pivot and unit starting scale. A model with another starting scale needs that scale multiplied component by component by the body's factors. Joint anchors remain in local metres. A primary grip at the origin stays fixed. Update any offset anchor that should move with the geometry.

Boxes, convex hulls and meshes support independent factors. Spheres and capsules require uniform scaling. Cylinders and cones allow a different length factor when their axis follows X, Y or Z and both transverse factors agree. Each part of a compound must support the requested stretch. The shape changes instantaneously and CCD uses that new shape for subsequent motion.

A dynamic body keeps its density, origin velocity and spin. The engine scales its local center of mass and recomputes automatic inertia or transforms an explicit inertia tensor, including rotated principal axes. A later `massProperties` action sets new mass data at the current size. Apply it after `bodyScale` in the array when both change at once.

### Slow or hold rigid bodies in Venom

In the world step, call `f.physics_time_scale(0.32f32)` for 32% speed or `f.physics_time_scale(0.0f32)` to hold the solver while moving the camera. A positive rate must be between `0.01f32` and `1.0f32`. The last call applies for this tick only. Omitting the call restores full speed.

Input, `f.dt`, timers, audio and animation clocks stay at their usual rates. Advance your own movement and AI with `f.dt * rate`. Leave velocities in metres per second. A hold preserves velocity and suppresses repeated contact callbacks. Scripted edits still apply, so skip movement and force commands while held.

## Queries and movement

For repeated queries of engine code against one snapshot, build a `Physics.query_index()` once. It caches enabled body bounds in a tree and shares the same narrow phase, filtering and result order as `Physics.query`. Terrain sampling, placement and perception can reuse this path.

`physics.query` reads committed state immediately. In a script, `f.ray`, `f.ray_first` and `f.scene` answer at once. See [gameplay queries](scene-queries.md). The world script can also ask by name with `f.queries(…)`, a value with one query in each field. The next call has the hits of all of them in `f.hits<T>()`, where `id` and `query` are the name of the query and `actor` is the ID of what it struck. `f.result<T>("name")` has the whole answer of one query, as `f.scene` gives it. This also works for the types without hits, such as `water`, `route` and `spots`. Rays normalize the direction and use a distance in metres. A sweep uses a world displacement and holds its supplied orientation fixed. An overlap needs only a shape and pose. Both accept convex or compound shapes and default to identity rotation.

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

A hit has `id`, `sensor`, `point` on the hit surface, outward `normal`, `distance`, `fraction` along the path and `penetration` at the start, plus optional metadata omitted when absent: `surface` (resolved physical surface identifier), `triangle` (zero-based mesh triangle index), `part` (zero-based compound part index), `section` (zero-based mesh section/piece index), `uv` (barycentric-interpolated `[u, v]` on meshes with `uvs`), and for animated hit-region hits `region` (hit region name) and `bone` (rig bone name). Results contain one hit per collider (and per struck hit region when `filter.hitRegions` is true), ordered by distance, then descending penetration, stable ID, region and bone. `filter` accepts `layer` and `mask` (all bits), `ignore` (one ID), `terrain` (true), `sensors` (false), `hitRegions` (false) and `limit` (64, up to 4,097). Starting inside or touching a collider returns distance zero. A horizontal clearance test should ignore or clear the supporting surface. On the edge of a box, a ray reports the face it comes in through, never a side it runs along.

`moveAndSlide` uses world displacement for one tick. Its defaults are `stepHeight: 0.3` m, `snapDistance: 0.08` m, `maxSlopeDegrees: 50`, `carry: true` and `maxSlides: 5`. Supply vertical displacement for jumping or falling. Combining a kinematic `rotation` with `moveAndSlide` sets the facing for the entire sweep and lets the controller determine the position. The controller probes for support, inherits a moving platform’s translation and rotation, resolves initial overlap, steps up, slides along blocking planes and probes for ground again. To step up it rises by `stepHeight`, moves ahead and comes down on a walkable tread. If something overhead stops that, it rises only to the height of the tread instead, so a step under a low ceiling works if the character fits at the height of the tread, both in front of the step and on it. Only a character standing on the ground steps up. The actor’s `movement` report includes the achieved displacement, hits, `normal`, `support`, `grounded`, `blocked` and `stepped`. A script can preview the same request with a [`previewMove` query](scene-queries.md), and engine code with `Physics.move_and_slide`. Simultaneous character requests read a shared pre-step state with pending platform targets.

At a steep edge the controller discards horizontal input into the slope before it slides. During a fall it uses the actual contact plane so a rounded foot can slip down past the lip and reach the floor. The slope and headroom checks still govern whether a step can be climbed.

## Joints, suspension and water

The word `physics` of the scene code sets how things fall and touch: `gravity`, `substeps`, `iterations`, `ground_layer`, `ground_friction`, `ground_restitution`, `ground_surface`, `plane`, `exact_contacts`, `contact_hertz`, `contact_damping`, `contact_speed` and `contact_reach`. The engine stores them in `game.play.physics` as `gravity` (default [0, −9.81, 0]), `substeps` (4, range 1–8), `iterations` (4, range 1–32), `terrainLayer` (1), `terrainFriction` (0.7), `terrainRestitution` (0), optional `terrainSurface` (fallback surface ID for `@terrain` hits when `terrain.surfaces` is unset), `plane`, `contactWitnessLayers`, `contactHertz`, `contactDampingRatio`, `contactSpeed` and `speculativeDistance`, beside `joints` (empty), `ragdolls` (empty) and `hitRegions` (empty; see [Animated hit regions](hit-regions.md)). Each joint references two body IDs, at least one dynamic. Its local `anchorA` and `anchorB` default to zero. The connected bodies ignore each other unless `contacts` is true. Disabling either endpoint suspends the constraint.

A joined group without loops, or with only a few, is solved exactly in every substep, along with the stops, motors and springs that push. It holds a heavy load on light bodies at rest with any number of `iterations`, and a skeleton of fifteen joints costs about as much as its contacts. A single joint closes in on the answer in passes instead, and so do groups where many joints close loops, as in nets and rope bridges. They take at most four times as many passes as there are `iterations` before the bodies of a substep move and three times as many after it, and end early once a pass changes no velocity by more than 0.1 mm/s. Each pass builds on the one before, so that a net comes to rest under a heavy load too. There the number still counts: if a large one with a heavy load starts to shake, raise it. Contacts share the `iterations` out among the substeps.

A rope bridge moves less if it hangs a little than if it is straight between its ends. A long straight one pulls so hard under a load that its light planks start to swing. More `iterations` make that worse. Raise `substeps`, let the bridge hang more or make the planks heavier.

```json
{
  "joints": [{
    "a":"wheelHub", "b":"frame", "anchorB":[0.8,0,0],
    "kind":{"type":"hinge","axisA":[1,0,0],"axisB":[1,0,0],"motorSpeed":4,"maxTorque":12}
  }]
}
```

The default `ball` joint holds both anchors at one point while allowing free rotation. `distance` holds a specified `distance` in metres. `rope` limits separation to `length`. `fixed` adds a rest `rotation` giving B in A’s local frame. `hinge` aligns unit local axes. A torque-limited motor targets the spin of A relative to B in radians per second. Hinge limits, springs, `slider` and `coneTwist` joints are described [below](#joint-limits-springs-sliders-and-cone-twist-joints).

For a simple vehicle, send one `wheel` action per wheel each tick, up to 16. Local `mount`, `axis` and `forward` define the suspension attachment, travel and steering. The two directions must be perpendicular unit vectors. The defaults use negative Y and negative Z. Wheel forces combine a sphere cast, spring compression, damping, forward drive, braking and lateral grip. A dynamic support receives the opposite force. Read `actor.wheels` in submission order for centre positions, hits, compression, forward and lateral speeds and applied forces.

```json
{
  "type":"wheel",
  "value":{
    "mount":[0.7,0,1.3], "radius":0.3, "restLength":0.35, "mask":1,
    "stiffness":30000, "damping":3500, "friction":1, "drive":1000, "brake":0
  }
}
```

Stiffness is in N/m, damping in N·s/m and drive and brake in N. Whole-vehicle handling and wheel visuals remain under game control. The legacy sea and river modes use their waterline and terrain footprint. Authored [water surfaces](water.md) add moving waves, currents, dry regions and local density. Spheres displace a spherical cap. Boxes and capsules use weighted samples for buoyancy, drag and restoring torque. Convex and compound bodies use the clipped volume of each part. Shading ripples have no physical force.

The optional wheel `mask` limits the suspension sweep to layers shared with the chassis collision mask. Omit it to use the whole chassis mask. For a frame that collides with the road on layer 1 and a rider on layer 2, a chassis mask of 3 and a wheel mask of 1 let the suspension ride on the road while preserving physical contact with the rider. The suspension also leaves out what the chassis passes through and the bodies of its `group`.

## Joint limits, springs, sliders and cone-twist joints

Every joint may carry an `id`. Named joints can be read and retuned while the game runs. Angles are in radians and follow the right-hand rule about the joint axis.

```json
{
  "joints": [
    {"id":"door", "a":"door", "b":"frame", "anchorA":[-0.4,0,0], "anchorB":[0,0,0.05],
     "kind":{"type":"hinge","axisA":[0,1,0],"axisB":[0,1,0],"limits":[0,1.9],
             "spring":{"stiffness":6,"damping":1.2,"rest":0}}},
    {"id":"lift", "a":"platform", "b":"shaft",
     "kind":{"type":"slider","axisB":[0,1,0],"limits":[0,3],"motorSpeed":0.8,"maxForce":4000}},
    {"id":"shoulder", "a":"upperArm", "b":"chest", "anchorA":[0,0.14,0], "anchorB":[0.2,0.3,0],
     "kind":{"type":"coneTwist","axisA":[0,-1,0],"axisB":[1,0,0],"swing":1.4,"twist":[-0.8,0.8]}},
    {"a":"lamp", "b":"ceiling",
     "kind":{"type":"distance","distance":0.6,"spring":{"stiffness":200,"damping":5}}}
  ]
}
```

| Kind | Fields | Behaviour |
| --- | --- | --- |
| `hinge` | `limits:[lower,upper]`, `spring` | The angle is the rotation of A relative to B about the axis. It is zero where the two bodies have the relative orientation that lines `axisA` up with `axisB` by the shortest arc. Limits may sit anywhere within ±2π and span at most one turn, so they can be written around any rest pose. The angle is read on the turn nearest the middle of the range. The spring's `rest` is an angle. |
| `slider` | `axisB`, `rotation`, `limits:[lower,upper]`, `motorSpeed`, `maxForce`, `spring` | A slides along a unit axis fixed in B and keeps the rest `rotation`, which gives B in A's local frame. Travel is the offset of A's anchor from B's anchor along the axis in metres, up to ±10,000. The motor targets a travel speed in m/s with at most `maxForce` newtons. The spring's `rest` is a travel. |
| `coneTwist` | `axisA`, `axisB`, `swing`, `twist:[lower,upper]`, `spring`, `target` | A ball joint whose two axes may lean apart by at most `swing`, from 0.01 to π. `twist` limits the rotation that remains about the axes once the swing is removed. The spring is angular and pulls toward `target`, which gives B in A's local frame and defaults to aligned axes with zero twist. |
| `distance` | `spring` | With a spring the rod becomes elastic and relaxes at `distance`. |

A `spring` has `stiffness` in N/m or N·m/rad, `damping` in N·s/m or N·m·s/rad, an optional `rest` and an optional `maxForce` in N or N·m. Zero `maxForce` leaves it unbounded. One of stiffness and damping must be positive, so a pure damper is a spring with zero stiffness. Springs are integrated implicitly. A stiff spring stays stable at any step size and loses a little energy instead of gaining it.

Limits are one-sided stops. A body reaches a stop without bouncing, and a motor or spring pushing into a stop is held there. Joint impulses carry over from the previous tick. A loaded chain or a limb resting on its stop therefore holds its pose instead of sagging and recovering each tick. The carried impulses are part of the checkpoint, so a restored run continues bit for bit.

Jointed bodies sleep as a group once all are quiet, provided the group contains a supported or immovable body. A moving kinematic partner or a retuned joint wakes them. Jointed bodies sleep on a slightly looser test than free ones: a limb also counts as quiet when its spin moves no point on it faster than 2.5 cm/s. A jointed body inside the contact skin is allowed to close the remaining gap, so limbs settle onto a surface instead of hovering at the skin's edge. Worlds without joints step exactly as before.

`f.joints()` lists the named joints from the first tick on, with or without `play.sdk`. `f.joint<T>(id)` reads one of them, or is `.None` when there is none. Each has `separation`, the distance between its two anchors, optional `enabled` (when `false`), and one or more of `angle`, `travel`, `swing` and `twist`. Create, retune, suspend, or remove named joints at runtime:

- `f.tune_joint(id, patch)` merges `kind` fields (`motorSpeed`, `limits`, `spring`, `target`, etc.) and optional joint-level fields (`enabled`, `anchorA`, `anchorB`, `contacts`, `breakForce`, `breakTorque`, or full `kind`). Setting an optional field to `null` clears it.
- `f.add_joint(id, spec)` creates a new named joint dynamically. The value contains `a` and `b`, as in a scene.
- `f.remove_joint(id)` removes that named joint.
- Setting `breakForce` (N) and/or `breakTorque` (N·m) on a joint automatically disables the joint (`enabled: false`) when solved constraint force or torque exceeds the limit, waking both endpoints, delivering `f.joint_breaks<T>()` (`id`, `index`, `a`, `b`, `force` and `torque` of each) on the next frame, and emitting a deterministic `joint.break` event in `run.events`.

```venom
@derive(std.Json)
pub struct State { pub angle: f64 = 0.0 }

@derive(std.Json)
struct Spring { stiffness: f64, damping: f64, rest: f64 }

@derive(std.Json)
struct Door { spring: Spring }

@derive(std.Json)
struct Lift { motorSpeed: f64 }

@derive(std.Json)
struct Reading { angle: f64 = 0.0 }

pub fn step(mut s: State, mut f: pe.Frame) {
    let rest = if f.input("open") > 0.0f32 { 1.6 } else { 0.0 }
    if f.joint<Reading>("door") is .Some(door) { s.angle = door.angle }
    f.tune_joint("door", Door { spring: Spring { stiffness: 6.0, damping: 1.2, rest } })
    f.tune_joint("lift", Lift { motorSpeed: if s.angle > 1.0 { 0.8 } else { -0.8 } })
}
```

Behaviors use the same functions. A write needs Body write permission and one component may write a joint per tick. A tick accepts 256 joint changes. `Physics.add_joint`, `remove_joint`, `remove_joint_by_id`, `set_joint_enabled`, `set_joint_anchors`, `set_joint_break`, `retune`, `tune`, `apply_joint_edit`, `joint_reading` and `named_joints` do the same in the engine.

## Ragdolls

[`ragdoll.blood`](../packages/world/src/physics/ragdoll.blood) builds a ragdoll from a skeleton. Give it bones with names, parents and rest poses in model space. It recognises the usual humanoid names of common rigs, such as Mixamo, Blender and Biped, or takes an explicit `regions` map from bone name to `pelvis`, `spine`, `chest`, `head`, `upperArm`, `forearm`, `hand`, `thigh`, `shin` or `foot`. Map a bone to `null` to leave it out. A full humanoid becomes 16 capsules on 15 joints. A partial skeleton becomes whatever chain it describes.

| Joint | Kind | Limits |
| --- | --- | --- |
| Knee, elbow | `hinge` | Knee −0.05 to 2.4 rad of flexion, elbow −0.05 to 2.5, measured from a straight limb whatever bend the rest pose has. A limb bent by more than 14° at rest, such as an arm holding a rifle, flexes in the plane it is bent in |
| Hip | `coneTwist` | Swing 1.0 about an axis tilted 0.6 rad forward of the thigh, twist ±0.5 |
| Shoulder | `coneTwist` | Swing 1.5 about an axis tilted 0.3 rad forward of the arm, twist ±0.9 |
| Spine, chest | `coneTwist` | Swing 0.35, twist ±0.3 |
| Neck | `coneTwist` | Swing 0.6, twist ±0.7 |
| Wrist | `coneTwist` | Swing 0.8, twist ±0.3 |
| Ankle | `coneTwist` | Swing 0.5, twist ±0.2 |

Masses follow common body-segment proportions: pelvis 14, spine 13, chest 20 and head 8 parts, and on each side thigh 10, shin 5, upper arm 3, forearm 2, hand 1.5 and foot 1.5. A partial skeleton divides the same total among the parts it has. Every joint has a light damper so a limp body settles.

| Option | Default | Meaning |
| --- | --- | --- |
| `prefix` | `ragdoll` | A body's ID is `<prefix>.<bone name>`. A character that an ID cannot hold becomes `_` |
| `mass` | 75 | Kilograms of all parts together, 0.1–100000 |
| `regions` | {} | Bone name to region, or to `null` to leave the bone out. The name decides for bones that are not listed |
| `forward` | From the feet | The way the character faces in model space. Knees and elbows bend by it. Without it the first toe decides, and −Z for a skeleton without toes |
| `layer`, `mask`, `overlaps` | 1, all, 0 | The [field of the same name](#pass-through-some-layers) in the body of every part. Name in `overlaps` the layers that a limp body falls through, such as curtains |
| `group` | 1 | The collision `group` of every part, which keeps the parts from colliding with each other. With 0 only parts that share a joint pass through each other. Give every character a number of its own, or two ragdolls fall through each other. Give the character's own body the same one |
| `friction` | 0.8 | Friction of every part, 0–8 |
| `damping` | 3 | How fast a joint calms down, per second, 0–1000. It is scaled by the inertia of each limb, so heavy and light limbs settle alike. 0 leaves the joints free |

An unknown option, a value out of range, a region for a bone that the skeleton lacks, or bones that do not form one tree are refused with the reason.

```json
{
  "bones": [
    {"name":"Hips","translation":[0,1,0]},
    {"name":"Spine","parent":0,"translation":[0,1.15,0]},
    {"name":"Head","parent":1,"translation":[0,1.55,0]},
    {"name":"LeftUpLeg","parent":0,"translation":[0.09,0.93,0]},
    {"name":"LeftLeg","parent":3,"translation":[0.09,0.5,0]},
    {"name":"LeftFoot","parent":4,"translation":[0.09,0.08,0]}
  ],
  "options": {"prefix":"hero","mass":70}
}
```

Pass this object as an item to `geometry.ragdoll` to receive `parts`, each with a body, its rest pose and its bone offset, and `joints` ready for `game.play.physics.joints`. A part has the `id` of its body, the `bone` and `region` it carries, the `translation` and `rotation` of the body at rest, the bone's place in the body as `offset` and `nodeRotation`, the limb's `inertia` about its joint, and the IDs of its `parent` body and `joint`. Add `"local":true` when bone poses are relative to their parents. Add `"actor":"hero"` to also receive a `link` for `game.play.physics.ragdolls`.

### Switch an animated character into its ragdoll

In the [code of the scene](scene-recipes.md) a person or an animal falls with the word `can_fall`. The build makes the bodies and joints with the assembly above, from the bones that the model has, and links them to the person.

```venom
place("guard", model("guard", clip: "stand"), [0.0, 0.0, 0.0], with: [
    driver(), can_fall(weight: 82.0, hold: muscles(5.0, limbs: [("upperArm", 2.0)]), blend_out: 0.6)
])
```

The bodies are things of the scene, such as `guard.Hips`, and off until somebody falls. `weight`, `family` (the `group` below), `layer`, `meets`, `through`, `friction`, `damping` and `forward` are the options of the table above, and `bones: [("b_07", "thigh")]` names the limbs of a skeleton whose names say nothing. The model needs its bones in the simulation, which [`plugin.animation.bind`](animation-bindings.md#bind-the-model) pins once. Without them the build stops at the line and says so. A thing with a scale of its own cannot fall, so import the model in the right size.

A script starts the fall, and ends it with `active: false`:

```venom
@derive(std.Json)
struct Fall { ragdoll: Limp }
@derive(std.Json)
struct Limp { active: bool }

fn lets_fall(mut f: pe.Frame, who: str) { f.set_field(who, "animation", Fall { ragdoll: Limp { active: true } }) }
```

The engine keeps the bodies, `play.physics.joints` and a link for each person under `play.physics.ragdolls`. A tool that writes a link itself lists the parts like this:

```json
{"joints":[], "ragdolls":[{"actor":"hero","parts":[
  {"body":"hero.Hips","node":"Hips","translation":[0,1,0],"rotation":[0,0,0,1],"offset":[0,0,0],"nodeRotation":[0,0,0,1]}]}]}
```

In the Venom player a link can also start with its bodies enabled. Give the skinned actor a `Driver` and a model whose joint names match the link. The renderer samples the bodies at the same display time as their rigid attachments, applies each offset in the body's frame, and supplies the resulting world pose to the named joint. No clip is required. Unlinked descendants keep their animated or rest transforms relative to the nearest driven parent.

For modular characters, add `"skins":["hero.coat","hero.gloves"]` beside `actor`. Give each listed visual its own `Driver`. A model can use just the named joints it needs. The actors share the body's motion while retaining separate visibility, section masks and material overrides. List a body only once and keep the actor and skin IDs distinct across links. Disabling the first body returns the visuals to ordinary animation.

Use `skinDrivers` on the same link when two skins need different poses for a shared joint. For example, an upper section can continue to use a waist weight after the chest separates. If its waist joint rests 26 cm below the chest body's centre, these fields make that joint follow the chest on just the upper section.

```json
{
  "skins": ["hero.upper", "hero.lower"],
  "skinDrivers": [{
    "skins": ["hero.upper"],
    "parts": [{"node":"waist","body":"hero.chest","offset":[0,-0.26,0]}]
  }]
}
```

Each group selects at least one secondary skin and one part. Name skins already on this link and choose the target node and source body from its original `parts`. Each skin and node pair can appear only once. The primary actor and unlisted joints keep their original drivers. A replacement can drive several joints. Its `offset` in metres and `nodeRotation` in XYZW order describe the target directly in the replacement body's local frame. Both default to identity transforms.

The player resolves these bindings at scene load. Keep the link's first body active and enable each replacement before showing the corresponding skin. Use the same frame for the new body and its initial visual pose to avoid a jump. Changing the binding itself requires reloading the scene.

The [animation side](animation-graph.md#ragdoll-blending) then decides when the bodies run. When a script sends `animation.ragdoll:{"active":true}` for the actor, every part is switched on with its node where the animation shows it, and moves and turns as that node did since the previous tick. After every physics step each part tells how its node is turned, and the root part also where it is, so the blend shows the simulated body. When the script lets go with `"active":false`, the parts switch off and the animation side holds the last pose. The actor's own body stays as it is, because a disabled body hides its actor. Give it the ragdoll's `group` so the two never collide, and move it with the body if it should follow. The actor needs unit scale. A link takes 1 to 256 parts, and the first is the root.

To start from the animated pose the simulation must know the skeleton of the model, which [`plugin.animation.bind`](animation-bindings.md#bind-the-model) pins. It evaluates the clips, the graph, the layers, the looks and the reaching limbs of the actor. Every linked node must be in that skeleton, or the run stops in the tick in which the ragdoll starts and names the node. Without a pinned model the parts start from the rest pose of the link under the actor and move with its body. Use `blendIn` to ease over the difference.

A script can also do without the blend. If an actor has no `animation.ragdoll`, it may put the bodies where the character is and switch them on with `f.set_enabled`. The model follows them at once.

In the engine, an animation system uses these calls of [`ragdoll_link.blood`](../packages/world/src/physics/ragdoll_link.blood) and keeps ownership of the skeleton.

| Call | Purpose |
| --- | --- |
| `Ragdoll.assemble(bones, options)` | Plain data: parts and joints. The poses of the bones are in model space. |
| `install(mut world, translation, rotation, enabled)` | Insert the bodies and joints, usually disabled. |
| `enter(mut world, pose, previous)` | Enable the parts at the current world-space bone poses. With the previous tick's poses, each part inherits its bone's linear and angular velocity. |
| `pose(world)` | Read back each part's bone index, world-space bone pose and velocities. |
| `drive(mut world, .Some((pose, drive)))` | Pull every joint toward a target pose with springs given as a natural `frequency` in Hz, a `dampingRatio` and an optional largest acceleration. `.None` returns the body to limp. |
| `exit(mut world)` | Disable the parts again. |

An animation system can drive the parts directly. It has `pose` for the simulated bones, `drive` and `drive_profile` for powered ragdolls with per-region/per-bone strength, `enter` with velocities for a seamless switch, and named joints (`<prefix>.<bone>.joint`) for per-joint tuning. `Ragdoll.link` builds the link (including per-part region, parent, joint name, inertia, rest angle and damping metadata). The [character-animation plugin](../plugins/character-animation) keeps its own physical-motion solver for now.

### Active (powered) ragdolls, partial-body blending and impact triggers

Somebody who still tries to hold himself, whose arms alone hang, or who falls when something hits him:

```venom
place("drunk", model("guard", clip: "walk"), [3.0, 0.0, 0.0], with: [
    driver(), can_fall(
        hold: muscles(10.0, damping: 0.85, most: 80.0, limbs: [("upperArm", 2.0)])
        shows: [("chest", 0.7), ("upperArm", 1.0)], others: 0.0
        hit: falls_when(12.0, limbs: ["chest", "head"], blend_in: 0.05, push: 0.75))
])
```

`hold` is the `drive` of the table below, `shows` and `others` are the `weights`, and `hit` is the `impactTrigger`. The entity keeps them in `components.Ragdoll`. A script can send the same fields in `animation.ragdoll`, and `bones` beside `regions` for a single bone:

```json
{
  "Ragdoll": {
    "blendIn": 0.1,
    "blendOut": 0.4,
    "drive": {
      "frequency": 10.0,
      "dampingRatio": 0.85,
      "maxAcceleration": 80.0,
      "regions": {"upperArm": {"frequency": 2.0, "dampingRatio": 0.5}},
      "bones": {"Head": {"frequency": 14.0, "dampingRatio": 1.0}}
    },
    "weights": {
      "default": 0.0,
      "regions": {"chest": 0.7, "upperArm": 1.0}
    },
    "impactTrigger": {
      "impulse": 12.0,
      "regions": ["chest", "head"],
      "blendIn": 0.05,
      "impulseScale": 0.75
    }
  }
}
```

- **Springs (`drive`)**: While the `phase` is `simulated`, every tick pulls the joints of the link toward the pose that the animation shows without the ragdoll. `frequency` is in Hz from 0 to 30, `dampingRatio` from 0 to 100 and the optional `maxAcceleration` in rad/s² up to 1,000,000. What is said of a bone goes before what is said of its region (`pelvis`, `spine`, `chest`, `head`, `upperArm`, `forearm`, `hand`, `thigh`, `shin`, `foot`), and that before the rest. So an arm can hang while the body holds itself. `"drive":null` lets all joints hang.
- **Weights (`weights`)**: How much of the simulated pose each region or bone takes, from 0 to 1, multiplied by the `weight` of the whole ragdoll. The legs can go on walking (`"default":0`) while an arm is simulated (`"regions":{"upperArm":1}`). What is not listed takes `default`, which is 1.
- **Hits (`impactTrigger`)**: The ragdoll waits with the phase `armed`, and its bodies are off. If a contact of the actor's own body has an impulse of at least `impulse` N·s, and the linked bone that is nearest to it is among `regions` or `bones`, the ragdoll starts in this tick from the animated pose. All bones count if neither list is there. A sensor does not hit. The hit goes on to that part, times `impulseScale` from 0 to 2. The run tells it as the event `ragdoll.impact` with `actor`, `other`, `impulse`, `region`, `node`, `point` and `normal`, and a script reads it in `lastImpact`. `drive`, `weights` and `blendIn` in the trigger take effect with the hit. After it got up, the actor waits for the next hit.

An actor that waits for a hit keeps its bodies switched off, and nothing is worked out for its bones until something touches it hard enough. All of this is part of the actor's state, so a seek, a restored recording and a replay go the same way.

A hard landing can open a ragdoll joint by a few hundredths of a radian or about a centimetre for a tick or two before it closes again. The limits are met at rest.

## Physical surfaces and rich hit metadata

Ray, sweep, overlap, `moveAndSlide`, and `wheel` hits report optional surface and geometry metadata without altering snapshots or JSON for bodies that omit it:

```json
{
  "kind": "static",
  "shape": {
    "type": "mesh",
    "vertices": [[0,0,0],[2,0,0],[2,0,2],[0,0,2]],
    "triangles": [[0,1,2],[0,2,3]]
  },
  "surface": "stone",
  "surfaces": ["wood", "metal"],
  "triangleSurfaces": [0, 65535],
  "triangleSections": [0, 1],
  "uvs": [[0,0],[1,0],[1,1],[0,1]]
}
```

- **Surface precedence**: On `mesh` bodies, `triangleSurfaces[triangle]` indexes `surfaces` (`65535` falls back to `Body.surface`). On `compound` bodies, `partSurfaces[part]` overrides `Body.surface` (`null` falls back to `Body.surface`). Primitives report `Body.surface`.
- **Terrain surfaces (`@terrain`)**: When `game.terrain.surfaces` is configured, terrain hits deterministically classify steep slopes (`normal.y < 0.73` → `rock`), water banks (`shore`), painted paths (`road < 1` → `trail`), and default ground (`ground`), returning the matching surface asset ID. When `terrain.surfaces` is absent, `game.play.physics.terrainSurface` is used if configured; otherwise `surface` is omitted.
- **Mesh UV and section preservation**: `fitted(…, kind: "mesh")` in the code of a scene and `geometry.collision` with `settings.kind: "mesh"` carry the vertex `uvs` and the `triangleSections` of each piece from the model into the `Body`. `geometry.collision` also takes a `sectionSurfaces` map (e.g. `{"0": "wood", "1": "metal"}`) that fills in `surfaces` and `triangleSurfaces`. Forms such as `swept` carry vertex `uvs` too.
- **Animated hit regions**: Configure `game.play.physics.hitRegions` to attach primitive `sphere`, `capsule`, `box`, or `cylinder` hit volumes to animated rig bones (via `plugin.animation.bind`) or `"root"`. Queries with `filter.hitRegions: true` evaluate the exact 60 Hz animated skeleton (with per-tick caching), respect `replaceBody: true` so coarse movement capsules are skipped while walls/terrain still occlude, and report `region`, `bone`, and `surface` (`region.surface` → `link.surface` → `Body.surface`). See [Animated hit regions](hit-regions.md).
- **Determinism**: Barycentric UV interpolation uses pure double-precision vector math in the collider's local frame (clamped to the hit triangle for sweeps and overlaps) and canonicalizes signed zeros so native and WebAssembly queries match bit for bit.

## Replays and limits

The solver uses double-precision intermediate calculations and portable trigonometry. A uniform-grid broad phase reports exactly the pairs an exhaustive scan would and feeds contact manifolds in stable ID order. It searches once a tick with room around every body for its way through the tick, and all substeps and the sweep of fast bodies use that one list. Only a body that leaves its room is looked up again. A pair that is farther apart than its two shapes can have come since is left alone, and contacts of a pair that has hardly moved against each other (1 mm, 0.2°) are carried along with the bodies instead of found anew. Contact generation for pairs that moved runs on worker threads once a pass holds enough work to pay for them. A pair with a box, hull, mesh or compound counts as sixteen pairs of spheres and capsules, and each worker needs the equivalent of 128 round pairs. Each contact patch is a pure function of two poses, so the thread count changes speed and never a result. For the same reason, pairs that did not move keep their patch from tick to tick. Bodies connected by contacts and joints form an island, and islands are solved independently on all threads. If one island is more than the share of one thread, as when dozens of ragdolls lie in one heap, the threads share its skeletons, and its contacts are solved in order. The number of threads is that of the engine's worker pool, `std.sync.SimPool`. In the browser only the [player with threads](live.md#optional-threaded-browser-player) has more than one. The ordinary one produces the same state on one. An iterative impulse solver treats friction, restitution and joints together. Separate position corrections prevent penetration cleanup from adding bounce. The integrator transports angular momentum as the body rotates. Tick outputs use a 2⁻²⁰ grid for position and velocity and 2⁻²³ for quaternion components, subject to f32 precision. Explicit targets preserve the submitted endpoints.

A checked `Physics` snapshot contains authored bodies, poses, sleep counters, pending actions and contacts used to initialize the next solve. The fixed-step API publishes only after every substep succeeds. A bad action leaves its target unchanged. A failed gameplay tick discards the staged script, physics and event changes together.

- Positions are bounded to ±100 km, velocity components to ±10,000 m/s and spin components to ±1,000 rad/s. A body that is pushed past the largest speed or spin keeps that much of it. One that falls or flies 99 km away stops there, keeps its place and can fall asleep, and the budget report names it in its warnings. A place beyond ±100 km from a script or a file stays an error. Terrain is sampled at shape support points. Nonplanar casts bracket crossings at roughly 10 cm horizontal intervals up to 16,384 samples. Use a simplified mesh for sharp ledges or overhangs.
- A box or hull rests on hills with the corners of its lowest face. Where the ground rises more than 0.25 mm into the middle of that face, it stands on that point instead of its highest corner. Uneven ground gives a stack less hold than a flat slope. In a test with 1 m boxes on hills with a relief of 3 m and a wavelength of 19 m, a stack falls in theory at 18° with three boxes, at 14° with four and at 11° with five. On flat slopes every stack stood up to about 1° below that. On the hills 36 of 322 slid or fell. In 27 of these places the slope came within 4° of that angle, and in most of the others the ground rose or sank by 1 to 3 cm under the bottom of the stack.
- Continuous collision detection uses bounded conservative advancement, with up to 48 iterations per 3D convex cast, 128 when a solid polyhedron is present and a body rotates, or 96 per planar cast. Compound shapes apply the cap separately to each candidate part pair. Angular motion is estimated over each free-flight interval. Increase substeps for thin, rapidly tumbling objects. The number of bodies, joints and impacts has no limit of its own.
- A sweep is for what the solver cannot hold. The solver sees two bodies before they touch and keeps them from coming together faster than their gap allows, so a pair is swept only if the two can come closer within a substep than it looks ahead. It looks ahead as far as the two can go, up to the width of the thinner one or three eighths of the width of the thicker one (at most four times `speculativeDistance`), and never less than `speculativeDistance`. Two limbs therefore need no sweep up to about 25 m/s at 240 substeps a second, and a stick against a chest none up to about 15 m/s. Two blades are swept above 5 m/s. A body that senses another already is not swept against it.
- An impact is solved with every body that its crew's joints hold together. After it, a body is swept again only if the blow carries it off its path by more than a quarter of half its own width, or 1 mm. The next substep takes back what is left.
- An impact looks ahead as well. It takes in what its crews would reach by the end of the substep, and a little beyond, so that a body that the blow speeds up does not need a sweep of its own for the next thing it meets. Pairs that are too fast for that are swept after it.
- Two bodies that touch already may sink into each other by a quarter of half the width of the thinner one before a sweep stops them. A thin one against a thick one may sink in by the same share of the thick one, up to 5 mm, and any pair by 1 mm. The solver pushes them apart in the next substep. Without this, every limb that rests on another would be stopped again and again.
- Bodies in one spot make a pair of every two of them, and each pair takes about 4 kB. A tick ends with an error when more than 64 pairs for every body overlap, or more than 524,288 in a world of up to 8,192 bodies. That is 1,024 bodies in one place, usually spawned there by mistake, and the error names one of them. The world stays as it was before the tick. In a pile of 4,096 bodies each one touches 1 to 4 others on average, so piles of any size stay far below it. `game.budgets.world.pairs` sets another limit.
- The caps were raised as far as the solver benchmark ran cleanly. On one 16-core Apple M3 Max shared with other builds, the median tick for 4,096 resting boxes fell from 19.4 ms to 6.5 ms on one thread and 4.6 ms on eight. 8,192 boxes took 10.3 ms on eight threads. 2,048 spheres in a pit fell from 31.4 ms to 20.1 ms. 4,096 spheres, which the old solver rejected at its contact budget, take about 45 ms. 4,096 chained links took 15 ms and 128 ragdolls 35 ms, when joints were still solved in one place. Every scene produced the same digest before and after the change and at one and eight threads.
- The table shows a later change on Windows, on a laptop with an i9-13950HX (8 fast and 16 slow cores), in milliseconds a tick, before → after. Old and new build took turns while other work kept the processor at 12 to 55%, and its clock was limited to 2.3 GHz, so compare the columns and not the absolute times with other computers. The figures are the median of two runs, four for 1,024 boxes, from the start of the scene: falling and first contact cost most.

  | Scene | Ticks | 1 thread | 8 threads | 16 threads |
  | --- | --- | --- | --- | --- |
  | 1,024 boxes | 110 | 11.0 → 5.1 | 9.3 → 2.2 | 8.5 → 2.0 |
  | 4,096 boxes | 110 | 41.9 → 27.8 | 36.6 → 9.3 | 38.4 → 8.4 |
  | 4,096 boxes, last 60 ticks, mostly at rest | 60 | 18.4 → 8.0 | 12.9 → 5.6 | 16.5 → 5.7 |
  | 8,192 boxes, falling | 40 | 293 → 200 | 284 → 45 | 276 → 35 |
  | 2,048 spheres in a pit | 60 | 17.2 → 12.5 | 21.4 → 9.0 | 20.3 → 8.6 |
  | 64 ragdolls | 40 | 25.6 → 20.8 | 20.7 → 5.9 | 17.8 → 5.5 |
  | 4,096 chained links | 30 | 30.0 → 23.2 | 34.6 → 9.2 | 33.1 → 8.0 |
  | 1,000 machines of five bodies | 20 | 102 → 71 | 79 → 21 | 73 → 17 |

  With the processor at about 90% load, 60 ticks of 4,096 boxes took 175 → 113 ms on one thread and 140 → 23 ms on 16. All digests are the same before and after, at every thread count and in WebAssembly.

  The same change and the ones after it, up to 23 December 2026, on a 16-core Apple M3 Max (12 fast and 4 slow cores). It was fully loaded with other builds, so these times are too high as well. Milliseconds a tick over 240 ticks, the better of two rounds:

  | Scene | 1 thread | 8 threads | 16 threads |
  | --- | --- | --- | --- |
  | 1,024 boxes | 3.3 → 1.7 | 5.4 → 1.7 | 5.0 → 1.7 |
  | 4,096 boxes | 14.5 → 7.2 | 12.2 → 4.8 | 12.0 → 6.0 |
  | 2,048 spheres in a pit | 22.4 → 16.8 | 22.4 → 16.4 | 28.7 → 12.8 |
  | 4,096 spheres in a pit | 58.8 → 45.6 | 49.9 → 41.1 | 56.8 → 36.6 |
  | 4,352 chained links | 16.8 → 17.4 | 12.8 → 8.8 | 13.2 → 10.0 |
  | Ragdolls of 1,028 bodies | 21.2 → 20.3 | 11.6 → 7.5 | 12.5 → 9.2 |
  | Machines of 5,000 bodies | 42.4 → 30.2 | 42.6 → 10.5 | 61.9 → 11.8 |

  Digests match here too. Between 8 and 16 threads a second run found no clear winner.
- A world at rest takes no time. When no body is awake and a tick leaves the state as it was, bit for bit, every further tick would do the same, so ticks are skipped until something changes the world or its ground. Skipping changes nothing about when bodies fall asleep or wake. A body with `buoyancy` allows no such rest in a world with a water field, because waves and tides can lift a body that sleeps. A plain water level allows it until it changes.
- While some bodies move, a tick leaves the others out. Bodies that touch, nearly touch, share a joint or ride on one another form a group. A group that a tick leaves unchanged rests by itself, so later ticks visit only the other groups and the static bodies near them. When a moving body reaches a group that was left out, the tick starts over with that group in it. An action of a script on one body brings in the group of that body, and so does a change to a joint. A spawn from a pool is such an action, since it switches on a body that is there already. A body that is added, removed or given another frame brings in only the groups that it touches, and so does a static body that is switched, moved or taken away. A change to the ground, the gravity or the list of joints makes the next tick visit everything. The engine looks for groups again once enough idle bodies have been visited to pay for the search. Poses, contacts and queries show the bodies left out as before, and no result depends on which ones they are. A group with a rider, a body that has a `frame`, is left out only when the whole world rests.
- Awake and sleeping ticks differ so much that a mean or a median over both says little. The medians in the first point above come from ticks in which nearly all boxes slept. The next table keeps them apart, in milliseconds a tick, before → after resting worlds were skipped, on the Windows laptop. Old and new build took turns, four runs each, with the processor's performance limit at 86% and other work on it. Two copies of the same program differed by up to 10% in the awake ticks there, so those differences mean nothing. A scene falls and settles in its first 44 ticks. The mean of the sleeping ticks still contains the two or three full ones that find the world at rest. Every later one takes less than a microsecond, or about 30 µs on the largest height field, which is compared in every tick.

  | Scene | Threads | 44 awake ticks | Sleeping ticks |
  | --- | --- | --- | --- |
  | 1,024 boxes | 1 | 9.3 → 9.7 | 0.95 → 0.02 |
  | 1,024 boxes | 16 | 2.6 → 2.9 | 1.00 → 0.02 |
  | 4,096 boxes | 1 | 37.0 → 37.3 | 6.31 → 0.06 |
  | 4,096 boxes | 8 | 14.9 → 10.8 | 5.59 → 0.06 |
  | 4,096 boxes | 16 | 12.8 → 10.3 | 5.68 → 0.07 |
  | 8,192 boxes | 16 | 22.7 → 24.2 | 10.9 → 0.24 |

  The next table shows ticks in which a few balls roll while most boxes sleep, before → after sleeping groups were left out. It holds the median of four alternating runs over the last 60 of 400 ticks, on the same laptop with the same limit and other work on it. `roller` is one ball that rolls past stacks of boxes. In `skittles`, 32 balls roll among separate boxes and knock against some. Ticks in which every body is awake take as long as before.

  | Scene | 1 thread | 16 threads |
  | --- | --- | --- |
  | One ball alone | 0.009 → 0.010 | 0.009 → 0.011 |
  | One ball and 1,024 sleeping boxes | 1.38 → 0.011 | 1.78 → 0.007 |
  | One ball and 4,096 sleeping boxes | 7.90 → 0.006 | 6.82 → 0.007 |
  | 32 balls among 4,096 boxes | 7.44 → 0.25 | 6.65 → 0.26 |

  Walking characters and the wheels of vehicles look for the ground with casts. These use the tree over the bodies left out too, and build one of their own only over the others. The next table was measured like the last one. The characters walk in lanes, so none of them touches a box.

  | Scene | 1 thread | 16 threads |
  | --- | --- | --- |
  | 1 character on 4,096 static tiles | 1.10 → 0.02 | 1.03 → 0.02 |
  | 32 characters on 4,096 static tiles | 1.80 → 0.41 | 0.44 → 0.30 |
  | 200 characters on 4,096 static tiles | 4.82 → 3.61 | 1.91 → 2.02 |
  | 1 character between 4,096 sleeping boxes | 1.07 → 0.01 | 1.18 → 0.01 |
  | 32 characters between 4,096 sleeping boxes | 2.80 → 0.15 | 1.49 → 0.15 |
  | 200 characters between 4,096 sleeping boxes | 4.14 → 1.15 | 2.67 → 0.92 |

  A powered ragdoll gives its joints a new target in every tick. Eight of them beside 4,096 sleeping boxes took 24 to 26 ms a tick on 16 threads, most of it for copies of the whole world, and now take about 2.1 ms. Without the boxes they take about 2.0 ms.
- Script frames allow 512 receiving actors, 1,024 contact records, 64 queries and 512 returned hits per tick. Use layers, `Driver.receive` and query limits to control these costs.
- Run `./scripts/with-env venom test --release packages/world/src/physics_parity_tests.blood packages/world/src/world_tests.blood` for the main tests. They cover thin obstacles, meshes and their surfaces, joints, ragdolls, suspension, water, checkpoint restores and fifteen scenes whose digests are compared at 1, 2, 4 and 8 threads. Sleep and wake are in `physics_groups_tests.blood`, queries in `physics_queries_tests.blood` and character movement in `physics_walk_tests.blood` in the same folder. The [verification map](physics-navigation-verification.md) lists more. These checks cover the tested builds and scenarios. Other architectures, browser families and a comparison with Rapier remain unverified.


## Local moving reference frames (`frame`)

Attach dynamic or kinematic bodies to a moving, spinning, or tilted vehicle/ship/lift interior by setting `Body.frame` to the frame body's ID (or dynamically with `f.set_field(who, "frame", "ship")`, and with `f.set_field(who, "frame", pe.nothing())` to disembark back into world space while preserving momentum).

- **Local SE(3) transport**: Kinematic characters (`moveAndSlide`) and dynamic rigid bodies inside a frame are rigidly transported with the frame's translation and rotation every tick — even while airborne mid-jump — eliminating centrifugal drift and bulkhead lag at high ship speeds.
- **Frame-local gravity & sleep**: Dynamic bodies inside a frame integrate gravity in the frame's local basis (`frame.rotation * gravity`), damp velocities relative to the frame, and enter sleep cleanly while resting on a moving or banked deck.
- **Character controller flags**: Set `localSpace: true` on `moveAndSlide` to interpret `displacement` in the frame's local axes (with deck up `frame.rotation * Y` used for walkability, stepping, and snapping), and `carryRotation: true` to rotate character facing alongside the frame (also applied automatically while inside a `frame`).
- **Validation**: Static bodies cannot join a frame, self-references and chained frames (`A -> B -> C`) are rejected, and removing a frame body cleanly releases its passengers back to world space.
- **Thread count**: Riders get the same result on every number of threads and in the browser. Before December 2026, a world with 1,024 bodies or more that was stepped on several threads accelerated riders as if they had no frame, so a recording of such a world made then plays back differently now.
