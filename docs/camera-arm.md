# Plan a camera arm from an agent

Use [gameplay camera collision](camera-collision.md) to react to the world during play. The offline query below is useful for planning tracks, diagnosing a camera path and selecting clearance limits in advance.

Use `view.arm` to test a requested follow camera against a sealed build before committing a shot. It returns proposed eye positions, first contacts and remaining conflicts. It is a read-only, CPU-side planner for one authored level. It uses future samples to anticipate obstacles. The command leaves the running game, web export, simulation and timeline unchanged.

```sh
pe --session "$SID" view.arm '{
  "build": "'"$BUILD"'",
  "radius": 0.45, "padding": 0.2, "minimum": 1, "rate": 5,
  "samples": [
    {"seconds": 0,   "eye": [3,2,0], "target": [0,1,0]},
    {"seconds": 0.1, "eye": [3,2,1], "target": [0,1,1]}
  ]
}'
```

`BUILD` is the ID of the sealed build, which `build.list` shows. The answer has a `summary`, one of the `rows` for each sample and the `manifestSha256` of the build.

Use `describe` for the full schema. `samples` takes 1–256 items with strictly increasing seconds and world-space coordinates in metres. Use `level` for another authored level. Supply `ignore` to omit one subject entity from every query. Ignore by exact entity ID. A separate collision body or attached entity remains eligible unless it has that same ID.

| Input | Default | Meaning |
| --- | --- | --- |
| `radius` | 0.45 m | Radius swept along the arm from target to requested eye. This also protects the eye as it travels. |
| `padding` | 0.08 m | Stop this far before the first radial hit. Try a larger value if consecutive eyes still cross an obstacle. |
| `minimum` | 1 m | Shortest acceptable boom. Requests must already be at least this long. |
| `rate` | 5 m/s | Upper bound on the rate of retraction and recovery relative to the requested arm length, provided the minimum does not clamp it. |
| `samples[].cut` | false | Reset anticipation, recovery and center travel checks at this sample. |

For every sample, the planner sweeps a sphere against the terrain and the [film geometry survey](cinema-actors.md#test-camera-clearance). Shapes and models that stand still count with the triangles of their finest mesh, seen from both sides, so an arm passes through an opening. What moves, plays a clip or bends counts with its box, where the scene puts it. So does an entity with a `Prop` or a body and no `Visual`. The `mesh` report counts both kinds and names some of the boxes. The models are read once per call. Submit a path together instead of polling per frame.

## Interpret the result

- `requestedHit` names the first blocker, distance from the target and source. `source` is `triangles`, `bounds` or `terrain`. The radius models a sight corridor, so contact is possible while the center pixel remains clear.
- `eye` stays on the requested target-to-eye line. `target` is unchanged. `retraction` measures shortening in metres. A smooth cubic pulse covers each hit and the maximum pulse across the shot provides look-ahead and release. No correction crosses a cut. Entirely clear shots keep the input eyes exactly.
- `remainingHit` rechecks the proposed arm. `unresolved` means the minimum prevented the requested gap or the corrected arm still collides. `minimumLimited` also flags an interrupted transition. `travelHit` records contact along the straight line from the preceding proposed eye. Check all three summary counters before adopting a path. Change the shot if shortening alone cannot clear it.
- Evaluate dense samples around corners. Straight center travel checks do not test every intervening pivot, turn, near plane or pixel. The maximum of smooth pulses can change slope. These are suggested framing keys, without any guarantee about acceleration or subject visibility.

The model uses authored poses. Animated scenery is evaluated at rest, alpha cutouts are treated as solid surfaces, and dynamic motion, generated runtime attachments, moving crowds and actual streamed silhouette changes require separate review. Use `physics.query` for current bodies in a running game. Use `view.diagnose` or `view.visibility` at the matching ticks and inspect the images from both camera paths. The command does not establish visual approval.

The program [camera-arm.venom](../examples/programs/camera-arm.venom) does this for the frames of one continuous shot. Its input has `fps` and `frames`, each with a `frame`, an `eye` and a `target`, and the other fields of `view.arm` if you need them. It turns the frames into seconds, refuses a cut and returns the proposed place for each frame. Without input it tests a path through the arch of [cinema-arch.venom](cinema.md#example-programs). Apply corrected tracks only to an absolute camera. With a relative follow rig, convert the corrected eyes to the rig's frame first.

The test `camera arm envelope preserves cut resets and retracts cleanly around static boxes` in `plugins/cinema/src/cinema_tests.blood` checks cuts and the retraction. Mixed camera modes should be separated before planning.
