# Vehicles 0.5.1

This packaging update adds the MIT license and third-party notices. The executable modules are unchanged from 0.5.0.

Compose ground, air, water, hover and space vehicles from editable project data. One portable simulation-v2 guest runs in headless games and WebGPU exports. OuterEngine owns the bodies and the one 60 Hz integration. Controller histories, actuator states, ownership and event cursors live in typed components.

## Optional wheel presentation

[Fit the lower body and wheel rig](examples/lib/vehicle-support.md) for a close camera. Pass `wheelPresentation:true` to the driving author or `--wheel-presentation` to the showcase test. The default project keeps its original controls, box and solver-based wheel positions. Import the public Psychoscript helpers independently in other projects.

This release adds project tools and examples. The simulation and authoring Wasm, granted operations, schema-1 recipe format and 0.4.0 recipe catalogue are unchanged. The release itself has a distinct lock. Enable the optional hull before starting a new run. Changing physical geometry can change the route and contact history.

## Installed authoring tools

After installation, use `plugin.tools` to discover the package's authoring methods. [Preview a recipe](cook/propose.psy) through `script.run` and follow [the document workflow](cook/README.md) to review, edit and validate it. The tools produce editable project data. Psychoscript composes the scene.

Version 0.4 requires the simulation ABI 2 mass frame operations. Verify support for `host.simulation.massFrame` through `plugin.inspect`. Re-resolve each recipe, recreate its actors and start a new run. The release changes the Mass component layout and the inertia of asymmetric assemblies. Earlier project and replay locks remain tied to their previous release.

## Try it

Use the reviewed public SDK with mass frames with `ENGINE_HOME` pointing to its root and `ENGINE` to its launcher. The scripts use the plugin repository's `tools/guestbuild.py` and isolated project sessions. Games run independently of Python, a registry or a connected agent.

```sh
out="$(mktemp -d)"
python3 -B tests/showcase.py "$out/loop" --browser
python3 -B flight/verify.py "$out/air" --preset aircraft --browser
python3 -B flight/verify.py "$out/dock" --preset spacecraft --browser
python3 -B flight/verify.py "$out/hover" --preset hovercraft --browser
python3 -B marine/verify.py "$out/sea" --browser both
```

Serve an exported web directory on localhost. In **Ochre Loop**, use W to drive, S to brake, A and D to steer, X to reverse, Space for the parking brake, C for different views and R to reset. The four corner loads follow the same suspension poses as the rendered wheels. The road and collision triangles share one path. See [flight and hover](flight/README.md) and [the slipway](marine/README.md) for the other control schemes and optional Ocean and Cloth integration.

For an existing project, inspect `plugin.json`, preview `plugin.package.install` with `dryRun:true`, review the exact grants and apply against the current base. CLI, Psychoscript host calls and MCP expose the same operations. Run `plugin.package.test` with `id:"vehicles", examples:true` or submit [examples/use.psy](examples/use.psy) to `script.run`. The installed guest supplies [vehicles.d.ts](vehicles.d.ts) through `plugin.inspect` with `sdk:"typescript"`. Load the file alongside `sdk.types`.

## Prepare an assembly

[recipes/schema.json](recipes/schema.json) lists units, defaults, mutable fields, features and limits. Recipes include `sports-car`, `coupe`, `electric-rover`, `wagon`, `aircraft`, `motorboat`, `amphibious`, `hovercraft` and `spacecraft`. Concatenate [author.psy](recipes/author.psy) with an authoring program. The [resolve entry point](recipes/resolve.psy) and [test driver](tests/assembly.py) show the host calls.

```js
const vehicles=vehicleTools(ctx.input.schema,ctx.input.presets)
const car=vehicles.resolve({preset:"sports-car",parts:{gearbox:{finalDrive:3.73}}})
if(!car.ok)return car.errors
const tug=vehicles.resolve({body:"tug",mass:1000,gravityScale:0,aero:[0,0],parts:{
  port:{type:"thruster",at:[-1,0,2],maxForceN:500,input:"left"},
  starboard:{type:"thruster",at:[1,0,2],maxForceN:500,input:"right"}
}})
if(!tug.ok)return tug.errors
const costs=vehicles.plan([car.components,tug.components])
if(!costs.ok)return costs.errors
return await vehicles.bind(car.recipe,[0,.63,0],car.revision)
```

The result includes ordinary `recipe`, `body`, `components`, local `mounts`, stable numeric IDs, controller `actor`, channel contracts, provenance and resource preview. The revision is an FNV-1a edit tag over canonical JSON. The package lock supplies integrity separately. Overrides replace arrays as a whole. Set a part to null to remove it before binding. The mount tree and power connections are independent. One common shaft can feed weighted differentials. Use a common mode and bias across axle groups. A wheel's `powerScale` independently scales received torque.

Attach custom actors with `Extensions:{vehicles:assembly.components}` and create any `freeBodies` disabled as in [the release fixture](tests/separation.psy). Bind visuals by transform, entity ID or entries in the named socket map. The compiler checks names and axes. The project loads the models. Changes to geometry, mounts, mass or power graph require a revision. Use `plan` for custom multi-actor scenes. `bind` checks committed vehicles and dry-runs a single atomic patch.

## Step and inspect

Local +X is right, +Y up and −Z forward. Positive steering turns right. Distances are metres, times seconds, forces newtons, moments N·m, power kW, angles radians, angular speed rad/s except explicitly named RPM. Include [controller.psy](recipes/controller.psy) in the game. `vehicleInput(f,actor,controls)` maps named channels into drive and batched actuator updates. `vehicleEvents(f,target,cursor)` reads the bounded log. Or use the direct API.

```js
return {step(f){
  const v=f.extension("vehicles").methods
  const m=v.telemetry({target:"chassis"})
  const e=12-m.signedSpeed
  v.drive("cruise",{target:"chassis",owner:1,steer:0,park:0,
     throttle:Math.max(0,Math.min(1,e*.25)),brake:Math.max(0,Math.min(1,-e*.15))})
  return {}
}}
```

Queries observe the last committed tick. Commands execute in order before physics. `Vehicle.tick` labels measured loads and input speeds. `resultTick` labels integrated motion. Signed speed, magnitude, radius, local acceleration and angular rates are post-integration. `properG` subtracts effective gravity and divides by 9.81. Radius is unavailable when `turning` is false. Landing impulse covers the first grounded step.

| Interface | Meaning |
|---|---|
| `drive`, `fleet`, `shift` | Input order is throttle, steer, service brake and park. Fixed electric accepts signed throttle. Explicit gears use positive throttle and −1, 0 or a forward index. Fleet preflights up to 16 unique targets under one authority. |
| `handover`, `setAssists`, `setGroup` | Owner 1 by default. Transfer on an absolute tick clears stale inputs. A zero hold persists. Otherwise input expires after the declared number of ticks. Omitted aid strengths stay unchanged. |
| `setInputs`, `setChannels` | Use a stable ID or mask of actuator slots. Values are signed primary and steering or deflection input. |
| `activate`, `detach`, `tune`, `reset` | Address a wheel or module by ID. Mutable fields are listed in the schema. Reset clears histories and controls. The project chooses the recovery pose. |
| `telemetry`, `wheel`, `wheelById`, `part` | Read one chassis, indexed wheel, stable wheel ID or stable actuator ID. Check found, active, loaded, available and rpmAvailable where applicable. |
| `events`, `budget` | Page after a sequence cursor. The 16-entry ring reports truncation. Budget reports configured demand independent of visibility. |

Command codes are 0 success, 1 missing binding or duplicate fleet target, 2 owner mismatch, 3 inactive or duplicate edit, 4 invalid medium or sample time, 5 conflicting handover, 6 invalid value, 7 conflicting direction and 8 shift in progress. Events are 1 touchdown, 2 contact lost, 3 gear committed (ID equals gear + 1), 4 detached, 5 activated and 6 owner changed. Rows carry sequence, kind, ID and tick as f32 integers, exact through 16,777,216.

### Ground and propulsion

* **Vehicle** supplies mount positions, radii, springs, stops and tire properties. **Ground** adds per-wheel axes, widths, axle groups, tire curves and wetness. A swept spherical patch uses the lesser of half-width and rolling radius, offset to the tread. Ray mode is available. Normal loads include compression, rebound and anti-roll transfer. Five damped passes solve wheel inertia, brake locking and combined slip within the friction disk.
* **Road** supplies grip, rolling resistance, a material ID and optional world belt velocity. Moving supports contribute angular and linear contact velocity. Apply a dynamic reaction only with a bound Road and `reaction:true`. Otherwise contact limit bit 2 is set. Bit 1 marks an inactive wheel.
* **Drive** models are 1 combustion, 2 geared electric and 3 arcade. Omitting Drive selects fixed electric. The transmission exposes pending and engaged gears, clutch engagement, slip, shaft speed and torque. Axle rows give left and right torque followed by wheel speeds. Differential modes 0, 1 and 2 are open, locked coupling and limited slip. ABS, traction, stability and arcade assistance occupy consecutive `assisted` slots. Arcade RPM is unavailable.
* Wheel `state` gives suspension length, steer, spin rate and phase. `force` gives forward, lateral, normal and available tangent force. `slip` gives longitudinal ratio, lateral angle and two relative speeds. `torque` gives drive, applied braking, rolling resistance and grip utilization. Point, normal and support velocity are world-space values.
* **Parts** kinds are 1 vacuum thrust, 2 wing, 3 air propeller, 4 water propeller, 5 submerged foil and 6 hover. `part` reports force, moment about the center, point, medium velocity, point-relative flow, controls, deflection, stall, rotation phase, immersion, thrust and clearance. Limit bits are 1 missing medium, 2 dry, 4 capped, 8 stalled, 16 detached, 32 expired, 64 no support, 128 unavailable reaction and 256 inactive.
* Use `setMedium` per mount or ID zero for matching slots. Providers are 0 absent or built-in fallback, 1 project, 2 Atmosphere, 3 core water, 4 Ocean and 5 vacuum. Specify source tick, world flow, height, wetness and the water or wheel selector. Samples older than three ticks expire. Fallback wind is authored ambient plus volume drift. Scalar wind has no implicit direction. Water requires an explicit sample. Select one hull flotation provider. Cloth supplies sail loads directly or through a single script relay.

### Physical separation

Assign a leaf module or wheel a positive mass, `solid` box half-extents, a `release` body ID and a separate `visual.id` for its attached mesh. `vehicleAttachments` supplies poses while connected. Merge the `actors` of `vehicleRelease` into gameplay changes at release. The prepared independent body receives the mount velocity and prior spin. The guest verifies the handoff, disconnects the actuator and submits one mass replacement. A bare detach of a massive part without enabling its independent body rolls back the tick. Zero-mass logical parts need no independent body. Reconnection policy and collision layers belong to the project.

For a chassis with explicit principal moments in kg·m², supply `inertia:[200,300,440]` and an optional unit XYZW quaternion `inertiaOrientation`. The quaternion maps those principal axes into the chassis frame. All centers and attachment positions stay in chassis coordinates. Without explicit moments the recipe uses the box implied by `halfExtents` and `mass`.

Both the Psychoscript resolver and the installed planner rotate each module’s inertia into the body frame, account for its offset from the assembled center and include the cross terms. `preview.inertia` returns the diagonal in body axes. `preview.offDiagonal` contains the YZ, ZX and XY entries. `preview.principal` and `preview.inertiaOrientation` describe the same tensor in principal axes. The corresponding body properties are `inertia` and `inertiaOrientation`. The identity quaternion can be omitted on the body.

On a passive release the guest rebuilds the retained tensor once from the remaining parts. A new frame preserves the instantaneous rigid velocity field. Each detached body inherits the angular velocity and its own mount velocity. The solver applies no separation impulse. Multiple parts can depart in one tick. The caller needs the `body.mass` grant and owns the release bodies. The simulation rejects a mismatched tensor or child center with status 46, a combined attach and release with 47, and an invalid principal frame with 48. A failed transaction leaves the preceding committed tick intact.

A passive release is checked in the incoming mass center’s rest frame. The guest compares rotational energy before release to the sum of component spin and relative drift energy after release, before contact integration. An absolute change above 0.1% of the incoming spin energy plus 0.0001 J aborts the tick with status 49. Inspect `Mass.handoffTick` and `Mass.handoffEnergy` for the last accepted release. The four entries give before, after, signed change and the allowed absolute change, all in joules.

Inspect `Mass.currentPrincipal`, `Mass.currentOrientation`, `Mass.currentInertia` and `Mass.mask` on the root. In `play.actors`, request `inertiaOrientation` alongside `inertia`, `rotation`, `worldCenterOfMass`, `velocity`, `angularVelocity` and `mass`. Compare the sum of every enabled body’s spin and orbital angular momentum. A torque-free body can change angular velocity as its axes turn. The force-free fixture checks the whole step around a release, including numerical integration. It allows 0.01 kg·m/s linear drift, 0.03 kg·m²/s angular drift and a kinetic-energy difference up to 0.001 times the original rotational energy plus 0.01 J. These tolerances apply to the fixture. Powered changes and collisions can do work.

## Capacity and verification

Up to 16 active roots, 12 wheels, 12 additional modules and 12 prepared release bodies per root. A stage admits 128 wheel or hover probes. Estimate 22,500 fuel per root plus 12,500 per configured wheel and 4,200 per configured module. The pre-physics ceiling is 2.5 million, post-physics 100,000, 4,096 imports and 3,000 outputs per hook. These are rejection limits. Actual work varies with contacts. The schema gives typed byte costs. The manifest declares method limits. The engine allows 64 calls shared across a tick.

```sh
python3 -B tests/assembly.py
node tests/orientation.mjs
python3 -B tests/offaxis.py "$out/offsets.json" --count 64
python3 -B tests/dynamics.py
python3 -B tests/modules.py
python3 -B tests/removal.py
python3 -B tests/separation.py "$out/pod" --browser
python3 -B tests/fleet.py "$out/lanes" --network --browser
```

The fleet test writes native checkpoints, compressed contacts per tick, a bare-body comparison and browser timings. Set `PROFILE=standard` for 1920 × 1080 or use compact 1280 × 720. This short diagnostic does not establish a supported performance profile. The separation test checks the rendered part before and after release, including pixel samples. Test assertions specify initial conditions and tolerances. Use fresh output directories.

To remove the guest, unbind project components and scripts, then call `plugin.package.remove` against the new revision. Running sessions remain pinned. Core rigid bodies, joints and buoyancy remain available. To rebuild from reviewed sources use `python3 -B build.py` with the SDK and repository tools.
