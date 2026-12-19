# Filled convex collision shapes

Use `Body.shape.type = "convex"` for a solid with sloping sides, sharp edges and planar faces. It works on dynamic, kinematic and static 3D bodies, including sensors. A pose in the unused corner of a sloping collider’s bounding box can remain clear. Two cut faces can meet even when their bounding boxes overlap.

## Validate the local solid before placement

Call `geometry.convex` with `items` like the following. The operation is read-only. CLI, MCP and Psychoscript use the same contract.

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

Supply 4–64 distinct vertices within ±1,000 metres per coordinate and 4–124 zero-based index triples. Wind every triangle outward by the right-hand rule. Use every vertex. Each edge needs exactly two oppositely directed incidences. The connected, closed boundary must enclose positive volume and lie behind every face plane. Validation rejects open, inward, concave, collapsed and non-manifold input. A small scale-relative tolerance accommodates f32 rounding on planar faces. A split quad’s internal diagonal is absent from contact tests. Body transforms do not rescale physical vertices.

## Cook from a source

For point clouds and imported geometry, call `geometry.collision` with `buffers:true` and `items:[{mesh:{positions:[...]},settings:{kind:"convex"}}]`. A `visual`, `entity` or `asset` can replace the mesh. The response gives each local `shape` and its placement `translation` and `rotation`. Apply that transform with the shape. Passing just the local shape loses the fitted offset. Use `geometry.fit` to place a recipe as a static root by default, or supply `recipe.body.kind` of `"kinematic"` or `"dynamic"` with this convex setting. Regeneration preserves the usual authoring overrides.

An exact hull above the physical limit reports its size. Supply a simpler source or lower LOD. Existing `settings.kind:"hull"` and `"decompose"` return static triangle meshes. A single convex fit fills holes and recesses. Use a [compound body](compound.md) to keep several convex regions rigidly connected around an opening. The `compound` fit setting requests a single body with decomposed parts.

## Cast and move

Enable `game.play.sdk.version = 1` for immediate gameplay queries. Use `physics.query` on a running scene or `geometry.query` on an authored revision. Sphere, capsule, box, convex and compound shapes can all be sources or targets. Triangle meshes on static or kinematic bodies are targets only. A ray reports the closest surface per body. Filters, layers, sensors and hit ordering use the same rules as [other scene queries](scene-queries.md).

This script tests a sloping obstacle at the origin. The guest below reads its own tetrahedron, reuses that shape in a sweep, then changes its mass. The prisms on the right start with complementary faces touching. A later impulse separates them. A thin kinematic rotor crosses a sensor between integration endpoints on tick 6.

```js
function step(f) {
  const shape = {
    type:"convex",
    vertices:[[0,0,0],[2,0,0],[0,3,0],[0,0,4]],
    triangles:[[0,2,1],[0,1,3],[0,3,2],[1,2,3]]
  }
  const [sweep,corner] = f.scene([
    {type:"sweep",shape,translation:[0,3,0],displacement:[0,-5,0],filter:{ignore:"sample"}},
    {type:"overlap",shape:{type:"sphere",radius:0.05},translation:[0.8,0.8,0]}
  ])
  const guest = f.extension("solids").methods.measure({})
  const state = {guest, first:sweep[0].id, distance:sweep[0].distance, corner:corner.length}
  if (f.tick === 1) {
    return {state, actors:{sample:{actions:[{type:"angularImpulse",value:[0.5,0.7,-0.2]}]}}}
  }
  if (f.tick === 6) {
    return {state, actors:{rotor:{rotation:[0,0.70710678,0,0.70710678]}}}
  }
  if (f.tick === 13) return {state, actors:{right:{impulse:[1.5,1.5,0]}}}
  return {state}
}
return {step}
```

## Simulation ABI 2

The SDK exposes `CONVEX = 5` (C11 `PSY_CONVEX`) in `Body.shape`. The body header reports counts. Local indexed geometry uses the existing `psy_v2.mesh` with `kind=0` for three f32 coordinates or `kind=1` for three u32 indices. Reading the body needs `body.read`. Reading geometry needs `body.mesh`. Authoring topology remains outside the mutable tick.

Use `scene.query` and `psy_v2.cast` to sweep or overlap with the shape of a body carrying one of your component bindings. Set `Query.shape = CONVEX` and `Query.ignore` to that body's entity key. This applies the proposed position and rotation to its local vertices. It excludes that body from hits, as usual. `dimensions` is unused. A missing, unbound or nonconvex source fails the call. Cast targets need no component binding.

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
        assert!(b.shape == CONVEX && b.vertices == 4 && b.triangles == 4);
        let mut v = [[0.;3];4];
        let mut tri = [[0;3];4];
        assert!(mesh_vertices(id,0,&mut v)==4);
        assert!(mesh_triangles(id,0,&mut tri)==4);
        assert!(v[3] == [0.,0.,4.] && tri[3] == [1,2,3]);
        let query = Query{
            kind:SWEEP, shape:CONVEX, ignore:id, position:[0.,3.,0.],
            rotation:[0.,0.,0.,1.], displacement:[0.,-5.,0.],
            layer:u32::MAX, mask:u32::MAX, ..Default::default()
        };
        let mut hit = [Hit::default();1];
        assert!(cast(&query,&mut hit)==1 && hit[0].id==key("ramp"));
        result(key("distance"), &hit[0].distance);
        result(key("mass"), &m.mass);
        result(key("axes"), &m.inertia_orientation);
        result(key("moments"), &m.inertia);
    }
    0
}
```

A `body.mass` writer can request automatic inertia by supplying `AUTO_INERTIA` and the identity rotation. A round trip of the currently derived convex basis with that flag is accepted too. The solver recomputes the basis for the new mass and pivot. See [simulation extensions](simulation-extensions.md) for phase permissions and atomic failure behavior.

## Limits and verification

Convex solids use face and edge axes, clipped contact patches and continuous advancement against solid and rounded shapes. Collision against the terrain samples vertices and lower face centres. For irregular terrain requiring exact triangle interactions, cook a static collision mesh. Buoyancy clips the local solid to the tangent plane of the sampled water surface and computes its submerged volume and centre. The plane is an approximation for waves across a wide hull. Two-dimensional worlds use their existing circle, rectangle and capsule types.

`python3 tests/convex.py --engine target/release/engine --client target/client --browser` exercises a fresh blank project, the examples above, ABI 2, native replay, export, Wasm seek and muted Chromium restore. Omitting `--browser` still checks the exported player under Node. Run `cargo test -p world --features compiler --lib convex` for geometry, dynamics, invalid input and independent projection checks. Add `cargo test -p world --features compiler --lib stress_convex_pairs -- --ignored` to run the longer 50,000-pair sweep check.

