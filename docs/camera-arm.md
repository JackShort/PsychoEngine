# Plan a camera arm from an agent

Use [gameplay camera collision](camera-collision.md) to react to the world during play. The offline query below is useful for planning tracks, diagnosing a camera path and selecting clearance limits in advance.

Use `view.arm` to test a requested follow camera against a sealed build before committing a shot. It returns proposed eye positions, first contacts and remaining conflicts. It is a read-only, CPU-side planner for one authored level. It uses future samples to anticipate obstacles. The command leaves the running game, web export, simulation and timeline unchanged.

```js
const path = await call("view.arm", {
  build: ctx.input.build,
  radius: 0.45, padding: 0.2, minimum: 1, rate: 5,
  samples: [
    {seconds:0,   eye:[3,2,0], target:[0,1,0]},
    {seconds:0.1, eye:[3,2,1], target:[0,1,1]}
  ]
})
return {summary:path.summary, first:path.rows[0], source:path.manifestSha256}
```

Use `describe` for the full schema. `samples` takes 1–256 items with strictly increasing seconds and world-space coordinates in metres. Use `level` for another authored level. Supply `ignore` to omit one subject entity from every query. Ignore by exact entity ID. A separate collision body or attached entity remains eligible unless it has that same ID.

| Input | Default | Meaning |
| --- | --- | --- |
| `radius` | 0.45 m | Radius swept along the arm from target to requested eye. This also protects the eye as it travels. |
| `padding` | 0.08 m | Stop this far before the first radial hit. Try a larger value if consecutive eyes still cross an obstacle. |
| `minimum` | 1 m | Shortest acceptable boom. Requests must already be at least this long. |
| `rate` | 5 m/s | Upper bound on the rate of retraction and recovery relative to the requested arm length, provided the minimum does not clamp it. |
| `samples[].cut` | false | Reset anticipation, recovery and center travel checks at this sample. |

For every sample, the planner combines the body and terrain sphere sweeps used by [scene queries](scene-queries.md) with the [film geometry survey](cinema-actors.md). Ordinary physical casts can miss uncollidable Visuals, foliage and openings between body shapes. Static meshes use two-sided triangles and shared local hierarchies with the finest sealed geometry. The `mesh` report identifies fallback geometry and counts. Sealed build verification and geometry loading happen once per call. Submit a path together instead of polling per frame.

## Interpret the result

- `requestedHit` names the first blocker, distance from the target and source. A hit can come from triangles, fallback bounds, physics or terrain. The radius models a sight corridor, so contact is possible while the center pixel remains clear.
- `eye` stays on the requested target-to-eye line. `target` is unchanged. `retraction` measures shortening in metres. A smooth cubic pulse covers each hit and the maximum pulse across the shot provides look-ahead and release. No correction crosses a cut. Entirely clear shots keep the input eyes exactly.
- `remainingHit` rechecks the proposed arm. `unresolved` means the minimum prevented the requested gap or the corrected arm still collides. `minimumLimited` also flags an interrupted transition. `travelHit` records contact along the straight line from the preceding proposed eye. Check all three summary counters before adopting a path. Change the shot if shortening alone cannot clear it.
- Evaluate dense samples around corners. Straight center travel checks do not test every intervening pivot, turn, near plane or pixel. The maximum of smooth pulses can change slope. These are suggested framing keys, without any guarantee about acceleration or subject visibility.

The model uses authored poses. Animated scenery is evaluated at rest, alpha cutouts are treated as solid surfaces, and dynamic motion, generated runtime attachments, moving crowds and actual streamed silhouette changes require separate review. Use `physics.query` for current bodies in a running game. Use `view.diagnose` or `view.visibility` at the matching ticks and inspect the images from both camera paths. The command does not establish visual approval.

The [Psychoscript recipe](../examples/programs/camera-arm.psy) converts a clean, continuous shot to linear eye and target tracks. Input frames carry `frame`, `eye` and `target` with a shared `fps`. Apply corrected tracks only to an absolute camera. With a relative follow rig, convert the corrected eyes to the rig's frame first. A conflict returns no tracks.

For a regression test, use a [real gameplay recording](gameplay-recording.md) with an obstructed camera in one continuous shot. Open the session containing its sealed build, then run this test using that same state directory.

```sh
python3 -B tests/camera_arm.py PATH_TO_CLI SESSION_ID TAKE_DIRECTORY
```

The test checks the take's timeline digest and build pin, exact preservation of the pivot and sight direction, rate limits, a deliberately impossible minimum, and rejected malformed input. It requires a track with at least one hit and a feasible correction. Mixed camera modes should be separated before planning.
