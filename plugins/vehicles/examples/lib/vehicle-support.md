# Align a chassis and visible wheels

Use these helpers when a camera can see individual wheels or a body shell extends beyond its original collision shape. Both helpers are project Psychoscript. The movement solver and plugin grants stay the same. Changing the collision hull changes physical contact and can change the route, so begin a new run.

## Run the driving example

From the installed package directory, set `ENGINE` and `ENGINE_HOME` to the public SDK and run the optional correction for close views in a fresh folder.

```sh
base="$(mktemp -d)"
python3 -B tests/showcase.py "$base/loop" --wheel-presentation --browser
python3 -B tests/visual_rig.py "$base/geometry.json"
python3 -B tests/visibility.py "$base/visibility.json"
python3 -B tests/visual_platform.py "$base/platform.json"
```

The equivalent [driving author](../drive.psy) input is `wheelPresentation:true`. The default drive uses the original box and reported physical suspension length. The example's [vehicle model](coupe.psy) declares its lower body guard points and dimensions for the procedural wheel.

The public SDK's `with_libraries` function expands each `// @use` directive at the top of a project file. If calling `script.run` directly from CLI or MCP, concatenate the library text before the script that uses it. Keep build-time and gameplay sources separate.

## Fit a box prototype before play

Use `// @use vehicle-guard` with the [authoring library](vehicle-guard.psy). Give it a resolved dynamic box body and body-local vertices that the original box missed. Exclude flexible or detachable parts and rotating tires.

```js
const guards = [
  [-.96,-.471,-2.21],[.96,-.471,-2.21],
  [-.93,-.437,2.166],[.93,-.437,2.166]
]
const fitted = await vehicleGuardChassis(assembly.body, guards)
const body = fitted.body
```

The helper combines the guard points with all eight corners, calls `geometry.collision`, applies the returned local transform and checks the resulting solid through `geometry.convex`. The body origin, local mounts, explicit centre of mass and principal inertia frame are preserved. A centred box without explicit inertia receives its original box moments. A displaced centre requires explicit inertia. For a different shape or mass distribution, supply a suitable body directly. A single hull fills concavities and is subject to the host's convex vertex and face limits.

## Project the visible wheels

Include [vehicle-support.psy](vehicle-support.psy) in the gameplay module with `// @use vehicle-support`. Precompute the profile during project setup or in the module. All dimensions are local metres. The axis through the wheel is +X. A profile can be a simple closed cylinder or include a cylindrical hub and identical radial tread blocks. The first block is centred on +Y before spin.

```js
const profile = vehicleTireProfile({
  radius:.365, halfWidth:.13,
  hub:{radius:.319, halfWidth:.207},
  tread:{count:22, reach:.3665, halfDepth:.0285, halfWidth:.1035}
})
```

`reach` is the outer radial distance to the flat face of a block. `halfDepth` measures half its tangential length. Each `halfWidth` measures half the extent along the spin axis. At the current wheel phase the helper projects the nearest repeating corners onto the sampled surface normal. This bounds work independently of the number of blocks. A smooth outer cylinder alone can leave a small visible gap as each block rotates away from the contact.

In the [gameplay hook](../drive.game.psy), the first argument is the live world frame. Use the same committed chassis position and rotation for the shell and the wheel calculation. Skip the call during reset or before the physical vehicle is ready.

```js
const ext = f.extension("vehicles")
const car = ext.read("chassis","Vehicle")
const ground = ext.read("chassis","Ground")
const b = f.actors.chassis
const display = vehicleWheelSupports(f, car, b.translation, b.rotation,
  "chassis", {ground,profile,selected:15,layer:1,mask:car.mask,terrain:false})
for (const [i,v] of display.entries()) {
  if (v) actors["wheel"+i] = {translation:v.translation,rotation:v.rotation}
}
```

* `selected` is a project visibility bit mask. Bit zero addresses slot zero. Omit the mask to consider all wheels. The optional Ground component supplies suspension axes and the active slot mask. An omitted Ground component assumes vertical local suspension with every slot active.
* `profiles[i]` overrides the common profile. The default local rotation applies the measured steer and spin. Use `orientations[i]` for a complete custom local XYZW pose, including steer, spin and any model alignment.
* Use the same `layer`, effective `mask` and terrain policy as the physical model. A zero mask suppresses every query. The output preserves slot indices. Hidden and inactive slots return `null`. The project owns their visibility and any detached actor's pose.
* Each result gives world `translation`, `rotation`, display `extension`, `support` ID, `stop` and `atHitLimit`. A positive stop reports unmet travel in metres, so visible overlap can remain. At the eight-hit cap, another possible support may have been omitted. Continue to read loads, slip and landing events from the solver.
* The helper issues one batched `f.scene` request with one sphere sweep per selected active wheel. The SDK allows 64 shared request items and 512 hits per tick. Component reads also count. Budget these reads across all gameplay modules and keep distant vehicles on their ordinary length readings.
* A sweep supplies the local support plane. Contacts along a sharp ledge, highly curved surface or side wall can disagree with a full tire collision shape. Normals with incidence below .35 are discarded. This visual query applies no impulse and does not simulate rubber deformation.
