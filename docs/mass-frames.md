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

A script reads the principal triple and its orientation from the `Body` component. Reading `worldCenterOfMass` in a behavior also requires `Transform` access. Use `play.actors` with the same field names for CLI or MCP inspection.

```venom
@derive(std.Json)
pub struct State { pub load: Option<Load> = .None }

@derive(std.Json)
pub struct Load { pub mass: f32, pub inertia: [f32; 3], pub inertiaOrientation: [f32; 4], pub worldCenterOfMass: [f32; 3] }

@derive(std.Json)
struct Frame { inertia: [f32; 3], inertiaOrientation: [f32; 4] }

pub fn step(mut s: State, mut f: pe.Frame) {
    s.load = f.read<str, Load>("load", "Body")
    if f.tick == 1u32 {
        f.change("load", Frame {
            inertia: [400.0f32, 500.0f32, 650.0f32]
            inertiaOrientation: [0.0f32, 0.25881905f32, 0.0f32, 0.96592583f32]
        })
    }
}
```

The same fields work in a combined `massProperties` change or a mass action. Supply `inertia` together with a new orientation. Specifying moments alone selects the identity basis. Omitting both leaves the basis unchanged. Setting `autoInertia:true` resets both to the shape-derived model. `centerOfMass` remains in body axes, measured in metres from the entity origin. Primitive shapes use identity axes for automatic inertia. A [convex solid](convex.md) or [compound assembly](compound.md) computes the principal basis from its volume distribution and the chosen `centerOfMass`.

Default `keep:"velocity"` preserves the instantaneous rigid velocity field. Choose `keep:"momentum"` for a closed system whose linear and angular momentum should stay fixed while its mass distribution changes. Neither mode guarantees constant kinetic energy for arbitrary changes. See [changing mass properties](mass-properties.md) for the velocity and torque conventions.

## Reconstructing the tensor

Let `R` be the body's world orientation, `B` the principal-to-body orientation and `D` the diagonal matrix of principal moments. The world tensor is `(R B) D (R B)ᵀ`. The inverse uses reciprocal moments in the same basis. In a planar scene the effective moment about the normal `n` is `nᵀ I n`. Principal axes may tilt away from the plane without tilting the body pose. The orientation is also used for applied torques, contact impulses, constraints, wheel loads and free rotation.

Blank and identity frames use the same serialized physics checkpoint representation as an aligned body.

## Measured result

The pair test constructed ten independent assemblies from two cuboids each. It computes the parallel-axis terms and diagonalizes the combined tensor outside the solver. All ten separate at tick 61 in free flight. Each child starts with its point velocity and the assembly spin. The test uses no compensating impulse. It compares both bodies' combined momentum and energy against tick 60, then restores tick 60 and replays through tick 68.

| Maximum absolute change | Diagonal control | Principal frame |
| --- | ---: | ---: |
| Linear momentum, kg·m/s | 0.000611 | 0.000486 |
| Angular momentum, kg·m²/s | 152.825 | 0.000927 |
| Kinetic energy, fraction of initial | 0.054752 | 0.000000478 |

The control drops the off-diagonal entries when authoring the combined body. Eight control cases exceeded the angular tolerance of 0.03 kg·m²/s. All ten full frames passed. The aligned control's final digest matched the preceding host. These numbers describe the tested masses, spins and offsets. They do not bound errors for arbitrary inertia ratios or contact loads.

The script of this comparison has since been removed. Run `./scripts/with-env venom test --release packages/world/src/physics_changes_tests.blood packages/world/src/physics_joints_tests.blood` for the current checks of mass edits and tilted principal axes.
