# Gameplay camera collision

Supply `arm` on a spatial gameplay camera to bring the eye forward when a body, the ground or a piece of scenery gets between the target and the requested eye. Leave it out for an unrestricted camera. The authored eye and target stay in the script, save and replay. Only the presentation worker moves the eye. No new capabilities, scene data or network requests are required.

The [walking helper](../examples/programs/lib/walk.venom) has the option `use_camera_arm` for a third-person boom. The helper then disables its previous-tick sweep, and the script adds `arm` to the camera. [Witchlight](../examples/programs/witchlight.game.venom) shortens its boom in the script with such a sweep instead. Use [the offline path planner](camera-arm.md) to check static obstacles before recording.

## A chase camera in Venom

```venom
@derive(std.Json)
pub struct State {}

@derive(std.Json)
struct Arm {
    ignore: str
    radius: f32
    padding: f32
    minimum: f32
    returnHalfLife: f32
    subjects: Vec<[f32; 4]>
    margin: f32
    maxFov: f32
}

@derive(std.Json)
struct Chase { eye: [f32; 3], target: [f32; 3], fov: f32, arm: Arm }

pub fn step(mut _s: State, mut f: pe.Frame) {
    let at = f.translation("hero")
    let x = at[0]
    let y = at[1]
    let z = at[2]
    f.camera(Chase {
        eye: [x, y + 2.4f32, z + 6.0f32], target: [x, y + 1.0f32, z], fov: 48.0f32
        arm: Arm {
            ignore: "hero", radius: 0.32f32, padding: 0.18f32
            minimum: 1.2f32, returnHalfLife: 0.25f32
            subjects: [[x, y + 1.0f32, z, 1.05f32]], margin: 0.08f32, maxFov: 72.0f32
        }
    })
}
```

Use the same lens with the portable interface's `command("camera", {cut, lens})`. A scripted cut is `camera.cut`. Send the desired boom on each update, even while the eye is obstructed. Set a cut when switching subjects. Omit `arm` on free views. Named static Camera components, film and direct renderer draws keep their explicit composition. Menus bypass the arm. An orthographic player reports `unsupported`.

| Field | Default | Meaning |
| --- | --- | --- |
| `radius` | 0.45 | Radius of the swept sphere in metres, 0.02–2 |
| `padding` | 0.2 | Extra axial clearance in metres, 0–2 |
| `minimum` | 1 | Preferred minimum remaining length in metres, 0.1–100. Contact takes precedence over this preference |
| `returnHalfLife` | 0.25 | Simulation seconds for half of a held correction to relax, 0.01–10 |
| `lookAhead` | off | Optional seconds of anticipation for a steadily translating camera, 0–0.3. Zero disables it |
| `ignore` | absent | One exact entity ID to skip for both body and mesh tests |
| `subjects` | empty | At most eight world spheres `[x,y,z,radius]` in metres. Centres within ±10000, radii 0–100 |
| `margin` | 0.08 | Fraction inset from **each** viewport edge, 0–0.45 |
| `maxFov` | absent | Optional cap in vertical degrees, 5–155. Only supplying this field permits widening. Never narrows the requested field of view |

An armed eye must be within 250 m of the target. The target is the pivot. Place it outside solid geometry or ignore the attached actor. A near-zero hit has no usable camera segment. The worker preserves the authored pose in that case and reports `blockedOrigin`. Normal hits shorten the boom immediately, giving up padding before violating the preferred minimum. A recovering arm follows the current safe limit exponentially. It does not lag a clear authored zoom. Returning to an armed view, a camera cut, seek, restore, level change, time reversal or a gap over half a second clears the prior correction.

Use one sphere per subject or several smaller spheres along a tall subject. The camera evaluates exact sphere tangents against the rolled frustum, actual render aspect and gameplay near/far planes. Stable subject order permits interpolation between script ticks. When the requested angle cannot fit the spheres, the worker may widen up to the explicit cap. It damps the extra angle on release. Revoking permission immediately restores the requested angle. If the permitted framing is impossible, change the boom direction, target, subject description or angle. No lateral search is performed.

## Soften an approaching obstruction

For a side-follow camera with a fixed offset, try `arm.lookAhead = 0.24`. Compare the approach, first contact and return using the same requested poses with the field omitted. Watch for early zooms beside grazing obstacles. A longer lead can lower the largest one-frame correction and increase total camera travel.

The worker measures the velocity of the requested target across consecutive poses. Once two movements agree, it probes the static mesh along the translated boom, up to 1.25 m ahead. It advances the correction as the target travels toward the prediction. A stationary request or a reversal cannot trigger a new pull-in. An earlier correction still relaxes with `returnHalfLife`. A cut clears both. Changed boom offsets, time discontinuities and sharp turns discard predictions. Use cuts when changing subjects.

Only the current sweep establishes contact. A prediction must respect the subject margin and the explicit FOV cap. It cannot anticipate a moving body, terrain or an orbit. Abrupt contacts can still cause an immediate correction. During steady travel the worker adds at most one static test every 50 ms of simulation time. Each probe checks up to 1024 face blocks and 384 triangles. A small grazing allowance is capped at 5% of the radius and 2.5 cm. The worker stores up to eight short-lived predictions and rejects bounds-only estimates.

The optional `cameraArm.anticipation` report identifies the predicted `entity`, the proposed length `limit` in metres, whether it reduced the present safe limit (`applied`), and the extra work (`sampled`, `testedFaces`). Check `reason` for `tracking`, `stationary`, `heading`, `slow`, `reset`, `geometry`, `budget` or `framing`. The separate `cameraArm.hit` always describes the current sweep. A frame can use a recent prediction without sampling again.

## Check a presented frame

With a development attachment, request `runtime.query` with `parts: ["camera"]`. The resolved camera is in `camera`. The matching per-frame correction report is in `presentation.stamp.cameraArm` when the browser observed that armed frame. Check the report's tick and frame against the associated tick and GPU frame. An absent report says nothing about collision.

Use the exported page module's existing read-only `inspect()` function on a playing page.

```js
const {inspect} = await import(document.querySelector('script[type=module]').src)
const {camera, cameraArm} = inspect()
if (cameraArm) {
  const {frame, tick, hit, framing, geometry, geometryError, cpuMs} = cameraArm
  console.log(frame, tick, camera.eye, hit?.entity, framing?.violations, geometryError, cpuMs)
}
```

`camera` is the presented pose while armed. `cameraArm` is absent on unrestricted views. It carries the requested lens after player preferences, the resolved pose, requested and actual lengths, the first hit and source, the reset flag and `minimumLimited`. The status is `clear`, `retracted`, `cropped` or `blockedOrigin`. Failure to solve retains the input and reports `unavailable` with a reason. `framing` reports the nominal fit, indices violating the margin, indices crossing near or far planes and the required vertical angle when one exists. A geometric fit says nothing about intervening characters, transparency, UI or the subject's actual silhouette. Check object IDs and color captures too.

The worker's `cpuMs` measures wall time for the controller call, including the JS/Wasm boundary. The first call after creating an index reports `cold`. It includes the index build and can cost more than a steady frame. The controller reads the already verified foundation only. It does not rebuild as detail streams. The diagnostic `geometry` includes placements, stored faces, skipped dynamic Visuals and per-frame blocks and tested faces.

## Coverage and limits

- The nearest enabled body or ground contact comes from the current read-only physics world. Sensors are excluded. A game without an active physics host still tests terrain. Add a Body to moving blockers that need collision.
- Static authored prop clusters include the foundation fallback ranges. Rigid Visuals use their foundation pieces and rest transforms. This CPU index omits higher streamed detail, procedural scatter, wind motion, moving cast members, driven and deformed Visuals, skins, morphs and clip animation. Alpha-cutout surfaces are treated as solid triangles. A coarse shape can miss a thin branch or trigger too early.
- Geometry is two-sided. Sweeps test the segment at this frame. They do not prove solid containment or clearance between adjacent eye positions.
- A 16 MiB foundation, 131072 shared faces and 4096 instances bound the index. If construction fails, `geometryError` identifies why only physics was available. At most 4096 face blocks and 8192 triangles are examined per cast. When those limits are hit, the relevant conservative bounds participate and `geometry.boundsFallback` is true. Reject incomplete coverage for an acceptance test.
- The index is lazy and retained for reuse until scenery replacement or reconnect. An unrestricted player never builds it. No depth readback or gameplay query round trip occurs.

## Repeatable checks

Run `node --test tests/unit/camera-collision.test.mjs` for the worker lifecycle. Run `./scripts/with-env venom test --release packages/render/src/arm_controller_tests.blood packages/world/src/lens_tests.blood -k "camera arm"` for contacts, framing, anticipation and validation.

The script for these runs has since been removed. Its plan held an optional recording string in `record` and a list of camera requests. The following format uses illustrative tags. Choose the build ID and object IDs from the actual export.

```json
{
  "build": "replace-with-build-id",
  "subjects": [7],
  "blockers": [2011],
  "shots": [0],
  "samples": [{
    "tick": 60,
    "camera": {
      "eye": [0, 2.4, 6], "target": [0, 1, 0], "fov": 48,
      "arm": {"ignore": "hero", "subjects": [[0, 1, 0, 1.05]], "maxFov": 72}
    }
  }]
}
```

Each sample can specify `seconds`, `cut` and expected `status`, `fit`, `hit` (entity ID) or simulation `digest`. Set a cut on independent views. The harness compares the requested camera, the solved eye with fixed field of view, and the full solution at the same committed tick. It records nearest object ID coverage for the named tags, including border touches, verifies unchanged game state and saves, and captures the requested zero-based shot indices with color and temporal sampling enabled. These are controlled renderer measurements. Check the actual game's control path and inspect the resulting movement separately.
