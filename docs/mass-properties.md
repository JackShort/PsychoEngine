# Changing mass properties

For moving loads or part separation, edit a body's mass distribution independently of its collision shape. Its transform origin, orientation and attachments stay fixed at the instant of the edit. The caller manages separate actors.

## Psychoscript

Read `mass`, `inertia`, `inertiaOrientation`, `autoInertia` and `centerOfMass` from an actor or SDK `Body`. `worldCenterOfMass` also needs transform access. `play.actors` exposes all six. Write with `actors[id]` or SDK `Body` access.

```js
function step(f) {
  const load = f.actors.load
  if (f.tick === 1) return {actors:{load:{mass:900}}}
  if (f.tick === 2) return {actors:{load:{inertia:[600,650,630]}}}
  if (f.tick === 3) return {actors:{load:{massProperties:{
    mass:800, inertia:[515,560,550], centerOfMass:[0.1,0,0], keep:"velocity"
  }}}}
  const probe = f.extension("probe")
  let sum = 0
  for (let i=0; i<12; i++) sum += probe.methods.measure({}).mass
  return {state:{mass:load.mass, inertia:load.inertia, center:load.centerOfMass, sum}}
}
return {step}
```

Supply direct fields together, one `massProperties` object, or one `{type:"massProperties",value:{...}}` action. Transform edits run first, then mass, then other actions. A second writer on the same body in a tick causes rollback, including a script plus an extension. Fresh pool generations use the authored definition.

- `mass` is in kg, from 0.001 to 1,000,000.
- `inertia` gives principal moments about the new center. The three moments are in kg·m², range from 10⁻¹² to 10¹³ and must satisfy the triangle inequalities.
- `inertiaOrientation` rotates principal axes into body space. Specify a unit XYZW quaternion together with the moments. Specifying just the moments resets their basis to identity. See the [mass frame cookbook](mass-frames.md) for code, tensor reconstruction and extension access.
- `centerOfMass` is local, in metres within ±1,000 per axis. Planar motion uses the moment about the normal. The offset stays in the plane.
- Omitting both moments and orientation retains their definitions. Automatic moments scale with mass. Primitive shapes use a uniform distribution centred on the specified pivot. A [convex solid](convex.md) or [compound assembly](compound.md) integrates the actual volume and shifts the resulting tensor to the selected pivot. Supply measured moments for asymmetric loads. `autoInertia:true` restores the automatic model and conflicts with explicit inertia.
## Velocity conventions

`translation` is the body origin. `velocity` is the center velocity in world space. For a newly detached piece at world point `p` use `velocity + angularVelocity × (p − worldCenterOfMass)` at its own center and copy the original spin.

The default `keep:"velocity"` preserves instantaneous velocity at every point. Moving the center by `d` changes its velocity to `v + ω × d`. Departing material takes its share of momentum. `keep:"momentum"` conserves `P = m v` and angular momentum. In world axes the new spin satisfies `I′ ω′ = I ω − d × P`. The change fails if locked rotation or motion limits prevent conservation. Accumulated forces keep their world application points. Contacts, joints, wheels, buoyancy, pose integration and rotational sweeps account for the new pivot.

## Simulation ABI 2

`psy_v2.mass(entity,out)` needs `body.read`. It returns 1 or 0 for a missing body. `psy_v2.set_mass(entity,in)` needs a separate `body.mass` grant. The record is 32 bytes, aligned to four bytes and little-endian. The original Body record stays 128 bytes. Both old reads return the diagonal in body axes and therefore omit products of inertia on a tilted mass frame. `set_mass` writes aligned axes. Use [`mass_frame` and `set_mass_frame`](mass-frames.md) to preserve an independent principal basis.

| Offset | Type | Meaning |
| --- | --- | --- |
| 0 | f32 | Mass |
| 4 | f32 × 3 | Effective moments on read, explicit moments on write unless automatic |
| 16 | f32 × 3 | Local center |
| 28 | u32 | `AUTO_INERTIA` = 1, `KEEP_MOMENTUM` = 2. Flags combine with bitwise OR. |

Writes replace the whole record in `prePhysics`. The guest needs an attached component on an enabled dynamic body. Systems see phase-entry state. The phase commits mass changes before its own forces and impulses. `postPhysics` sees the result. Methods cannot write mass. Unknown flags and traps abort the entire tick.

```rust
#![no_std]
#[path="sdk/mod.rs"] mod api;
use api::*;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! { core::arch::wasm32::unreachable() }

#[unsafe(no_mangle)]
pub extern "C" fn step(token:u32) -> i32 {
    let id = key("load");
    let Some(mut part) = mass(id) else {return 1};
    if token == key("measure") {
        result(key("mass"), &part.mass);
    } else if token == PRE_PHYSICS && frame().tick == 6 {
        part.mass = 720.;
        part.inertia = [500.,520.,510.];
        part.center_of_mass = [0.2,0.,0.];
        part.flags = KEEP_MOMENTUM;
        set_mass(id, part);
    }
    0
}
```

Use `plugin.run` to inspect `entities[id].massProperties`, method costs and hook costs. See [simulation extensions](simulation-extensions.md) for imports and budgets and [physics](physics.md) for shape and motion limits.
The [public integration test](../tests/mass-properties.py) compiles the guest from this page, runs the script from a blank project, checks denial and restore, and compares native and exported state with `--client target/client`.
