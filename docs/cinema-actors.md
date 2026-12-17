# Actor direction, attachments and camera clearance

A camera can now follow an animated hand, focus through a lantern attached to it and keep moving while the recorded game is paused. Use the same sequence for `sequence.sample`, `film.preview` and `film.plan`. Give those operations a sealed `build`. If omitted for an attachment or mesh review, the host looks for a build matching the selected revision.

## Direct a prepared rig

Run [cinema-attach.psy](../examples/programs/cinema-attach.psy) through `script.run` using the project that owns the rig. This example uses the generated actor in [film-actors.py](../tests/film-actors.py). Replace the build ID and supply names from your project.

```json
{
  "build": "BUILD_ID",
  "entity": "pilot",
  "rig": {"socket": "grip"},
  "offset": [0, -0.226, 0],
  "frames": 12,
  "freeze": true,
  "actors": {
    "pilot": {
      "clip": "wave",
      "tracks": {"seconds": 0.62},
      "pose": {
        "inherit": false,
        "joints": [{
          "node": "role:lowerArm.L",
          "additive": true,
          "rotation": [0, 0, 0.25708055, 0.96638998],
          "weight": {"keys": [{"frame": 0, "value": 0}, {"frame": 11, "value": 1}]}
        }]
      }
    }
  }
}
```

The program returns the timeline, replay identity and a measurement artifact. Read it with `artifact.read`. An optional `inspect` array selects arbitrary destination frames. Supply a fresh request key as `preview` to render the selected frames and calculate visibility masks. A rig can also be used directly from a timeline.

```json
{
  "version": 1,
  "fps": [24, 1],
  "bindings": {
    "lamp": {"entity": "pilot", "rig": {"socket": "grip"}, "offset": [0, -0.226, 0]},
    "face": {"entity": "pilot", "rig": {"role": "head"}}
  },
  "shots": [{
    "id": "lean", "range": [0, 24],
    "follow": "face", "lookAt": "lamp", "focusOn": "lamp", "local": true,
    "tracks": {"eye": [-0.35, 0.31, 3.1], "target": [0, 0, 0], "focalMm": 40},
    "actors": {
      "pilot": {
        "clip": "wave",
        "tracks": {"seconds": 0},
        "pose": {
          "inherit": false,
          "layers": [{"clip": "wave", "mask": "arm.L", "seconds": 0.62}],
          "joints": [{"node": "arm.R", "rotation": [0, 0, 0, 1], "afterIk": false}],
          "look": [{"node": "role:head", "target": [0.8, 1.9, 4], "limit": 0.4}],
          "ik": [{
            "root": "arm.R", "joint": "elbow.R", "end": "wrist.R",
            "target": [-0.72, 1.47, 0.062], "pole": [-0.48, 1.1, 0.68]
          }],
          "morphs": [{"node": "part.face.0", "target": "blinkLeft", "weight": 0.89}]
        }
      }
    }
  }]
}
```

## Select an attachment

Choose one selector inside `binding.rig`. In a layered scene address the model with `part`, which defaults to `Visual`. A nested address looks like `Visual.parts.0.parts.2`. Leave the outer estimated `socket` and `part` fields unset.

| Selector | Resolution |
| --- | --- |
| `node` | A unique name in the sealed model or its stable `#index` |
| `role` | A prepared role such as `hand.L` resolved from the exact build revision |
| `socket` | The named mount created by `models.assemble`, including its imported or authored offset |

Use `models.pose` with `table:"nodes"` to list the hierarchy. For a prepared character use `models.character` with `table:"roles"` or `table:"sockets"`. A socket can have a fixed matrix. Bind the camera to it and direct its parent joint if it needs to move.

The optional `binding.offset` is a point in node-local coordinates. The evaluator applies the animated hierarchy, model correction, part transforms, live controller and entity placement, including authored scale. `local:true` rotates the camera's eye and aim offsets with the sampled orientation. Use this for a chase rig and leave it false for a camera that translates without rolling with the actor. Very strong nonuniform scale or shear can affect the orientation decomposition. The point itself uses the full matrix.

Every shutter sample evaluates the attachment from the recorded pose and the same clip keys, controls and staged joint contributions used in the player. The history retains only queried actors across the replay and has a separate 96 MiB budget. A missing, ambiguous, incompatible or hidden required attachment fails with context. Optional review subjects can report a missing sample.

In `sequence.sample`, look for the subject's `rig`, `worldAnchor`, `anchorRotation`, `anchorPx` and `motionPxPerSecond`. `rig` identifies the actual model, part, controller, resolved node, index and cast role or socket. The object's projected bounds and raster masks still describe its overall silhouette. Keypoint tracking does not infer a semantic per-bone segmentation mask.

## Direct a pose

Put controls in `shot.actors[entity].pose`. An actor needs a Driver or Body. A shot overlays an interpolated presentation on a temporary state. Saves, physics, gameplay events and guest state remain unchanged. An explicit base `clip` or `tracks.seconds` detaches the recorded animation controller as in earlier film versions. With `pose.inherit:false` the runtime controller is discarded, leaving the selected base clip and film controls. Committed guest joint contributions are still respected and a film joint edit at the same stage is applied last.

All controls reuse the [timeline curves](cinema.md). A scalar, vector or unit quaternion may be constant or keyframed. Quaternions use XYZW order with shortest-arc interpolation. The default contribution weight is 1. Resolve node selectors by unique name, `#index` or `role:hand.L` syntax.

| Array | Limit per film layer | Fields and units |
| --- | ---: | --- |
| `layers` | 8 | `clip`, optional subtree `mask`, absolute `seconds`, `looping`, `weight`, `additive`. Omitted seconds advance from shot start in film time. |
| `joints` | 128 | `node`, one or more of `translation`, `rotation`, `scale`, optional `weight`, `additive`, `afterIk`. Transforms are parent-local. |
| `look` | 8 | `node`, world-space `target`, optional local unit `axis` defaulting to +Z, angular `limit` in radians and `weight`. |
| `ik` | 8 | Consecutive `root`, `joint`, `end`, world-space `target`, optional world-space `pole` and `weight`. |
| `morphs` | 64 | `node`, `target`, signed shape `weight`, optional contribution `mix`. |

Joint contributions default to after the IK solve. Set `afterIk:false` for a joint that should influence it. An additive translation is a local delta, scale is a multiplier and rotation is a local quaternion composed on the right. A non-additive control blends toward the supplied absolute local value. Contributions run in array order within each stage.

Clip layers, morphs, look and IK currently require one primary articulated Visual on the actor. Addressed joint tracks can also target a nested part. Each actor overlay selects one part. Prepared fixed-matrix nodes are valid camera targets but cannot receive direct TRS keys. Generic bindings cover imported Visual rigs and prepared character mounts. Procedural formations still use their existing rider, mount and estimated anatomy anchors.

## Check attachment and IK error

Use [cinema-contact.psy](../examples/programs/cinema-contact.psy) to measure a hand against its reach target, two prop mounts against their intended separation or a planted foot against a socket on a moving support. Bind each subject in the timeline. The program takes a `source` object accepted by `sequence.sample` and up to eight checks.

```json
{
  "source": {
    "build": "BUILD_ID",
    "sequence": "passing-light",
    "width": 400, "height": 224, "range": [0, 6]
  },
  "checks": [
    {"from": "grip", "to": "lamp", "distanceMeters": 0.226, "toleranceMeters": 0.0001},
    {"from": "reach", "to": [-0.72, 1.47, 0.062], "shot": "layer", "toleranceMeters": 0.002}
  ]
}
```

`to` can be another binding or a fixed world point in metres. The defaults are zero separation and one centimetre of tolerance. The report includes the worst absolute error, first failure, number tested and missing count. A requested shot with no matching views fails the check. Both views of a dissolve count unless you select one shot. For a range, verify that coverage is exhaustive before drawing conclusions about every frame. These measurements check posed anchor geometry and do not establish a physical contact force.

The [189 contact fixture](evidence/film-contact-189.json) kept a 22.6 cm offset within 0.0000001 m over six frames. The wrist met its keyframed target within 0.00000005 m. The same program detected a deliberately wrong 12 cm separation in every frame and an unmatched shot.

## Reconstruct the prior exposure

The motion pass uses the prior destination frame, including on sparse extracts. During a hold the camera or joints can still move. Reversing take time reverses the displacement. Exact repeats, camera cuts and changes of dominant view during a dissolve reset the pair. `film.schedule` exposes the prior exposure. The first frame in a selected render range can therefore have a valid predecessor outside that range.

A player advertising `filmMotionVersion()` supports motion pairs version 1. Historical schedules keep their forward-only reconstruction. A shot with pose controls requires `filmPoseVersion()`. If a build predates the required player support, rebuild with the current engine.


## Test camera clearance

Add `"meshClearance"` to `measures` in `sequence.sample`, `film.preview` or `film.plan`. The first can test a shot before starting the renderer. This example reads a range in the [Under the Arch](../examples/programs/cinema-arch.psy) timeline. Use the build, take and revision returned when recording your own run.

```js
const review = await call("sequence.sample", {
  ...ctx.input.source, width:640, height:360, range:[336,352],
  subjects:["oak-rider"], measures:["meshClearance","focus"], radius:0.15
})
return {artifact:review.artifact, measures:review.measures}
```

Read `rows[].views[].clearance` from the result or its `artifact.read` payload. `contact.frame` gives the first hit along the straight segment connecting the previous and current camera centers. A cut starts a fresh segment. `minimumMeters` is the closest surface gap after subtracting the camera radius. `nearestSource` and `blockerSource` distinguish triangles, terrain and fallback bounds. The separate `nearPlane` reports what crosses the finite viewing rectangle at the current frame. Each subject's `sightLine` tests the ray to its animated anchor. A clear ray can coincide with partial occlusion elsewhere on the same subject. For silhouette coverage and pixel-level occluders, add `visibility` to an actual frame render.

The host reads sealed scene pages and walks each finest available geometry hierarchy. Static props and Visuals use triangle trees shared across placements. The sphere sweeps consider faces, edges and vertices. Consistently oriented closed meshes up to 250,000 triangles also support interior tests. Open and nonmanifold surfaces remain two-sided. The review limits input to 256 MiB of pages and 1.6 million unique triangles. Keep `clearance` for a cheaper bounds-only check.

The `mesh` record reports pages, counts, fallback examples and omitted sensors or water. Actor bounds still cover moving bodies, deformation, active clips, skins and morphs. Terrain uses sampled ground height. Shader-animated scenery is measured at rest. Alpha textures and material cutouts are not sampled. The path between frame centers is a chord, so use a higher sample rate if the camera turns tightly around a corner.

## Reproduce the checks

Run these against a matching native engine, web player and local Chromium. Add `--headless` for CPU-only pose or geometric checks.

```sh
python3 -B tests/film-actors.py --engine target/release/engine --out target/actors-proof
python3 -B tests/film-geometry.py --engine target/release/engine --out target/mesh-proof
```

| Evidence | Result |
| --- | --- |
| [Actor reports](evidence/film-actors-187.json) and frames [0](evidence/film-actors-187-0.png), [2](evidence/film-actors-187-2.png), [3](evidence/film-actors-187-3.png) | Six WebGPU frames each at 24 and 60 fps. The lamp socket moved 18.46 cm during a hold. Its absolute location agreed with independent forward kinematics within 0.00000018 m. Rendered emission centroids stayed within 2.83 pixels of the projected anchor. Motion differed from projection by at most 0.212 pixels. Out-of-order seeks, state hashes and event hashes agreed. |
| [Geometric report](evidence/film-geometry-187.json) with [open](evidence/film-geometry-187-0.png) and [blocked](evidence/film-geometry-187-3.png) rays | The mesh sweep passed an opening incorrectly flagged by coarse bounds. The wall contact was frame 3.95, the rounded edge contact was 6.486266, and a near miss left 2.5 cm. Four ID passes contained 164, 792, 2,240 and zero visible target pixels. |
| [Four Banners collision evidence](evidence/film-arch-clearance-188.json) | Replayed the separate camera paths from [cinema-review.psy](../examples/programs/cinema-review.psy) in a private copy of build `7370824ac42db53b494e`. The test covered 487,904 placed triangles in 69 instances. The arch proxy hit at 336.347, while its triangle surface hit at 336.751. The triangle near-plane test reported only the arch. A separate ray hit `tree_8` through frames 336–345, agreeing with the dominant occluder in the earlier [G11 masks](cinema.md#g11-acceptance-record). Its rest surface also intersected the deliberate camera sweep at frames 341, 342 and 345. All four queries retained one replay, state and event hash. |

The [189 signed-time check](evidence/film-geometry-189.json) verified canonical OpenEXR attribute order on beauty and geometry passes. The 13-frame motion film exercised forward, fractional, reverse and held times, animated camera moves and cuts. Maximum vector error was 0.0078125 pixels. Extracting reverse frame 5 alone produced the same motion pixels and the same complete EXR SHA-256. Earlier builds could write two custom header attributes in either order. Sorting those attributes before sealing the file leaves compressed pixel data untouched. This does not imply that all radiance samples are identical across devices.

Watch the short [24 fps attachment film](evidence/film-actors-187-24.webm), [60 fps attachment film](evidence/film-actors-187-60.webm) and [signed-time motion film](evidence/film-geometry-187-motion.webm). Step through individual frames to inspect the fast cuts. The engine's optional WebCodecs adapter encoded these silent WebM files from the synthetic PNG sequences. The [delivery record](evidence/film-movies-187.json) includes decoded frame counts, plan IDs and verified hashes. For local frame inspection use each plan's `.engine/films/<plan>/manifest.json` under the project folder created by the tests.
