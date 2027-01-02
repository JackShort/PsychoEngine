# Character animation

Movement for characters: feet that stay on the ground, a gaze that follows a target, hands that reach, partners that move together, blended ragdolls, and faces that follow speech. The engine owns clips, skeletons and skinning. This plugin decides at 60 Hz how they are used, and it can do so for a crowd.

## Use it

- Each part is a component on the character, which the [code of the scene](../../docs/scene-recipes.md) gives it after `with:`. The first one turns the plugin on. In this example `hello` is the entity with the `Utterance`.

```venom
place("guide", model("guide"), [0.0, 0.0, 0.0], with: [
    gaze([1.0, 0.0, 4.0, 5.0], target: "player", point: [0.0, 1.6, 0.0], limits: [0.9, 0.4]),
    speaks("hello", level: 2.0, allowed: 3.0)
])
```

| Word | Component |
| --- | --- |
| `gaze` | `Attention`, a look of one's own |
| `gaze_style`, `gaze_member`, `gaze_plan` | `AttentionStyle`, `AttentionMember`, `AttentionPlan`, for a crowd |
| `performer`, `follower`, `warp` | `Performer`, `Follower`, `Warp` |
| `ragdoll`, `ragdoll_body` | `Puppet`, and `Drive` on each of its bodies |
| `speaks`, `face_rig` | `Dialogue`, `RigLogic` |
| `character_part("Mover", fields()…)` | every other part by its name |

- The four numbers of a gaze are `partKey` and `assetKey` of `plugin.animation.inspect`, then the node of the joint and the node of its tip, as `models.mesh` with `table:"nodes"` counts them. `mesh:` takes `meshWords` of the same row.
- `characters(most: 64.0, sample_rate: 30.0)` changes the settings of the plugin. `more:` takes the fields that have no option.
- Parts with a lot of data, such as a `Library` with its pages or an `Utterance`, come from `animation.compile`. Put its rows into `character_part(name, fields().with(r#"{…}"#))`.
- `sdk.types` lists the components and the methods of the game script with their arguments.
- In the game script, `f.plugin("character-animation")` has the queries and commands. `query` answers at once with the state of the tick before. `call` takes a unique key first, and the answer is in `f.result(key)` on the next tick.

[use.venom](examples/use.venom) gives a character a small motion bank with a planted foot and a line of speech. Run it with `script.run` in a blank project.

## Share settings across a moving cast

Choose this optional storage layout when many actors wear the same rig. It uses `AttentionStyle`, `AttentionMember` and a plan. The other layout gives each actor its own `Attention`. Both layouts run the same spatial ranking, motion filter, angle limits, pair handling and fades. Free movement can use either layout.

Inspect `AttentionPlan.active`, `entering`, `leaving`, `eligible` and `population` on the owner. In a gameplay step the query sees the preceding committed state.

A shared `AttentionStyle` holds the verified part, asset, joint keys and mesh, basis, world or actor target, limits, response, noise and weight. It lives on a selected actor with that placement. Each `AttentionMember` references a style and owns its cadence and capture flag. All authored placement data must match its style. A style change affects all its members. Use `Attention` for direct writes to an individual actor's target, limit or filter. Per-actor sampling history, angular motion and optional observed points are stored inside the plugin's existing 131,072-byte committed memory. The `gazeState` query exposes these values for either layout. An unselected character may retain a previous sample. Check the tick fields before using it.

The shared layout requires one plan whose owner is a member and a stable cast of at most 256 distinct actors in a level. Rig assignment and membership stay fixed while actors move. Use the individual layout when the set of actor IDs can grow beyond this limit. Keep one layout per instance. Mixed membership rejects with status 79. A full history table rejects with 80. A selected actor without a usable style rejects with 81. A controller or Visual still owns its movement and clip when its attention layer sleeps.

## Choosing a gait through gameplay

Put the searchable library on shared entities. The performer's `Mover.library` refers to the directory entity. The game script writes the request, six rows of numbers, from live input.

| Playback | Behavior |
| --- | --- |
| `advance` | Enter a clip at a matched sample. While it remains selected, advance its clock once per tick. Steering, speed changes and updated forecasts can select a different clip. This is the default. |
| `fromStart` | Start a newly selected finite action on its first key. Keep the final key until the next selection. Looping clips still match their entry phase. |
| `resample` | Allow the matcher to seek within a clip on every search. This can repeat or skip frames. |

The policy occupies `input[5][3]` as 0, 1 or 2 in table order. An explicit `mandatory` support mask, `distance` or `segment` takes priority and requests a phase search every tick. Clear the request when the constraint ends. `MotionDetails.rejected[1][2]` counts samples excluded by playback policy. Other clips can still compete. Followers retain their own phase and share the committed rate of their leader. For large groups, the `clocks` batch already includes that rate at `meta[i][2]`.

When `MotionDetails`, `Posture` and `Adaptation.applyContacts` are enabled, a change of motion intent can use the last solved full-weight supports for matching and transition offsets. Keep the rig, landmark order and position offsets consistent. The automatic support solver preserves the incoming swing path while the pelvis moves, casts down against the same ground mask and aligns the sole near landing. It samples one tangent plane per transferring support. Set `Adaptation.shift[i][3]` to the optional sole radius in metres for extra rim clearance on that plane. A value of zero tracks the declared contact point. The first three values remain the XYZ correction from the indexed landmark to the joint centre. Manual targets retain their explicit authority. A single plane cannot describe a shoe spanning a sharp edge.

### Direct a reach

Use world coordinates for space 0, character coordinates for 1, moving owner coordinates for 2 and a bound owner socket for 3. The target is the contact point including the local tip offset. The solver converts it to a joint target, projects shared pelvis and torso adjustments in up to ten bounded iterations and fits each chain with its preferred bend, swing cone and flex interval. Highest priority is resolved last. A lower slot wins a tie. Planted contacts receive priority 255. Profile digit segments convert individual weights to local axis rotations.

`plantMask` controls stance independently per support. The first cast acquires point and normal after integration. A moving support keeps the anchor in its own coordinate frame. A missing surface, a vanished target and an unreachable goal report status bits 2, 4 and 1. `constraint` returns achieved and desired points in world metres, tolerance, error and the one-based limiting joint. `joint` exposes fitted input and solution, tick, active mask, status and iteration count. Spring state resets from the animation on a teleport or explicit reset.

Opt into `controlFeet` only for plugin-owned feet.

### What counts as ground

Planted feet, `PoseWarp` and `recover` look for bodies and terrain on the layers of `Posture.groundMask`, `PoseWarp.groundMask` and `Puppet.worldMask`. Sensors never count.

If a body of the character has a [`group` or `overlaps`](../../docs/physics.md#pass-through-some-layers), the character finds only what it collides with, and never its own bodies. The body of the character asks, or the root body of its `Puppet` if it has none. Its own `layer`, `mask`, `overlaps` and `group` decide, like in the simulation. To stand on terrain, its `mask` therefore needs the `terrainLayer`.

Without a group or overlaps, the masks above decide alone, except that a body whose `overlaps` names the layer of the character never counts. The character leaves out only the body that asks. Give the bodies of a puppet a `group` in common, so that its limbs are not in its own way when it gets up.

## Select, adapt and measure motion

Provide explicit feature names, support names, a fallback clip and tagged clip descriptors. Store the returned entities once. A library can contain 128 pages of 16 samples each. A page stays within one source clip, so short clips and partial pages reduce useful capacity. Each sample includes up to eight fitted landmarks with velocities, a 12-bit support mask, travel, trajectory and optional signed distance section. The index groups pages by velocity and tags. Set `Mover.library` to the shared entity. Add `MotionDetails` for pose history, smoothing and diagnostics.

`match` returns the winner, candidate count, three alternatives and eight cost terms. The first four score landmark position, speed, future path and heading. The next four score contact changes, clip switching, landmark velocity and distance. Ties break by clip and sample. Inspect the bounded candidate list rather than interpreting the result as an exhaustive nearest-neighbour search. Per-actor position and velocity offsets decay across the configured blend window. A cut clears these offsets.

`Adaptation` maps selected landmarks to effectors, bounds stride and heading adjustments, applies offsets and slope corrections and can transfer stance to the owning solver. Its diagnostics separate requested adjustments, applied values and clipped channels. `Warp` computes a world displacement and heading across a tick interval. Choose `followSupport:true` for a ground route where the controller owns vertical travel. The solver records the displacement actually achieved, remaining distance and blocked status. A blocked route never teleports the character to its marker.

### Rank switches by unavoidable contact changes

Attach the resulting `ContactIndex` to the same entity as `Library`. A missing index preserves the original coarse ranking. A set bit in `ContactIndex.common[j]` means that support is held by every actual sample in page j, excluding padding. The compiler stores 128 unsigned masks of up to twelve contacts. The runtime rejects a bit missing from its corresponding library union.

The shortlist already uses motion and heading. For competing clips with committed pose history the new term uses the project's contact weight to penalize each unavoidable contact change. These are current contacts absent from the whole page, plus new contacts already present throughout the page. A page with every foot present at some point can still lack a particular pose with both feet planted. This lower bound is conservative. It never excludes a page outright, alters an exact sample cost, penalizes authored advancement along the current clip or overrides an explicit mandatory support. A zero contact weight disables it.

Page selection remains an approximation. The extra term can change which clip wins, including a poor choice on an unfamiliar movement. Recheck project transitions, marker timing and contact behavior after enabling it.

### Share work

The runtime supports 16 full performers. The `clocks` method returns 32 actor clocks per call. The per-actor `presentation` query reads just enough committed data to drive a direct writer with a motion clock and face. Querying every component array from a world script every tick can exceed the gameplay transfer limit.

## Choreograph partners

One `Ensemble` shares an occurrence ID, timeline, markers, offsets, owner references and lock windows among two to four `Role` components. Use `synchronize` to enter or interrupt and `retime` to change speed or move the local cursor. An occurrence keeps separate marker bits for each role. Rewinding that occurrence does not reissue a previously delivered cue. A new occurrence must have its own ID.

## Guide attention on a moving crowd

`Attention` adds a rate-limited, damped gaze to one joint on an ordinary model. This lightweight layer works independently of full-body contacts. A plugin instance supports up to 256 such actors within the shared host budgets. Use a single owner for each node and stage. A separate head layer may move the endpoint of a chain, so avoid aiming through an active contact.

- The driven joint must accept local TRS controls. The marker is a descendant used to verify the effect. The incoming stage is `JOINT_CORE`, with the built-in IK solution included. Only rotation is written at `AFTER_IK`.
- `cadence` refreshes the request every 1–12 ticks. The damped rotation still advances each fixed tick. `sampleTick`, `sourceTick`, `requested` and `motion:[yaw,pitch,yawRate,pitchRate]` describe this distinction. `capture:true` additionally records `incoming`, `prior` and `solved` world positions for the marker, with `observedTick`. Check the tick before using them. The default omits these extra reads.

### Reserve motion detail for selected actors

Attach one optional `AttentionPlan` record to a stable actor or authored scene root to schedule this layer across all `Attention` subjects. For example, on `speaker` in a project that also has a `listener`:

```venom
gaze_plan(anchor: "speaker", point: [0.0, 0.0, 0.0], keep: ["speaker", "listener"],
    slots: 12.0, changes: 3.0, interval: 12.0, fade: 8.0, margin: 0.45)
```

The focus point is in the anchor's space or in world metres when `anchor` is omitted. It guides priority. Each actor keeps its own independent gaze target. A retained subject gets the `margin` advantage in metres. Equal scores use stable numeric entity keys. The decision does not read a camera or rely on draw frequency.

- `slots` specifies 1–32 steady active controls. Up to `changes` (1–8) may enter and leave at each update. For a fixed capacity the maximum concurrent controls are `slots + changes`. Lowering a live capacity retires at most `changes` per window. An excessive reservation or a second plan rejects the tick.
- `interval` and `fade` are simulation ticks. The next ranking waits until the previous transition finishes. Smoothstep fades share gain across incoming and outgoing controls. Choose longer fades for narrow angular speed limits. The pose spring limits the unweighted gaze motion. The layer gain changes independently during a transfer.
- A dormant subject retains its ordinary character animation and its last sampled diagnostics. Require a current `sourceTick` and, when capturing, `observedTick`. The spring resumes using up to 60 missed steps of its stored angular state and a single current direction measurement. This approximation avoids historical pose reads and may differ from an uninterrupted solve for moving targets.
- Read `epoch`, `sampleTick`, `focus`, `population`, `active`, `entering`, `leaving` and `blendTicks` on the plan. The transfer lists refer to that sampled window. The departing controls stop before the following ranking. Use `play.inspect.jointControls` for the actual writers and gains. Unscheduled actors do not claim or read their joints.

### Limit range and switch partners together

Use a fixed world-space or actor-relative point of interest for cosmetic detail. This plan keeps a pilot and mount together, protects a speaking pair and applies a radius to other subjects. It stands on `pilot`.

```venom
gaze_plan(anchor: "pilot", point: [0.0, 0.0, 0.0], keep: ["pilot", "speaker"],
    slots: 12.0, changes: 4.0, interval: 12.0, fade: 8.0, margin: 0.45, radius: 3.0,
    pairs: [("pilot", "mount"), ("speaker", "listener"), ("porter", "partner")])
```

- **Ownership.** A pair consumes two actor slots. Reserving one reserves both. Pair members always enter and leave on the same sample with the same scheduler gain. Each retains its own target, response, sampling cadence and final authored weight. A pair needs at least two slots and two changes. The fixed candidate list holds up to `slots` nearest eligible units, then greedily admits complete units that fit. Odd spare places may remain empty. The engine independently chooses presentation detail.
- `AttentionPlan.pairs` holds up to 128 disjoint pairs as a flat array of 256 entity IDs, padded with nulls. `pairs:` writes it. The `keep` field has eight entries. Retain a stable pairing during a running encounter. A change linking only one previously active actor to a dormant one is rejected. Status 76 means the budget cannot admit a complete unit, 77 means a reservation is invalid and 78 reports invalid links.
- **Inspection.** Read `eligible` at `sampleTick` before the slot cap and `watchers` after the animation pass for the requested records. Inspect current writes through `play.inspect.jointControls`. Check each recorded subject's `observedTick` before consulting a marker. Outside a ranking the planner visits only the saved slots and fade tail. With no watchers, it skips post-solve sampling. The radius is suitable for cosmetic layers. Reserve any actor whose exact contribution is required for gameplay.

### Reconstruct a turn when a character comes back into range

For upright characters facing fixed world points, give the plan `heading_history: true`. The planner retains two samples of the roots it already reads for ranking. It interpolates that angle through the missed spring steps, aligned to the character's sampling cadence. This does not read a past skeleton, evaluate a distant joint, request an additional host pose or change the authored weight. The core and project still advance gameplay every tick.

Inspect `Attention.historyTick` for the most recent admission and `Attention.history` for the two values `[spanTicks,previousBearingMinusCurrentRadians]`. A zero span means the ordinary current-direction estimate was used. This includes missing or reordered root history, an observation gap over 60 ticks, a direction behind the actor, an ambiguous change over 90 degrees, a target on the vertical axis and entity-relative targets. Pitch and higher-frequency movement between ranks remain approximations. Leave the option off when world targets move independently, the rig is not upright or the character teleports. Reserve important actors for uninterrupted sampling.

## Drive physical reactions

Put `ragdoll([…])` on a character with the names of its bodies, up to 16, and `ragdoll_body(character, joint)` on each of them beside `loose(…)`. They are the components `Puppet` and `Drive`. Project data declares the sphere, capsule or other shapes, constraints, damping, masks and target offsets. A body can follow a fixed actor-relative point or the current authored animation with `follows_clip: true`. `offset:` and `joint_rotation:` transform from the body to the joint. `parent:` names its immediate controlled parent. Set `rest` to their neutral orientation and `cone` to the permitted radians, stiffness, angular damping and maximum reaction torque.

The pre-physics hook derives velocity from successive animation samples and adds the specified movement on entry. It applies bounded springs, damping and torque. A root handoff requires the whole body mask and full strength. Dynamic bodies have soft angular limits. Relative joints receive equal and opposite bounded torques and report angular overshoot under `violation`. During the animation hook the visual solver projects each controlled orientation into the cone and preserves segment length. `projected` identifies these corrections. Physical and drawn orientations can therefore differ.

A ball joint uses three perpendicular pairs of tension-only links. At least one lever has a projection perpendicular to the rotation axis of at least √(2/3) times the lever length. Its chord limits the rotation. The opposite link also resists anchor drift. A hinge needs one perpendicular pair. These conservative stops can tighten the usable cone, especially along a principal axis. Constraint iteration counts and impact speed still affect the result. Profile the additional constraints on your target.

Call `recover` to request a support ray and controller clearance sweep. Blocked recovery keeps physical ownership, reports a failure and requires an explicit retry. What its root body does not collide with, and the puppet's own bodies, are [not in the way](#what-counts-as-ground) if one of its bodies has a `group` or `overlaps`. A clear route captures the last rigid pose, selects the matching face-up or face-down clip and blends to the authored rig.

## Bind speech and facial controls

An `Utterance` can reference 128 pages. Split longer tracks at a pause. It estimates visible mouth movement from energy, spectral bands, nasality and onsets. Review lip closures and unvoiced consonants. The estimates do not transcribe words.

`speaks(line)` puts a `Dialogue` on the character, where `line` is the entity with the `Utterance`. Call `f.sound_control` for pause, resume, rate, seek and stop. The hook reads the committed sample plus the fractional remainder on that exact playback generation. The `face` result exposes sample, rate, frame count, remainder, voice flags, generation, revision, source tick and curve values. This is the simulation's source clock. Device and speaker latency are outside this clock. For silent previews or isolated probes use instance 0 with `transport` and a simulation clock.

| Requested level | Allowed bit | Input |
| --- | --- | --- |
| 1 | 1 | Energy envelope for a limited jaw |
| 2 | 2 | Authored cue centres, durations and optional gains |
| 3 | 4 | Signal-derived articulation, confidence and gesture |

The plugin tries the requested level and any permitted lower levels. Read `delivered` and `reason`. Bits 1, 2, 4, 8, 16 and 32 identify unavailable source data, denied fallback, missing rig controls, jaw-only articulation, no viable level and unavailable playback instance respectively.

### Choose a support range for a rig

The `flex` pair in a chain sets the minimum and maximum fold in radians. A straight chain has zero fold. Choose a range for each rig and recheck pelvis motion, toe clearance and reach on perturbed timings.
