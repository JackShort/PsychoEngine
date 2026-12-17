# Cloth 0.6.11

This packaging update adds the MIT license and third-party notices. The executable modules are unchanged from 0.6.10.

Install the portable Cloth guest when a project needs deformable fabric with explicit loads, contacts, editable seams or tracked attachments. The same Wasm advances a 60 Hz simulation on the headless host and in an exported game. The project chooses materials, worn items, routes and gameplay rules. Core fitted panels and baked clips remain available with no plugin installed.

## Start in a blank project

Use the package manager with the project session, its immutable base revision and the absolute local package path. First inspect the dry run. A local package contains source and executable Wasm. Review this exact release and its grant list before the installation call. No service login, network asset, other plugin or installer hook is involved.

```sh
"$ENGINE" --session "$S" plugin install "$CLOTH" --base "$BASE_REVISION" --dry-run
"$ENGINE" --session "$S" plugin install "$CLOTH" --base "$BASE_REVISION" --allow "$APPROVED" --key install-cloth
"$ENGINE" --session "$S" plugin test cloth --examples
```

The equivalent operations are `plugin.package.install`, `plugin.package.test`, `plugin.inspect` and `plugin.run`. [Verification](tests/verify.py) uses them directly, tests a missing permission and proves local export and removal. [The pressure and tear probe](examples/use.psy) is a standalone `script.run` program. It uses a generated recipe to test installation without changing the scene.

`APPROVED` must map `cloth` to the exact reviewed permissions. The package needs component and method access, fixed time, pose and bone reads, local weather and terrain data, scene queries, body reads and actuation, simulation channels and GPU storage, channels, frame data, compute, drawing and mesh deformation. Body actuation enables reactions only where a project opts in. [The manifest](plugin.json) gives the exact list, machine-readable methods, fields, ranges, defaults and allocations. [SDK declarations](lib/extensions.d.ts) reproduce the complete `plugin.inspect` TypeScript response for this package in a clean project. [Cloth types](lib/cloth.d.ts) describe the standalone authoring contract. Use the engine's `sdk.types` for handles and generated overloads for a particular game revision.

## Author a surface

See [cosmetic distance, curved render edges and safe clip fallback](cook/DISTANCE.md) to keep one owner and one material while changing physical detail.


Use [the installed recipe tools](cook/TOOLS.md) for editable documents and typed component products. Confirm the lock with `plugin.tools`. Six tools cover discovery, creation, editing, validation, compilation and aerodynamic estimates. [The editable fan](examples/material-plan.psy) shows a dry run. [The installed check](tests/installed.py) applies and verifies both versions, then tests the game through the ordinary project API.

[The offline cooker](cook/README.md) accepts an indexed triangle surface with named panels, UV islands and explicit seam chains. [Examples](examples/yard/assets.py) include a tapered cape, pleated mantle, asymmetric sail, net with real openings, gathered curtain and banner. The [presets](cook/presets.json) are editable. [Mesh import](cook/mesh.py) uses immutable model revisions and the public `models.mesh` API. The authoring adapter uses the registry's `tools/cooked.py`. No Python runs inside a game.

```python
from examples.yard.assets import prepare, sheet
from records import compact

flag = prepare(
    sheet(3, 3, 1.4, 1.2),
    material=dict(preset="linen", density=.35),
    attachments=[dict(id="rail", group="rail")],
    solver=dict(substeps=2, iterations=2),
    fabric=dict(kind=2, motif=2, width=1.4, height=1.2,
                wind=[0, 0, 4], climate=[0, 0, 0], advection=0)
)
records = compact(flag["records"])
```

Use `flag["records"]` for the full typed form. `compact` removes only unused array tails, preserving floating-point values, IDs, topology and solver output. It raises an exception when a mesh cannot fit. The guest accepts full and small records side by side. Keep the returned IDs, source asset hash, rest hash and binding hash with the project. Recook after topology or mapping changes.

Prefix [bind.psy](examples/bind.psy) with [plan.psy](examples/plan.psy) and pass the concatenated program to `script.run`. Set `input.entities` to the same rows used by `plugin.run`, with `id`, `at`, optional `body` and `components:records`. Include referenced supports. The program checks limits and observes two isolated guest ticks by default before it can modify a scene. One additional hook exposes the last completed tick. Omitting `input.commit` gives a read-only preview, including fuel and estimated bytes. With `commit:true` it updates the existing root entities and preserves unrelated extensions. The binder reads existing project panels to check aggregate limits before a commit. It conservatively counts all authored levels. A project with mutually exclusive levels can call clothPlan on the co-resident records for each level. For a skeleton, use an actual project placement with [animation binding](examples/rider/rig.psy) and [attachment setup](tests/rider.py). A standalone `plugin.run` probe has no authored visual rig.

### Typed component contract

| Component | Purpose |
| --- | --- |
| Fabric | One owner, presentation, local wind, orientation, colliders, transfer and output metrics. A lone Fabric selects the legacy rectangular recipe. |
| Surface, Textile, Render | Required together for arbitrary indexed surfaces. Physical controls, per-node and per-edge properties, detailed render mesh and barycentric bindings. |
| Anchors, Stitches | Optional named groups and matching vertices on separately triangulated sides of each seam. |
| MiniSurface, MiniTextile, MiniRender, MiniAnchors, MiniStitches | Smaller records with the same field semantics. Use all small or all full within a panel. |
| ReactionBody | Explicit `accept:true` on a separate dynamic recipient allows reactions to that body. |
| Playback | A cached, cosmetic-only sample with current and previous origins and positions. |
| Scatter | Optional mapping to an existing model's vertex stream. Each entry points at a Render vertex. The unsigned value 4294967295 preserves unbound vertices. |
| Emblem | Optional 32 × 32 custom print on indexed panels drawn by Cloth. |
| Wardrobe | The original visual batch of up to 200 root-relative garments. It owns the entire garment channel. |
| Garment | One independent cosmetic garment per scene root or controller subject. |
| GarmentSet | A shared fit with per-wearer actor IDs, slots, colours, motifs and damage. Up to 16 sets and individual Garment records can share 240 slots. |

Local mesh coordinates use metres. Apply Fabric orientation and offset before the owner's world rotation and translation. Positions use XYZ with +Y up. Bake scale into the rest mesh. Skeletal matrices include the actual model scale. Rebase by writing `Surface.rebase` with the accumulated world-space origin shift on the same tick as the root transforms. Motion remains local. An owner jump beyond `teleport`, default 3 m, resets transient motion, disables interpolation and suppresses reaction transfer for that tick.

## Gameplay

A world program enables `play.sdk.version=1` and gets `f.extension("cloth")`. A behavior lists `cloth` in its permitted plugins. Queries read the prior committed post-physics sample. Queued commands take a unique result key and return acceptance in `f.results[key]` on the following tick. [Windward](examples/yard/game.psy) checks responses, applies directional airflow and updates a project-authored HUD.

```js
return {step(f) {
  const cloth=f.extension("cloth").methods
  const target="rider"
  if(f.tick===180)cloth.release("openClasp",{target,attachment:f.state.clasp})
  if(f.results.openClasp)f.state.failed=!f.results.openClasp.accepted
  const mount=cloth.attachment({target,attachment:f.state.clasp})
  if(mount.ready&&mount.available)f.state.attached=mount.attached
  return {}
}}
```

| Method | Operation |
| --- | --- |
| inspect | Area, maximum collision projection, mean pressure, air force, reactions, torque, speed, energy, strain, contact count, peak opening and legacy damage mask. |
| budget | Authority, instance and sample tick, topology, binding, quality, work estimate, counts, mass, displacement reset, clipped values, contact capacity and pin error. |
| nodes, vertex, mesh | Indexed nodes return up to 96 positions, velocities, masses, pin state and strain. Use `vertex.index` for one node. The compatibility `mesh` is available for at most 56. Legacy `vertex` addresses row, column and side. |
| contacts | Hit and check counts, swept hits, self-contact, maximum applied correction, residual depth, contact-budget exhaustion and depths by node. |
| attachment | Query by attachment hash. Read the attached body, state, application point, error, load, moment about the body centre, submission and transfer flags. |
| attach, release | Reposition a prepared attachment in its selected space or release its whole group. `point` adds an offset to the authored local targets. |
| setConstraint | Edit attachment strength 0–1, distance in m and compliance in m/N. The command replaces all three values. |
| setMaterial | Set one property on a region or edge group. Region 0 selects the panel. Up to 16 overrides per instance, replaced in place by region and property. |
| stitch, events | Query one stitch or page up to 16 seam events by zero-based offset. Each includes the instance, seam, segment, cause and tick. |
| cut, pluck, reset | Open an inclusive prepared range, add a local velocity impulse with smooth falloff, or restart from the fitted pose. Set `preserve:true` to retain opened stitches on reset. |
| activate | Deactivate or restart an indexed sheet while keeping the other owners' histories. The allocated physical slot remains reserved. |
| airflow, flow | Submit or inspect local mean velocity and gust, source and receipt ticks, filter response and effective clipping. |
| submit | Submit one scripted attachment reaction from the latest observed tick. Reject duplicates, stale samples, inactive or automatic attachments and unauthorized recipients. |

A `setMaterial` request changes one override field. It reports `changed:1` for a selected field, including replacement of an existing value. It reports `accepted:false, changed:0` when no physical element matches or a new key exceeds capacity. Failed selections consume no slots. Replacement preserves the existing slot order. Later slots take precedence on overlap.

| Runtime property | Selection |
| --- | --- |
| 1–4 | A named vertex region. Use explicit vertex groups for endpoint properties. |
| 5–7 and 9 | A named edge, or a link with both endpoints in the selected vertex region. |
| 8 | A hinge whose shared edge belongs to the edge group or whose two shared vertices are in the region. Boundary edges have no bending constraint. |

Region zero matches the entire applicable domain. A single triangle has no bend targets. The runtime uses one numeric ID per vertex and per edge. Use distinct names for independent selections. Bake weighted masks and intersecting groups during preparation. The [game example](examples/material-game.psy) checks a refused boundary selection and a successful interior edit through the next tick's results.

Edits to constraint, material and anchor controls report `accepted`, `changed` and `recook`. An invalid selection changes nothing. Recook topology, seam membership or render mappings offline. Never rewrite the topology arrays under an unchanged topology or binding ID. Agents should retain their input tag and request key alongside the result.

### Dynamics and limits

* The [XPBD implementation](src/surface.rs) partitions each rest triangle's area equally over its corners, then multiplies by each corner's areal density in kg/m². Pinning removes inverse mass during projection while preserving reported material mass. A seam already has two independent edge chains. Opening a stitch removes its constraint, preserving mass. Cause 1 is a requested cut. Cause 2 follows the authored consecutive break-load ticks. Use event pages for exact per-segment state. The 32-bit legacy mask saturates its last lane for higher indexed stitches.
* The solver uses compliance in m/N. An ideal linear spring with stiffness k in N/m uses compliance 1/k. Zero is rigid. For each physical substep of length h, XPBD uses compliance divided by h². Link compliance weights weft, warp and shear by the fourth powers and mixed square of the rotated UV edge direction. Bending constrains signed distance from the adjacent triangle. These are discrete panel parameters and depend on chosen resolution.
* For `setMaterial`, property IDs 1–4 change density, thickness in m, friction and damping in s⁻¹. IDs 5–8 change weft, warp, shear and bend compliance. ID 9 rotates grain in degrees. Named material groups are emitted by the cooker. Constraint modes 0–4 mean pin, tether, animation drive, backstop and maximum distance. Anchor spaces 0–3 mean entity, world, socket and joint. The public mesh ID, part key, asset key and pose key identify the exact animation source. Both fixed-tick matrices drive intermediate substeps.
* Explicit supports accept spheres, capsules and oriented boxes. The guest can sample terrain and cast against the rest of a scene independently. Enable continuous contact for fast motion. Sphere-to-triangle contact handles small balls and real openings. Triangle-to-box separating axes prevent a saddle edge crossing a face between two nodes. Self-contact excludes adjacent surfaces and intact seam neighbours. The bounded solver reports exhaustion and residuals. A finite collision budget does not guarantee separation for arbitrary intersections.
* `Surface.authority` defaults to true. It forces authored physical density and iterations independently of the camera, visibility and rendering profile. A false value disables gameplay reaction transfer, hides physical measurements and permits an explicitly selected cheaper solver. Inspect availability via `budget`. The camera may adjust the Wardrobe GPU batch. A GPU history never drives a gameplay result.

### Fast contacts between vertices

Set `Surface.continuous` for a fast prop. With a capsule the guest sweeps particles and also clips the moving capsule spine against each potentially crossed triangle. A shared support plane moves the intersected facet clear of the prop. The test uses the mean relative displacement of its three vertices for fast motion, including changes in the capsule frame. Travel below half the capsule radius per substep uses the ordinary particle sweep. The extra face test is conservative around grazes and uses a linearized trajectory for rotation or deformation. Subdivide very sharp turns. Monitor `contacts`, `residual` and `exhausted` on the actual asset.

The first time a support appears there may be no earlier pose. Attach `SupportStart` to that support if it must cross fabric on that first tick. Supply the tick being integrated and the pre-integration transform in metres, in the same origin as the committed pose. The rotation uses XYZW order. For example, a projectile launched at 24 m/s crosses 40 cm on the first 60 Hz step.

```js
const projectile = {
  SupportStart: {tick: 1, translation: [.125, 2.63, -.2], rotation: [0, 0, 0, 1]},
  ReactionBody: {accept: true}
}
```

An expired sample has no effect. Tracked history wins on subsequent steps. A teleport clears the trajectory. Missing history initializes at the current transform to avoid an invented impact. On an authoritative sheet, `Surface.returnImpulse` scales the normal impulse returned to an authorized dynamic support. The host has already committed the rigid position for that step. The guest adjusts the cloth points and shares the change in normal speed with the accepted patch. A cosmetic panel or a support without permission cannot actuate the body.

Run [capsule.py](tests/capsule.py) to check interior, cap, grazing and reversed impacts, the actual clearance of every triangle against the finite axis, a real aperture, layer exclusions, permission checks and exhausted contact limits. [hull.py](tests/hull.py) checks a moving sail against all of its attachment loads over 18 ticks. It measures the unforced velocity quantization first, keeps the raw cumulative discrepancy and records the predicted boundary error separately.

## Air and force transfer

The direct path samples each triangle's environment and adds `Fabric.wind + Fabric.climate × scalarWind + Fabric.advection × volumeVelocity`. All resulting velocities are world XYZ in m/s. For an explicitly complete local vector, use zero climate and advection or use the command below. Its input replaces the entire direct path while enabled. Supply a sample from the Atmosphere plugin or any other project source.

```js
const api=f.extension("cloth").methods
api.airflow("breeze",{target:"sail",enabled:true,mean:[1,0,5],
  gust:[.1,0,2],sourceTick:f.tick,responseTicks:0})
```

A response of zero uses the current sample immediately. Otherwise, the old velocity moves toward the requested velocity by the fraction 1/(1+responseTicks) each tick. Input magnitude is limited to 48 m/s. `flow` distinguishes source and receipt ticks, direct and external paths, requested and effective velocity and clipping. Set `enabled:false` to restore the configured direct fields. The baked cooker instead takes acceleration. [The fallback recipe](examples/yard/prepare.psy) converts a unit reference gust using a normal drag coefficient, air density and areal mass.

The indexed solver samples each triangle centroid. Relative velocity subtracts mean node velocity. Normal pressure and tangential drag use half the 1.225 kg/m³ air density, independent `Fabric.pressure` and `Fabric.skin` coefficients and a stable mass-dependent update. `Surface.lift` adds a perpendicular component. Reversing the winding preserves force. The solver bounds linear speed at 48 m/s and attachment loads at 50 kN and 100 kN·m. Review `budget.limited` and `flow.clipped` before using reported measurements.

The hook runs after rigid integration. For automatic transfer, enable the group's automatic field during preparation and set `Fabric.transfer` in [0,1]. The hook submits the attachment's force and moment times the full 1/60 s tick to the authorized body. Velocity changes that tick and position responds on the following integration. For scripted transfer, read `attachment` and issue `submit` with its attachment ID, source tick and scale. This costs one additional sampling tick. Never combine a project-applied duplicate force with a transferred reaction. External bodies require `ReactionBody.accept`, and all impulse recipients must be enabled dynamic non-sensors.

## Cost and diagnostics

| Limit | Indexed | Mini |
| --- | ---: | ---: |
| Nodes and simulation faces | 96 and 160 | 16 and 24 |
| Stretch links and interior hinges | 256 and 224 | 40 and 36 |
| Stitches and attachment groups | 64 and 16 | 8 and 4 |
| Render vertices and triangles | 512 and 768 | 64 and 64 |
| Contacts per tick | 1–256 | 1–256 |
| Substeps and iterations | 1–4 and 1–6 | 1–4 and 1–6 |

The shared limit is four physical owner records including inactive slots, up to two generated panels and 196 active nodes. The work admission bound is 3,850,000 estimated units. Up to 128 explicit scene casts are admitted each tick. The isolated dry-run probe also measures real Wasm fuel for the chosen inputs. Estimates are separate from host-metered fuel. An actual fuel overrun aborts the tick. Only the post-physics hook reserves 4,000,000 fuel. Commands reserve 240,000, bulk node queries 68,000 and other queries 32,000 each. Private state is 65,536 bytes. Transient Wasm memory is bounded to ten 64 KiB pages.

The preview reports requested and available resources with affected IDs. Errors from the guest preserve the prior committed tick. The host supplies diagnostics for grant, schema or fuel failures.

| Guest status | What to check |
| --- | --- |
| 31, 32, 33 | Panel capacity, missing owner transform or mismatched Fabric/Surface membership |
| 41–45 | Missing typed records, topology/count mismatch, out-of-bounds indices, invalid textile or invalid attachment |
| 46–49 | Incomplete bone key, cosmetic automatic transfer, invalid seam or invalid render mapping |
| 51–56 | Aggregate vertex, work or cast limit, degenerate geometry, absent attachment entity or unauthorized actuation |
| 57–59 | Stale or authoritative cache playback, duplicate scatter slot, or missing mapped render vertex |
| 61–64 | Duplicate or conflicting Wardrobe, reversed distance thresholds, invalid garment shape or appearance, or missing root |
| 65–66 | More than 240 wearers across individual and grouped records, or a missing typed field |
| 67–69 | Null or duplicate wearer, duplicate slot, slot outside the combined count or more than 16 sets |
| 70, 72–77 | Missing actor, unauthored, unloaded, unbound, stale mesh, absent part or absent joint. These add 70 to the SDK's pose status. |
| 78, 79 | Joint/socket type mismatch or pose clock mismatch |
| 80–82 | Stale curve binding, invalid tangent stencil or inconsistent playback damage mask |
| 83–86 | Invalid range, incompatible authority, mismatched mesh identity or invalid transfer map |
| 87–91 | Unstable projection, missing anchor or seam, unavailable material edit, invalid display map or reversed distant range |
| 92 | A matching initial support pose has an invalid quaternion or exceeds the 48 m/s motion bound. |

### GPU, inspection and replay

The three draw passes submit complete channel rows. `fabricDraw` and `garmentDraw` use 1,856 and 144 bytes per instance. For `surfaceDraw`, each four-byte `drawRanges` row selects up to 32 triangles. Bits 8–9 hold the active physical packet index and bits 0–7 the group number within that packet. Other bits remain zero. A maximum of 24 groups covers 768 triangles per owner. The vertex shader rejects the unused tail of the last group. A bound model supplies its own beauty draw. Its inspection overlays still submit the appropriate physical or display triangles. The public [range tests](tests/ranges.py) check sorted mixed ownership, empty draws, partial groups and every overlay mode. Use `submittedVertices`, `submittedInstances` and `executed` to inspect a given frame.

[The live shader](shaders/indexed.wgsl) reconstructs world positions from the corresponding barycentric binding and signed normal offset. UV seams have independent mappings. Smooth normals and position and UV derivatives define a two-sided woven finish. The previous origin and previous sample travel with the surface. Overlay modes 1–5 inspect pin state, constraint geometry, collisions, strain and active density. Mode 0 restores regular shading.

The per-instance simulation channel `deformation` uses 22,016 bytes. Read the following vec4 slots as little-endian floats except where marked u32. Each packet contains its own identity. Packet order can change as actors are activated.

| Relative slots | Contents |
| --- | --- |
| 0–3 | Tick, kind, event count, motif, base tint and width, trim and height, mean wind and pressure |
| 4–5 | u32 owner, topology key, binding key, [ABI 1 or packed display version 2](cook/DISTANCE.md), physical vertex/triangle counts and render vertex/triangle counts |
| 6–7 | Current origin and overlay, previous origin and quality or a negative discontinuity flag |
| 8–295 | 96 current positions with pin bit, 96 previous with projected contact depth, 96 smooth normals with strain |
| 296–415 | u32 simulation triangle indices |
| 416–671 | Render UV pairs |
| 672–1183 | Source triangle, two barycentric coordinates and signed normal offset |
| 1184–1375 | u32 render triangles, ten bits per corner |

The `timeline` channel adds 1,120 bytes per indexed owner. It pairs the topology keys and solver version with input and receipt ticks, flow values, authority, cache state and up to 64 event entries. `poses` supplies a 208-byte sample per live skeletal attachment. It contains owner, mount, target, space, ABI, part, asset and node as u32 followed by the SDK's 176-byte BonePose. `scatterMap` reserves 2,064 bytes per slot through the highest occupied slot. The `projectMesh` compute pass writes up to four 512-entry world streams. Each vertex contains four float4 values for current position and normal, followed by the previous pair. Each fourth lane is a blend weight. Missing lanes have zero weight.

Bind a prepared model using [the original textile example](examples/yard/loom.py) or [the cooked mesh adapter](cook/mesh.py). Set `Visual.deformation` to the returned binding and provide its complete mapped span. Use `plugin.deformation.inspect` to verify that each declaration is bound. The producer dispatch runs before shadows and indexed drawing. The ordinary surface and its material take over when a Scatter slot exists. The separate shader remains active for inspection views and unbound geometry.

The `panel` stream uses world positions and a conservative 6.5 m radius measured from the ordinary posed mesh. Choose rig bounds and offsets accordingly. The renderer clamps larger motion. Coarse-only spans stay at that representation. Use whole-tile UV offsets to identify coincident split vertices in a repeating material. Non-repeating materials require separate islands or another unambiguous vertex correspondence. Four 512-entry slots at 64 bytes reserve 131,072 bytes and another 262,144 bytes for the two presentation histories.

For custom prints, set `Emblem.rows` to 32 unsigned words. Bit zero of row zero is the first texel at the low-UV corner. A set bit selects the trim colour. The mask spans the central 70% of each UV axis with filtered edges. This overrides the built-in motif on both sides of a Cloth-drawn indexed surface. A visual with an engine model still uses the model's material and texture. The `emblems` channel contains tick, owner, topology key, active flag and 32 row words. It uses 144 bytes per slot through the highest printed slot. The preview reserves all live indexed slots whenever one is printed.

The cosmetic `garments` upload uses 144 bytes per wearer. [Wardrobe](shaders/wardrobe.wgsl) keeps current and prior positions at 49 nodes per garment on the GPU. Near solver samples use 7×7 nodes, mid-distance uses 4×4, and distant motion uses a 3×3 procedural fallback. Distance hysteresis and an interpolated grid transfer motion when changing tiers. The same garment index retains dye, emblem and authored damage. These are visual-only wearables with an approximate body envelope. The grouped demo uses formation transforms for stationary wearers and an independently moving mounted actor. The second fixture gives all 200 wearers independent root handles. Set `Driver.receive:false` when gameplay scripts do not need to read those transforms. The guest still reads them through the public pose API.

[Cache capture](examples/cache.mjs) replays a sealed export, warms up the first 20 ticks, validates native replay and random access, and saves 200 frames. The on-disk take includes the authoring hashes, solver version, sample times, owner pose, wind inputs, pinned vertices and seam events. The sampler holds discontinuous intervals. It refuses times outside the take. `playback(cache,label,current,previous)` returns a typed Playback component for that interval. Set authority to false before binding it. An incompatible solver or asset fails before commit. Film rendering uses the in-engine sequence sampler and synchronized replay. The separate cache reader is a project option for retiming individual panels.

### Garments on existing controllers

Use [ensemble.psy](examples/ensemble.psy) with `script.run` on a passive controller with Cast placements. The host still owns movement, animation, UI, camera and rules. For an authenticated joint, find the actor with `plugin.subjects`, review the current digest, bind it explicitly with `plugin.animation.bind` and choose a retained `jointName` from `plugin.animation.inspect`. A logical root works without a rig. No script in this route grants animation access.

One recipe per actor remains the default for new garments. Set `group:true` to combine identical fits in a `GarmentSet`. A recipe can override that choice with `group:false`. Keep a one-off hero or a frequently changing local wind independent. Matching includes the authenticated mesh, part and joint keys, offset, orientation, dimensions, wind, trim and camera thresholds. Dye, motif and damage remain per wearer. A set pays for fixed arrays, so compare transfer bytes as well as host calls for small groups.

Pass the following shape as `input`, substituting your actual actor and joint names.

```json
{
  "group": true,
  "garments": {
    "courier-00": {
      "jointName": "shoulder_r",
      "offset": [-0.1,0.03,-0.08],
      "orientation": [0,0,0,1],
      "dimensions": [0.36,0.65,0.16,0.46],
      "distance": [8,20],
      "tint": [0.26,0.05,0.08],
      "trim": [0.8,0.6,0.22],
      "wind": [2,0,-0.5],
      "motif": 1,
      "damage": 0
    }
  }
}
```

1. Inspect first with `{"inspect":true,"offset":0,"limit":32}`. Each row identifies its actor, slot, current owner, root or retained joint, asset pin and low-level garment fields. Page by offset with a limit up to 64. This reads existing controller bindings and checks for competing authored garments.
2. Preview with `garments` keyed by actor ID. The default replaces each selected recipe and leaves unselected garments in place. An existing recipe keeps its current grouping unless explicitly changed. Use `roots:true` or a per-recipe `root:true` for logical pivots. A supplied `meshId`, raw `joint` or `mesh` must match the resolved attachment. Preview returns `ready`, `base`, `count` of supplied recipes, `total` wearers, `groups`, `individuals`, `profiles`, `changed` owner maps and optionally `rows`. Set `limit` to include planned rows.
3. After reviewing the result, pass the same input with `apply:true` and `expectedRevision` equal to `base`. The script performs one `plugin.bind` for changed actors. A repeated identical edit returns `changed:0` and `applied:false` at the existing revision.
4. To change only damage use `{"patch":true,"garments":{"courier-00":{"damage":5}}}`. Patch requires an existing garment. A differing wind can split a set. Use `{"remove":["courier-00"]}` to remove a garment. Removing the owner transfers a set to its first remaining member. Check the new slots after any addition or removal.

Every call checks existing controller ownership and pins at the same revision. The planner preserves unrelated Cloth records on new and previous owners. Other plugins keep their own maps. It refuses malformed or stale bindings, duplicate ownership, unsupported actors, authored scene garments, the exclusive `Wardrobe` mode and excess capacity. A refusal returns `ready:false`, `code`, `entity` and `message` without editing. Fix conflicting records through a separately reviewed `plugin.bind` or `scene.patch`, then inspect again. Host validation and permission failures remain host errors.

The controller planner sorts the complete wearer list lexically by ID, independent of input order. Every grouped member reserves its ordinal slot. Individual records fill the remaining slots in stable engine order. The first actor in each set holds its record. This keeps the same slot and animation phase when a fixed roster changes representation. A change of actor identity resets interpolation on the affected slot. A set holds `count` from 1 to 240 and five fixed arrays of 240 entries. `actors` contains typed entity IDs with null padding, `slots` uses zero-based ordinal indices, and `tint`, `motif` and `damage` contain independent visual controls. Unused numeric fields are zero. Use the public planner for canonical ordering and padding. The guest independently checks active membership, bounds, geometry, colour and rig identity at each simulation tick.

The runtime `Garment` record supports the following fields.

| Field | Meaning |
| --- | --- |
| joint, mesh | Part key, asset key and pose key as three unsigned words, plus eight mesh identity words. An all-zero joint selects the logical root. An authenticated joint selects the solved world-space pivot each tick. |
| offset, orientation | Pivot displacement in the actor's heading frame, in metres. XYZW local quaternion transforms the cloth axes. Offset remains relative to the actor when a joint turns. |
| dimensions | Top width, length, signed hem displacement along local Z and hem width, all in metres. |
| tint, trim, motif, damage | Linear RGB dye and edging, emblem 0–3 and a seven-bit open hem mask. |
| wind, distance | World-space velocity in m/s. Two increasing camera distances in metres determine the reduced and procedural ranges. |

All cosmetic garments leave contact decisions and scripted interactions to authoritative panels. A garment begins at the logical actor or at a current solved joint. A hidden skeletal drive clears its prior position. Camera visibility cannot change the fixed sample. [The optional ensemble test](tests/ensemble.py) reads a project the caller owns through the public SDK. It stages a private copy, preserves all controller identities, and checks rollback and playback at an explicit project fuel ceiling. In the private battle test the additional shoulder favours and horse-tail streamers preserve the existing cloaks and saddle blankets. Four custom prints use four independently simulated standards. The [matching WebGPU test](tests/ensemble.mjs) compares attachment origins against the submitted joint palette and checks the actor IDs in the garment buffer. No example project or licensed character data is bundled here.

For cinema cache playback the guest checks solver identity 102. This revision changes swept capsule contacts. Older caches use an incompatible solver identity. Regenerate those captures from the original inputs. The portable guest now uses the scalar Wasm square-root instruction and projects soft drives in original vertex order. It skips inactive collision and lift calculations while keeping all configured contact and weather paths.

## Validate and play

Run from this package's directory in the private registry checkout. Set `ENGINE_HOME` to the absolute reviewed SDK directory, `ENGINE` to its engine launcher and `PIN` to the reviewed kit SHA-256. Use an isolated `ENGINE_STATE` and a new output directory. The supplied package includes Wasm, so running a game does not require a compiler. A reproducibility test also needs Python 3, Node, Rust 2024 with the wasm32-unknown-unknown target and the public SDK's browser prerequisites.

```sh
python3 -B records.py
python3 -B build.py
python3 -B tests/verify.py "$OUT" --expect "$PIN" --browser
python3 -B tests/film.py "$OUT" --render
python3 -B tests/channels.py "$OUT"
```

`demo.json`, `baked.json`, `muster.json`, `rider/rider.json` and `independent.json` each point at a separate browser export. Serve a receipt's `dist` directory on localhost. The browser checks use the exported player on WebGPU and write captures under `frames/`. Windward uses W for wind speed, Space for a gust, D to reverse, X for the middle seam, T to tear, R to mend, L for the clasp, G to change overlays and C to change view. The courier and muster use C for the camera. The baked fallback requires only the core and two locally generated clips. If a required baked asset is missing, the author returns its ID and the preparation script before submitting a scene edit.

The [qualification guide](QUALIFICATION.md) separates implemented controls, measured results and open limits. No release has been published.

## Lighting for custom fabric draws

Version 0.6.2 added `gpu.scene` to the reviewed grants. It requires the public direct light interface present in core-204. Review the extra permission when upgrading from 0.5.4. The current scene supplies the two directional shadow cascades and the local light list. Their shared metadata adds 1,200 bytes to the GPU graph. No gameplay methods, saved constraint data or deformation records change.

The grid panel, indexed surface and cosmetic garment use geometric normals when querying sun visibility per fragment. Their direct sun contribution follows this visibility, including the back-lit textile term. Ambient sky lighting and grazing highlights remain material approximations. All three query eight tiled local sources per vertex and interpolate the diffuse irradiance. A small moving shadow or a lamp close to a sparse patch can soften across a triangle. The SDK limits proxy walks to 128 nodes per source, so clipped queries can overestimate incident light. The occluder hierarchy and mapped faces belong to the renderer. This grant only reads lighting. To cast a moving textile silhouette, bind a mesh to the [deformation stream](cook/README.md). A standalone custom draw receives shadows and contributes no geometry to the shadow maps.

Run the [three-panel test](tests/receivers.py) to compare the sun and reversible red, green and blue point lighting with [linear HDR samples](tests/receivers.mjs). The test includes an occluder and an unchanged-state replay of the lighting controls. See [qualification](QUALIFICATION.md).

## Continuous support cost

The planner, installed creation tool and guest now reserve additional work for finite capsule faces. The upper bound for tested active panels remains 3,850,000 work units per step. Cost units are an estimate. A solver budget is still enforced independently by the host. Use [the planner](examples/plan.psy) before activation and run representative probes, including poses with moving supports. A 90-vertex, 144-face sheet, two supports, continuous contacts and one iteration per substep fits with two substeps. Three substeps exceed the estimate. Lower the number of substeps only after a clearance comparison. The plugin never silently lowers authoritative quality.

### Diagnose and reserve contact capacity

Set `Surface.contactBudget` or `MiniSurface.contactBudget` before activation. The default stays at 64 accepted corrections per panel per tick, summed across all substeps. Version 0.6.10 raises the explicit maximum to 256. Four panels can request up to 1,024 corrections in total, subject to aggregate work and vertex limits. The 128 scene-cast limit is separate. Each requested correction beyond 128 reserves 3,200 extra estimated work units. Storage remains bounded per node and the permission list is unchanged.

Call `contacts` on an active authoritative instance. The response identifies its `instance` and completed `tick`. A zero `remaining` alone is safe if the last available slot was sufficient. On overflow, `exhausted` is true and `firstRejected` identifies the first skipped zero-based simulation vertex. `rejections` counts observed denials. `requested` equals accepted `hits` plus one when a further correction was needed. Some loops stop after the first denial and the corrected trajectory can touch different vertices. Only a fresh probe can establish the demand of that trajectory. `budget` reports limitation 4 with the first unmet request and the configured capacity. A positive `residual` can also indicate a pinned vertex or conflicting support, even when capacity remains.

Prefix a project script with [plan.psy](examples/plan.psy). Pass rows exactly as for `plugin.run`. Add a separate caller-approved ceiling for each affected ID.

```js
const proposal=await clothReserve(ctx.input.rows,{rig:256},{
  gravity:[0,0,0],terrain:{form:"flat",water:"dry"},observeTicks:3
})
return proposal
```

The helper checks 1–12 completed ticks, two by default. It refuses over-budget configurations and contact overflow. It then tests at most one authorized increase per saturated owner from the unchanged initial state. If the new request fails, `changes` stays empty. The original rows and project remain unchanged. On success, review `before`, `after` and `changes`, set each proposed `contactBudget` in the corresponding source recipe and recook. [bind.psy](examples/bind.psy) accepts the same probe options in `input.probe`. An insufficient allowance stops that edit before `scene.patch`.

The probe tests the supplied geometry, supports, motion and environment over the selected interval. Keep checking committed contacts during play. A capacity flag during play describes a partially projected state. To reproduce an impact with more capacity, return to the pre-impact state and repeat it with an approved recipe. Increasing a budget cannot repair a previously committed penetration. A lower physical resolution with a retained display mesh remains an explicit authoring choice.

### Two fast capsule supports

Sequential contact corrections can move a vertex back across a neighbouring support. [The paired contact pass](src/coupled.rs) handles two nearby capsules moving together towards one side of a sheet. It runs after the individual continuous tests. The contact sweep supplies the affected vertices. The pass tests their faces against both capsules in a shared moving frame. Conservative transverse and slanted bounds include both endpoint triangles and the rotating spines. Tests along the rounded shoulders and tips can rule out false contact candidates near the capsule corners. A correction along a common forward direction leaves the two transverse coordinates unchanged. The guard runs on the final substep only, while there is contact capacity. Fixed vertices remain fixed. Every additional correction counts against the same panel budget.

Inspect these fields on the committed `contacts` result.

* `coupledHits` counts additional vertex corrections from that pass.
* `initialTests` counts start-of-tick vertex and capsule pairs checked when the shared direction applies. Zero means no paired diagnostic ran.
* `initialOverlaps` counts those pairs initially inside a capsule. `initialDepth` gives the deepest measured overlap in metres, excluding fabric thickness.

A premature start, a rigid attachment conflict and insufficient contact capacity require different edits. In `clothPreview`, `clothReserve` or a binder's `input.probe`, set `rejectInitialOverlap:true` to refuse detected initial overlaps. Set `residualToleranceM` to a finite nonnegative threshold to refuse unresolved projections above it. The defaults return both measurements for review. Only contact overflow can request an explicitly authorized capacity increase.

The paired diagnostics do not certify entire triangles, opposing motions or an interior initially pierced between vertices. A small projection residual does not establish separation over time. For high-speed interactions, check actual physical and mapped geometry over the interval. The [paired tests](tests/paired_capsules.py) reconstruct display triangles and bound interpolated distances independently. The [aperture tests](tests/aperture.py) also check nearby trajectories which should cause no contact.

### Host compatibility

This edition requires `psy_v2.get_range` in the simulation imports returned by `plugin.inspect`. The reviewed core-209 kit provides it under the existing `components.read` grant. The guest narrows private solver input arrays and garment fields to the active count. Published render data retains all authored bytes, including unused suffixes. Rebuild and qualify with the matching public SDK. Restore snapshots with the same locked package and engine.
