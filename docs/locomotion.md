# Locomotion on an imported rig

A driven [Visual](models.md) can use sampled poses, desired movement and support contacts to select an animation phase. The fixed 60 Hz simulation owns the selection, clip clocks and anchors. Each presentation applies those targets to the articulated pose after its upper-body layers. The controller or physics still owns the actor's world transform.

## Index a model

Use `settings.locomotion:true` on a rigged model with named gait clips. This works in `models.prepare`, `asset.import` with `visual:true` and `fab.import` with `kind:"model"`. An existing prepared model is enough. Normal acquisition and licence checks apply to any new source.

This example expects a model called `source-actor` with `idle`, `walk` and `run` clips. Inspect its clip and bone names first with `models.inspect`. `REV` is the `revision` of `session.attach`.

```sh
pe --session "$SID" models.prepare --base "$REV" --id walker --source source-actor \
  --settings '{"locomotion":true}' --key index-walker
pe --session "$SID" models.inspect --id walker --table motion --clip walk --limit 4
pe --session "$SID" models.match --id walker --clip walk --seconds 0.27 --iterations 64 \
  --query '{"velocity":[0,0,3],"facing":[0,1]}'
pe --session "$SID" models.pose --id walker --clip walk --seconds 0.27 --floor 0 \
  --animation '{"locomotion":{"mode":"manual"}}' --table bones --limit 4
```

The first answer has the index in `details.report.locomotion`, the last one the contacts in `summary.locomotion`. The MCP equivalents are `models_prepare`, `models_inspect`, `models_match` and `models_pose`. Use `pe mcp --tools models` for that subset.

### Supply missing anatomy, paths or contacts

For explicit control, replace `true` with a profile like this one. The turn in this example lasts 0.6 seconds.

```json
{
  "fps": 30,
  "pelvis": "hip",
  "feet": [
    {"node":"ankle.L","sole":0.135,"forward":[0,0,1]},
    {"node":"ankle.R","sole":0.135,"forward":[0,0,1]}
  ],
  "features": ["wrist.L","wrist.R","head"],
  "clips": {
    "idle": {"kind":"idle"},
    "start": {"kind":"start","velocity":[0,1.2]},
    "walk": {"kind":"cycle","velocity":[0,1.2]},
    "run": {"kind":"cycle","velocity":[0,3.1]},
    "stop": {"kind":"stop","velocity":[0,1.2]},
    "right": {
      "kind":"turn",
      "path":[[0,0,0,0],[0.3,0.04,0.09,0.6],[0.6,0.12,0.11,1.571]],
      "contacts":{"ankle.L":[[0,0.3]],"ankle.R":[[0.3,0.6]]}
    },
    "wave": {"kind":"action"}
  }
}
```

- Unspecified anatomy uses the same role aliases as retargeting. Names must resolve uniquely. `#12` addresses a node by index. Select one to four ankle nodes with direct knee and upper-leg ancestors under the pelvis. The animated chains and pelvis need editable translation, rotation and scale.
- `sole` is the fitted height in metres from ankle to floor. The default comes from the bind ankle and the model's minimum Y. Override it when a garment or prop extends below the boot. The optional `toe` node or a `forward` vector guides knee bend. Feet, pelvis and additional features share a 16-point budget.
- Omit `clips` to index all clips. The name heuristics recognize starts, stops, turns, locomotion cycles and rest poses. Unrecognized names become explicit actions. An explicit map limits the index to its keys. Idle and cycle loop by default. Starts, stops and turns must end. Actions may opt into looping.
- Path keys are `[seconds, x, z, yaw]`, beginning at zero and ending at the clip duration. Distances are in fitted metres. Positive yaw rotates +Z toward +X. Alternatively, supply a constant XZ velocity in m/s and total yaw in radians. Start and stop use a linear acceleration or deceleration to or from this speed. A supplied path excludes both overrides.
- In the absence of path and velocity overrides, the importer uses extracted root displacement if available. For an in-place gait it estimates velocity from the median backwards motion of the lowest soles. Check `pathSource` and `warnings`. For travelling source clips, configure [root stripping](models.md#cues-and-displacement) before indexing.
- `contacts` overrides individual ankle intervals in clip seconds. An empty interval list disables inferred contacts for that ankle on the clip. Otherwise each candidate sole must lie within `contactHeight` of its clip minimum and move slowly in the restored trajectory frame. Defaults are 0.055 m and `contactSpeed` of 0.42 m/s plus 19% of average clip speed. A three-sample majority smooths single-frame changes.
- `followJoint` on a clip maps an ankle or wrist node to a share from 0 to 1, for example `"followJoint":{"hand.L":1,"hand.R":1}`. By default the elbow or knee of a planted limb always points along that contact's `forward`, whatever the clip shows. With 1 it keeps the direction the clip gives it, so a tucked elbow in a narrow gait stays tucked. Values between turn it part of the way. Clips that blend mix their shares with the same weights as the pose. The rig's direction takes over smoothly where the clip has none to offer: as the limb straightens (the joint less than a fifth of the shorter bone's length off the line between its ends, and entirely below a twentieth), and as the clip bends more than 90° away from `forward`, entirely at 180°. Set `forward` to roughly where the joint points in the clips.
- Sampling defaults to 24 Hz and accepts 1–60 Hz. Each track includes both endpoints and evenly spaced intervals. Budgets are 262,144 samples per model and eight million sample × node evaluations. Landmark coordinates use signed millimetres within ±32.76 m. Path offsets use millimetres and unwrapped milliradians. Inspect decoded values with `models.inspect`, `table:"motion"` and an optional `clip` filter.

Preparation samples the final fitted and retargeted pose. A resize, pivot change, axis correction or new root extraction can invalidate an old index. Supply `locomotion` again to rebuild it. Transferred clips use the target's landmarks. `false` removes inherited samples. Live replacement checks timing and feature compatibility. A partial mesh or animation replacement also checks the fitted coordinate frame.

## Drive a character

Use a `Driver` or `Body` and a direct top-level `Visual` such as `{kind:"model",asset:"walker",clip:"idle"}`. Use a positive Visual speed for indexed motion. Children retain their own clip selection. This simple game script moves a Driver along +Z on a clear, flat surface while `moveY` is held.

```venom
@derive(std.Json)
pub struct State {}

@derive(std.Json)
struct Travel { velocity: [f32; 3], facing: [f32; 2], path: [[f32; 2]; 3] }
@derive(std.Json)
struct Animation { locomotion: Travel }

pub fn step(mut _s: State, mut f: pe.Frame) {
    let speed = if f.input("moveY") > 0.0f32 { 1.2f32 } else { 0.0f32 }
    let at = f.translation("guide")
    f.set_translation("guide", [at[0], at[1], at[2] + speed * f.dt])
    f.set_field("guide", "animation", Animation { locomotion: Travel {
        velocity: [0.0f32, 0.0f32, speed]
        facing: [0.0f32, 1.0f32]
        path: [[0.0f32, 0.2f32 * speed], [0.0f32, 0.4f32 * speed], [0.0f32, 0.7f32 * speed]]
    } })
}
```

For a collision-aware controller, send its desired velocity to animation and let the movement system decide how far to travel. For a root-motion action, submit the displacement of the clip to the [character sweep](physics.md) before moving a solid kinematic body. The selector itself never moves a body. A phase jump suppresses markers and root displacement from skipped portions of the clip.

This example runs a non-looping `walk` action with stripped XZ movement. The simulation does not pass the root displacement to scripts yet, so the script takes it from the clip's clock. It uses the previous playback interval even on the tick when the clip reaches its end. The final displacement therefore reaches the sweep. Keeping the animation clock independent of the achieved distance allows a blocked action to finish.

```venom
/// The length of the clip and how far it goes, from the last row of its motion table.
const LENGTH: f32 = 1.1f32
const DISTANCE: f32 = 1.2f32

@derive(std.Json)
pub struct State { pub seconds: f32 = 0.0f32, pub done: bool = false }

@derive(std.Json)
struct Rest { velocity: [f32; 3] }
@derive(std.Json)
struct Resting { locomotion: Rest }
@derive(std.Json)
struct Act { action: str, fade: f32 }
@derive(std.Json)
struct Acting { locomotion: Act }

@derive(std.Json)
struct Sweep { displacement: [f32; 3], stepHeight: f32 }
@derive(std.Json)
struct Move { r#type: str, value: Sweep }

pub fn step(mut s: State, mut f: pe.Frame) {
    let guide = f.look("guide")
    if f.text(guide.clip) == "walk" && !s.done {
        let ahead = DISTANCE * (guide.seconds - s.seconds) / LENGTH
        let actions: Vec<Move> = [Move { r#type: "moveAndSlide", value: Sweep { displacement: [0.0f32, 0.0f32, ahead], stepHeight: 0.0f32 } }]
        f.set_field("guide", "actions", actions)
        s.seconds = guide.seconds
        s.done = guide.seconds >= LENGTH
    }
    if s.done {
        f.set_field("guide", "animation", Resting { locomotion: Rest { velocity: [0.0f32, 0.0f32, 0.0f32] } })
    } else {
        f.set_field("guide", "animation", Acting { locomotion: Act { action: "walk", fade: 0.0f32 } })
    }
}
```

| Request field | Meaning and default |
|---|---|
| `enabled`, `mode` | A request persists until replaced. `{enabled:false}` clears it. `match` searches phases, `graph` chooses by stride and heading, `manual` uses the actor's supplied clip and clock while retaining contacts. |
| `velocity` | XYZ world velocity relative to support. If omitted, measure the actor's movement after subtracting translation and rotation of the supporting rigid body. A grounded driver between foot contacts can use the surface beneath the fitted model origin. |
| `facing`, `path` | Desired world XZ direction and three world XZ offsets relative to the actor at 0.2, 0.4 and 0.7 seconds. Defaults are actor +Z and a constant-velocity forecast. |
| `normal` | Optional world-space ground normal. Otherwise use the previous planted surface when available. The slope affects stride rate. |
| `action` | A named indexed clip takes priority. Clear the field in the next request to resume automatic selection. Send `seconds:0` on the actor to restart a held action. Explicit indexed seeks discard intervening displacement and markers. |
| `interval`, `fade` | Search every six ticks, with immediate reconsideration on start, stop or a changed action. Crossfade for 0.14 s. Ranges are 1–60 ticks and 0–2 s. |
| `minRate`, `maxRate` | Cycle playback limits, default 0.65–1.45×. |
| `grounded`, `plant`, `toePlant` | Contact solving defaults to grounded and full weight. Set `grounded:false` during an airborne action. `plant` controls the leg. `toePlant` multiplies that weight for the articulated forefoot. Each accepts 0–1. Use `toePlant:0` to keep the clip's toe pose. |
| `stepHeight`, `maxPin`, `maxDrop`, `slopeLimit` | Probe 0.38 m above and below a candidate sole. Renew the pin beyond 0.38 m of reach. Allow the animated pelvis to drop at most 0.16 m. Reject supports steeper than 0.88 radians. |
| `maxSlide` | Optional limit from 0.01 to 4 m on the horizontal part of `maxPin`, unset by default. On a slope, a planted foot rises or sinks from its anchor without sliding, so a narrow `maxPin` keeps renewing the pin. Keep `maxPin` above that rise and set `maxSlide` to the slide that should renew it, for example `{maxPin:.22,maxSlide:.022}`. |

When the index lacks an idle clip, a stationary character holds the current cycle phase or the end of its stop clip. The decision reports `stationary` with a rate of zero. Movement resumes the normal stride limits.

Each foot cast ignores the controlled body and sensors. If that body or a part of its ragdoll has a `group` or [`overlaps`](physics.md#pass-through-some-layers), the feet stand only on what the body collides with, by its `layer` and `mask` too, and never on the ragdoll. Without both of them the feet find all other solid bodies, whatever the mask. A contact keeps its anchor and normal in the support frame. The weight rises over three ticks and releases over four. When the sole passes `maxPin` or `maxSlide`, the pin moves under it. The foot keeps its weight and slides there, closing half the distance every two ticks. It trails a sole that slides on by at most twice those limits. A foot that lands on another support, or is moved further than `maxPin` and `stepHeight` together, starts a new contact. The solver lowers the shared pelvis as needed, bends each two-link leg and swings the ankle toward the ground normal while retaining twist. Explicit gaze and IK run afterward. A final measurement includes any conflict with those controls. The anchor follows the platform through toe-off and between simulation ticks.

For a planted foot, the solver also aligns the forefoot's bind up vector with the corrected ankle. Each swing is limited to 0.65 radians and keeps the authored twist. The player looks for one editable direct child whose name contains `toe` or `ball`, excluding end and tip markers. With ambiguous anatomy set `feet[].toe` to an editable direct child in the import profile. A missing or fixed joint keeps its original pose. The correction blends out with the foot contact. Lower `toePlant` for choreography with a deliberate curl or raised toe.

## Explain a decision

`models.match` runs both selectors against one warm index in fitted model coordinates. Provide the outgoing `clip`, `seconds` and `rate`, plus the desired `query`. Use `models.pose` for manual inspection. A native pose preview samples a flat surface at `floor` and applies full contact weight immediately.

The graph evaluates one phase per eligible clip. It continues the current phase or enters at zero. Matching compares local landmark positions and velocities, contact changes, future displacement, facing and the cost of switching clips or seeking. It searches each distinct cycle phase and the first fifth of a finite entrance. A continuing entrance or requested action keeps its clock. Nonlinear cycles evaluate look-ahead along the time-scaled curve. Costs are rounded to millionths with stable clip and frame order for ties. `graph.cost` evaluates the graph's chosen boundary with the same comparison metrics.

- `play.actors` exposes `animation.locomotion` with the last decision, support-relative velocity, contact start ticks and anchors. `since` is the tick the pin was set. After a renewal, `landed` is the tick of the first contact, and `settle.offset` is what is left of the slide, in the support's frame. A decision records clip, sample frame, playback rate, reason, candidate count, component costs, RMS errors and contact bit changes.
- `view.diagnose` followed by `view.records` with `table:"visuals"` returns the rendered foot transforms. In a visual's `locomotion` object, `tick` is the last selection tick. Use `frameStamp.tick` for the observation time. Match consecutive contacts by node, support and `since`. Compare `rawLocal` and `local` to measure sliding independently of platform movement. `error` is the final distance to the anchor. `angle` is the residual normal angle in radians.
- A supported forefoot reports `contacts[].toe` with the node index, effective weight and `rawAngle` and `angle` before and after correction. Angles are radians from the support normal. `models.pose` with a locomotion request also returns `summary.locomotion.surfaces` at the requested `lod`. This measures actual vertices after morphing and skinning, including rigid attachments and vertices with at least 128 of 255 weight units assigned to the ankle and its descendants. It reports `minimum` signed clearance in metres, the lowest vertex, its piece and position, and `belowTwoMm` as a vertex count. Negative clearance means penetration. A foot with no qualifying geometry has no surface row.
- `database.trackBytes` counts the JSON-encoded gait tracks. Feature bytes estimate the numeric descriptors and names used by each selector. They exclude allocation overhead, clip keys, root samples and event metadata. `micros` measures warm native search and boundary metrics only. Use 1–256 iterations. Browser frame time, collision queries and skinning require separate profiling.

## Verification

Run `python3 tests/plugins/model_locomotion.py` with a built release host, web client and the local WebGPU test dependencies. It authors a 16-joint character, tests retargeting onto a shorter model, combines an upper-body layer with gaze, hand IK and feet, and compares CLI, Venom script and MCP selections. An optional `--prepared path/to/character.asset.json` uses a previously authorized, local character with idle, walk and run clips. The test copies its prepared record and model binary into a temporary project and never acquires an asset. For the paired crowd telemetry see [Geometry and motion sweep](motion-sweep.md).

The following timings used a release host. Each row averages 16 outgoing phases with 64 native timing iterations per phase. The positions and velocities are outgoing versus incoming landmarks before crossfade.

| Actor and transition | Graph → match position RMS, m | Velocity RMS, m/s | Changed contacts | Candidates | Search, μs |
|---|---:|---:|---:|---:|---:|
| Original, walk to run | .0906 → .0391 | 2.042 → 1.004 | 1.125 → 0 | 2 → 54 | .188 → 2.563 |
| Original, start | .0012 → .0476 | .936 → .386 | 2 → 1 | 1 → 3 | .162 → .245 |
| Original, stop | .1471 → .1379 | 1.467 → 1.251 | .938 → .938 | 1 → 3 | .181 → .264 |
| Original, left turn | .0865 → .0696 | .935 → .838 | .875 → .875 | 2 → 8 | .218 → .493 |
| Original, right turn | .0866 → .0645 | .694 → .581 | .875 → .875 | 2 → 8 | .184 → .493 |
| Prepared witch, walk to run | .3653 → .2997 | 4.144 → 2.263 | 1.125 → .125 | 2 → 87 | .175 → 3.956 |

The original start traded 4.6 cm of additional pose mismatch for better velocity and one fewer contact change. The 220-sample original index used 27,805 track bytes and an estimated 39,997 match feature bytes versus 177 graph feature bytes. The 549-sample witch used 70,153 track bytes and an estimated 99,517 versus 148 feature bytes.

Both fixtures ran for 204 ticks on a translating and turning deck pitched by 0.1 radians. The final replay checks used a debug host and sealed optimized WebGPU clients on Apple Metal. The original character accumulated 1.009 m of raw sole travel in support coordinates over 144 consecutive full-weight pairs, falling to 0.000090 m after correction. The prepared witch accumulated 1.648 m over 205 pairs, falling to 0.000151 m. Its soles still travelled 1.466 m in world coordinates. Peak root error in either fixture stayed under 0.000001 m. The halfway samples remained within 0.000002 m of the full-weight anchor.

The fixture independently inverts the programmed deck transform. Through 32 original and 28 witch release samples the fading target remained within 0.000001 m of its support-local position. This metric tracks the anchor. The actual sole moves away as the foot lifts.

Each fixture matched eight native checkpoints, restored tick 107, replayed to tick 204 and reproduced its saved state. A separate `view.diagnose` seek reproduced the selected phase and final soles within 0.00001 m at tick 122 on the original and tick 113 on the witch. These are calibrated sole points on two rigs and one platform. Inspect deformed geometry separately for toe tips, long clothing and arbitrary nonuniform scales.

A test that has since been removed ran the sweep above on two solid kinematic actors playing the same 1.1-second action. Both requested 2.4 m. The rotated actor travelled 2.4 m along world +X. A wall stopped the other at 1.04988 m along +Z with 38 blocked steps. Both emitted the two cues once each on ticks 14 and 47 and reported completion on tick 68. Restoring tick 46 reproduced the tick-90 digest and cue history. The WebGPU pose at tick 46 matched both authoritative root positions within 0.0001 m.

A fork at tick 46 restarted the same held action. The open lane reached 4.03636 m cumulative travel. The new interval emitted its two cues on ticks 60 and 93. No backwards movement or duplicate markers occurred at the restart. A fresh browser reproduced the fork's tick-120 digest and final traveller position.

### Forefoot and deformed surface check

The local prepared witch exposed clipping at the ball of the foot while its calibrated ankle was within a micrometre of the anchor. A native check sampled all indexed frames on a flat floor, once at each forefoot strength, with the same IK, clip clocks and anchor targets.

On the prepared witch content from `877c49866221c5455350`, each pass sampled 549 indexed poses across five clips and 941 full-weight foot contacts. The maximum ankle error stayed at 0.000731 mm. The table counts foot observations whose lowest qualifying vertex crossed each threshold.

| Mesh | `toePlant` | Deepest penetration | Beyond 2 mm | Beyond 5 mm |
|---|---:|---:|---:|---:|
| Fine | 0 | 9.58 mm | 284 | 10 |
| Fine | 1 | 3.01 mm | 6 | 0 |
| Coarse | 0 | 8.80 mm | 62 | 6 |
| Coarse | 1 | 2.58 mm | 4 | 0 |

With an updated client on the same moving-deck fixture, WebGPU measured 214 full-weight forefeet over 204 ticks. The maximum angle dropped from 0.37184 to 0.000598 radians. All eight saved native checkpoints and the rewind replay matched. This checks a support plane and majority-weight shoe vertices. It does not guarantee garment clearance, full triangle contact on uneven terrain or support under separate toes.
## Checking two movement policies

Use `models.prepare` with `settings.locomotion` on a rig that already has clips and skinning. Give it a new ID. `verify_indexed` in the [indexing helper](../examples/programs/lib/locomotion.venom) checks the source digest and recipe before you use an existing result again. Commit subsequent changes against the returned revision.

Use graph mode for ordinary travel and select explicit clips for casts and celebrations. This lets the graph match the measured movement of the actor. A manual walk at a constant playback rate produced noticeable ground slip when the actor was moving much faster than the recorded stride.

The script that audited the contacts of an exported project has since been removed. Two of its audits, made with the same player, controls and shot ticks, are compared with:

```sh
python3 -B tools/compare_contacts.py target/baseline-contact target/candidate-contact witchlight \
  --presentation target/paired-frames.json >target/paired-audit.json
python3 -B tools/collect_presentation.py target/paired-frames.json target/paired-review
```

The Core 215 comparison rejects changes to the tick, root position, level or cut schedule. Standard and Compact each submitted every tick. Travel ended with victory at tick 539 of a 560-tick input plan. The state was restored and replayed from tick 269 in each run.

| Quantity | Manual travel | Motion graph |
|---|---:|---:|
| Contacts with weight at least 0.999 | 576 | 528 |
| Longest sole distance to its planted target | 52.58 mm | 0.00113 mm |
| Pairs of consecutive ticks on the same planted foot and anchor | 537 | 496 |
| Largest sole movement over such a pair | 48.23 mm | 0.002 mm |
| Largest pelvis correction change, excluding cuts | 158.20 mm | 58.67 mm |
| Pelvis changes larger than 80 mm | 6 | 0 |

Contact counts differ because the selected gait changes stance duration. These figures describe the solved rig. The separate mesh check samples 549 poses from five clips, testing 941 planted contacts against a flat plane per run. With toe planting enabled, the number of samples penetrating by more than 2 mm fell from 63 to 5 on the coarse mesh and from 285 to 8 at full detail. Maximum full-detail penetration fell from 9.79 mm to 3.01 mm. Check the actual surface, partial blends and moving platforms separately.
