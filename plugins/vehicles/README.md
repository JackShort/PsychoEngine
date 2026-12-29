# Vehicles

Cars, boats, aircraft, hovercraft and tugs built from wheels, engines, propellers, wings and thrusters. The engine moves the bodies. This plugin computes their forces at 60 Hz and keeps controls, gears and damage.

## Use it

- `vehicles.configure` turns the plugin on for a project and `vehicles.clear` removes it. `vehicles.create` starts a recipe from a preset such as `sports-car`, `vehicles.edit` changes its parts and `vehicles.plan` returns its components and cost. Put them on an entity under `PluginData`, such as `"vehicles.Vehicle"`.
- Every command is listed by `engine api`. `sdk.types` lists the methods of the game script with their arguments.
- In the game script, `f.plugin("vehicles").methods` has the queries and commands. A query answers at once with the state of the tick before. A command takes a unique key first and answers in `f.results[key]` on the next tick.

## Examples

- [use.psy](examples/use.psy) drives a car across flat ground.
- [drive.psy](examples/drive.psy) is a road course with a car.
- [boat.psy](examples/boat.psy) has a motor boat on the water of the Ocean plugin.
- [flight.psy](examples/flight.psy) flies an aircraft from takeoff to parking.

Run `use.psy` with `script.run` in a blank project. The others are whole scenes. This builds one, plays its routes and opens a preview.

```sh
./scripts/with-env python3 scripts/author.py plugins/vehicles/examples/drive.psy --out target/scene --preview
```

## Step and inspect

Local +X is right, +Y up and −Z forward. Positive steering turns right. Distances are metres, times seconds, forces newtons, moments N·m, power kW, angles radians, angular speed rad/s except explicitly named RPM.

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

A part that breaks off needs its own body, prepared and disabled. Enable it in the tick of `detach`, with the pose and velocity of its mount.

For a chassis with explicit principal moments in kg·m², supply `inertia:[200,300,440]` and an optional unit XYZW quaternion `inertiaOrientation`. The quaternion maps those principal axes into the chassis frame. All centers and attachment positions stay in chassis coordinates. Without explicit moments the recipe uses the box implied by `halfExtents` and `mass`.

`preview.inertia` returns the diagonal in body axes. `preview.offDiagonal` contains the YZ, ZX and XY entries. `preview.principal` and `preview.inertiaOrientation` describe the same tensor in principal axes. The corresponding body properties are `inertia` and `inertiaOrientation`. The identity quaternion can be omitted on the body.

A new frame preserves the instantaneous rigid velocity field. Each detached body inherits the angular velocity and its own mount velocity. The solver applies no separation impulse. Multiple parts can depart in one tick. A failed transaction leaves the preceding committed tick intact.

Inspect `Mass.currentPrincipal`, `Mass.currentOrientation`, `Mass.currentInertia` and `Mass.mask` on the root. In `play.actors`, request `inertiaOrientation` alongside `inertia`, `rotation`, `worldCenterOfMass`, `velocity`, `angularVelocity` and `mass`. Compare the sum of every enabled body’s spin and orbital angular momentum. A torque-free body can change angular velocity as its axes turn. Powered changes and collisions can do work.

## Capacity

Wheel and hover probe storage grows on demand without a fixed 128-probe ceiling, bounded only by explicit project `budgets` (`maxVehicles`, `maxWheels`, `maxProbes`, `maxFuel`). The cost of a vehicle varies with its contacts. `vehicles.plan` estimates it.
