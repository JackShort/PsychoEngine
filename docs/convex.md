# Filled convex collision shapes

Use `Body.shape.type = "convex"` for a solid with sloping sides, sharp edges and planar faces. It works on dynamic, kinematic and static 3D bodies, including sensors. A pose in the unused corner of a sloping collider’s bounding box can remain clear. Two cut faces can meet even when their bounding boxes overlap.

## Validate the local solid before placement

Call `geometry.convex` with `items` like the following. The operation is read-only. The CLI, MCP and authoring scripts use the same contract.

```json
{
  "items": [{
    "shape": {
      "type": "convex",
      "vertices": [[0,0,0],[2,0,0],[0,3,0],[0,0,4]],
      "triangles": [[0,2,1],[0,1,3],[0,3,2],[1,2,3]]
    },
    "mass": 5
  }]
}
```

The tetrahedron encloses 4 m³. Its geometric centroid is `[0.5,0.75,1]` in local metres. The response includes `volume`, `centroid`, merged `faces`, physical `edges`, `mass`, `frame` and `centered`. Both frames include `centerOfMass`, `inertia`, `inertiaOrientation` and the symmetric 3×3 `tensor` in kg·m². Mass defaults to one kilogram. `frame` uses the requested local `centerOfMass`, defaulting to the body origin. `centered` uses the geometric centroid rounded to the coordinate precision of a Body.

**Choosing the pivot is explicit.** A shape can sit away from its centre of mass. Author `Body.centerOfMass` using `centered.centerOfMass` for a uniform solid free to rotate around its geometric centroid. Leave the field empty to keep the local origin as the physical centre. The automatic tensor integrates uniform tetrahedral volume, shifts moments to that selected pivot, and derives principal moments and a right-handed XYZW basis. Explicit `inertia` and `inertiaOrientation` override that model. See [mass frames](mass-frames.md) for edit and momentum policies.

Supply 4–256 distinct vertices within ±10,000 metres per coordinate and 4–508 zero-based index triples. Wind every triangle outward by the right-hand rule. Use every vertex. Each edge needs exactly two oppositely directed incidences. The connected, closed boundary must enclose positive volume and lie behind every face plane. Validation rejects open, inward, concave, collapsed and non-manifold input. A small scale-relative tolerance accommodates f32 rounding on planar faces. A split quad’s internal diagonal is absent from contact tests. Body transforms do not rescale physical vertices.

## Cook from a source

For point clouds and imported geometry, call `geometry.collision` with `buffers:true` and `items:[{mesh:{positions:[...]},settings:{kind:"convex"}}]`. A `visual`, `entity` or `asset` can replace the mesh. The response gives each local `shape` and its placement `translation` and `rotation`. Apply that transform with the shape. Passing just the local shape loses the fitted offset. In the code of a scene, `solid(fitted("crate", kind: "convex"))` gives a model this body, and `loose` in place of `solid` one that moves.

A hull above the physical limit keeps the 64 corners that stand out the most, and `simplifiedHulls` in the answer says so. `residuals` tells how far the model then sticks out. Existing `settings.kind:"hull"` and `"decompose"` return static triangle meshes. A single convex fit fills holes and recesses. Use a [compound body](compound.md) to keep several convex regions rigidly connected around an opening. The `compound` fit setting requests a single body with decomposed parts.

## Cast and move

Enable `game.play.sdk.version = 1` for immediate gameplay queries. Use `physics.query` on a running scene or `geometry.query` on an authored revision. Sphere, capsule, box, convex and compound shapes can all be sources or targets. Triangle meshes on static or kinematic bodies are targets only. A ray reports the closest surface per body. Filters, layers, sensors and hit ordering use the same rules as [other scene queries](scene-queries.md).

This script tests a sloping obstacle at the origin. The prisms on the right start with complementary faces touching. A later impulse separates them. A thin kinematic rotor crosses a sensor between integration endpoints on tick 6.

```venom
@derive(std.Json)
pub struct State { pub first: str = "", pub distance: f32 = 0.0f32, pub corner: u64 = 0u64 }

@derive(std.Json)
struct Prism { r#type: str, vertices: Vec<[f32; 3]>, triangles: Vec<[u32; 3]> }

@derive(std.Json)
struct Ignore { ignore: str }

@derive(std.Json)
struct Sweep { r#type: str, shape: Prism, translation: [f32; 3], displacement: [f32; 3], filter: Ignore }

@derive(std.Json)
struct Ball { r#type: str, radius: f32 }

@derive(std.Json)
struct Overlap { r#type: str, shape: Ball, translation: [f32; 3] }

@derive(std.Json)
struct Hit { id: str, distance: f32 }

@derive(std.Json)
struct Spin { r#type: str, value: [f32; 3] }

pub fn step(mut s: State, mut f: pe.Frame) {
    let shape = Prism {
        r#type: "convex"
        vertices: [[0.0f32, 0.0f32, 0.0f32], [2.0f32, 0.0f32, 0.0f32], [0.0f32, 3.0f32, 0.0f32], [0.0f32, 0.0f32, 4.0f32]]
        triangles: [[0u32, 2u32, 1u32], [0u32, 1u32, 3u32], [0u32, 3u32, 2u32], [1u32, 2u32, 3u32]]
    }
    let fall = Sweep {
        r#type: "sweep", shape, translation: [0.0f32, 3.0f32, 0.0f32], displacement: [0.0f32, -5.0f32, 0.0f32]
        filter: Ignore { ignore: "sample" }
    }
    if f.scene<Sweep, Vec<Hit>>(fall) is .Some(hits) && hits.len() > 0u64 {
        s.first = hits[0].id.clone()
        s.distance = hits[0].distance
    }
    let corner = Overlap { r#type: "overlap", shape: Ball { r#type: "sphere", radius: 0.05f32 }, translation: [0.8f32, 0.8f32, 0.0f32] }
    if f.scene<Overlap, Vec<Hit>>(corner) is .Some(hits) { s.corner = hits.len() }
    if f.tick == 1u32 {
        let spin: Vec<Spin> = [Spin { r#type: "angularImpulse", value: [0.5f32, 0.7f32, -0.2f32] }]
        f.set_field("sample", "actions", spin)
    }
    if f.tick == 6u32 { f.set_rotation("rotor", [0.0f32, 0.70710678f32, 0.0f32, 0.70710678f32]) }
    if f.tick == 13u32 { f.impulse("right", [1.5f32, 1.5f32, 0.0f32]) }
}
```

## Limits and verification

Convex solids use face and edge axes, clipped contact patches and continuous advancement against solid and rounded shapes. Collision against the terrain samples vertices and lower face centres. For irregular terrain requiring exact triangle interactions, cook a static collision mesh. Buoyancy clips the local solid to the tangent plane of the sampled water surface and computes its submerged volume and centre. The plane is an approximation for waves across a wide hull. Two-dimensional worlds use their existing circle, rectangle and capsule types.

Run `./scripts/with-env venom test --release packages/world/src/physics_hulls_tests.blood` for geometry, moments, water, casts, resting contacts and invalid input.
