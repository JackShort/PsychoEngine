# Oriented principal inertia

A body's collision shape and its mass distribution can have different axes. A diagonal record is enough to describe the distribution when it also carries the orientation of those axes. Set `Body.inertia` to three principal moments in kg·m² about the mass center. Set `Body.inertiaOrientation` to the unit XYZW quaternion mapping the corresponding principal axes into **local body axes**.

For example, a uniform rotor can sit diagonally inside an axis-aligned case. Changing the rotor's basis does not rotate the case, collider, entity origin, attachment points or center of mass.

```json
{
  "kind": "dynamic",
  "shape": {"type":"box","halfExtents":[1,0.4,0.9]},
  "mass": 4,
  "inertia": [2,4,5],
  "inertiaOrientation": [0,0,0.38268343,0.92387953],
  "centerOfMass": [0.1,0,0]
}
```

This rotates the first axis 45° around local Z. The resulting tensor in body axes is `[[3,-1,0],[-1,3,0],[0,0,5]]`. With the body at identity, a world angular impulse of `[8,0,0]` therefore adds `[3,1,0]` radians per second to the angular velocity.

## Read and change at a committed tick

Psychoscript sees the principal triple and its orientation on `f.actors[id]` or the SDK `Body` component. Include `inertiaOrientation` if `play.sdk.actorView.fields` selects individual fields. Reading `worldCenterOfMass` in a behavior also requires `Transform` access. Use `play.actors` with the same field names for CLI or MCP inspection.

```js
function step(f) {
  const b = f.actors.load
  const state = {
    readMass:b.mass,
    moments:b.inertia,
    axes:b.inertiaOrientation,
    center:b.worldCenterOfMass
  }
  if (f.tick === 1) {
    return {state, actors:{load:{
      inertia:[400,500,650],
      inertiaOrientation:[0,0.25881905,0,0.96592583]
    }}}
  }
  return {state}
}
return {step}
```

The same fields work in a combined `massProperties` change or a mass action. Supply `inertia` together with a new orientation. Specifying moments alone selects the identity basis. Omitting both leaves the basis unchanged. Setting `autoInertia:true` resets both to the shape-derived model. `centerOfMass` remains in body axes, measured in metres from the entity origin. Primitive shapes use identity axes for automatic inertia. A [convex solid](convex.md) or [compound assembly](compound.md) computes the principal basis from its volume distribution and the chosen `centerOfMass`.

Default `keep:"velocity"` preserves the instantaneous rigid velocity field. Choose `keep:"momentum"` for a closed system whose linear and angular momentum should stay fixed while its mass distribution changes. Neither mode guarantees constant kinetic energy for arbitrary changes. See [changing mass properties](mass-properties.md) for the velocity and torque conventions.

## Simulation extensions

`plugin.inspect` exposes `host.simulation.massFrame`, the import permissions and the SDK files. The additive ABI 2 operations use a 48-byte little-endian record aligned to four bytes. The C type is `PsyMassFrame` and the Rust type is `MassFrame`.

| Offset | Type | Field |
| --- | --- | --- |
| 0 | float | `mass` in kg |
| 4 | float[3] | `inertia` in principal axes |
| 16 | float[3] | `center_of_mass` in body axes |
| 28 | uint32 | `flags` with `AUTO_INERTIA = 1` and `KEEP_MOMENTUM = 2` |
| 32 | float[4] | `inertia_orientation` in XYZW order |

`psy_v2.mass_frame(entity,out)` needs `body.read`. It returns the phase-entry frame, or zero for an entity without a body. `psy_v2.set_mass_frame(entity,in)` needs `body.mass`. It queues a complete replacement in `prePhysics` on an enabled dynamic body with an owned component binding. Use `[0,0,0,1]` to request automatic moments, or echo the current derived quaternion on an automatic convex or compound body. A zero quaternion is invalid. An invalid frame, a second writer including an old mass write, a trap or the wrong phase aborts the tick. The following guest supplies a rotated frame, then lets a query inspect both APIs.

```rust
#![no_std]
#[path="sdk/mod.rs"] mod api;
use api::*;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! { core::arch::wasm32::unreachable() }

#[unsafe(no_mangle)]
pub extern "C" fn step(token:u32) -> i32 {
    let id = key("load");
    let Some(mut part) = mass_frame(id) else {return 1};
    if token == key("measure") {
        let Some(old) = mass(id) else {return 1};
        result(key("moments"), &part.inertia);
        result(key("axes"), &part.inertia_orientation);
        result(key("legacy"), &old.inertia);
    } else if token == PRE_PHYSICS && frame().tick == 4 {
        part.mass = 800.;
        part.inertia = [300.,500.,580.];
        part.inertia_orientation = [0.,0.,0.38268343,0.92387953];
        part.center_of_mass = [0.1,0.,-0.1];
        part.flags = KEEP_MOMENTUM;
        set_mass_frame(id, part);
    }
    0
}
```

Declare imports `psy_v2.mass_frame`, `psy_v2.set_mass_frame`, `psy_v2.mass`, `psy_v2.result` and `psy_v2.frame`. Grant `body.read`, `body.mass`, `method.write` and `time.tick`. Declare `prePhysics`, a component binding on `load` and a query `measure` with `moments:vec3`, `axes:quat` and `legacy:vec3` results. Query the installed extension with `f.extension("basis").methods.measure({})`. The [integration test](../tests/mass-frames.py) compiles both examples and exercises the public commands.

## Reconstructing the tensor

Let `R` be the body's world orientation, `B` the principal-to-body orientation and `D` the diagonal matrix of principal moments. The world tensor is `(R B) D (R B)ᵀ`. The inverse uses reciprocal moments in the same basis. In a planar scene the effective moment about the normal `n` is `nᵀ I n`. Principal axes may tilt away from the plane without tilting the body pose. The orientation is also used for applied torques, contact impulses, constraints, wheel loads and free rotation.

The 128-byte `Body` guest record and 32-byte `MassProperties` remain unchanged. Their `inertia` reads contain the diagonal **in body axes**, so the example guest's `legacy` result is `[400,400,580]`. The products of inertia are absent. A legacy `set_mass` explicitly writes an aligned frame. Use the new pair for any read-modify-write that must retain a rotated basis. Blank and identity frames use the same serialized physics checkpoint representation as an aligned body.

## Reproduce the measurements

The [recorded checks](evidence/mass-frames-188.json) use blank projects, public commands and the exported player. The [pair test](../tests/mass-pairs.py) constructs ten independent assemblies from two cuboids each. It computes the parallel-axis terms and diagonalizes the combined tensor outside the solver. All ten separate at tick 61 in free flight. Each child starts with its point velocity and the assembly spin. The test uses no compensating impulse. It compares both bodies' combined momentum and energy against tick 60, then restores tick 60 and replays through tick 68.

| Maximum absolute change | Diagonal control | Principal frame |
| --- | ---: | ---: |
| Linear momentum, kg·m/s | 0.000611 | 0.000486 |
| Angular momentum, kg·m²/s | 152.825 | 0.000927 |
| Kinetic energy, fraction of initial | 0.054752 | 0.000000478 |

The control drops the off-diagonal entries when authoring the combined body. Eight control cases exceeded the angular tolerance of 0.03 kg·m²/s. All ten full frames passed. The aligned control's final digest matched the preceding host. These numbers describe the tested masses, spins and offsets. They do not bound errors for arbitrary inertia ratios or contact loads.

The guest and pair tests restored checkpoints in native playback, the exported Wasm module and muted Chromium. The existing legacy mass test also compared 77 native and Wasm states byte for byte. The browser check runs the shipped gameplay API without rendering a scene.

From the engine root, choose a matching host and player. The browser option requires local loopback access. Omit it for native and Node Wasm checks.

```sh
HOST=target/release/engine
CLIENT=target/client
python3 -B tests/mass-frames.py --engine "$HOST" --client "$CLIENT" --browser
python3 -B tests/mass-pairs.py --engine "$HOST" --client "$CLIENT" --browser
MASS_DIAGONAL_CONTROL=1 python3 -B tests/mass-pairs.py --engine "$HOST"
cargo build -p world --features compiler --example trace
python3 -B tests/mass-properties.py --engine "$HOST" --client "$CLIENT"
```
