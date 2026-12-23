# Fixed-tick animated attachments

A simulation-v2 guest can read rig nodes and authored sockets in world coordinates before the renderer starts. A pose belongs to an exact cooked model, one visual placement and one 60 Hz simulation tick. At the tick boundary the headless host and WebGPU player share the same clip, skin, layer and constraint evaluator. Camera jitter, rendering frequency and mesh detail residency never enter this calculation.

Repeated models can [share exact clip samples](visual-samples.md) within one simulation call or one draw. Each entity keeps its own placement, clock and animation authority.

## Bind the model

The project owner chooses which rig data becomes simulation input. This example uses the `guide` model on `pilot`. Change those two names to the model asset and scene entity in the project. It is a Psychoscript `script.run` body. Each operation is also available through CLI and MCP.

```js
const mesh = await call("models.mesh", {
  revision:ctx.revision, id:"guide", table:"nodes", limit:256
})
const matches = mesh.rows.filter(x => x.name === "socket.grip")
if (matches.length !== 1) throw new Error("Choose one socket by its cooked node index")
const pin = await call("plugin.animation.bind", {
  base:ctx.revision, asset:mesh.asset, meshId:mesh.meshId, requestKey:ctx.task+"/pin"
})
const parts = await call("plugin.animation.inspect", {
  revision:pin.revision, entity:"pilot", asset:mesh.asset
})
return {revision:pin.revision,node:matches[0].poseKey,parts}
```

A pin belongs to one exact model file. To change a clip on a model that is already pinned, import it again with `rebind:true`:

```js
return await call("asset.import", {
  base:ctx.revision, id:"guide", path:"assets/source/guide.glb", rebind:true,
  settings:{visual:true}, author:ctx.input.author, license:ctx.input.license,
  distribute:ctx.input.distribute, requestKey:ctx.task+"/clip"
})
```

This stores the new model and its pin in one revision, so hit regions, ragdolls and bone queries never see an unpinned rig. If a hit region names a bone that the new rig does not have, the import fails and names the bone, and the project stays as it was. With `dryRun:true` the same checks run and nothing is stored. `details.binding` has the new `meshId`, `rigId` and node counts. Its `lostNodes` lists the bones and sockets of the old rig that are gone. Scripts look those up by name while the game runs, so check the list for names your scripts use. An installed guest that holds the old `meshId` needs the new one.

Without `rebind`, an import removes the pin. It fails if a hit region needs the pin. Otherwise it succeeds and `details.binding.dropped` is `true`.

`fab.import` and `models.replace` put another model under a pinned ID too. They take the same `rebind:true` and report the same `details.binding`. A complete donor (`mode:"all"`) that is pinned itself brings its own pin along. `models.compatibility` accepts `rebind` and previews the result, including a bone that a hit region would miss. `models.prepare` and `models.assemble` only create new IDs, so they never remove a pin. To put their result under a pinned ID, pass it to `models.replace` as the donor with `rebind:true`.

Use `cursor` to retrieve further rows before choosing among duplicate names. The cooker provides `poseKey` in its nodes and joints tables. This is a zero-based rig node index. A skin's palette index, a vertex index and a display label have different meanings. Identify sockets by the `socket.` prefix on a fixed child. Use `models.character` for attachment definitions.

The `plugin.animation.inspect` result includes rows for every matching placement. The `binding` summary is present when querying by asset. Filters include `level`, `entity`, `part` and `asset`. The result also tells whether the project currently has an active reader.

| Guest input | Source |
| --- | --- |
| `entity` | `entityKey` or `key("pilot")` |
| `part` | `partKey` or `key("Visual")` for the top-level model. Nested positions use zero-based paths like `Visual.parts.0.parts.2` |
| `asset` | `assetKey` or `key("guide")` |
| `node` | Numeric `poseKey` from `models.mesh` |
| `mesh_id` | Eight `meshWords` interpreted as little-endian u32 values. The underlying bytes are the decoded 64-character BLAKE3 `meshId` |

Keys use FNV-1a over the exact UTF-8 spelling. The asset digest secures source bytes. The separate mesh identity covers the resolved rig, animation data and both geometry levels. A material-only change can preserve that identity. Recheck the cooker result before reusing a binding. `plugin.animation.bind` accepts `dryRun:true` and rejects a mismatched optional `meshId` before committing. Use `clear:true` to unbind. This leaves the authored animation and core renderer available.

One binding holds the rig, model correction and clip keys for all placements of that model. A rig is limited to 128 MiB of compact JSON and the keys to one million packed records. The simulation allows 1 GiB total encoded rig and key text per scene. Binding several models increases project storage. Export keeps explicit bindings on referenced models for gameplay bone queries, animated hit regions and ragdolls, including in pure PsychoScript projects. An ensemble actor profile is retained only when a guest imports a pose read or joint write. The inspection flag `active` reports guest imports.

## Read a pose

Declare `psy_v2.bone` in `manifest.imports`, `animation.read` in capabilities and grant that capability at installation. The direct function has five u32 parameters in the order shown above. The last is a guest address pointing to a 176-byte in/out record. Initialize the first 32 bytes with the expected mesh ID before each call. The Rust wrapper accepts `meshWords` by value. Request `plugin.inspect` with `sdk:"rust"` or `sdk:"c"` for the actual files. Enable `play.sdk.version=1` for Psychoscript calls to exported plugin methods.

```rust
// Inside a guest using the public SDK as module psy.
fn read_grip(node:u32, mesh:[u32;8]) -> Result<psy::BonePose,u32> {
    psy::bone(psy::key("pilot"), psy::key("Visual"), psy::key("guide"), node, mesh)
}
```

```c
#include "psy_v2.h"
int32_t sample(const uint32_t mesh[8], uint32_t node, PsyBonePose *out) {
    for (int i=0; i<8; ++i) out->mesh_id[i]=mesh[i];
    return psy_v2_bone(psy_key("pilot"), psy_key("Visual"), psy_key("guide"),
                       node, (uintptr_t)out);
}
```

| Byte offset | BonePose field | Meaning |
| ---: | --- | --- |
| 0 | `mesh_id[8]` | Required input digest words |
| 32 | `current[16]` | Current column-major 4 × 4 node-to-world matrix |
| 96 | `previous[16]` | Previous fixed-step matrix in the same coordinate system |
| 160 | `tick` | Source tick of the current pose |
| 164 | `previous_tick` | Previous sample index, clamped to zero |
| 168 | `flags` | Visible 1, joint 2, socket 4, pre-physics 8 |
| 172 | `node` | Sampled rig index |

Translation lives at indices 12–14 in metres. The matrix includes the world transform, child hierarchy, visual scale and cooked correction. To skin a vertex in the source mesh space, multiply a joint matrix by that joint's inverse bind matrix. The visibility bit reflects authored visibility and body enablement. It does not measure occlusion.

| Code | SDK symbol with `BONE_` prefix | Action |
| ---: | --- | --- |
| 1 | `READY` | Use the returned matrices |
| 0 | `MISSING` | Check the entity identity |
| 2 | `UNAUTHORED` | The placement has no authored model rig, for example an engine primitive |
| 3 | `UNLOADED` | The actor belongs to an inactive level. Wait for its activation |
| 4 | `UNBOUND` | Pin this model with `plugin.animation.bind` |
| 5 | `STALE` | Check the expected model ID and mesh digest against this visual slot |
| 6 | `NO_PART` | Resolve the authored visual path again |
| 7 | `NO_NODE` | Choose an index present in this model |

C names add `PSY_`. Test specifically for `PSY_BONE_READY`. Rust returns the other codes in `Err`. An unavailable read preserves the input digest and zeroes the rest of the output. A solver can explicitly skip optional joints or return the error from `step` to fail the whole transaction on a required one. Missing grants, invalid pointers and budget overflow fail without committing any part of the tick.

A gameplay method at tick n observes the completed pose from n−1. The pre-physics hook sees authored changes and animation advance before body integration. The post-physics hook sees the final body position and locomotion controls. A snap synchronizes the previous sample as it does for interpolation. At time zero the two initial poses coincide. Non-driven models use the fixed world clock. The reader never depends on whether an asset refinement page is installed.

Queries reuse the sampled rig across joints in the same guest invocation. Each call charges one host operation and 208 transfer bytes. The per-invocation ceiling is 16,384 distinct rig nodes across sampled placements. A second ceiling of 1,048,576 units charges both samples, including the node, joint, morph and channel counts and current animation layers and constraints. The `poseNodes` and `poseWork` counters appear in simulation hook costs.

## Read local and world stages

Ask `plugin.inspect` for `host.simulation.animation.joints`. The ABI 2 imports below have their own record version 1. Use the exact same entity, part, asset and cooked pose key as `bone`. The fifth argument is a guest pointer. All fields occupy little-endian four-byte words.

Declare `psy_v2.joint_read` and grant `animation.read`. The `JointRead` in/out record is 280 bytes. Initialize the first 40 bytes. A missing node or model returns the corresponding `BONE_` status and preserves the first ten words. Unsupported versions and stages abort the tick.

| Offset | Field | Content |
| ---: | --- | --- |
| 0 | `version, stage` | `JOINT_VERSION` = 1 and a read stage below |
| 8 | `mesh_id[8]` | Expected model digest words |
| 40 | `current[16], previous[16]` | World matrices at two fixed ticks |
| 168 | `tick, previous_tick, flags, node` | Sample clocks and node metadata |
| 184 | `translation[3], rotation[4], scale[3]` | Current local pose relative to the parent node |
| 224 | `previous_translation[3], previous_rotation[4], previous_scale[3]` | Prior local pose at the same stage |
| 264 | `observed_tick, source_tick` | Invoking tick and the tick that produced the current placement's controls, or its pose tick without controls |
| 272 | `before_owner, after_owner` | FNV-1a plugin IDs on this specific node, zero when unclaimed |

| Read stage | Value | Sample |
| --- | ---: | --- |
| `JOINT_BASE` | 1 | Authored clip, fades and masks before joint controls, planting, look and chain IK |
| `JOINT_CORE` | 2 | Same inputs with the engine's plant, look and IK passes enabled, excluding plugin controls |
| `JOINT_SOLVED` | 3 | All committed controls and built-in passes. `bone` always returns this stage |

`JOINT_FIXED` adds flag 16 for matrix-authored nodes, including fixed sockets. Their exact world matrices remain authoritative. The local values are a decomposition, so shear cannot be reproduced from them. Singular fixed transforms report a zero scale. `JOINT_OVERRIDDEN` adds flag 32 when this node has a committed owner on the selected stage. A child can move with its controlled parent and have no owner of its own.

## Apply weighted local poses

Declare `psy_v2.joint_write`, grant `animation.write` and include `"animation"` in `manifest.simulation.systems`. To read input poses, also authorize `joint_read` as above. The target must have one of the writer's components under `entity.components.Extensions`. Choose a TRS node using `models.mesh`. A pelvis, other root or child is addressed identically. Matrix-only nodes and sockets are read-only. Moving an ancestor moves its sockets.

1. On a fixed tick, gameplay changes and skeletal animation advance. `prePhysics` runs before integration.
2. Body poses and locomotion finish. Each `animation` hook (token 3) reads the same incoming pose. Writes stay private. `JOINT_SOLVED` reads the entry state until this phase commits. Read `previous` to access the last completed solution.
3. The evaluator blends `BEFORE_IK` controls after authored layers, runs planting, look targets and chain IK, then blends `AFTER_IK` controls. It recomposes affected world transforms and skin matrices.
4. `postPhysics` receives the completed pose, including any changes inherited by sockets. At the next gameplay tick a query method sees this same result. Enable `game.play.sdk.version=1` for `f.extension` or `c.extension` methods.

The hook can set `simulation.systemFuel.animation` to a lower reservation than `limits.fuel`. Only the animation hook accepts joint writes. Physics impulses and forces still use their designated physics hooks.

| Offset | `JointWrite` field | Content |
| ---: | --- | --- |
| 0 | `version, stage` | 1 and `BEFORE_IK` = 1 or `AFTER_IK` = 2 |
| 8 | `mesh_id[8]` | Expected digest words |
| 40 | `translation[3]` | Absolute local metres, each axis within ±10,000 |
| 52 | `rotation[4]` | Absolute local unit quaternion in XYZW order |
| 68 | `scale[3]` | Absolute local scale, 0.0001 through 1,024 per active axis |
| 80 | `weights[3]` | Independent translation, rotation and scale gains from 0 through 1 |

The full record occupies 92 bytes. All values must be finite. Zero-weight rotation and scale can be zero-filled. At least one channel must be active. Translation and scale use linear interpolation. Rotation follows the shortest quaternion arc. Render frames interpolate the two fixed-step sets of targets using their gains, including a transition to or from an unclaimed input.

```rust
// Called only from step(psy::ANIMATION). A half-weight absolute translation
// adjusts this pose by 4 cm. The other channels retain their authored values.
fn raise(entity:u32,part:u32,asset:u32,node:u32,mesh:[u32;8]) -> Result<(),u32> {
    let base = psy::joint_read(entity,part,asset,node,mesh,psy::JOINT_BASE)?;
    let mut position = base.translation;
    position[1] += 0.08;
    psy::joint_write(entity,part,asset,node,&psy::JointWrite {
        version:psy::JOINT_VERSION, stage:psy::BEFORE_IK, mesh_id:mesh,
        translation:position, weights:[0.5,0.,0.], ..Default::default()
    });
    Ok(())
}
```

A successful raw write returns 1. One writer may claim a given placed node and stage per tick. This includes claims from the same plugin and across plugins even when the requested translation and rotation channels differ. A duplicate, stale pin, invalid transfer, nonfinite composed matrix or guest failure rolls back the complete tick. No solver is selected by a write. If a guest takes responsibility for a contact, configure the actor's other controls so that contact receives a single final correction.

Omit the write next tick to release the node. An experiment that freezes the actor or animation retains the last applied controls and their source tick. Moving to another level establishes fresh ownership. Snapshot restore and seek recover both sets of fixed poses. To remove an extension permanently, detach its components and scripted dependencies, then remove the package or standalone plugin. The authored clips and built-in controls remain available.

Each `joint_read` charges 320 transfer bytes. Each `joint_write` charges 92 transfer bytes and one output. Sampling budgets count each distinct placement and requested stage. A phase accepts at most 4,096 controls across all writers, with a separate final validation limit of 16,384 nodes and 1,048,576 work units across touched placements. `play.inspect` lists the committed `jointControls` count, affected placements and up to 64 rows with owner, source tick, local target and weights. Use `omitted` to identify a truncated report.

## Fixed actor placements

A project using a built-in controller can authorize the same pose API without transferring control to a gameplay script. Install a simulation-v2 module with the ordinary `plugin.install` operation. Its hooks run on a passive host. Observe the host with `plugin.inspect` and keep the project's existing controls, identities, roster and seed.

1. Call `plugin.animation.inspect` with `part:"Cast"`. Follow the cursor. Each placement has an `entity`, a stable `entityKey`, its `source` scene entity, `kind`, `asset`, `assetKey`, `partKey`, diagnostic `tag` and, where applicable, a paired `partner` ID. Resolve the entity again when changing project content. Tags identify draw submissions and can change when authored order changes.
2. For each distinct ACT1 asset call `plugin.animation.bind` with the selected row's `sourceDigest` as `meshId`. This authenticates the complete actor file. The result pins the motion profile once, shared by all placements. Query by asset to obtain `binding.poseKeys` with the retained node indices, names and parents. Keep the eight `meshWords` on the guest's binding together with the asset key. ACT1 joints have named pivots and a fixed hierarchy. The retained subset does not include imported socket definitions.
3. Attach per-actor components by patching `passive.bindings` via `scene.patch` and `game.set`. Its shape is `{[entity]:{[plugin]:{[component]:fields}}}`. A whole-map set replaces prior bindings. Preserve other actors and plugins when doing so. Use the SDK's `members` and `get` with those typed components, then read or write against `key("Cast")`. A mounted actor and its mount are independently addressable. Choose authorized nodes and detail rates in the guest.

To change one plugin's bindings while preserving others use `plugin.bind`. This Psychoscript example targets the profile component of a plugin that is already installed, with its asset pinned.

```js
const selected = await call("plugin.animation.inspect", {
  revision:ctx.revision, part:"Cast", limit:1
})
const actor = selected.rows[0]
if (!actor?.bound || actor.stale) throw new Error("Bind this actor's current ACT1 file")
const {binding} = await call("plugin.animation.inspect", {
  revision:ctx.revision, asset:actor.asset, limit:1
})
const root = binding.poseKeys.find(joint => joint.parent === null)
if (!root) throw new Error("Missing retained root")
return await call("plugin.bind", {
  base:ctx.revision, id:"cast-probe", requestKey:ctx.task+"/profile",
  bindings:{[actor.entity]:{Profile:{
    mesh:actor.meshWords,
    meta:[actor.assetKey,actor.tag,root.poseKey,binding.poseKeys.length,2]
  }}}
})
```

At tick n the actor `prePhysics` hook reads the committed controller motion from n−1. The controller then advances and captures one world-space drive per actor, including a short history of support points on the terrain. A motion drive tracks gait phase, heading, clip, animation time, gesture, visibility and retirement. The `animation` hook sees that tick's incoming pose. The `postPhysics` hook sees the same tick after all edits commit. An edited mount root moves its saddle and rider. A late pelvis edit on the rider can deliberately leave the seat. The animation pose does not change the controller's travel or collision position.

The core builds local transforms from retained bind pivots and parent relationships. The root's parent is the logical actor transform. World-space matrices agree with the player's skin palettes at the tick boundary. In-between frames interpolate drive state and controls. A skipped draw or a camera-only edit leaves the two simulation samples intact. Without an enabled reader or writer, there is no authoritative drive history or exported motion profile for simulation.

## Reproduce the checks

After building the host, `world` trace example and web player, run the following from the engine directory.

The test prepares a local skinned character and a socket using public operations, binds two placements under a moving body, compiles the SDK in C11 and a Rust Wasm guest, then exercises step, seek and snapshot restore. The guest also checks a missing entity, primitive, unbound model, mismatched mesh, unknown part and absent index. A required-joint error halts at the prior digest. Browser diagnostics read submitted joint transforms before and after detail pages arrive. Reports default to `target/bones-proof`. Set `POSE_PROOF` to choose another path.

The December 16 read-only trial matched 129 recorded native/Wasm states. Each of Standard and Compact captured thirteen ticks. On the local GPU, measured joint translations and all sixteen entries of both socket matrices agreed exactly with the guest. The acceptance threshold is 0.00002 in world matrix components.

The weighted-control trial on build 173 matched the same 129 states and thirteen measured ticks per profile. Standard and Compact matched the guest's world transforms exactly, including the final wrist socket. Across a measured 64.33 mm motion, the interpolated halfway sample was within 0.051 mm of the midpoint. The trial checked 17 atomic refusals and verified that removing the writer restored ordinary playback. Its reports default to `target/joints-proof`.

### Crowd verification

A test that has since been removed made an isolated copy of the reference battle and built a Rust Wasm guest from `plugin.inspect`'s SDK. It resolved all 200 people and 40 mounts through `plugin.animation.inspect` and checks identities against `battle.roster`. Every tick the guest proposes a weighted control on all 240 placements, including the mount roots. It reads the positions of all 7,280 retained pivots at tick one. After that, the guest's three sampling rates cover 16, 112 and 112 placements and read 1,384 pivots per tick. The renderer independently changes mesh detail by camera distance.

The test compares the guest's hashes with the actual submitted skinning palettes, then cross-checks root and edit coordinates directly. It also compares consecutive current and previous positions, switches cameras at a single tick, resumes a checkpoint, seeks, and compares 71 complete native and Wasm states. A stale mesh word and a post-physics fuel exhaustion must leave the entire controller at the original digest. Reports and overview and close captures go to `target/ensemble-proof`. Override the location with `ENSEMBLE_PROOF`.

For a fixed ACT1 drive the stage can reuse two core palettes per placement. The cache is keyed by capture identity, so two replay branches at one tick cannot share changed motion. Saved state carries its drive, contact anchors and sparse controls. A missing cache simply recomputes the palette. Pre-IK edits and an edited mount driving its rider receive their own solve. The same validation and sampling limits apply on hits and misses.

On December 16 the build 175 export and optimized build 176 matched the same tick-70 digest `5f0c04c2791315c143aeaae45c42f703c3a5c0e9b19ddc3f76d4c84dc6a68ad8`. Both WebGPU profiles measured zero difference in sampled root and edited-node coordinates. Maximum measured seat drift was 3.94 micrometres. Matched camera routes in Chromium 147 on Apple Metal gave the following diagnostic timings in milliseconds. Each series measures 62 individual Wasm simulation steps after eight warmup ticks, excluding drawing and diagnostic readback. These timings describe this test workload, which includes its guest. They do not establish a frame-rate or startup gate.

| Profile | Build 175 p50 | Build 175 p95 | Build 176 p50 | Build 176 p95 |
| --- | ---: | ---: | ---: | ---: |
| Standard | 33.1 | 35.8 | 13.7 | 14.7 |
| Compact | 36.1 | 42.7 | 13.2 | 14.2 |


### Contact history with sparse reads

An ACT1 registration retains four ground contact points per controller slot. A cached prior pose supplies those points when available. On a miss the host samples just the eight walking leg keys or the four hoof transforms. It uses the same terrain, contact correction and clip interpolation as a full pose. A rider uses the mount's ground support. The next read can request any joint. There is no read count threshold, visibility filter or lower detail pose in the simulation.

Paired development-build measurements cover 200 humanoids and 40 mounts on Apple M2 Max. The Node 24.24 test alternated four players in process, rotating the first player at each tick and reversing the order after a reset. Each player warmed for 45 ticks, then measured 300 single-step calls per order. Each cell below is the median of 600 paired costs for registering the same two animation assets, in milliseconds. Each guest and behavior remained fixed within a pair. The machine was running concurrent workloads. Both runs are included to show timing variation.

| Guest workload | Before | After | Repeat before | Repeat after |
| --- | ---: | ---: | ---: | ---: |
| Idle with no active members | 2.178 | 0.601 | 3.086 | 0.677 |
| 240 independent origin reads | 2.127 | 0.596 | 2.483 | 0.597 |

The native animation workload ran four 12-tick trials per build in alternating order. Median **subjects** capture fell from 0.972 to 0.276 ms with 16 consumers and from 0.082 to 0.072 ms with 240. A full group still reuses more cached poses than a sparse group. These are CPU diagnostics, excluding WebGPU, UI and presentation. The development player grew by 4,000 uncompressed Wasm bytes.

Across six idle, root, joint and layered animation fixtures both player builds agreed at 12 checkpoints through tick 345. Restoring tick 45 and advancing to 120 matched the uninterrupted state. The registered and unregistered worlds keep different state by design. The portable comparator requires state parity across player builds for each world separately.

To repeat on two exported app directories, use matching worlds and a common seed and seat. The source test fixtures are private. The script works with other projects.

