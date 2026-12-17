# Filming a level transition

A take may move between scenes, return to an earlier scene or restart a room. Use the same build, input ledger and sequence you would use for a single scene. The simulation decides when a level becomes active. A shot can start on either side of a handoff, run backward or overlap a shot in a different room.

## Inspect the cut

Run [cinema-levels.psy](../examples/programs/cinema-levels.psy) through `script.run` with `build`, either `recording` or a named `take`, a `sequence` and a half-open `range`. It returns each change in the sampled camera path. The script follows the evidence pages from `sequence.sample` and verifies that no view rows are missing. In the long hold test it read 480 frames in three pages. Supply `revision` to evaluate the original sequence after a branch head changes.

```js
const sequence = {
  version:1, fps:[24,1], shutter:180, aspect:[16,9],
  shots:[{id:"ascent", range:[0,56], startTick:220, camera:"game"}]
}
const source = {build:ctx.input.build, revision:ctx.input.revision, take:"ascent", sequence}
const survey = await call("sequence.sample", {
  ...source, range:[0,56], subjects:["witch","vault","gate"],
  measures:["trajectory","clearance"]
})
const plan = await call("film.plan", {
  ...source, preset:"review", width:960, height:540,
  outputs:["png","exr","wav"], passes:["motion","objectId"],
  subjects:["witch","vault","gate"], measures:["visibility","clearance"],
  requestKey:ctx.task+"/plan"
})
return {overview:survey.measures, violations:survey.violations, plan:plan.id, take:plan.take}
```

Queue this plan with `film.render` and validate the resulting files with `film.verify`. To take only the frames of interest, use `film.preview` with `frames` before scheduling the master. Both paths enforce the same active-level checks.

| Readout | Meaning |
|---|---|
| `views[].camera.level` | The scene that owns this particular view. During a dissolve each side has a separate camera and level. |
| `views[].camera.levelSince` | The committed entry tick. A reload of the current scene gets a fresh entry tick. |
| `views[].cut` and `trajectory.discontinuity` | Camera and motion history restart. The first frame of an authored dissolve starts a new trajectory without a hard cut. |
| `geometryLevel` | Level of the strongest view for depth, normals, motion and integer IDs. The later view wins an equal-weight tie. |
| `film.schedule` rows | Each optical sample identifies its own level, entry tick, committed tick and camera. |
| `states.json` | A `levels` array records entry ticks in ascending simulation order, even during reverse playback. |
| `ids.json` | Look up an integer surface in `levels[geometryLevel].objects` or `.materials`. The top-level dictionaries describe the opening scene. |
| `frames/*.json` | Read the camera and `geometryLevel` from `sample`. Each pass records the resources used by its visits in `reports[pass].visits`. |

## Auditing the level history

Call `film.replay` with a plan ID. Even with `limit:0` it steps through the entire original recording, compares every state digest and event hash, then checks the ordered visits in `states.json`. The response includes `levelVisits`, `matchesLevels` and `firstLevelMismatch`. Each returned tick in a level game includes `level` and `levelSince`.

A missing entry, unexpected visit or wrong ID makes `matchesLevels`, `matchesLedger` and `valid` false. `matchesPlan` can still be true because the simulation and the independently stored visit list describe different checks. Before a worker writes the ledger, `matchesLevels` is null. A game without levels may omit the list entirely. Use `film.verify` for media integrity.

## What changes at a handoff

The film worker seeks to each requested exposure and checks its simulation hash. Native and WebAssembly replay must agree on the complete level history. Before the first sample in a new visit, the worker stages the sealed foundation, materials and sky, then waits for the finest geometry and material layers. A missing file, invalid digest or mismatched level stops delivery. Only the current scene and its prepared replacement need to coexist on the device. A slow load has no effect on output time.

Use stable names for actors and lights. An integer object tag can refer to two different things across a cut. Subject bounds, isolated visibility masks, occluder names, rig targets, moving bodies, terrain height and sealed triangle checks resolve against the active projection. An optional subject from an unloaded room reports `missing`. A required tracking target, actor override or camera from that room fails validation with its frame number.

The first pose after a level commit cannot borrow coordinates from the departing room. Motion vectors start at zero, camera damping restarts, clearance checks start at the new lens position and lighting gets its normal cold-start samples. A shutter sample on the wrong side of an automatic cut is clamped to the nearest in-level instant. Only an explicit dissolve integrates both rooms. Camera coordinates stay local to the current level, including cell rebases. For a continuous tracking move through a handoff, author matching paths on either side and inspect them separately.

Use a client exposing `filmLevelVersion() === 1` for multilevel takes. An older sealed game may be paired with a compatible installed player through `ENGINE_CINEMA_CLIENT`. The renderer fingerprint includes the selected player and worker scripts. Resume requires the same pin. Older, already delivered receipts stay readable. A single-scene film keeps its existing frame fields and ID dictionary.

## Verification

[Film worker 192 measurements](evidence/film-levels-192.json) include the build, take, renderer fingerprints, receipts, view clocks and per-frame mask counts. The test authoring script creates two rooms with different geometry using the same local object ID. It also moves a shared character's tag from 2002 to 2003.

| Earlier film worker at tick 7 | Level-aware film worker at tick 7 |
|---|---|
| ![Wrong opening room with orange posts](evidence/film-levels-192-before.png) | ![Committed blue room with a sphere](evidence/film-levels-192-after.png) |

Both images use the same build, take, player module, shot, camera and optical seed. The center changed from a box occupying 8,580 pixels to the intended sphere occupying 5,437 pixels. The earlier worker also treated the two mutually exclusive subjects as simultaneously visible in its bounds test and failed to match sealed triangle geometry. The new test checks 20 delivered frames and 22 views, including a restart, a return visit, reverse playback, a dissolve and an invalid focus target. Each center ID count matched the isolated visibility result for its level. The motion pass was zero across cuts.

```sh
python3 -B tests/film-levels.py --engine target/release/engine --out target/room-proof
```

A second check used a private copy of Witchlight build `864141c44e881b38530e` and its original `ascent` route. The game transferred to the summit on tick 301. Six 640 × 360 frames exercised wood → summit → wood, using the named head joint for focus. Geometry residency changed from 58 pages to 61 and back, with 32, 31 and 32 material layers. The visible character covered 7,363–8,110 pixels. The two evaluations of the same forest frame matched in every object-ID pixel. The private project retains the rendered media. The portable report contains numerical measurements only.

For this second test, place a private project copy with that build in `OUT/project` and run the same test with `--out OUT --witchlight 864141c44e881b38530e`. Set `ENGINE_CINEMA_CLIENT` to the new player directory when using a build that predates this capability.

### Independent ledger check

[The ledger regression](evidence/film-ledger.json) replays all 20 states of the synthetic two-room take against disposable copies of the stored visit list. The earlier verifier accepted incorrect room IDs, omitted restarts, extra visits and missing visit lists when tick digests still matched. The current verifier rejects all four changes plus an out-of-order visit. Both the original and restored copies pass. The room at tick 8 is still `azure`, and that restart must count as a fresh visit.

Use the following after completing the synthetic test. This path needs only the native worker. It creates a temporary project copy and leaves the original files intact.

```sh
python3 -B tests/film-levels.py --engine target/release/engine --out target/room-proof --ledger-only
```
