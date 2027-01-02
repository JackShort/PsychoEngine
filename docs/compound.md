# Compound rigid bodies

Use `Body.shape.type = "compound"` to move several [convex solids](convex.md) as a single rigid body. A doorway can have a lintel and two posts. A capsule fits between the posts, both feet can rest on the floor, and one impulse on the lintel moves the entire frame. Adjacent and disconnected solids both work.

All vertices use the same body-local coordinates in metres. Bake offsets and rotations into those coordinates first. Use one body transform, mass frame, velocity, friction, restitution, layer, mask and sensor policy. The same shape works for static, kinematic and dynamic 3D bodies. Parts have no independent transforms, triggers or joints.

## Inspect the geometry before placing it

Submit this request to `geometry.compound` over the CLI, MCP or an authoring script. The two tetrahedra share the triangle in the XY plane.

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

The public fixture checks a pair of one-metre cubes at local x = ±3 m. The pivot at x = 53 m lies on dry ground. One cube sits half submerged in a basin at x = 50 m and the other is dry. A quarter of the total volume is submerged, so `buoyancy:4` balances gravity. With terrain collision disabled to isolate the water force, the frame stayed at y = 0 through tick 140. An identical dry control at x = 65 m fell 26.70 m.

## Bounds and contact policy

- Supply 1–256 `convex`, [`cylinder` or `cone`](collision-shapes.md#in-a-compound-body) parts, up to 16,384 vertices and 32,768 triangles combined. Each convex part has its own zero-based indices, 4–256 vertices, 4–508 triangles and a closed outward-wound boundary. Cylinder and cone parts add no vertices or triangles. Other shape types and nested compounds are rejected.
- Every local coordinate must be within ±10,000 m and each component of `centerOfMass` within ±1,000 m. Each part needs a finite volume above 10⁻¹⁵ m³. Body mass must be between 0.001 and 1,000,000 kg. Dynamic principal moments must each be between 10⁻¹² and 10¹³ kg·m² and satisfy the triangle inequalities. Very small or thin dynamic solids can fail that check even when their geometric measurements are valid.
- Interior overlap fails validation, including complete containment. Shared faces, edges and vertices are permitted. A separating-axis test distinguishes true penetration from overlapping bounding boxes. At a seam, a neighboring solid suppresses a contact direction that would push an object sideways across a continuous face. A query starting inside a join still detects the body.
- The test allows a small rounding tolerance for f32 input. For each part let `r = max(10⁻¹⁰ m, 2⁻²³ × max(2 × largest absolute coordinate, 4 × longest bounding-box span))` and `d` be the minimum distance from its centroid to a face plane. A pair uses `min(max(r₁,r₂), 10⁻⁴ × min(d₁,d₂))`. `contactTolerance` is the largest pair tolerance in metres, or zero for one part. An overlap error gives the failing pair, depth and its own tolerance. Author shared vertices identically where possible.

## Cook a concave source

Use `geometry.collision` with `buffers:true` and `items:[{mesh:{positions,indices},settings:{kind:"compound",maxShapes:8}}]`. Existing `asset`, `visual` and `entity` sources also work. None of the pieces stands in another one: where two meet they are cut, and with too few pieces for that they become one, which is coarser. A piece with more than 256 corners keeps the 64 that matter most. The output has a single `shape` and a fitted `translation` and `rotation`. Apply all three together. Without buffers, inspect the part, vertex and triangle counts. The 243-ray `queryCost` profile counts broad-phase body checks separately from individual part tests. One body can contribute zero, one or several part tests to a ray. `slice:{shape:0}` requests the full selected assembly.

In the code of a scene, `solid(fitted("gate"))` gives a model this body and `loose(fitted("gate"), 20.0)` one that moves, with its mass. Review the fit diagnostics and cast through important openings. A decomposition fit is an approximation and can fill small details. Every part of a model is where the game shows it at rest, so the leaf of a door gets its piece inside the frame. Use authored convex parts for exact cuts. The existing `"decompose"` setting continues to return separate static triangle meshes.

## Probe an opening and move through it

Use `geometry.query` against an authored revision, `physics.query` against a running world or `f.scene` with gameplay SDK 1. The body is a valid sweep or overlap source and a target. A hit returns the body ID once even if several parts are touched. The solver uses a shared contact patch and emits one contact event per body pair.

The following example places the doorway at `[-6,0,0]`. A kinematic capsule starts at `[-6,0,2]`. The ray looks for the right post while the capsule moves 4 m through the opening in 32 ticks. A separate dynamic assembly named `sample` at `[8,3,0]` is a second body to push. An impulse above its geometric centre on tick 5 both spins and translates it. The fixture also tests two stacked walkways in a single static body at x = 30. A second actor named `courier` navigates the lower deck. Specifying y = 3 selects the upper deck and crossing between them requires a connection.

```venom
@derive(std.Json)
pub struct State { pub blockers: u64 = 0u64, pub post: str = "", pub distance: f32 = 0.0f32, pub support: str = "" }

@derive(std.Json)
struct Capsule { r#type: str, radius: f32, halfHeight: f32 }

@derive(std.Json)
struct Filter { ignore: str, terrain: bool }

@derive(std.Json)
struct Sweep { r#type: str, shape: Capsule, translation: [f32; 3], displacement: [f32; 3], filter: Filter }

@derive(std.Json)
struct Hit { id: str }

@derive(std.Json)
struct Displacement { displacement: [f32; 3] }

@derive(std.Json)
struct Move { r#type: str, value: Displacement }

@derive(std.Json)
struct Push { point: [f32; 3], impulse: [f32; 3] }

@derive(std.Json)
struct Impulse { r#type: str, value: Push }

@derive(std.Json)
struct Standing { support: Option<str> = .None }

@derive(std.Json)
struct Goal { to: [f32; 3], speed: f32 }

pub fn step(mut s: State, mut f: pe.Frame) {
    let clear = Sweep {
        r#type: "sweep", shape: Capsule { r#type: "capsule", radius: 0.18f32, halfHeight: 0.6f32 }
        translation: [-6.0f32, 0.0f32, 2.0f32], displacement: [0.0f32, 0.0f32, -4.0f32]
        filter: Filter { ignore: "walker", terrain: false }
    }
    if f.scene<Sweep, Vec<Hit>>(clear) is .Some(hits) { s.blockers = hits.len() }
    let post = pe.Ray {
        origin: [-4.5f32, 0.0f32, 2.0f32], direction: [0.0f32, 0.0f32, -1.0f32], distance: 4.0f32, terrain: false
    }
    if f.ray_first(post) is .Some(side) {
        s.post = f.name(side.id())
        s.distance = side.distance
    }
    if f.tick <= 32u32 {
        let stride: Vec<Move> = [Move { r#type: "moveAndSlide", value: Displacement { displacement: [0.0f32, 0.0f32, -0.125f32] } }]
        f.set_field("walker", "actions", stride)
    }
    if f.tick == 5u32 {
        let push: Vec<Impulse> = [Impulse { r#type: "impulseAt", value: Push { point: [8.0f32, 4.5f32, 0.0f32], impulse: [0.0f32, 0.0f32, 2.0f32] } }]
        f.set_field("sample", "actions", push)
    }
    if f.find("courier") is .Some(courier) {
        f.set_field(courier, "navigate", Goal { to: [34.25f32, 0.0f32, 0.25f32], speed: 5.0f32 })
        if f.read<pe.Id, Standing>(courier, "Body") is .Some(body) && body.support is .Some(floor) { s.support = floor }
    }
}
```

## Verification

Run `./scripts/with-env venom test --release packages/world/src/physics_hulls_tests.blood`. It exercises parts that touch and overlap, invalid geometry, mass and water calculations, rays and sweeps, and contacts of flat faces.

Native 201 and web 200 passed all 11 state checks through tick 140, with 10 restore continuations in Node and Chromium. The courier arrived on the lower deck, the upper deck had its own route, and a cross-deck path failed as expected. The moving frame’s centre of mass stayed within 0.000005 m of the calculated position. These are development builds. The earlier sealed core 197 supports individual convex solids. Use a build that advertises `geometry.compound` for assemblies.

## Release two bodies that share a seam

The release test pairs two L-shaped solids on a stepped seam. Each starts as a separate, awake dynamic body with zero gravity and continuous collision detection enabled. One solid is rotated 180° in the other’s local XY plane. Both are then turned about world Y. Their bounding boxes intersect and their interiors remain disjoint. The test repeats the arrangement at 0.01×, 1× and 10×, giving overall widths of 4 cm, 4 m and 40 m.

In a run of hosts 201 and 200, whose script has since been removed, all three pairs registered contact on tick 1 and remained stationary through tick 12. The metre-scale control using enclosing boxes shifted 0.394 m per body. Equal and opposite central impulses on tick 13 sent the assemblies apart. The largest position error at tick 60 was below 0.052 mm. Reversing the velocities on tick 61 produced a new contact and a positive impact impulse for every pair on tick 108. All nine state checks and eight restore continuations matched in Node and Chromium through tick 120.

## Check existing primitive workloads

The script of this comparison has since been removed. It took two native release executables for the same platform. The test profiles 48 awake spheres, boxes and capsules in separate worlds. Each scene steps 128 ticks, with six continuous bodies and a static floor. `run.profile` measures `cpu.physics` over ticks 33 through 127. Pairs alternate execution order. The report includes per-trial medians and p95 values, median per-build times and the median of paired relative changes. The final simulation hash must match for each pair. The optional `--mixed` check drops three layers of offset spinning bodies onto one another and compares seven intermediate and final state hashes. Use the same clock and comparable machine load when interpreting the times.

A first 193 to 198 comparison found paired p50 increases of 6.31% for spheres, 1.15% for boxes and 13.29% for capsules. This led to changes in segment projection, rotation about a centred pivot and the handling of zero positional corrections. Two fresh 12-pair comparisons against the updated host checked the three final state hashes and seven mixed-pile checkpoints. All matched.

| Shape | Host 193 median p50 (ms) | Host 201 median p50 (ms) | 193 to 201 paired p50 | 198 to 201 paired p50 |
| --- | ---: | ---: | ---: | ---: |
| Sphere | 0.12746 | 0.10885 | −14.90% | −20.63% |
| Box | 0.57923 | 0.55069 | −4.39% | −3.53% |
| Capsule | 0.22794 | 0.21908 | −3.25% | −13.74% |

Absolute times in the table come from the 193 and 201 run. Each percentage uses its own interleaved pairs. Negative percentages indicate less time in the physics step. The timings describe these workloads on one shared development machine. Other work on the machine can affect individual samples, especially p95.
