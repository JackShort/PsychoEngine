# Cylinders, cones and large or moving meshes

This page covers three additions to [3D physics](physics.md). Cylinders and cones are exact curved solids. A triangle mesh can belong to a kinematic body, so it can move and turn. A mesh can hold up to 65,536 vertices and 131,072 triangles. Existing shapes keep their code paths, so earlier scenes and recordings hash the same as before.

## Cylinders and cones

```json
{"type":"cylinder","radius":0.3,"halfHeight":0.5}
```

```json
{"type":"cone","radius":0.4,"halfHeight":0.6,"center":[0,0.6,0],"axis":[1,0,0]}
```

A cylinder is a solid with two flat caps. A cone has a flat base disc `halfHeight` below `center` along `axis`, and its apex `halfHeight` above. `center` defaults to the local origin and `axis` to local +Y. Default values are left out of saved JSON. `radius` and `halfHeight` range from 0.001 to 1,000 m. `center` stays within ±1,000 m and `axis` must be a unit vector.

Both shapes work on static, kinematic and dynamic bodies, including sensors. Contacts use the curved surface itself, not a polygon approximation. A flat cap reports an exact normal and up to four contact points, so a standing cylinder rests and sleeps like a box. A cylinder lying on its side rolls. Rays clip the exact solid. Sweeps and continuous collision use the same separation test as contacts. Terrain contacts sample the lowest point of the solid and points around its rims.

When a flat cap meets a convex face, the solver intersects the face edges with the circular rim. A narrow edge can touch between the four axial points on the disc. The solver keeps that glancing contact and excludes points beyond the rim.

`geometry.convex` reports a cylinder's or cone's volume, centroid and inertia in closed form. It reports no faces or edges. Water buoyancy uses a 12-sided prism of equal volume. Contacts never use that prism.

### In a compound body

A [compound body](compound.md) can mix cylinder and cone parts with convex parts, up to 16 parts in all. A curved part does not count toward the 256-vertex and 496-triangle budget. Parts must not overlap. In the `geometry.compound` response, a curved part's row has zero `vertices` and `triangles`.

### Character movement and queries

`moveAndSlide` moves a kinematic cylinder or cone body as it does a capsule. In the tests, a cylinder walks, slides, steps up and climbs slopes. Scene queries accept both shapes as sweep and overlap sources, and as targets. The gameplay declarations type them as `SceneRevolved`. Navigation actors still need an upright capsule or sphere.

### Where they are not available

- Planar worlds reject cylinders and cones.
- Simulation plugins use shape code `7` for a cylinder and `8` for a cone, with dims `[radius, halfHeight, 0]`. A plugin cannot read or set a non-default `center` or `axis`.

## Moving meshes

A mesh can belong to a static or kinematic body. Move a kinematic mesh with `kinematicTarget` or a velocity. Bodies resting on it wake, ride along and turn with it. A turning mesh paddle pushes what it meets. Continuous collision covers fast bodies against a moving or turning mesh, and fast meshes against still bodies. Ray, sweep and overlap queries, and the character controller, see a kinematic mesh where it is at the current tick. Snapshot, restore and replay give the same state as an uninterrupted run.

A dynamic body cannot have a mesh shape. A triangle soup has no inside, so it has no volume to give mass, inertia or buoyancy. It cannot report how deep another surface has gone into it. The engine also has no mesh-to-mesh contact test, so two meshes do not collide with each other. Use a [compound body](compound.md) of convex, cylinder and cone parts for a concave object that falls and tumbles.

A character controller body cannot be a mesh. `moveAndSlide` asks for a primitive, convex, compound, cylinder or cone shape.

## Large meshes

A mesh can use the full range of its 16-bit indices: 3–65,536 vertices and 1–131,072 triangles. The same limits apply to collision meshes from `geometry.generate` and to exact fits with `settings.kind:"mesh"` in `geometry.collision` and `geometry.fit`.

Each mesh keeps a tree of triangle boxes in its local frame. Each leaf holds up to eight triangles. The tree is built once per mesh and shared by every body that has it, also in snapshots. A run that starts over or restores a save uses the trees that are still there and builds the others. Its build splits at the median along the widest axis and breaks ties by triangle index, so it is the same on every platform. The largest accepted mesh gives a tree 15 levels deep.

The tree keeps the work per contact and query bounded by what is near the moving shape, not by the mesh size:

- Contacts and overlaps test only triangles in leaves whose boxes meet the body's box.
- Rays and sweeps follow their path through the tree. They enter a branch only when the moving box reaches it, and skip any branch that starts after the nearest hit found so far. Results are bit-identical to testing every triangle in the swept box.

In the tests, four diagonal casts cross an 80,000-triangle field. The swept box of each holds over 60,000 triangles. The casts test 25, 40, 709 and 0 triangles. The cast with 709 spins as it moves, so its box is larger. The cast with 0 passes above the field.

The `geometry.fit` diagnostics still count mesh candidates by the ray's box. For a long diagonal ray, that count is an upper bound on what the query tests.

A sweep against a turning kinematic mesh tests every triangle the turn could bring near the moving body. For a large mesh that turns quickly, that can be much of the mesh.

## Determinism

Collision code for these shapes uses only addition, subtraction, multiplication, division and square roots. These give the same bits on native and WebAssembly builds. A probe hashed world states and query results natively and in `wasm32-unknown-unknown`. It covered existing shapes, cylinders and cones, kinematic meshes and a 45,000-triangle field. All four hashes matched across the two builds. The scene with only existing shapes also matched its hash from before these changes.

## Run the tests

The track's tests are in the `world` crate:

```sh
./scripts/with-env cargo test --locked -p world --features compiler --lib physics::curved
./scripts/with-env cargo test --locked -p world --features compiler --lib physics::mesh
./scripts/with-env cargo test --locked -p world --features compiler --lib plugins::simulation::scene::shape_tests
```

Run the full workspace:

```sh
./scripts/with-env cargo test --locked --workspace --no-fail-fast
```
