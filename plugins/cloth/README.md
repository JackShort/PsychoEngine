# Cloth

Flags, sails, curtains and garments. Sheets and panels are simulated on the CPU at 60 Hz, so the game can cut them, push them and read their forces.

**The players do not draw these sheets and garments yet.** A game script can use a sheet, but nobody sees it, and a garment has no effect at all. A capture says so in its `notices` as `cloth_left_out`. For cloth that shows, import a model with [`liveCloth`](../../docs/cloth.md).

## Use it

- The word `sheet` in the [code of the scene](../../docs/scene-recipes.md) puts a cloth into the scene and turns the plugin on. `cloth.create` starts a panel from a preset, `cloth.edit` changes it and `cloth.compile` returns the component records to put on an entity.
- Every command is listed by `./pe api`. `sdk.types` lists the methods of the game script with their arguments.
- In the game script, `f.plugin("cloth")` has the queries and commands. `query` answers at once with the state of the tick before. `call` takes a unique key first, and the answer is in `f.result(key)` on the next tick.

```venom
cloth(wind: [1.0, 0.0, 0.0], weather: 0.8)
sheet("sail", [0.0, 6.0, 8.0], fabric(2.0, 3.0, kind: "sail", held: ["top", "bottom"], tears_at: 900.0), turn: 90.0)
place("pole", model("pole"), [3.0, 0.0, 8.0], with: [hangs(fabric(1.4, 0.9, kind: "banner", held: ["left"]))])
place("raft", model("raft"), [0.0, 0.0, 8.0], with: [loose(box([2.0, 0.4, 3.0]), 400.0), feels_cloth()])
cloth_block("yard", [-1.0, 6.0, 8.0], [1.0, 6.0, 8.0], 0.1)
```

`sheet` and `cloth_block` move with a thing if they have `on:`. Every other field of a cloth goes after it, such as `fabric(2.0, 3.0).number("bend", 0.4)`, and the records of `cloth.compile` into `component("PluginData", r#"{"cloth.Surface":{…}}"#)`. `setting("pluginConfigs.cloth", "false")` turns the plugin off.

## Examples

- [use.venom](examples/use.venom) loads a sail with wind, cuts its seam and measures the opening.

Run it with `script.run` in a blank project.

## Components

| Component | Purpose |
| --- | --- |
| Fabric | One owner, presentation, local wind, orientation, colliders, transfer and output metrics. A lone Fabric selects the legacy rectangular recipe. |
| Surface, Textile, Render | Required together for arbitrary indexed surfaces. Physical controls, per-node and per-edge properties, detailed render mesh and barycentric bindings. |
| Anchors, Stitches | Optional named groups and matching vertices on separately triangulated sides of each seam. |
| MiniSurface, MiniTextile, MiniRender, MiniAnchors, MiniStitches | Smaller records with the same field semantics. Use all small or all full within a panel. |
| ReactionBody | Explicit `accept:true` on a separate dynamic recipient allows reactions to that body. |
| Playback | A cached, cosmetic-only sample with current and previous origins and positions. |
| Scatter | Optional mapping to an existing model's vertex stream. Each entry points at a Render vertex. The unsigned value 4294967295 preserves unbound vertices. |
| Wardrobe | The original visual batch of up to 200 root-relative garments. It owns the entire garment channel. |
| Garment | One independent cosmetic garment per scene root or controller subject. |
| GarmentSet | A shared fit with per-wearer actor IDs, slots, colours, motifs and damage. Up to 16 sets and individual Garment records can share 240 slots. |

Local mesh coordinates use metres. Apply Fabric orientation and offset before the owner's world rotation and translation. Positions use XYZ with +Y up. Bake scale into the rest mesh. Skeletal matrices include the actual model scale. Rebase by writing `Surface.rebase` with the accumulated world-space origin shift on the same tick as the root transforms. Motion remains local. An owner jump beyond `teleport`, default 3 m, resets transient motion, disables interpolation and suppresses reaction transfer for that tick.

## Gameplay

Queries read the prior committed post-physics sample. Queued commands take a unique result key and return acceptance in `f.result(key)` on the following tick.

| Method | Operation |
| --- | --- |
| inspect | Area, maximum collision projection, mean pressure, air force, reactions, torque, speed, energy, strain, contact count, peak opening and legacy damage mask. |
| contacts | Hit and check counts, swept hits, self-contact, maximum applied correction, residual depth, contact-budget exhaustion and depths by node. |
| attachment | Query by attachment hash. Read the attached body, state, application point, error, load, moment about the body centre, submission and transfer flags. |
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

Region zero matches the entire applicable domain. A single triangle has no bend targets. The runtime uses one numeric ID per vertex and per edge. Use distinct names for independent selections. Bake weighted masks and intersecting groups during preparation.

Edits to constraint, material and anchor controls report `accepted`, `changed` and `recook`. An invalid selection changes nothing. Recook topology, seam membership or render mappings offline. Never rewrite the topology arrays under an unchanged topology or binding ID. Agents should retain their input tag and request key alongside the result.

### Dynamics and limits

* The [XPBD implementation](src/surface.blood) partitions each rest triangle's area equally over its corners, then multiplies by each corner's areal density in kg/m². Pinning removes inverse mass during projection while preserving reported material mass. A seam already has two independent edge chains. Opening a stitch removes its constraint, preserving mass. Cause 1 is a requested cut. Cause 2 follows the authored consecutive break-load ticks. Use event pages for exact per-segment state. The 32-bit legacy mask saturates its last lane for higher indexed stitches.
* The solver uses compliance in m/N. An ideal linear spring with stiffness k in N/m uses compliance 1/k. Zero is rigid. For each physical substep of length h, XPBD uses compliance divided by h². Link compliance weights weft, warp and shear by the fourth powers and mixed square of the rotated UV edge direction. Bending constrains signed distance from the adjacent triangle. These are discrete panel parameters and depend on chosen resolution.
* `Surface.authority` defaults to true. It forces authored physical density and iterations independently of the camera, visibility and rendering profile. A false value disables gameplay reaction transfer, hides physical measurements and permits an explicitly selected cheaper solver. Inspect availability via `budget`. The camera may adjust the Wardrobe GPU batch. A GPU history never drives a gameplay result.

### Fast contacts between vertices

Set `Surface.continuous` for a fast prop. A shared support plane moves the intersected facet clear of the prop. The test uses the mean relative displacement of its three vertices for fast motion, including changes in the capsule frame. Travel below half the capsule radius per substep uses the ordinary particle sweep. The extra face test is conservative around grazes and uses a linearized trajectory for rotation or deformation. Subdivide very sharp turns. Monitor `contacts`, `residual` and `exhausted` on the actual asset.

The first time a support appears there may be no earlier pose. Attach `SupportStart` to that support if it must cross fabric on that first tick. Supply the tick being integrated and the pre-integration transform in metres, in the same origin as the committed pose. The rotation uses XYZW order. For example, a projectile launched at 24 m/s crosses 40 cm on the first 60 Hz step.

```venom
place("bolt", model("bolt"), [0.125, 2.63, -0.2], with: [loose(ball(0.05), 1.0), feels_cloth()
    component("PluginData", r#"{"cloth.SupportStart":{"tick":1,"translation":[0.125,2.63,-0.2],"rotation":[0,0,0,1]}}"#)])
```

An expired sample has no effect. Tracked history wins on subsequent steps. A teleport clears the trajectory. Missing history initializes at the current transform to avoid an invented impact. On an authoritative sheet, `Surface.returnImpulse` scales the normal impulse returned to an authorized dynamic support. The host has already committed the rigid position for that step. A cosmetic panel or a support without permission cannot actuate the body.

## Air and force transfer

The direct path samples each triangle's environment and adds `Fabric.wind + Fabric.climate × scalarWind + Fabric.advection × volumeVelocity`. All resulting velocities are world XYZ in m/s. For an explicitly complete local vector, use zero climate and advection or use the command below. Its input replaces the entire direct path while enabled. Supply a sample from the Atmosphere plugin or any other project source.

A response of zero uses the current sample immediately. Otherwise, the old velocity moves toward the requested velocity by the fraction 1/(1+responseTicks) each tick. Input magnitude is limited to 48 m/s. `flow` distinguishes source and receipt ticks, direct and external paths, requested and effective velocity and clipping. Set `enabled:false` to restore the configured direct fields. The baked cooker instead takes acceleration.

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

The shared limit is four physical owner records including inactive slots, up to two generated panels and 196 active nodes. The work admission bound is 3,850,000 estimated units. Up to 128 explicit scene casts are admitted each tick.

| Status | What to check |
| --- | --- |
| 31, 32, 33 | Panel capacity, missing owner transform or mismatched Fabric/Surface membership |
| 41–45 | Missing typed records, topology/count mismatch, out-of-bounds indices, invalid textile or invalid attachment |
| 46–49 | Incomplete bone key, cosmetic automatic transfer, invalid seam or invalid render mapping |
| 51–56 | Aggregate vertex, work or cast limit, degenerate geometry, absent attachment entity or unauthorized actuation |
| 57–59 | Stale or authoritative cache playback, duplicate scatter slot, or missing mapped render vertex |
| 61–64 | Duplicate or conflicting Wardrobe, reversed distance thresholds, invalid garment shape or appearance, or missing root |
| 65–66 | More than 240 wearers across individual and grouped records, or a missing typed field |
| 67–69 | Null or duplicate wearer, duplicate slot, slot outside the combined count or more than 16 sets |
| 78, 79 | Joint/socket type mismatch or pose clock mismatch |
| 80–82 | Stale curve binding, invalid tangent stencil or inconsistent playback damage mask |
| 83–86 | Invalid range, incompatible authority, mismatched mesh identity or invalid transfer map |
| 87–91 | Unstable projection, missing anchor or seam, unavailable material edit, invalid display map or reversed distant range |
| 92 | A matching initial support pose has an invalid quaternion or exceeds the 48 m/s motion bound. |

### GPU, inspection and replay

The three draw passes submit complete channel rows. `fabricDraw` and `garmentDraw` use 1,856 and 144 bytes per instance. For `surfaceDraw`, each four-byte `drawRanges` row selects up to 32 triangles. Bits 8–9 hold the active physical packet index and bits 0–7 the group number within that packet. Other bits remain zero. A maximum of 24 groups covers 768 triangles per owner. The vertex shader rejects the unused tail of the last group. A bound model supplies its own beauty draw. Its inspection overlays still submit the appropriate physical or display triangles. Use `submittedVertices`, `submittedInstances` and `executed` to inspect a given frame.

[The live shader](shaders/indexed.wgsl) reconstructs world positions from the corresponding barycentric binding and signed normal offset. UV seams have independent mappings. Smooth normals and position and UV derivatives define a two-sided woven finish. The previous origin and previous sample travel with the surface. Mode 0 restores regular shading.

The per-instance simulation channel `deformation` uses 22,016 bytes. Read the following vec4 slots as little-endian floats except where marked u32. Each packet contains its own identity. Packet order can change as actors are activated.

| Relative slots | Contents |
| --- | --- |
| 0–3 | Tick, kind, event count, motif, base tint and width, trim and height, mean wind and pressure |
| 6–7 | Current origin and overlay, previous origin and quality or a negative discontinuity flag |
| 296–415 | u32 simulation triangle indices |
| 416–671 | Render UV pairs |
| 672–1183 | Source triangle, two barycentric coordinates and signed normal offset |
| 1184–1375 | u32 render triangles, ten bits per corner |

The `timeline` channel adds 1,120 bytes per indexed owner. It pairs the topology keys and solver version with input and receipt ticks, flow values, authority, cache state and up to 64 event entries. `poses` supplies a 208-byte sample per live skeletal attachment. `scatterMap` reserves 2,064 bytes per slot through the highest occupied slot. The `projectMesh` compute pass writes up to four 512-entry world streams. Each vertex contains four float4 values for current position and normal, followed by the previous pair. Each fourth lane is a blend weight. Missing lanes have zero weight.

Set `Visual.deformation` to the returned binding and provide its complete mapped span. The producer dispatch runs before shadows and indexed drawing. The ordinary surface and its material take over when a Scatter slot exists. The separate shader remains active for inspection views and unbound geometry.

The `panel` stream uses world positions and a conservative 6.5 m radius measured from the ordinary posed mesh. Choose rig bounds and offsets accordingly. The renderer clamps larger motion. Coarse-only spans stay at that representation. Use whole-tile UV offsets to identify coincident split vertices in a repeating material. Non-repeating materials require separate islands or another unambiguous vertex correspondence. Four 512-entry slots at 64 bytes reserve 131,072 bytes and another 262,144 bytes for the two presentation histories.

Bit zero of row zero is the first texel at the low-UV corner. A set bit selects the trim colour. The mask spans the central 70% of each UV axis with filtered edges. This overrides the built-in motif on both sides of a Cloth-drawn indexed surface. A visual with an engine model still uses the model's material and texture. The `emblems` channel contains tick, owner, topology key, active flag and 32 row words. It uses 144 bytes per slot through the highest printed slot.

### Diagnose and reserve contact capacity

Set `Surface.contactBudget` or `MiniSurface.contactBudget` before activation. The default stays at 64 accepted corrections per panel per tick, summed across all substeps. Four panels can request up to 1,024 corrections in total, subject to aggregate work and vertex limits. The 128 scene-cast limit is separate. Each requested correction beyond 128 reserves 3,200 extra estimated work units. Storage remains bounded per node and the permission list is unchanged.

Call `contacts` on an active authoritative instance. The response identifies its `instance` and completed `tick`. A zero `remaining` alone is safe if the last available slot was sufficient. On overflow, `exhausted` is true and `firstRejected` identifies the first skipped zero-based simulation vertex. `rejections` counts observed denials. `requested` equals accepted `hits` plus one when a further correction was needed. Some loops stop after the first denial and the corrected trajectory can touch different vertices. Only a fresh probe can establish the demand of that trajectory. `budget` reports limitation 4 with the first unmet request and the configured capacity.

The probe tests the supplied geometry, supports, motion and environment over the selected interval. Keep checking committed contacts during play. A capacity flag during play describes a partially projected state. To reproduce an impact with more capacity, return to the pre-impact state and repeat it with an approved recipe. Increasing a budget cannot repair a previously committed penetration. A lower physical resolution with a retained display mesh remains an explicit authoring choice.

### Two fast capsule supports

Sequential contact corrections can move a vertex back across a neighbouring support. [The paired contact pass](src/coupled.blood) handles two nearby capsules moving together towards one side of a sheet. It runs after the individual continuous tests. The contact sweep supplies the affected vertices. The pass tests their faces against both capsules in a shared moving frame. Conservative transverse and slanted bounds include both endpoint triangles and the rotating spines. Tests along the rounded shoulders and tips can rule out false contact candidates near the capsule corners. A correction along a common forward direction leaves the two transverse coordinates unchanged. The guard runs on the final substep only, while there is contact capacity. Fixed vertices remain fixed. Every additional correction counts against the same panel budget.

Inspect these fields on the committed `contacts` result.

* `coupledHits` counts additional vertex corrections from that pass.
* `initialTests` counts start-of-tick vertex and capsule pairs checked when the shared direction applies. Zero means no paired diagnostic ran.
* `initialOverlaps` counts those pairs initially inside a capsule. `initialDepth` gives the deepest measured overlap in metres, excluding fabric thickness.

The paired diagnostics do not certify entire triangles, opposing motions or an interior initially pierced between vertices. A small projection residual does not establish separation over time. For high-speed interactions, check actual physical and mapped geometry over the interval.
