# Two-dimensional physics

Set `game.play.physics.plane` to `"xy"` for a side view or `"xz"` for a top-down world. Omit it for full 3D physics. For a [sprite game](planar.md) choose the matching `plane.axis` on the source passed to `ui.set`. Rendering and physical motion can also be tested independently.

A planar world runs the same 60 Hz actions, joint solver, contact delivery, snapshot, recording and query protocols as a [3D physical world](physics.md). It uses two-dimensional shape tests, projected broad-phase bounds, planar polar moments of inertia and continuous casts. Sprite layer order, size and draw depth do not determine collision.

## A short side-view crossing

Add these operations to a blank scene with `scene.patch`. Include `script.set` in the same patch for the `game` module below.

```json
[
  {"op":"terrain.configure","value":{"form":"void","water":"dry"}},
  {"op":"game.set","field":"play","value":{"physics":{"plane":"xy"},"state":{}}},
  {"op":"create","id":"runner","at":[-2,0.35,4],"components":{"Body":{
    "kind":"kinematic","ccd":true,"shape":{"type":"sphere","radius":0.35}}}},
  {"op":"create","id":"ball","at":[-3,2,3],"components":{"Body":{
    "shape":{"type":"sphere","radius":0.3},"ccd":true,"restitution":0.18}}},
  {"op":"create","id":"wall","at":[1.5,1,-2],"components":{"Body":{
    "kind":"static","shape":{"type":"box","halfExtents":[0.1,1,0.02]}}}},
  {"op":"create","id":"floor","at":[0,-0.1,-4],"components":{"Body":{
    "kind":"static","shape":{"type":"box","halfExtents":[5,0.1,0.02]}}}},
  {"op":"create","id":"gate","at":[-0.5,0.75,9],"components":{"Body":{
    "kind":"static","sensor":true,"shape":{"type":"box","halfExtents":[0.05,0.75,0.01]}}}}
]
```

```js
function step(f) {
  const runner = f.actors.runner
  const move = {type:"moveAndSlide",value:{displacement:[4*f.dt,0,0]}}
  const ahead = {type:"ray",origin:runner.translation,direction:[1,0,0],distance:6,
                 filter:{ignore:"runner",limit:1}}
  if (f.hits.ahead?.length) f.state.ahead = f.hits.ahead[0].id
  if (runner.movement?.blocked && !f.state.stop) f.state.stop = f.tick
  if (f.contacts.some(h => h.sensor && h.phase === "begin")) {
    f.state.entries = (f.state.entries || 0) + 1
  }
  f.state.x = runner.translation[0]
  f.state.grounded = runner.grounded
  return {actors:{runner:{actions:[move]}},queries:{ahead},state:f.state,ui:{...f.state}}
}
return {step}
```

Start a run, step 150 ticks and inspect `play.actors`. The runner crosses one sensor and stops at X ≈ 1.05 m. The loose ball falls and settles on the floor. Every actor preserves its separately authored Z value. `geometry.query` on the revision and `physics.query` on the run see the projected solids at their respective poses.

## Coordinates and dimensions

| Quantity | `xy` | `xz` |
| --- | --- | --- |
| Translation, impulse, force and controller displacement | `[x,y,0]` | `[x,0,z]` |
| Sprite depth in the world transform | Z | Y |
| Rotation and angular vectors | Around Z | Around Y |
| Upright capsule direction at zero rotation | +Y | −Z |
| Rectangle dimensions | `2 * halfExtents.xy` | `2 * halfExtents.xz` |
| Default projected gravity | [0, −9.81, 0] | [0, 0, 0] |
| Controller | Move, step, slide, ride and ground probe | Slide along in-plane solids |

Absolute positions, including spawn, teleport, kinematic targets and query origins, retain the usual three coordinates. Positions can have any legal draw depth. All shapes interact at depth zero. Contacts, overlap points and ray hits are reported there. Use layer and mask bits to separate different collision groups. Rotations remain unit XYZW quaternions. A positive angle θ uses Z = sin(θ/2) in the side view or Y = sin(θ/2) in the top view, W = cos(θ/2), and all other components zero.

A `sphere` is a disk and a `capsule` is a line segment with rounded ends. Use positive dimensions for all three `box` half-extents, including the ignored one. Shape mass defines a uniform areal density. Off-centre impulses use the projected lever arm. Continuous detection includes rotation. Ray, overlap and shape sweep queries use the same projected shapes and masks. Supply nonzero in-plane ray directions. For entity-origin searches in `geometry.query`, add the matching `plane` to each `nearest` or `region` request. Without this field origin searches still use 3D distances and bounds. Kinematic `moveAndSlide` takes one tick of displacement. In XY the game supplies vertical motion for jumps and falling. In XZ the controller has no floor or automatic step and reports `grounded:false`.

Planar joints use local anchors in the plane. A ball joint is a free pin. Distance and rope joints constrain separation. A fixed joint also locks relative angle. Hinge axes must be parallel to the plane normal and share direction. Motors use radians per second and torque limits. Cross-plane linear actions and rotations fail atomically.

Keep the terrain flat or void for predictable spawn heights. The root transform still uses the project's terrain-relative spawn convention. Planar solids supply floors and walls. A 3D terrain collider, water displacement, suspension, static triangle meshes and `play.navigation` require a 3D world. A simulation does not mix 2D and 3D bodies.

## Verification

Run `cargo test --locked -p world --lib physics::planar`. With a built host, trace example and browser client, run `python3 -B tests/physics_plane.py --client target/client --browser` for the side and overhead versions. The test uses the public agent tools, reads sprite poses through `ui.test`, checks collisions against the displayed positions and compares restored native and WebAssembly state at every recorded tick.
