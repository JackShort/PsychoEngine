# Compound rigid bodies

Use `Body.shape.type = "compound"` to move several [convex solids](convex.md) as a single rigid body. A doorway can have a lintel and two posts. A capsule fits between the posts, both feet can rest on the floor, and one impulse on the lintel moves the entire frame. Adjacent and disconnected solids both work.

All vertices use the same body-local coordinates in metres. Bake offsets and rotations into those coordinates first. Use one body transform, mass frame, velocity, friction, restitution, layer, mask and sensor policy. The same shape works for static, kinematic and dynamic 3D bodies. Parts have no independent transforms, triggers or joints.

## Inspect the geometry before placing it

Submit this request to `geometry.compound` over CLI, MCP or Psychoscript. The two tetrahedra share the triangle in the XY plane.

```json
{
  "items": [{
    "shape": {
      "type": "compound",
      "parts": [
        {"type":"convex","vertices":[[0,0,0],[1,0,0],[0,1,0],[0,0,1]],
         "triangles":[[0,2,1],[0,1,3],[0,3,2],[1,2,3]]},
        {"type":"convex","vertices":[[0,0,0],[1,0,0],[0,1,0],[2,2,-1]],
         "triangles":[[0,1,2],[0,3,1],[0,2,3],[1,3,2]]}
      ]
    },
    "mass": 8
  }]
}
```

The read-only response reports a total volume of 1/3 m³, centroid `[0.5,0.5,0]` and two parts of 4 kg each. `parts` preserves input order. Each row includes `index`, `firstVertex`, `vertices`, `firstTriangle`, `triangles`, `volume`, `centroid` and `mass`. Totals of merged faces and real edges count each part separately, including its shared boundary. `frame` gives the aggregate tensor, principal moments and orientation about the requested local `centerOfMass`. `centered` gives those values at the geometric centroid. The body pivot defaults to the local origin. Set `Body.centerOfMass` to `centered.centerOfMass` to rotate around the centroid.

The automatic mass frame uses one uniform density. Each part contributes in proportion to its volume. Parallel-axis terms preserve the distances between parts and the chosen pivot. An assembly with dense ballast or a hollow shell can supply its own [principal moments and frame](mass-frames.md). Buoyancy checks each part’s centroid against the water footprint, clips the part to its local surface plane and weights the result by its volume share. Hydrology also applies forces at the submerged centroids. The default flat-water model uses just the aggregate submerged fraction.

The [public fixture](../tests/compound.py) checks a pair of one-metre cubes at local x = ±3 m. The pivot at x = 53 m lies on dry ground. One cube sits half submerged in a basin at x = 50 m and the other is dry. A quarter of the total volume is submerged, so `buoyancy:4` balances gravity. With terrain collision disabled to isolate the water force, the frame stayed at y = 0 through tick 140. An identical dry control at x = 65 m fell 26.70 m.

## Bounds and contact policy

- Supply 1–16 `convex`, [`cylinder` or `cone`](collision-shapes.md#in-a-compound-body) parts, up to 256 vertices and 496 triangles combined. Each convex part has its own zero-based indices, 4–64 vertices, 4–124 triangles and a closed outward-wound boundary. Cylinder and cone parts add no vertices or triangles. Other shape types and nested compounds are rejected.
- Every local coordinate and each component of `centerOfMass` must be within ±1,000 m. Each part needs a finite volume above 10⁻¹⁵ m³. Body mass must be between 0.001 and 1,000,000 kg. Dynamic principal moments must each be between 10⁻¹² and 10¹³ kg·m² and satisfy the triangle inequalities. Very small or thin dynamic solids can fail that check even when their geometric measurements are valid.
- Interior overlap fails validation, including complete containment. Shared faces, edges and vertices are permitted. A separating-axis test distinguishes true penetration from overlapping bounding boxes. At a seam, a neighboring solid suppresses a contact direction that would push an object sideways across a continuous face. A query starting inside a join still detects the body.
- The test allows a small rounding tolerance for f32 input. For each part let `r = max(10⁻¹⁰ m, 2⁻²³ × max(2 × largest absolute coordinate, 4 × longest bounding-box span))` and `d` be the minimum distance from its centroid to a face plane. A pair uses `min(max(r₁,r₂), 10⁻⁴ × min(d₁,d₂))`. `contactTolerance` is the largest pair tolerance in metres, or zero for one part. An overlap error gives the failing pair, depth and its own tolerance. Author shared vertices identically where possible.

## Cook a concave source

Use `geometry.collision` with `buffers:true` and `items:[{mesh:{positions,indices},settings:{kind:"compound",maxShapes:8}}]`. Existing `asset`, `visual` and `entity` sources also work. The bounded decomposition must fit the requested part budget and the limits above. The output has a single `shape` and a fitted `translation` and `rotation`. Apply all three together. Without buffers, inspect the part, vertex and triangle counts. The 243-ray `queryCost` profile counts broad-phase body checks separately from individual part tests. One body can contribute zero, one or several part tests to a ray. `slice:{shape:0}` requests the full selected assembly.

Use `geometry.fit` to install the recipe as a static root by default. To make it move, supply `recipe.body.kind` as `"dynamic"` or `"kinematic"`. Keep the body origin or choose its centre explicitly. Review the fit diagnostics and cast through important openings. A decomposition fit is an approximation and can fill small details. Use authored convex parts for exact cuts. The existing `"decompose"` setting continues to return separate static triangle meshes.

## Probe an opening and move through it

Use `geometry.query` against an authored revision, `physics.query` against a running world or `f.scene` with gameplay SDK 1. The body is a valid sweep or overlap source and a target. A hit returns the body ID once even if several parts are touched. The solver uses a shared contact patch and emits one contact event per body pair.

The following example places the doorway at `[-6,0,0]`. A kinematic capsule starts at `[-6,0,2]`. The ray looks for the right post while the capsule moves 4 m through the opening in 32 ticks. A separate dynamic assembly named `sample` at `[8,3,0]` supplies the guest query below. An impulse above its geometric centre on tick 5 both spins and translates it. The fixture also tests two stacked walkways in a single static body at x = 30. A second actor named `courier` navigates the lower deck. Specifying y = 3 selects the upper deck and crossing between them requires a connection.

```js
function step(f) {
  const clear = {type:"sweep", shape:{type:"capsule",radius:0.18,halfHeight:0.6},
                 translation:[-6,0,2], displacement:[0,0,-4], filter:{ignore:"walker",terrain:false}}
  const post = {type:"ray", origin:[-4.5,0,2], direction:[0,0,-1], distance:4, filter:{terrain:false}}
  const [opening,side] = f.scene([clear,post])
  const guest = f.extension("solids").methods.measure({})
  const state = {guest, blockers:opening.length, post:side[0].id, distance:side[0].distance}
  const move = {type:"moveAndSlide",value:{displacement:[0,0,-0.125]}}
  const actors = {}
  if (f.tick <= 32) actors.walker = {actions:[move]}
  if (f.tick === 5) {
    const value = {point:[8,4.5,0], impulse:[0,0,2]}
    actors.sample = {actions:[{type:"impulseAt",value}]}
  }
  if (f.actors.courier) {
    actors.courier = {navigate:{to:[34.25,0,0.25],speed:5}}
    state.route = f.actors.courier.navigation?.status || "start"
    state.support = f.actors.courier.movement?.support || ""
  }
  return {state,actors}
}
return {step}
```

## Simulation ABI 2

Check that `plugin.inspect` reports `host.simulation.compound.shape = 6` before installing a reader. `Body.shape` uses Rust `COMPOUND` or C11 `PSY_COMPOUND`, value 6. `Body.dimensions[0]` is the part count as f32. `vertices` and `triangles` give total counts. `body.read` permits header access. `body.mesh` permits indexed geometry reads through the existing `psy_v2.mesh` import. Start and capacity count records.

| Kind | Rust helper | Record |
| --- | --- | --- |
| 0 | `mesh_vertices` | Three f32 coordinates in metres, concatenated in part order |
| 1 | `mesh_triangles` | Three u32 indices rebased to the concatenated vertex array |
| 2 | `mesh_parts` | Four u32 values in the order first vertex, vertex count, first triangle, triangle count |

The import returns the number of complete rows written. In C11 the same query can use a stack buffer.

```c
#include "psy_v2.h"

int32_t read_parts(uint32_t id, uint32_t ranges[16][4]) {
    PsyBody b = {0};
    if (!psy_v2_body(id, (uintptr_t)&b, 0, 0, 0)) return 0;
    if (b.shape != PSY_COMPOUND) return 0;
    int32_t n = psy_v2_mesh(id, 2, (uintptr_t)ranges, 16, 0);
    return n == (int32_t)b.dimensions[0] ? n : -1;
}
```

The [C11 test](../tests/compound-c11.py) fetches the public header over MCP, compiles this reader to WebAssembly, installs it and compares the returned words against the `geometry.compound` report. Run `python3 -B tests/compound-c11.py --engine target/release/engine` with a Wasm-capable Clang and either `wasm-ld` or the linker included with Rust. [Development host 201](evidence/compound-c11-201.json) returned all three ranges exactly.

In a cast with `scene.query`, set `Query.shape = COMPOUND` and `Query.ignore` to a component-bound compound body. The query borrows that geometry at the proposed pose and excludes its source from hits. Target bodies need no such binding.

This guest checks the topology of three eight-vertex solids, then sweeps the assembly past the centre sphere to the sphere under the right post. The `prePhysics` system changes the mass from 5 to 6 kg on tick 3, preserving automatic inertia. The `measure` query reads the committed result. See [the executable fixture](../tests/compound.py) for component bindings, grants, imports and method definitions.

```rust
#![no_std]
#[path="sdk/mod.rs"] mod api;
use api::*;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! { core::arch::wasm32::unreachable() }

#[unsafe(no_mangle)]
pub extern "C" fn step(token:u32) -> i32 {
    let id = key("sample");
    let Some(mut m) = mass_frame(id) else { return 0 };
    if token == PRE_PHYSICS && frame().tick == 3 {
        m.mass = 6.;
        set_mass_frame(id, m);
    }
    if token == key("measure") {
        let b = body(id).unwrap();
        assert!(b.shape == COMPOUND && b.dimensions[0] == 3.);
        assert!(b.vertices == 24 && b.triangles == 36);
        let mut ranges = [[0;4];3];
        assert!(mesh_parts(id,0,&mut ranges) == 3);
        assert!(ranges == [[0,8,0,12],[8,8,12,12],[16,8,24,12]]);
        assert!(mesh_parts(id,2,&mut ranges) == 1 && ranges[0] == [16,8,24,12]);
        assert!(mesh_parts(id,3,&mut ranges) == 0);
        let mut tri = [[0;3];2];
        assert!(mesh_triangles(id,11,&mut tri) == 2 && tri[1] == [8,10,9]);
        assert!(mesh_triangles(id,24,&mut tri) == 2 && tri[0] == [16,18,17]);
        let mut v = [[0.;3];1];
        assert!(mesh_vertices(id,8,&mut v) == 1 && v[0] == [1.,-1.5,-0.3]);
        let query = Query {
            kind:SWEEP, shape:COMPOUND, ignore:id, position:[0.,0.,3.],
            rotation:[0.,0.,0.,1.], displacement:[0.,0.,-6.],
            layer:u32::MAX, mask:u32::MAX, ..Default::default()
        };
        let mut hits = [Hit::default();2];
        assert!(cast(&query,&mut hits) == 1 && hits[0].id == key("ramp"));
        result(key("distance"), &hits[0].distance);
        result(key("mass"), &m.mass);
        result(key("axes"), &m.inertia_orientation);
        result(key("moments"), &m.inertia);
    }
    0
}
```

Run `python3 -B tests/compound.py --engine target/release/engine --client target/client --browser` to verify the examples, a concave cook, the live controller, native snapshots and the exported player. `cargo test -p world --features compiler --lib compound` exercises touching at different scales, invalid geometry, mass and water calculations, seams, angular casts, sensors and support on terrain and triangle meshes.

[Native 201 and web 200](evidence/compound-201-200.json) passed all 11 state checks through tick 140, with 10 restore continuations in Node and Chromium. The courier arrived on the lower deck, the upper deck had its own route, and a cross-deck path failed as expected. The moving frame’s centre of mass stayed within 0.000005 m of the calculated position. These are development builds. The earlier sealed core 197 supports individual convex solids. Use a build that advertises `geometry.compound` for assemblies.

## Release two bodies that share a seam

The [release test](../tests/compound-release.py) pairs two L-shaped solids on a stepped seam. Each starts as a separate, awake dynamic body with zero gravity and continuous collision detection enabled. One solid is rotated 180° in the other’s local XY plane. Both are then turned about world Y. Their bounding boxes intersect and their interiors remain disjoint. The test repeats the arrangement at 0.01×, 1× and 10×, giving overall widths of 4 cm, 4 m and 40 m.

Run `python3 -B tests/compound-release.py --engine target/release/engine --client target/client --browser`. In the [201 and 200 run](evidence/compound-release-201-200.json), all three pairs registered contact on tick 1 and remained stationary through tick 12. The metre-scale control using enclosing boxes shifted 0.394 m per body. Equal and opposite central impulses on tick 13 sent the assemblies apart. The largest position error at tick 60 was below 0.052 mm. Reversing the velocities on tick 61 produced a new contact and a positive impact impulse for every pair on tick 108. All nine state checks and eight restore continuations matched in Node and Chromium through tick 120.

## Check existing primitive workloads

Use two matching-platform native release executables. Replace the first path below with the earlier build.

```sh
python3 -B tests/physics-legacy.py --baseline /path/to/earlier/engine \
    --engine target/release/engine --pairs 12 --mixed
```

The test profiles 48 awake spheres, boxes and capsules in separate worlds. Each scene steps 128 ticks, with six continuous bodies and a static floor. `run.profile` measures `cpu.physics` over ticks 33 through 127. Pairs alternate execution order. The report includes per-trial medians and p95 values, median per-build times and the median of paired relative changes. The final simulation hash must match for each pair. The optional `--mixed` check drops three layers of offset spinning bodies onto one another and compares seven intermediate and final state hashes. Use the same clock and comparable machine load when interpreting the times.

A first [193 to 198 comparison](evidence/physics-legacy-193-198.json) found paired p50 increases of 6.31% for spheres, 1.15% for boxes and 13.29% for capsules. This led to changes in segment projection, rotation about a centred pivot and the handling of zero positional corrections. Two fresh 12-pair comparisons against the updated host checked the three final state hashes and seven mixed-pile checkpoints. All matched.

| Shape | Host 193 median p50 (ms) | Host 201 median p50 (ms) | [193 to 201 paired p50](evidence/physics-legacy-193-201.json) | [198 to 201 paired p50](evidence/physics-legacy-198-201.json) |
| --- | ---: | ---: | ---: | ---: |
| Sphere | 0.12746 | 0.10885 | −14.90% | −20.63% |
| Box | 0.57923 | 0.55069 | −4.39% | −3.53% |
| Capsule | 0.22794 | 0.21908 | −3.25% | −13.74% |

Absolute times in the table come from the 193 and 201 run. Each percentage uses its own interleaved pairs. Negative percentages indicate less time in the physics step. The timings describe these workloads on one shared development machine. Other work on the machine can affect individual samples, especially p95.

