# Animated hit regions and gameplay bone queries

Attach primitive hit volumes (`sphere`, `capsule`, `box`, `cylinder`) directly to animated skeletal bones so deterministic 60 Hz gameplay rays, sweeps, and overlaps test against where a character's head, torso, limbs, or weak spots actually are on screen — without spawning extra physics bodies or running GPU readbacks.

The simulation reuses the same deterministic CPU skeletal evaluator as rendering and active ragdolls, including clips, crossfades, animation graphs, layers, look targets, two-bone IK, FBIK, rig constraints, and ragdoll blends.

## Author hit regions on `game.play.physics.hitRegions`

List up to 256 actors under `game.play.physics.hitRegions`. Each link maps one actor to 1–64 uniquely named hit regions mounted in bone-local coordinates:

```json
{
  "physics": {
    "gravity": [0, -9.81, 0],
    "hitRegions": [
      {
        "actor": "guard",
        "layer": 4,
        "replaceBody": true,
        "surface": "flesh",
        "regions": [
          {
            "name": "head",
            "bone": "mixamorig:Head",
            "shape": { "type": "sphere", "radius": 0.14 },
            "offset": [0, 0.08, 0],
            "surface": "bone"
          },
          {
            "name": "torso",
            "bone": "mixamorig:Spine2",
            "shape": { "type": "capsule", "radius": 0.2, "halfHeight": 0.22 },
            "offset": [0, 0.05, 0],
            "rotation": [0, 0, 0, 1],
            "surface": "armor"
          },
          {
            "name": "leftArm",
            "bone": "mixamorig:LeftForeArm",
            "shape": { "type": "capsule", "radius": 0.08, "halfHeight": 0.16 },
            "offset": [0, 0.14, 0]
          }
        ]
      }
    ]
  }
}
```

### Link fields

| Field | Default | Meaning |
| --- | --- | --- |
| `actor` | Required | Stable entity ID (unique across `hitRegions`). |
| `layer` | `1` | Nonzero 32-bit layer bitmask matched against `filter.mask`. |
| `replaceBody` | `false` | When `true` and a query enables `filter.hitRegions`, skip the actor's own coarse `Body` shape in favor of its animated hit regions while walls, terrain, and other bodies still occlude normally. |
| `surface` | None | Default physical surface identifier (`1–64` ASCII alphanumeric/`-`/`_`/`.`) inherited by regions on this link. |
| `regions` | Required | Nonempty array of 1–64 `Region` entries with unique `name` values. |

### Region fields

| Field | Default | Meaning |
| --- | --- | --- |
| `name` | Required | Unique per-link hit region identifier (`1–64` ASCII alphanumeric/`-`/`_`/`.`, e.g. `"head"`, `"torso"`, `"weakspot"`). Reported as `region` of a hit. |
| `bone` | Required | Rig node/bone name (`1–128` bytes, e.g. `"mixamorig:Head"` or `"#4"`) in the actor's bound model, or `"root"` on actors without a pose binding. Reported as `bone` of a hit. |
| `shape` | Required | Primitive shape in metres, unscaled unless `inheritScale` is set: `sphere`, `capsule`, `box`, or `cylinder`. `mesh`, `compound`, `convex`, and `cone` are rejected to keep queries fast and bounded. Planar (`plane: "xy" \| "xz"`) worlds support `sphere`, `box`, and `capsule`. |
| `offset` | `[0, 0, 0]` | Bone-local translation in metres (within ±1,000 m), rotated by the bone's world orientation. Unscaled unless `inheritScale` is set. |
| `rotation` | `[0, 0, 0, 1]` | Bone-local unit XYZW quaternion applied after the bone's world orientation. |
| `inheritScale` | `false` | Scale the region's `offset` and `shape` with its actor. See [Scale with the actor](#scale-with-the-actor). |
| `surface` | None | Optional per-region physical surface override. Resolution order is `region.surface` → `link.surface` → `Body.surface`. |
| `layer` | None | Optional nonzero per-region layer override replacing `link.layer` for this region. |

### Scale with the actor

A bone follows its actor's scale, but by default a region's `offset` and `shape` stay in world metres at any scale. Set `inheritScale: true` on a region to scale them too, then author it once for an actor at scale 1:

```json
{ "name": "head", "bone": "head", "shape": { "type": "sphere", "radius": 0.145 }, "offset": [0, 0.067, -0.046], "inheritScale": true }
```

The scale is the actor's current `Transform`, also as set by `f.set_scale`, including any parent's. It is read with the pose, so a change applies to the next tick's queries. `Visual.scale`, `Visual.size` and import scaling fit the model to the actor and do not count.

With a uniform scale, everything is multiplied by it. When the three axes differ:

- **Offset and centre** go through the full scale, so the region stays on the same spot of the drawn model.
- **Capsule and cylinder length** is multiplied by the stretch along the shape's own axis, and that axis turns with the scaled model. Capsule segment ends match the drawn limb exactly.
- **Radius** of a sphere, capsule or cylinder is multiplied by the largest of the actor's three axis scales, whatever the pose. A round shape is therefore never thinner than the drawn one. With scale `[1.1, 1, 1]` a 0.1 m radius becomes 0.11 m in every direction. With `[0.9, 1, 1]` it stays 0.1 m.
- **Box half extents** are each multiplied by the stretch along that edge. The box stays rectangular, with its local Y edge exact.

Actor scales are always positive (zero and negative values are rejected). Scaled dimensions are held within the usual 0.001–1000 m shape limits. `{ type: "hitRegions" }` returns the scaled shape.

## Pose bindings (`plugin.animation.bind`) and `"root"` fallback

Skeletal bone evaluation requires the actor's model asset to carry a deterministic pose binding (`settings.poseBinding`), created with `plugin.animation.bind`:

- **Bound models**: Every `region.bone` is resolved against the bound rig when the stage is built. A missing bone name or missing `Visual.clip` fails loudly at run startup with the actor, model, and bone name.
- **Unbound actors**: Actors without a pose binding (primitives, unbound models, or body-only props) can still attach multi-part hit regions using `"bone": "root"`, which places each region relative to the actor's world transform. Naming any non-`"root"` bone on an unbound actor fails with an actionable error prompting you to run `plugin.animation.bind`.
- **Changed models**: Import a changed clip or rig with `rebind: true` on `asset.import` or `fab.import`, or adopt another model with `rebind: true` on `models.replace`. The new model and its pin arrive in one revision, so the regions can stay. See [Bind the model](animation-bindings.md#bind-the-model).

## Opt-in queries (`filter.hitRegions`) and `replaceBody`

Existing ray, sweep, and overlap queries default `filter.hitRegions` to `false`, preserving 100% backwards compatibility. Pass `filter: { hitRegions: true }` to include active (visible and enabled) animated hit regions:

```venom
@derive(std.Json)
pub struct State { pub harm: f32 = 0.0f32, pub target: str = "" }

@derive(std.Json)
struct Lens { eye: [f32; 3], target: [f32; 3] }

@derive(std.Json)
struct Filter { ignore: str, hitRegions: bool, limit: u32 }

@derive(std.Json)
struct Shot { r#type: str, origin: [f32; 3], direction: [f32; 3], distance: f32, filter: Filter }

@derive(std.Json)
struct Hit { id: str, r#region: Option<str> = .None, bone: Option<str> = .None, surface: Option<str> = .None }

pub fn step(mut s: State, mut f: pe.Frame) {
    let .Some(lens) = f.camera_was<Lens>() else { return }
    let aim: [f32; 3] = [lens.target[0] - lens.eye[0], lens.target[1] - lens.eye[1], lens.target[2] - lens.eye[2]]
    let shot = Shot {
        r#type: "ray", origin: lens.eye, direction: aim, distance: 60.0f32
        filter: Filter { ignore: "player", hitRegions: true, limit: 1u32 }
    }
    if f.scene<Shot, Vec<Hit>>(shot) is .Some(hits) && hits.len() > 0u64 {
        let hit = hits[0]
        // hit.id      -> "guard" (or "wall" if a solid wall stood in front)
        // hit.region  -> "head" | "torso" | "leftArm" (.None on body/terrain hits)
        // hit.bone    -> "mixamorig:Head" (.None on body/terrain hits)
        // hit.surface -> "bone" | "armor" | "flesh" (region -> link -> body)
        let zone = hit.r#region ?? ""
        s.target = hit.id.clone()
        s.harm = if zone == "head" { 2.5f32 } else if zone == "torso" { 1.0f32 } else { 0.6f32 }
    }
}
```

- **Occlusion with `replaceBody: true`**: When `replaceBody` is `true`, a ray/sweep/overlap with `filter.hitRegions: true` skips the actor's coarse movement capsule so shots pass cleanly through gaps between limbs and strike exact animated head/torso/limb volumes — while static walls, terrain, props, and other actors' bodies still occlude normally.
- **Ignoring self**: `filter.ignore` excludes both an actor's physics body and all of its hit regions.
- **Visibility & enabled state**: Disabled physics bodies (`enabled: false`) and hidden actors (`visible: false`) are excluded from hit-region queries.
- **All query entry points**: `filter.hitRegions: true` works in synchronous `f.scene`, `f.ray` and `f.ray_first` with `hit_regions: true`, deferred `f.request`, `f.queries` of the world script, and CLI/MCP `physics.query`.

## Direct bone and hit-region queries

Two lightweight read-only scene queries expose animated bone transforms and world-space hit regions directly to scripts:

### `{ type: "bone", actor, bone }`

Samples any rig bone or socket on any actor whose model carries a pose binding (`plugin.animation.bind`), returning its place or `null` if the actor is unbound or lacks that bone:

```venom
@derive(std.Json)
pub struct State { pub muzzle: [f32; 3] = [0.0f32; 3] }

@derive(std.Json)
struct AskBone { r#type: str, actor: str, bone: str }

@derive(std.Json)
struct BoneAt { translation: [f32; 3], rotation: [f32; 4], visible: bool, socket: bool }

pub fn step(mut s: State, mut f: pe.Frame) {
    let ask = AskBone { r#type: "bone", actor: "player", bone: "socket.muzzle" }
    if f.scene<AskBone, Option<BoneAt>>(ask) is .Some(.Some(muzzle)) && muzzle.visible {
        // muzzle.translation -> [x, y, z] in world metres
        // muzzle.rotation    -> [x, y, z, w] unit quaternion
        // muzzle.matrix      -> 16-float column-major world matrix
        // muzzle.visible     -> bool (visual + body enabled)
        // muzzle.socket      -> true for socket.* nodes
        s.muzzle = muzzle.translation
    }
}
```

In behaviors, `{ type: "bone" }` requires only `Transform` read permission (no `Body` read needed).

### `{ type: "hitRegions", actor }`

Returns all configured hit regions for `actor` evaluated in current world space as a list of `{ name, bone, surface?, layer, translation, rotation, shape }`, or `[]` if the actor has no hit-region link. Useful for AI weak-spot targeting, debug-draw visualization, and hit-volume verification:

```venom
@derive(std.Json)
pub struct State { pub head: [f32; 3] = [0.0f32; 3] }

@derive(std.Json)
struct AskZones { r#type: str, actor: str }

@derive(std.Json)
struct Zone { name: str, bone: str, layer: u32, translation: [f32; 3], rotation: [f32; 4] }

pub fn step(mut s: State, mut f: pe.Frame) {
    let ask = AskZones { r#type: "hitRegions", actor: "guard" }
    if f.scene<AskZones, Vec<Zone>>(ask) is .Some(zones) {
        for zone in zones { if zone.name == "head" { s.head = zone.translation } }
    }
}
```

In behaviors, `{ type: "hitRegions" }` requires `Transform` and `Body` read permissions.

## Per-tick caching and determinism

- **Per-tick pose caching**: Evaluated bone poses and world-space hit regions are cached per `(actor, tick)` for the duration of the tick's queries. Firing 20 rays, reading several bones, and inspecting hit regions in the same tick evaluates each actor's skeleton once.
- **Bit-for-bit determinism**: All hit-region transforms, contact points, normals, distances, and checkpoint floats canonicalize signed zeros (`-0.0` → `+0.0`). Hits sort by `(distance, descending penetration, id, region, bone)` for a total, order-independent tie-break across native, WebAssembly, seek, and checkpoint restore.
- **Backwards compatibility**: Worlds without `hitRegions` emit identical snapshots and digests. Queries with `filter.hitRegions: false` (the default) never evaluate skeletons and never emit `region` or `bone` on hits.
