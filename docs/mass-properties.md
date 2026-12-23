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
  return {state:{mass:load.mass, inertia:load.inertia, center:load.centerOfMass}}
}
return {step}
```

Supply direct fields together, one `massProperties` object, or one `{type:"massProperties",value:{...}}` action. Transform edits run first, then mass, then other actions. A second writer on the same body in a tick causes rollback. Fresh pool generations use the authored definition.

- `mass` is in kg, from 0.001 to 1,000,000.
- `inertia` gives principal moments about the new center. The three moments are in kg·m², range from 10⁻¹² to 10¹³ and must satisfy the triangle inequalities.
- `inertiaOrientation` rotates principal axes into body space. Specify a unit XYZW quaternion together with the moments. Specifying just the moments resets their basis to identity. See the [mass frame cookbook](mass-frames.md) for code and tensor reconstruction.
- `centerOfMass` is local, in metres within ±1,000 per axis. Planar motion uses the moment about the normal. The offset stays in the plane.
- Omitting both moments and orientation retains their definitions. Automatic moments scale with mass. Primitive shapes use a uniform distribution centred on the specified pivot. A [convex solid](convex.md) or [compound assembly](compound.md) integrates the actual volume and shifts the resulting tensor to the selected pivot. Supply measured moments for asymmetric loads. `autoInertia:true` restores the automatic model and conflicts with explicit inertia.

## Velocity conventions

`translation` is the body origin. `velocity` is the center velocity in world space. For a newly detached piece at world point `p` use `velocity + angularVelocity × (p − worldCenterOfMass)` at its own center and copy the original spin.

The default `keep:"velocity"` preserves instantaneous velocity at every point. Moving the center by `d` changes its velocity to `v + ω × d`. Departing material takes its share of momentum. `keep:"momentum"` conserves `P = m v` and angular momentum. In world axes the new spin satisfies `I′ ω′ = I ω − d × P`. The change fails if locked rotation or motion limits prevent conservation. Accumulated forces keep their world application points. Contacts, joints, wheels, buoyancy, pose integration and rotational sweeps account for the new pivot.

See [PLUGINS.md](../PLUGINS.md) for compiled simulation plugin hooks and [physics](physics.md) for shape and motion limits.
