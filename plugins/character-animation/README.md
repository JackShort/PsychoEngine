# Advanced Character Animation

`character-animation` is an independent simulation-v2 Wasm package for headless and WebGPU games. It shares a pose index among compatible characters, solves contacts around a common pelvis and spine, coordinates participants, drives physical reactions, and maps dialogue to expressive facial controls. The core owns clips, skeletons, skinning, retargeting, joint primitives, markers, physics, audio playback and presentation. The plugin runs at the committed 60 Hz simulation rate. A game needs no agent during play.

## Version 0.4.0 · SDK 209

### Share settings across a moving cast

Choose this optional storage layout when many actors wear the same rig. In an attention recipe, set `shared` to `true` and supply a plan. Leave the flag absent for individually editable controls in `Attention`. Both layouts run the same spatial ranking, motion filter, angle limits, pair handling and fades. Free movement can use either layout. The new layout does not require a prepared trajectory.

1. Pin each model using `plugin.animation.bind`. Obtain the [attention request](cook/README.md) through the installed tools or provide the same shape from project files.
2. Preview [the attachment script](cook/attention.psy) with `script.run`. Check the resolved cast, styles and per-member references. Set `apply:true` on the same input to bind the verified revision. Controller-only projects can also use [the controller entry](author/attention.psy).
3. Inspect `AttentionPlan.active`, `entering`, `leaving`, `eligible` and `population` on the owner. Query a character's last solved filter with the public call below. In a gameplay step the query sees the preceding committed state.

```js
const ext = f.extension("character-animation")
const gaze = ext.methods.gazeState({actor:"scout"})
if (gaze.found && gaze.shared) {
  const style = ext.read(gaze.style,"AttentionStyle")
  const sampleAge = f.tick - gaze.sampleTick
  const captured = gaze.capture && gaze.observedTick === gaze.sourceTick && gaze.sourceTick > 0
}
```

A shared `AttentionStyle` holds the verified part, asset, joint keys and mesh, basis, world or actor target, limits, response, noise and weight. It lives on a selected actor with that placement. Each `AttentionMember` references a style and owns its cadence and capture flag. All authored placement data must match its style. A style change affects all its members. Use `Attention` for direct writes to an individual actor's target, limit or filter. Per-actor sampling history, angular motion and optional observed points are stored inside the plugin's existing 131,072-byte committed memory. The `gazeState` query exposes these values for either layout. An unselected character may retain a previous sample. Check the tick fields before using it.

The shared layout requires one plan whose owner is a member and a stable cast of at most 256 distinct actors in a level. Rig assignment and membership stay fixed while actors move. Use the individual layout when the set of actor IDs can grow beyond this limit. Keep one layout per instance. Mixed membership rejects with status 79. A full history table rejects with 80. A selected actor without a usable style rejects with 81. A failed invocation discards its staged writes. A controller or Visual still owns its movement and clip when its attention layer sleeps.

### Bound a directed take

For a recorded replay or a camera take with known root motion, add `route` to the **script input** after compiling the recipe. Its `samples` contain the effective world-space focus and every original selected actor's world-space root at each ranking. Supply the first ranking at tick one, then every `max(plan.interval, plan.fade)` ticks through the inclusive `through` tick. Defaults are 12 and 8 ticks. A nonzero world-space radius is required. For example, with three selected characters and a fixed focus at the origin, this fragment covers one twelve-tick interval.

```js
request.route = {
  through:12,
  padding:0.25,
  samples:[{tick:1,focus:[0,0,0],positions:{
    scout:[0,0,2],guard:[1,0,3],porter:[14,0,8]
  }}]
}
```

The script resolves the entire source cast and assigns cadences before filtering. It keeps the owner, reserved actors, a member used as the anchor, anyone within the radius plus margin plus padding, and both members of each necessary pair. The default retention margin is 1.25 metres. A small rounding allowance covers floating-point conversion. Include any recording error in the padding. The preview reports actor names, their original cadences, pair count, conservative distance, ranking count and covered ticks. Missing or inconsistent samples fail before attachment.

This optimization relies on independently valid trajectories and fixed plan settings. The script checks completeness, fixed focus and simple anchored focus. It cannot predict future input, verify a moving offset from actor position alone or observe an unrecorded future route. It does not add actors back at the declared end. Regenerate and confirm exact control equality for each changed take. Omit `route` for unbounded movement. A complete roster remains available to gameplay in all cases.

[Generated schedule and cadence checks](tests/attention_route.mjs), [ordinary actor attachment](tests/attention_route.py) and [shared-state handoff](tests/attention_shared.py) exercise these options. Rebuild projects and re-record checks after a schema upgrade.

### Read only the active samples

This release requires the public `psy_v2.get_range` import under the existing `components.read` permission. Verify it with `plugin.inspect` before installation. Older SDKs without this import can keep version 0.3.3. The runtime reads the populated motion directory, shares loaded pages among actors and narrows skipped searches on a lone performer. Dialogue reads the two adjacent samples, including a pair split across two pages, and reuses a matching source interval during the same tick. A final sample is used twice without reading past the recording. Bounded reads can trade less transferred data for more calls or guest fuel. Measure all three resources with the desired cast.



## Version 0.3.3 on Core 204

The bundled [TypeScript declarations](gameplay/animation.d.ts) come directly from the installed SDK. [The blank-project install check](tests/proof.py) compares them byte for byte with the public `plugin.inspect` output. Rebuild and check declarations whenever a simulation schema changes. The earlier release includes `AttentionPlan` distance, pairing, watcher and heading fields, `Attention` history, and the optional `ContactIndex` component.

A [contact index](#rank-switches-by-unavoidable-contact-changes) can improve the page shortlist for clip switches. An agent can generate the optional component through the installed authoring tools or Python. Existing motion libraries keep their previous page ordering. The contact index adds 512 bytes per library.

### Version 0.3.1 on Core 204

The optional [attention planner](#reserve-motion-detail-for-selected-actors) can leave distant slots empty and switch two related characters together. The use of linked actors and a maximum distance is opt-in. Existing projects can keep their original slot counts and gaze targets. A new plan exposes the eligible population and number of requested marker observations. The engine continues advancing all character controllers, clips and gameplay. The [blank-project check](tests/attention_pairs.py) covers radius changes, dormant characters, handoffs, capture and replay across a transition.

A separate, opt-in heading estimate uses two root samples to improve the first visible turn after admission. It fits inside the existing guest state budget.

Rebuild the project and generate fresh replay checks after upgrading. The plan schema, authoring guest and runtime bytes have changed. The package retains the previous runtime grants, limits and private state capacity. Simulated pose clocks and gameplay markers remain independent of camera placement and display rate.

### Earlier additions

The [contact baker](author/contact_bake.py) adds optional sparse rotation keys to a solved clip. An agent can check every committed shoe, the intervening samples and actual baked geometry with [the skinned-mesh test](tests/sole_keys.py). The trial uses a private branch and leaves the playable project on its source revision. The baker runs in the Python authoring kit. The six installed Wasm tools below keep their existing entry points.

Use `plugin.tools` to discover the [installed character tools](cook/README.md) and the exact locked release. Core 186 adds the pure authoring guest. It provides `describe`, `create`, `edit`, `validate`, `compile` and `probe`. An MCP client attached to the same session can discover the advertised names. Psychoscript can call the same methods through `studio().plugin`.

Create an editable biped and review the proposed document with this Psychoscript.

```js
const id = "character-animation"
const tools = (await studio().plugin(id)).methods
const result = await tools.create({preset:"guide",id:"porterRig"})
const plan = {
  id, base:ctx.revision, document:"porter",
  invocation:result.invocation.id, source:result.files.source.id
}
const review = await call("plugin.apply",{...plan,dryRun:true})
return {plan,review,cost:result.cost}
```

A reviewed `plugin.apply` commits the source document. Compare source digests when checking document equality. An invocation and its file IDs are an opaque pair. Numeric spellings such as `0` and `0.0` can produce different IDs across JSON transports even when the source digest agrees. Attach selected components through the scene APIs separately. The compiler returns JSON and requires no runtime configuration. The optional attention layer adds no permission requests to the earlier plugin.

| Recipe | Installed workflow |
| --- | --- |
| Rig | Start from `guide` or `limb`. Check hierarchy, limits, actuator ownership, symmetry and skipped roles. Probe a named effector with an actor-space reach target. |
| Motion | Use `cycles` or [capture model samples](cook/capture.psy). Build a shared searchable library and inspect a requested path, contact mask or distance segment through a generated `match` case. |
| Speech | Start from `dialogue` and supply timed mouth cues. Preview the authored interpolation or compile full pages. PCM analysis stays in the separate offline helpers. |
| Attention | Start from `attention`. Use [the placement script](cook/attention.psy) to resolve ordinary Visuals or existing controller placements, then explicitly apply the reviewed request. |

The [source identity test](tests/source_ids.py) submits the same authoring data with integer zero, decimal zero and signed zero through all three clients. Compare the normalized source and document digests. Keep each returned file ID paired with its own invocation when applying changes.

Run [the installed tests](cook/installed.py) in a fresh directory. One release contains the runtime and offline authoring modules. It exercises document edits, a 15-clip motion index with 1,124 samples, a two-slot gaze plan, and the maximum 8,192-frame speech track. The optional capacity check uses a second blank project and 2,048 motion samples. This qualification requires the pinned SDK with authoring support and the shared builders in the plugin workspace.

For a world script with a known roster, set `play.sdk.actorView` according to the fields that script reads. In a separate Core 186 native test, 32 original Visual performers with four motion selectors and 28 followers advanced 48 ticks. The full view sent 1,323,609 bytes to the world script. Selecting `{"fields":["translation","clip"],"components":[]}` sent 326,506 bytes. Handles used 242,058 bytes. A clock-driven absolute position script with `"none"` used 67,434 bytes. Across two orders all eight runs produced identical final positions, clip times, script state and simulation digests. These figures cover world-script input. The larger browser tests below still require performance qualification.

The historical Core 174 and Core 176 comparisons below retain their original pins and failure reports. They apply to the specific builds identified there. Human review of natural motion and speech remains pending.

## Choosing a gait through gameplay

Include [the gameplay adapter](gameplay/animation.psy) before your project's step function. Put the searchable library on shared entities. The performer's `Mover.library` refers to the directory entity. In a world script, a named request can be built from live input.

```js
const actor = animationAgent(f, "courier", profile)
const walking = animationIntent({
  velocity: [0, 1.4], facing: [0, 1],
  style: 1, action: 2, pages: 2, cadence: 4
})
f.extension("character-animation").write("courier","Mover",{input:walking})
const change = animate(f,"courier",profile,{translation:acceptedPosition})
```

Use your project's style IDs, action IDs and accepted root position. You can also call `actor.intent(key,options)` for a queued request and check it on the next tick. The adapter accepts both the named options and the six numeric rows returned by Python `intent`. Give a predicted path as three character-local XZ offsets in metres at 0.2, 0.4 and 0.7 seconds.

| Playback | Behavior |
| --- | --- |
| `advance` | Enter a clip at a matched sample. While it remains selected, advance its clock once per tick. Steering, speed changes and updated forecasts can select a different clip. This is the default. |
| `fromStart` | Start a newly selected finite action on its first key. Keep the final key until the next selection. Looping clips still match their entry phase. |
| `resample` | Allow the matcher to seek within a clip on every search. This can repeat or skip frames. |

The policy occupies `input[5][3]` as 0, 1 or 2 in table order. An explicit `mandatory` support mask, `distance` or `segment` takes priority and requests a phase search every tick. This can suppress a natural foot release. Clear the request when the constraint ends. If no candidate qualifies, inspect the fallback reason and continue playing the default clip. `MotionDetails.rejected[1][2]` counts samples excluded by playback policy. Other clips can still compete. Followers retain their own phase and share the committed leader rate through `animate`. For large groups, the `clocks` batch already includes that rate at `meta[i][2]`.

When `MotionDetails`, `Posture` and `Adaptation.applyContacts` are enabled, a change of motion intent can use the last solved full-weight supports for matching and transition offsets. Keep the rig, landmark order and position offsets consistent. The automatic support solver preserves the incoming swing path while the pelvis moves, casts down against the same ground mask and aligns the sole near landing. It samples one tangent plane per transferring support. Set `Adaptation.shift[i][3]` to the optional sole radius in metres for extra rim clearance on that plane. A value of zero tracks the declared contact point. The first three values remain the XYZ correction from the indexed landmark to the joint centre. Manual targets retain their explicit authority. A single plane cannot describe a shoe spanning a sharp edge.

### Reproduce the checks

From the package directory, use the public SDK and fresh output paths. [The clock suite](tests/progression.py) checks steady and changing controls, explicit constraints, fallback playback and four ordinary Visual actors. [The deck crossing](tests/crossing.py) installs the package in a blank project, assembles an original courier, drives the game with eight commands and exports the player. The [project script](tests/crossing.psy) combines walking, moving support, hand contact, gaze, expression, blink, authored speech and retreat. It uses an original synthetic voice. The [measurement code](tests/contact_path.py) compares native checkpoints, all standalone ticks and ordinary baked shoe vertices. The optional browser pass checks presented socket matrices, facial targets and restored state. Inspect its PNGs in the output's `gpu` directory. These are correctness checks. They do not certify crowd performance or human speech quality.

```sh
python3 -B tests/progression.py "$CLOCK_OUTPUT"
python3 -B tests/crossing.py "$CROSSING_OUTPUT" --webgpu
```

## Start with a small probe

Use the published engine launcher and a blank private project. These commands use a local package checkout. Supply your project's session and current revision. Inspect the review plan before applying the precise hash and grants it returns.

```sh
engine --session "$SESSION" plugin.package.install '{"base":"REV","path":"/absolute/path/character-animation","dryRun":true}'
engine --session "$SESSION" plugin.package.install '{"base":"REV","path":"/absolute/path/character-animation","sha256":"REVIEWED","allow":{"character-animation":["animation.read","animation.write","audio.read","body.actuate","body.read","components.read","components.write","method.read","method.write","scene.query","time.tick","transform.read","world.seed"]},"requestKey":"animation/install"}'
engine --session "$SESSION" plugin.package.test '{"id":"character-animation","examples":true}'
engine --session "$SESSION" plugin.inspect '{"id":"character-animation","sdk":"typescript"}'
```

[The isolated example](examples/use.psy) runs a small query with no renderer. [The installed signatures](gameplay/animation.d.ts) and the simulation schema in [plugin.json](plugin.json) are authoritative for array sizes, defaults, permissions and bounds. Gameplay modules need `play.sdk.version=1`. Add the included [adapter](gameplay/animation.psy) to a module. These authoring and gameplay files remain project data. There are no installer hooks or runtime network dependencies.

The package reads committed transforms, pinned placements, physics bodies, collision queries and named playback cursors. `animation.write` applies weighted local transforms to opted-in nodes during the animation hook. `body.actuate` permits forces, torques and impulses on the project's attached dynamic bodies. It also reads the tick and world seed, reads and writes owned components and exchanges typed method arguments and results. A missing grant refuses installation. An incompatible required mesh or exhausted stage budget rolls back the tick.

## Choose a character

Use the [profiles](profiles/fixtures.json) as editable data. Public preparation works in fitted metres, radians and seconds with +Y up and XYZW quaternions. [profiles.py](author/profiles.py) converts semantic roles, joint rows, contacts, mirror pairs, digit links, collision spheres and spring settings to one `Rig` binding. It returns both numeric slots and name maps. Required names must be unique. Parent cycles, ambiguous pairs, missing links and degenerate segments are errors with a profile path. Optional omissions appear in `skipped`.

| Profile | Support names | Additional controls |
| --- | --- | --- |
| [Guide](profiles/guide.json) | Two soles | Palms, named grip, face and torso |
| [Horse](profiles/horse.json) | Four hooves | Seat and spring tail |
| [Lynx](profiles/lynx.json) | Four independent paws | Compact span and spring tail |
| [Walker](profiles/walker.json) | Six simultaneous supports | No wrists required |

Attach `Rig` to a shared profile entity and `Posture:{rig:"myRig",plantMask:3}` to each controlled actor under `Extensions["character-animation"]`. The supported maximum is 48 solve joints and 12 disjoint direct two-link chains per actor. Sharing the torso and pelvis is supported. The source render skeleton may have more joints. Supply a solve subset containing the required ancestor links. The profile also carries up to 16 digit segments, eight spring nodes and eight collision spheres. Parent indices in the wire bind rows are one-based with zero denoting a root. Effector and method indices are zero-based.

Read `models.mesh` nodes for `poseKey` values. Verify `meshId` in `plugin.animation.bind`. Read the placement using `plugin.animation.inspect`. [bind.py](author/bind.py) uses the package workspace's public `tools/cooked.py` client. A mesh identity consists of eight little-endian u32 words. `PoseInput` records current and previous world positions of those exact pinned joints. With `feed:true` the animation hook samples the current authored pose before any controls. This avoids feeding a planted pose into the next correction. For a visible correction, set the source to the actor itself. Pass `stage='beforeIK'` or `stage='afterIK'` to the Python helper. These map to stages 1 and 2 with one translation and rotation gain per joint. The default stage 0 writes nothing. Leave fixed sockets and joints owned by a look layer at weight zero. Positive uniform placement and parent scales are supported. A nonuniform parent or fixed-node write stops the tick. Opt into `capture:true` for final fitted positions, rotations and tick in the post-physics hook. This optional lane observes core look and IK after the plugin's controls. `Attachments` maps a moving bone or socket to the appropriate effector or participant. `sampleBone` reads the full committed matrix pair, ticks, flags and a typed SDK availability code. Neither read relies on a GPU draw.

### Direct a reach

The following module assumes a prepared project with a guide and a moving deck. Name the persistent goal in the profile's `constraints` map, for example `{rail:12}`. Each request key identifies a single command. The adapter checks the next-tick result, separate from the persistent goal ID.

```js
function step(f) {
  const actor=animationAgent(f,"guide",profile)
  if (f.tick===1) actor.reach("begin",{
    id:"rail",limb:"palmL",target:{actor:"deck",point:[.39,1.235,.46]},
    weight:1,fadeTicks:10,priority:55,tolerance:.015
  })
  if (f.tick===2) actor.checked("begin")
  if (f.tick===72) actor.release("finish","rail",10)
  if (f.tick===73) actor.checked("finish")
  return {actors:{guide:animate(f,"guide",profile,{})}}
}
return {step}
```

Use world coordinates for space 0, character coordinates for 1, moving owner coordinates for 2 and a bound owner socket for 3. The target is the contact point including the local tip offset. The solver converts it to a joint target, projects shared pelvis and torso adjustments in up to ten bounded iterations and fits each chain with its preferred bend, swing cone and flex interval. Highest priority is resolved last. A lower slot wins a tie. Planted contacts receive priority 255. The release curve is cubic smoothstep. `grip` assigns four fingers and a thumb to an active constraint. Profile digit segments convert individual weights to local axis rotations.

`plantMask` controls stance independently per support. The first cast acquires point and normal after integration. A moving support keeps the anchor in its own coordinate frame. A missing surface, a vanished target and an unreachable goal report status bits 2, 4 and 1. `constraint` returns achieved and desired points in world metres, tolerance, error and the one-based limiting joint. `joint` exposes fitted input and solution, tick, active mask, status and iteration count. Spring state resets from the animation on a teleport or explicit reset.

Opt into `controlFeet` only for plugin-owned feet. Then the adapter uses the core manual selector with `plant:0` and `toePlant:0`. Otherwise ordinary core contacts remain active. The legacy [performer](gameplay/performer.psy) retains its two-hand, two-foot regression contract. The bounded [legacy index](author/index.psy) remains available for 96 looping samples.

## Select, adapt and measure motion

[database.py](author/database.py) reads a cooked model's motion rows. Provide explicit feature names, support names, a fallback clip and tagged clip descriptors. Store the returned entities once. A library can contain 128 pages of 16 samples each. A page stays within one source clip, so short clips and partial pages reduce useful capacity. Each sample includes up to eight fitted landmarks with velocities, a 12-bit support mask, travel, trajectory and optional signed distance section. The index groups pages by velocity and tags. Set `Mover.library` to the shared entity. Add `MotionDetails` for pose history, smoothing and diagnostics.

[coverage.py](tests/coverage.py) supplies a working example including mirroring, direction changes, stopping, authored approach distances and a fallback. `intent()` builds the six numeric input rows from planar velocity, facing, optional path, style, action, mandatory stance, distance, section, cadence, page budget, slope and blend. Style and action 0 allow any value. A conservative style or support requirement can empty the search. Inspect the fallback code and rejection counts before assuming a selected pose met all constraints.

`match` returns the winner, candidate count, three alternatives and eight cost terms. The first four score landmark position, speed, future path and heading. The next four score contact changes, clip switching, landmark velocity and distance. Ties break by clip and sample. Inspect the bounded candidate list rather than interpreting the result as an exhaustive nearest-neighbour search. Per-actor position and velocity offsets decay across the configured blend window. A cut clears these offsets.

`Adaptation` maps selected landmarks to effectors, bounds stride and heading adjustments, applies offsets and slope corrections and can transfer stance to the owning solver. Its diagnostics separate requested adjustments, applied values and clipped channels. `Warp` computes a world displacement and heading across a tick interval. The included adapter submits a single core `moveAndSlide` action on the next tick. Choose `followSupport:true` for a ground route where the controller owns vertical travel. The solver records the displacement actually achieved, remaining distance and blocked status. A blocked route never teleports the character to its marker.

### Rank switches by unavoidable contact changes

Set `contactBounds:true` on the motion source when using the [installed compiler](cook/README.md), or pass `contact_bounds=True` to [database](author/database.py). Attach the resulting `ContactIndex` to the same entity as `Library`. Regenerate them together whenever the contact labels, ordering or page boundaries change. A missing index preserves the original coarse ranking. A set bit in `ContactIndex.common[j]` means that support is held by every actual sample in page j, excluding padding. The compiler stores 128 unsigned masks of up to twelve contacts. The runtime rejects a bit missing from its corresponding library union.

The shortlist already uses motion and heading. For competing clips with committed pose history the new term uses the project's contact weight to penalize each unavoidable contact change. These are current contacts absent from the whole page, plus new contacts already present throughout the page. A page with every foot present at some point can still lack a particular pose with both feet planted. This lower bound is conservative. It never excludes a page outright, alters an exact sample cost, penalizes authored advancement along the current clip or overrides an explicit mandatory support. A zero contact weight disables it.

Page selection remains an approximation. The extra term can change which clip wins, including a poor choice on an unfamiliar movement. Recheck project transitions, marker timing and contact behavior after enabling it. The [independent switch check](tests/page_contacts.py) measures each shortlisted result against all eligible changes to another clip, the number of prior contacts lost, residual travel and metered cost. Run `python3 -B tests/page_contacts.py NEW_FOLDER` on a built package.

### Share work

The runtime supports 16 full performers. A shared bank and 224 lighter followers were tested together on the separate 240-actor route. The `clocks` method returns 32 actor clocks per call. [fleet.psy](tests/fleet.psy) reads the whole route in eight batches. The per-actor `presentation` query reads just enough committed data to drive a direct writer with a motion clock and face. [company.py](tests/company.py) uses this path for 16 simultaneous full rigs. Querying every component array from a world script every tick can exceed the gameplay transfer limit.

`profile.components` can restrict adapter reads to a project's declared bindings. A reader caches each field group only for the current script step. For an actor with custom roles, physics or controller settings use ordinary `animationAgent` reads so it receives these additional controls. `animationPresentation` is deliberately limited to `PoseInput`, `Posture`, `Mover` and `Dialogue` and returns partial rows.

## Choreograph partners

One `Ensemble` shares an occurrence ID, timeline, markers, offsets, owner references and lock windows among two to four `Role` components. Use `synchronize` to enter or interrupt and `retime` to change speed or move the local cursor. An occurrence keeps separate marker bits for each role. Rewinding that occurrence does not reissue a previously delivered cue. A new occurrence must have its own ID. [ensemble.py](tests/ensemble.py) exercises interruptions, a moving carry prop and two participant clip lengths.

[shared.py](tests/shared.py) assembles a moving saddle socket, pins it and tests seat error from the actual moving pelvis. The rider's adapter transports the last committed socket by the known parent request, preserving local offset while the mount turns. For a dynamic parent with no predicted target the adapter retains the committed transform. `Role.lock` records authority. At full lock a follower's root uses the shared anchor and its configured seat offset. A role marked as driver keeps its own movement authority.

The paired regression also binds two stirrup sockets and reads each ankle and socket through separate bone samples in [shared.psy](tests/shared.psy). On the core-176 fixture it measured a 7.988 mm maximum pelvis error over 52 locked ticks and a 0.00068 mm maximum discrepancy over 104 ankle observations. Interruptions at ticks 7 and 31 released the roles before and after seating. This fixture uses rigid offsets on an animated trunk. It does not simulate freely swinging stirrups.

## Guide attention on a moving crowd

`Attention` adds a rate-limited, damped gaze to one joint on an ordinary model or authenticated controller subject. This lightweight layer works independently of full-body contacts. A plugin instance supports up to 256 such actors within the shared host budgets. Use a single owner for each node and stage. A separate head layer may move the endpoint of a chain, so avoid aiming through an active contact.

- Supply `placement:[partKey,assetKey,jointPoseKey,markerPoseKey]` and the eight `mesh` words obtained from `plugin.animation.inspect`. The driven joint must accept local TRS controls. The marker is a descendant used to verify the effect. The incoming stage is `JOINT_CORE`, with the built-in IK solution included. Only rotation is written at `AFTER_IK`.
- The neutral direction is local +Z with +Y up. Set `basis` to rotate this frame into the joint’s local axes. Set `point` in world metres, or set `target` to an actor and supply `point` in that actor's frame. Author `limits:[yaw,pitch]` in radians, `response:[frequency,speed]` in inverse seconds and radians per second, and `weight` in 0–1. Zero weight releases the joint. `noise` controls bounded seed-dependent gaze variation.
- `cadence` refreshes the request every 1–12 ticks. The damped rotation still advances each fixed tick. `sampleTick`, `sourceTick`, `requested` and `motion:[yaw,pitch,yawRate,pitchRate]` describe this distinction. `capture:true` additionally records `incoming`, `prior` and `solved` world positions for the marker, with `observedTick`. Check the tick before using them. The default omits these extra reads.
- In scripted play, write targets and weights through `f.extension("character-animation").write(actor,"Attention",patch)`. [The moving-target test](tests/attention.py) turns a guide toward a lantern, moves it across the character, and releases the joint. The registered observer sees the previous committed tick. A stale mesh fails the entire transaction.

For a game using an existing controller, query `plugin.subjects` and page `plugin.animation.inspect` with `part:"Cast"`. Pin each asset with `plugin.animation.bind` using `sourceDigest` as `meshId`. A reviewed install adds a passive host to these projects, leaving their movement, input and UI code intact. Run [attention.psy](author/attention.psy) through `script.run` using the example below with project-specific names. The default is a preview. Resubmit with `apply:true` to call `plugin.bind`. The script refuses to overwrite prior bindings belonging to this package. An optional `actors` list restricts the selection. Inspect applied controls with `play.inspect` and page `play.actors` with `fields:["subject","extensions"]`.

```json
{
  "profiles": {
    "traveler": {
      "joint": "neck",
      "tip": "head",
      "options": {"point":[0,1.6,5], "limits":[0.4,0.25], "capture":true}
    }
  },
  "cadences": [1,2,5],
  "apply": false
}
```

### Reserve motion detail for selected actors

Attach one optional `AttentionPlan` record to a stable actor or authored scene root to schedule this layer across all `Attention` subjects. In [attention.psy](author/attention.psy), add a `plan` field alongside `profiles`. The helper consumes the owner ID and pads the eight optional reserved slots. For example, in a project with characters named `speaker` and `listener` use this object.

```json
{
  "owner":"speaker", "anchor":"speaker", "point":[0,0,0],
  "keep":["speaker","listener"], "slots":12, "changes":3,
  "interval":12, "fade":8, "margin":0.45
}
```

The focus point is in the anchor's space or in world metres when `anchor` is omitted. It guides priority. Each actor keeps its own independent gaze target. The guest samples committed root positions on a fixed schedule, gives reserved subjects first choice and ranks others by distance. A retained subject gets the `margin` advantage in metres. Equal scores use stable numeric entity keys. The decision does not read a camera or rely on draw frequency.

- `slots` specifies 1–32 steady active controls. Up to `changes` (1–8) may enter and leave at each update. For a fixed capacity the maximum concurrent controls are `slots + changes`. Lowering a live capacity retires at most `changes` per window. An excessive reservation or a second plan rejects the tick.
- `interval` and `fade` are simulation ticks. The next ranking waits until the previous transition finishes. Smoothstep fades share gain across incoming and outgoing controls. Choose longer fades for narrow angular speed limits. The pose spring limits the unweighted gaze motion. The layer gain changes independently during a transfer.
- A dormant subject retains its ordinary character animation and its last sampled diagnostics. Require a current `sourceTick` and, when capturing, `observedTick`. The spring resumes using up to 60 missed steps of its stored angular state and a single current direction measurement. This approximation avoids historical pose reads and may differ from an uninterrupted solve for moving targets.
- Read `epoch`, `sampleTick`, `focus`, `population`, `active`, `entering`, `leaving` and `blendTicks` on the plan. The transfer lists refer to that sampled window. The departing controls stop before the following ranking. Use `play.inspect.jointControls` for the actual writers and gains. Unscheduled actors do not claim or read their joints.

### Limit range and switch partners together

Use a fixed world-space or actor-relative point of interest for cosmetic detail. The following project keeps a pilot and mount together, protects a speaking pair and applies a radius to other subjects.

```json
{
  "owner":"pilot","anchor":"pilot","point":[0,0,0],
  "slots":12,"changes":4,"interval":12,"fade":8,
  "keep":["pilot","speaker"],"margin":0.45,"radius":3,
  "pairs":[["pilot","mount"],["speaker","listener"],["porter","partner"]]
}
```

Set `plan` to this object when preparing `author/attention.psy` or the installed [authoring tools](cook/README.md). Select only existing subjects with valid pins. Preview first and issue a second request with `apply:true` to attach. In a scripted game, move the point through the normal component API.

```js
const e=f.extension("character-animation")
const last=e.read("pilot","AttentionPlan")
if(last && f.tick===60) e.write("pilot","AttentionPlan",{point:[1,0,2],radius:5})
```

- **Distance.** Positive `radius` sets the admission distance in metres. Zero or an omitted radius retains the unlimited selection. Incumbents stay eligible through `radius + margin`. The planner ranks by the closer root in each pair. A pinned unit ignores the distance limit. Membership changes only at a ranking. Release also takes the fade window and can take several rankings when the change budget is small.
- **Ownership.** A pair consumes two actor slots. Reserving one reserves both. Pair members always enter and leave on the same sample with the same scheduler gain. Each retains its own target, response, sampling cadence and final authored weight. A pair needs at least two slots and two changes. The fixed candidate list holds up to `slots` nearest eligible units, then greedily admits complete units that fit. Odd spare places may remain empty. The engine independently chooses presentation detail.
- **Representation.** Both authoring scripts accept up to 128 disjoint pairs and expand them into adjacent IDs in the 256-entry `AttentionPlan.pairs` field. Direct component requests must use this flat array padded with nulls. The `keep` field has eight entries. Retain a stable pairing during a running encounter. A change linking only one previously active actor to a dormant one is rejected. Status 76 means the budget cannot admit a complete unit, 77 means a reservation is invalid and 78 reports invalid links.
- **Inspection.** Read `eligible` at `sampleTick` before the slot cap and `watchers` after the animation pass for the requested records. Inspect current writes through `play.inspect.jointControls`. Check each recorded subject's `observedTick` before consulting a marker. Outside a ranking the planner visits only the saved slots and fade tail. With no watchers, it skips post-solve sampling. The radius is suitable for cosmetic layers. Reserve any actor whose exact contribution is required for gameplay.

### Reconstruct a turn when a character comes back into range

For upright characters facing fixed world points, set `plan.headingHistory` to `true`. The planner retains two samples of the roots it already reads for ranking. When a character enters, the guest estimates how the bearing to its target changed between rankings. It interpolates that angle through the missed spring steps, aligned to the character's sampling cadence. This does not read a past skeleton, evaluate a distant joint, request an additional host pose or change the authored weight. The core and project still advance gameplay every tick.

Inspect `Attention.historyTick` for the most recent admission and `Attention.history` for the two values `[spanTicks,previousBearingMinusCurrentRadians]`. A zero span means the ordinary current-direction estimate was used. This includes missing or reordered root history, an observation gap over 60 ticks, a direction behind the actor, an ambiguous change over 90 degrees, a target on the vertical axis and entity-relative targets. Pitch and higher-frequency movement between ranks remain approximations. Leave the option off when world targets move independently, the rig is not upright or the character teleports. Reserve important actors for uninterrupted sampling.

The [eight-actor turn test](tests/attention_history.py) compares the actual joint request against a continuously sampled mannequin on entry at tick 61 and after its six-tick fade. It checks linear, eased and translated paths, stable motion, fallback cases, and restoration from tick 55. The acceptance bound on the five supported changes is two degrees at full weight. The moving-target and rapid-turn controls explicitly retain the ordinary estimate and can differ significantly from the always-active reference.

[attention_budget.py](tests/attention_budget.py) steers a focus point across 12 original characters. It checks boundary hysteresis, a three-slot budget, one simultaneous handoff, continuous gains, priority fidelity and restoration mid-transition. The scheduled and unrestricted priority marker positions matched at every full-weight sample. The largest full-weight marker error was 0.031 mm. The [private scheduled route](tests/attention_roster.py) uses the original controller game with its complete roster, active gaze slots and separate unrestricted references. It accepts the same project, manifest, output and browser arguments as `roster.py`, plus `--control "$PRIVATE_RUN"`.

## Drive physical reactions

Bind `Puppet` to a character and `Drive` to each of up to 16 distinct core dynamic bodies. Project data declares the sphere, capsule or other shapes, constraints, damping, masks and target offsets. A body can follow a fixed actor-relative point or the current authored animation with `followBase:true`. `offset` and `jointRotation` transform from the body to the joint. `relativeTo` identifies its immediate controlled parent. Set `rest` to their neutral orientation and `cone` to the permitted radians, stiffness, angular damping and maximum reaction torque.

The pre-physics hook derives velocity from successive animation samples and adds the specified movement on entry. It applies bounded springs, damping and torque. A root handoff requires the whole body mask and full strength. Dynamic bodies have soft angular limits. Relative joints receive equal and opposite bounded torques and report angular overshoot under `violation`. During the animation hook the visual solver projects each controlled orientation into the cone and preserves segment length. `projected` identifies these corrections. Physical and drawn orientations can therefore differ.

For tighter physical limits, add [cone_stops](author/physics.py) to the project's core joints. Use the same parent and child, anchor pair, rest orientation and cone as the drive. Keep the existing ball or hinge joint. Supply the child-local axis for a hinge.

```python
from author.physics import cone_stops
joints.extend(cone_stops(parent,child,.46,anchorA=parent_anchor,
                         anchorB=child_anchor,rest=neutral,lever=.20,reserve=.10))
```

A ball joint uses three perpendicular pairs of tension-only links. At least one lever has a projection perpendicular to the rotation axis of at least √(2/3) times the lever length. Its chord limits the rotation. The opposite link also resists anchor drift. A hinge needs one perpendicular pair. These conservative stops can tighten the usable cone, especially along a principal axis. Constraint iteration counts and impact speed still affect the result. Profile the additional constraints on your target. The 16-body trial uses 74 extra links, 22 solver iterations and three substeps. Its [alignment tests](tests/cones.py) also check a rotated rest frame and arbitrary axes.

Call `recover` to request a support ray and controller clearance sweep. Blocked recovery keeps physical ownership, reports a failure and requires an explicit retry. A clear route captures the last rigid pose, selects the matching face-up or face-down clip and blends to the authored rig. Set the adapter's `recoveryOffset` to the actor-relative controller pivot. [authority.py](tests/authority.py) exercises 16 controlled joints, a three-joint arm blend, full fall and both recovery directions. [physical.py](tests/physical.py) measures momentum and command refusal on a smaller probe.

## Bind speech and facial controls

[speech.py](author/speech.py) prepares authorized mono or stereo PCM WAV input into 64-frame pages. An `Utterance` can reference 128 pages. Split longer tracks at a pause. The processor records its version, source SHA-256, source rate, confidence, supported channels, manual corrections and limitations. It estimates visible mouth movement from energy, spectral bands, nasality and onsets. Review lip closures and unvoiced consonants. The estimates do not transcribe words.

Attach `Dialogue` with `line` set to the utterance entity. Use `instance=key("narrator")` from [bind.py](author/bind.py) and start `f.sound("welcome",{instance:"narrator",bus:"dialogue"})`. Call `f.soundControl` for pause, resume, rate, seek and stop. The hook reads the committed sample plus the fractional remainder on that exact playback generation. The `face` result exposes sample, rate, frame count, remainder, voice flags, generation, revision, source tick and curve values. This is the simulation's source clock. Device and speaker latency are outside this clock. For silent previews or isolated probes use instance 0 with `transport` and a simulation clock.

| Requested level | Allowed bit | Input |
| --- | --- | --- |
| 1 | 1 | Energy envelope for a limited jaw |
| 2 | 2 | Authored cue centres, durations and optional gains |
| 3 | 4 | Signal-derived articulation, confidence and gesture |

The plugin tries the requested level and any permitted lower levels. Read `delivered` and `reason`. Bits 1, 2, 4, 8, 16 and 32 identify unavailable source data, denied fallback, missing rig controls, jaw-only articulation, no viable level and unavailable playback instance respectively.

The adapter binds named rig morphs to four-component mouth, expression, eyes and gesture groups. Timed cues blend neighbouring sounds. Gaze and seeded blink automation use independent lanes. Timed direct overrides then own selected channels and fade out. The final closure clamps mouth opening, rounding and spreading while preserving the expression and eye layers. The adapter consumes these committed curves on the following gameplay tick. For an exact presentation bake, record the morph controls sent to the visual alongside `PoseInput.finalPose` and `finalOrientation` as in [trace.py](tests/trace.py).

## Inspect and bake

[tools.psy](author/tools.psy) dispatches public operations from `script.run`. For example use `{"operation":"animation.pose","id":"courier","clip":"pause","seconds":0.5}`. The Python [authoring helpers](author/animation.py) operate on the same public method client and ordinary project data. These operation names belong to the package helpers. They do not install separate engine commands.

- `inspect`, `pose` and `trajectory` query prepared assets. Use `sampleBone`, `joint`, `constraint` or a capture binding for the exact running instance. Read joint owner and stage with `play.inspect.jointControls`.
- `retarget` previews named mappings before optionally committing a derived model. `match` compares a supplied query with the graph and core matcher.
- `database` and `speech` accept entity sets generated offline. `validate` in Python measures motion and marker faults. The Psychoscript variant delegates to the engine sequence validator.
- `preview` and `compare` delegate to the film API. [overlay.py](tests/overlay.py) renders a matched camera and skeleton overlay using `view.diagnose` and `view.sheet`.
- [bake.py](author/bake.py) emits ordinary linear local TRS and morph keys, sample metadata, source dependencies, optional travel, root extraction and markers. It keeps every supplied sample. The core prepares and compresses the destination model. `recheck` samples the cooked result to report reconstruction error.

### Choose a support range for a rig

The `flex` pair in a chain sets the minimum and maximum fold in radians. A straight chain has zero fold. The [crossing character](tests/crossing.py) uses a lower bound of 0.25 rad on the two supports. Reserving 5.7 mm of reach on these 736.5 mm chains reduces the rapid change in knee angle near full extension. The profile builder continues to default to zero. Choose a range for each rig and recheck pelvis motion, toe clearance and reach on perturbed timings.

Use `node tests/crossing.mjs "$STAGE" --browser-only --contact` on an exported crossing test directory. This camera list includes matched side views through the reverse step, the rail grip and three facial close-ups. Check the captured matrices and tick stream with `contact_path.compare(Path(stage), "contact")` from the tests directory.

### Correct sole clearance between keys

Linear interpolation of *local* tracks can move a foot through its support even when both endpoint poses are correct. [The contact baker](author/contact_bake.py) checks the chain in fitted metres and applies the smallest normal lift needed at a sampled midpoint, plus a two-micrometre margin. It inserts rotation samples into the three affected channels only. The length of each link, the terminal frame's orientation and translation keys stay fixed. A supplementary rotation key can move descendants, so verify any attached props too.

Use the same profile, committed frames and marker options as `bake`. Each frame needs `tick`, component-space `positions` and `rotations` in profile order, plus `morphs` if recording a face. The geometry sample must match the calibration frame. Each plane is a four-number equation in model space before optional root travel, with positive distances above the surface. A shoe over a horizontal platform at local height `y` has plane `[0,1,0,-y]`.

```python
from author.animation import bake_contacts, footprint

points = footprint(profile, frames[calibration], "soleL",
                   [row["position"] for row in fitted_vertices])
settings, audit = bake_contacts(
    profile, frames, name="walk", fps=60,
    supports={"soleL": {"points": points, "planes": support_planes}},
    tolerance=0.000125, max_shift=0.016, depth=4,
)
left = audit["supports"]["soleL"]
if left["unresolved"] or left["predictedAfter"]["belowTolerance"]:
    raise ValueError("Review the source stance and support samples")
```

- Use 1 to 256 points per rigid footprint, for example the outer corners or every vertex returned by `models.pose`. The sample must use the terminal joint's motion. A deforming shoe requires independent mesh checks. For moving supports, supply one plane per input frame. Split the clip where supports or surface normals change abruptly.
- Each correction keeps the interpolation's bend side. A degenerate bend, a reach or swing limit, or a shift larger than `max_shift` produces a named residual. The default limit is 16 mm. The shared limit of 4,098 additional rotation keys can be lowered with `budget`, in multiples of three. Exceeding it rejects the take.
- The default four split levels give a predicted before/after sample every 1/32 of a key interval. Actual committed errors remain visible. The report includes the unmodified recipe digest, final digest, intervention ticks, displacement and segment length errors. Predicted minima are finite samples. Use `models.prepare` and `models.pose` to verify the cooked model.
- The short [geometry tests](tests/contact_bake.py) cover three scales, changing support height, inclined surfaces, correction limits, an exhausted budget and a clean control. The second command below takes a completed `tests/crossing.py` directory. Add `--full` to include every integer and half-tick instant on the 234-tick route. Without it, the test checks selected instants and all interventions.

```sh
python3 -B tests/contact_bake.py
python3 -B tests/sole_keys.py "$STAGE" --full
```

### Measure committed contacts from a blank project

Use `observation` in [animation.py](author/animation.py) on a `play.actors` row with a bound profile. Supply the tick from the same commit and the world transforms of the active supports. Place local Y = 0 at each surface. A support for the palm can use its own origin on the rail. Use `stage="base"` for the incoming fitted pose with feed enabled, `"solved"` for the plugin's solution and `"final"` for the core pose with capture enabled. All stages return world-space joint centres and declared tips. A mismatched tick or unavailable stage raises an error.

Pass these samples to [tools.psy](author/tools.psy) as the `frames` input of `script.run`. Up to 256 observations are accepted per request. A sample has an observation `tick`, an optional `sourceTick`, a named `stage`, a dictionary of world `points`, a map of point names to support names in `contacts`, and `supports` with translation and an optional unit XYZW quaternion. An absent source tick yields a null age. The code does not infer screen presentation age.

```python
from author.animation import observation

frame = observation(
    actor, profile, tick, stage="final", joints=["hip"],
    contacts={"soleL":"floor", "soleR":"floor", "palmL":"rim"},
    supports={"floor":floor, "rim":rail},
)
trace.append(frame)
request = dict(operation="animation.contacts", actor=actor["id"], frames=trace)
report = p.call("script.run", source=tools, input=request, requestKey="rail/contacts")["result"]
```

- `animation.contacts` reports contact intervals, local XZ drift, signed clearance and missing samples. An interval ends on release, change of support or stage, an absent point or a gap in observation ticks. Set `tickStride` when deliberately subsampling regularly.
- `animation.pose` labels world points with their clocks. `animation.trajectory` compares world `desired` and accepted `root` in metres.
- `animation.validate` accepts `required` joint names, `loop`, `expected` and observed `markers`, plus metre limits for `slip`, `penetration`, `spike`, `drift` and `seam`. Defects include the affected channel, space, thresholds and reproducible ticks. Omitting `frames` retains the existing sequence validator.
- For `animation.profile`, supply `run`, `center` and `radius` to read a live `run.profile` aggregate. Alternatively pass the returned aggregate in `snapshot` or use Python's `runtime_cost(snapshot)`. Missing measurements include a reason. Nested costs overlap. Use `profile.measure` on the exported game for renderer and release timings.

Run `python3 -B tests/observer.py "$NEW_FOLDER"` for a private project, two clean controls, seven isolated defects, stale and missing samples, and a translating, rotating deck. In the core-176 check, both implementations agreed on all seven defects and passed both controls. Over 60 live ticks the base pose drifted 112 mm at the feet and reached a peak palm error of 437 mm. The committed pose kept each below 0.001 mm. Those observations refer to skeleton tips. The separate [vertex test](tests/bake.py) measures visible shoe penetration.

### Compare two acoustic processors

The default stays `outer-formants-1`. The opt-in call `speech(path, processor=TRIAL)` from [speech.py](author/speech.py) selects `outer-formants-2-trial`. It normalizes energy locally, combines spectral evidence with short gaps between voiced sections and smooths closures across neighbouring frames. A quiet segment may resemble either a stop or a pause. The trial caps confidence on strong predicted seals. Authored cues and edits remain separate.

[articulation.py](author/articulation.py) measures a prepared asset with `measure_track`, or four uniformly sampled normalized controls with `articulation`. Supply source seconds, not wall-clock time. No annotations are passed to the estimator.

```python
from author.articulation import measure_track
from author.speech import speech, TRIAL

track = speech(path, processor=TRIAL)
landmarks = [
    {"kind":"vowel", "label":"a", "time":0.14},
    {"kind":"closure", "label":"m", "time":0.25},
    {"kind":"vowel", "label":"i", "time":0.38},
]
metrics = measure_track(track, landmarks)
```

Use the same SDK environment as the other trials. Set `VOICE` to a fresh absolute output directory. The two original synthetic generators write PCM locally. The development set excites resonators. The held-out set uses a different harmonic generator and independent transitions. Keep the estimators fixed before evaluating the latter.

```sh
python3 -B tests/transitions.py "$VOICE/development"
python3 -B tests/heldout.py "$VOICE/held"
python3 -B tests/voice_checks.py "$VOICE/development" "$VOICE/held"
for voice in 0 1
do
  python3 -B tests/voice_motion.py "$VOICE/$voice" "$voice" --export
  node tests/voice_motion.mjs "$VOICE/$voice"
  python3 -B tests/voice_film.py "$VOICE/$voice"
done
python3 -B tests/voice_review.py "$VOICE/review.html" "$VOICE/development" "$VOICE/held" "$VOICE/0" "$VOICE/1"
node tests/voice_review.mjs "$VOICE"
```

The film step renders 150 PNG frames plus 120,000 stereo sample frames from the verified replay. A separate `film.encode` produces WebM. Omit the film step on both projects for a stills-only review.

The diagnostic requires a mean lip seal of at least 0.8 at a target and at most 0.2 at both neighbouring vowels. Each window covers three samples at 60 Hz. These thresholds are diagnostic choices. Three development voices passed 7 of 33 targets with the default and 33 of 33 with the trial. On two held-out synthetic voices, the counts were 4 of 24 and 19 of 24. The trial missed five M sounds, with zero leaks across 64 vowels and zero strong closures on ten pauses. The largest single-tick change in any of four channels fell from 1.000 to 0.368.

Two fresh core-176 exports drove identical characters from one source per project. Over 1,076 committed ticks, maximum prepared-to-script vector error was below 0.000016. The 3,136 submitted WebGPU weights in 392 sampled frames agreed with the native controls within 0.000000005. An additional image check measures the interior of the cyan lip outline on the two synthetic heads. This camera-specific diagnostic uses the median gap over nine central pixel columns in 960 × 540 WebGPU captures. The one-pixel closure threshold was chosen for this fixture. Both processors showed a closed mouth at 21 of 24 target centres. Sustained closures across all three samples rose from 19 to 21. Requiring open lips at all six adjacent vowel samples yielded 15 and 18 passes. The trial also lost a sustained M closure on the second voice at 4.77 s. These image counts are distinct from the seal control score.

The two review clips each decoded to 150 frames, with no measured waveform offset. These probes cover original synthetic fixtures only. Evaluation on recorded human voices and human review of timing and expression remain open.

## Reproduce the trials

Use a reviewed plugin workspace checkout with its matching SDK, compiler, Wasm target, Node runtime and browser harness. Set `ENGINE_HOME`, `ENGINE` and `PIN` to that SDK's directory, launcher and SHA-256. Use a fresh output directory for each command. Rebuilding is only necessary when changing the package. The qualification uses new blank projects, original geometry, synthesized audio and explicit SDK calls.

```sh
python3 -B build.py
python3 -B tests/generate.py
python3 -B build.py
node cook/check.mjs --limits
python3 -B cook/installed.py "$AUTHORING_OUTPUT" --limits
python3 -B tests/qualification.py "$OUTPUT" --webgpu
python3 -B tests/evidence.py "$OUTPUT"
```

Select `--groups cases actors speech deck crowd legacy` to choose a subset. Omitting `--webgpu` skips browser, sheet and film checks. The runner verifies the SDK digest before and after the selected groups. CPU and GPU cadence require a separate measurement. Run `python3 -B tests/profile_route.py "$COST_OUTPUT"` for the sealed controls and browser advance timings. Use `python3 -B tests/cost_summary.py "$COST_OUTPUT" > "$OUTPUT/cost-summary.json"` to aggregate native timings, browser advances, sealed release measurements and any missing results. The control scripts are [fleet.psy](tests/fleet.psy), [cohort.psy](tests/cohort.psy) and [palette.psy](tests/palette.psy).

For optional movie delivery, run `python3 -B tests/films.py "$OUTPUT/deck" --webm` before collecting evidence. Use `--mp4` when the SDK reports a local MP4 encoder. Each command uses the public `film.encode` adapter on the existing 24 and 60 fps PNG and PCM masters. It verifies the decoded frame counts, grid comparisons, audio offset and file digests. It does not rerender the take. The review page embeds any successfully verified movies for both frame rates.

Run `python3 -B tests/review.py "$OUTPUT" --cost "$OUTPUT/cost-summary.json"` after a complete browser run and timing capture to build a script-free local review page. Omit `--cost` to review the motion tests alone. Open `$OUTPUT/review.html` for paired live and baked frames, mouth motion traces, skeleton overlays, motion search comparisons and roster coverage. The page embeds original captures and requires no service or network connection. Use `node tests/review.mjs "$OUTPUT"` to exercise all ten pairs, expand the detail tables and seek and play any embedded movies at phone and desktop widths.

The [test inputs](profiles/fixtures.json) identify each original fixture and the recorded intent route. The [moving deck](tests/voyage.py), [rider](tests/shared.py), [body handoff](tests/authority.py), [dialogue](tests/voiceclock.py), [crew](tests/company.py) and [roster](tests/fleet.py) all start from blank projects. The delivery package contains generators and comparisons. Generated games, videos and large browser captures stay in each private output folder.

### Reproduce linked scheduling

```sh
python3 -B tests/attention_pairs.py "$FRESH_OUTPUT"
python3 -B tests/attention_history.py "$FRESH_TURNS"
```

The generated ordinary Visual test attaches five actors, moves a deterministic focus across linked actors, mutes and restores capture, and replays 22 steps after a mid-fade restore. It requires a full-weight marker discrepancy below 4 mm. A second probe keeps 128 pairs out of range and requires zero guest joint sampling on both ranking and intervening ticks. The control runs all actors with the same input. The test records individual transfer gains and distinguishes stale from current observations.

For an authorized private roster, `tests/attention_roster.py` also accepts `--paired --radius 3 --history`. Use `node tests/attention_cost.mjs OUT.json JOB1 JOB2` on matching local roster exports, or add `--browser` to run within the SDK browser. This measures only `Game.advance(1)` over two rounds of 300 paired ticks with 45 warmup ticks per round. The rotation of the first game and reversed order on the second round help separate scheduling noise. Ranking summaries assume twelve-tick intervals beginning at tick one. The harness compares repeated state digests and final gameplay ledgers. Draws and GPU waits are excluded. Use a separate `profile.measure` run for presentation and GPU time. Keep all private input and capture files confined to an authorized workspace.

### Historical qualification

The following checks used core-174 at `5fd0fb4d1d3d7b0c1f010406059d4f1ca47487c1b4469abaa9323c24f23c888d`. The guest was 136,799 bytes at SHA-256 `f2cb446f1d014016ad9cd9fd221a1b31a3d3057f97c35330acb83670254863cc`. The 128 KiB private state stores control history independently of the project component data.

[The coverage route](tests/coverage.py) prepared 1,124 samples across 15 original clips. Eight transitions measured starts, acceleration, stops, turns, reversals, style and mirrored motion. Raw boundary RMS compares eight fitted landmarks at the selection boundary. Drift measures the largest horizontal travel through up to 12 subsequent uninterrupted contact samples, before applying a contact lock. The table averages available observations across transitions. A missed contact means a previous support is absent at selection.

| Selector | Boundary RMS | Raw contact drift | Missed contacts | Mean candidates | Index bytes |
| --- | ---: | ---: | ---: | ---: | ---: |
| Core graph | 110.0 mm | 125.0 mm | 1 | 5.25 | 364 |
| Core matcher | 99.3 mm | 84.7 mm | 1 | 317 | 207,082 |
| Plugin, ungated | 74.1 mm | 59.8 mm | 0 | 61.125 | 328,220 |
| Plugin, style and action | 63.8 mm | 84.2 mm | 1 | 50.25 | 328,220 |

The filtered right turn selected `clockwise` at frame 11, preserving both the required action and the existing support. Of 48 evaluated candidates its cost was 0.9455, including 0.6693 for heading and 0.2700 for switching. The next candidate at frame 10 scored 0.9490. Restricting the search improved mean transition error on this route and increased raw foot drift relative to the ungated search. The index includes padding and page references. These figures apply to the generated clips.

Native `models.match` timed the graph and core matcher at means of 0.29 and 22.47 microseconds. The independent [V8 query harness](tests/query-cost.mjs) reproduced all eight guest choices at a median 9.25 microseconds per warm standalone query. This excludes engine scheduling, Wasmi metering and full gameplay transfer. The measured isolated `plugin.run` batch cost including process startup and JSON transfer was 34.69 milliseconds per actor for the filtered route. These timings cover different operations and cannot establish a relative runtime speedup.

### Measured fixture coverage

| Fixture | Result | Evidence from the test project |
| --- | --- | --- |
| Motion coverage | Passed numerical route | `cases/selection/coverage.json` compares all four selections. The unavailable action probe reached the declared fallback. |
| Deck and rail | Passed | Across Standard and Compact, the largest measured held-tip error was 0.0003 mm. Sole penetration from sampled skinned vertices stayed below 0.001 mm. An intentionally unreachable goal reported a finite 2.29 m residual and its limiting joint. |
| Adaptive movement | Passed | The controller climbed steps, retained slope support through every sampled step on a 0.17 radian grade, turned 1.572 radians in place and stopped over 1.2 m before a blocked marker. |
| Rig diversity | Passed numerical probes | Four original profiles held 2, 4, 4 and 6 contacts. A separate 48-joint probe used 12 contacts, exercised finger controls and reset a spring chain. The [retarget check](tests/retarget.py) previewed a renamed wrist, rejected an unsupported mapping and measured a 0.182 mm peak error across seven samples after cooking. Only the guide and mount have full visual fixtures. |
| Shared movement | Passed numerical probes | Maximum measured rider pelvis to seat separation was 8 mm across 52 locked ticks. The [two-person carry](tests/carry.py) measured both skinned wrists against a moving crate over 104 contact samples. The worst tip error was under 0.001 mm. Both interruption routes cleared all participants. |
| Physical animation | Passed visible pose checks | Sixteen bodies drove a full skinned rig. Three joints blended independently first. The two clear recoveries selected different clips. The beam prevented recovery. With soft torques alone the physical bodies exceeded the cone by 1.025 radians. Adding the paired stops kept all 15 joints within 90.03% of their limits across 69 committed samples per route. The projected visible pose stayed within 0.001 radians of its limit or inside it. |
| Dialogue | Passed synthetic source checks | All 120 source-timed mouth cues were observed. Paused seek, fractional rate, stop, loop and restore matched the playback cursor. The signal-only activity centre differed by a mean 0.5 tick across 53 marked vowel windows. This is a source-filter robot voice. Human speech quality remains unreviewed. |
| Diagnostics | Passed | Seven inserted faults were detected. A clean loop and a moving support remained clean. |
| Bake and replay | Passed | On 20 matched browser captures the largest joint difference was below 0.001 mm and all twelve morph weights matched exactly. The standalone 30-second clip delivered all 120 markers at the expected PCM sample. The two 1.5 s films rendered 36 and 90 frames with identical state and event hashes, 72,000 audio sample frames and no clipping. |
| Scale and isolation | Partial | Sixteen full rigs each performed a motion search, animated their face, held three contacts and wrote 15 controls. The 200-guard, 40-mount ordinary model route passed 24 browser comparisons and network repair after a 125 mm error. Grant refusal, a stale pin, fuel rollback and restoration matched expectations. The dedicated Four Banners renderer requires a separate integration test. |

### Release timing failed on the 240-character control

All scenes in this table use 200 articulated guards and 40 mounts in an ordinary game project. Each generated character retains its own clip clock and marker history. The first two controls hold positions still. The next four use the same movement requests. The active route queries 16 matching actors and 224 followers. The cohort variant reads 16 leaders once per tick and distributes phase offsets. The palette variants use two selectors and 14 phase followers for compatible groups. The kinematic variant also moves actors through body velocities and rounds presentation rates to 1/120. This approximation can accumulate phase error. Independent interaction participants should use their own controls.

The first timing column measures simulation alone across 60 warm four-tick windows, in milliseconds per tick. The other columns use separate sealed Standard `profile.measure` runs of eight seconds each. A dash indicates a measurement was unavailable. These samples ran on a shared development machine. Scheduling noise and the different workloads preclude a speedup guarantee.

| Control | Advance median | Frames | Frame p95 | Simulation | Script VM | GPU |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Stationary, package removed | 6.63 | 464 | 24.74 | 9.40 | 8.34 | 8.06 |
| Stationary, extension systems active | 15.65 | 24 | 416.67 | 45.57 | 17.98 | — |
| Active, all 240 queried | 23.88 | 20 | 625.12 | 55.60 | 28.71 | — |
| Cohort, 16 selectors | 17.95 | — | — | — | — | — |
| Shared phase palette | 19.70 | 224 | 67.01 | 18.39 | 13.05 | 9.31 |
| Kinematic shared palette | 12.85 | 93 | 125.21 | 18.44 | 13.90 | 15.01 |

Compact measured frame p95 of 199.86 ms for the palette and 150.27 ms for the kinematic palette. No measured run met the complete release budgets. Standard requires 18 ms frame p95, 3 ms simulation, 0.75 ms script VM and 12 ms GPU. The stationary package-free script returns only the tick, yet native instrumentation counted 183,744 input bytes per invocation. Script input transport and extension scheduling both warrant independent measurements. The [advance harness](tests/cost.mjs) also checks all six replay digests. The [cost collector](tests/cost_summary.py) rejects mixed build IDs.

### Original Four Banners qualification on core-176

The original controller route is separate from the blank-project animation fixtures. Its input and media require access to the licensed project and remain outside the package. The package supplies generators for all other tests. The command below expects a private, read-only source and its reviewed inventory, listing relative paths and file digests under `inventory` plus the SHA-256 of that sorted compact JSON object under `sha256`. It copies only verified inputs into a fresh isolated project and writes all captures there.

```sh
python3 -B tests/roster.py --project "$PRIVATE_GAME" --manifest "$PRIVATE_INVENTORY" --out "$PRIVATE_RUN" --webgpu
python3 -B tests/roster_metrics.py "$PRIVATE_RUN" --measure standard compact
python3 -B tests/evidence.py "$OUTPUT" --roster "$PRIVATE_RUN/numerical.json"
```

The SDK digest was `82f26807d63ca84b9a37df9b8bbb289c7a1cb5a16607a40d09d206181e7d4aaf`. The 141,116-byte guest had SHA-256 `5c439b9e0446dbba55191d1e0c7f2f3f13ce179c1416b17b259bedea21a672a4`. All 200 people and 40 mounts used their actual controller poses. The script selected each head's parent joint by its authenticated hierarchy. Requests refreshed at cadences of 1, 2 and 5 ticks, each on 80 subjects. All markers moved by tick 8. Maximum measured displacement from the incoming pose was 39.85 mm.

Across 20 Standard and Compact views, 4,800 final head positions agreed exactly with the native simulation. The maximum measured seat gap was 0.004 mm. Three presentation tiers were exercised. Tick 35 was rendered close and wide. Replaying to 70 from tick 8 or 34 preserved the digest. An intentional replica offset at 18 was repaired by 36. A stale mesh and an exhausted post-physics budget each left the original tick, digest and ownership intact. Removing the package and clearing the asset pins restored the original roster and gameplay digest at tick 12.

The numerical pose, replay and isolation checks passed. Release timing failed. With all 240 marker records enabled, the diagnostic runs measured median advances of 28.90 and 28.50 ms per tick. Sixty timestamped submissions per profile had GPU medians of 13.86 and 6.00 ms. Separate eight-second sealed release measurements omitted GPU diagnostic readbacks and retained the same guest marker observations. They presented 15 Standard and 21 Compact frames, with frame p95 of 657.80 and 491.69 ms respectively. Sealed GPU timing was unavailable. These are single runs under shared machine load.

[roster_cost.py](tests/roster_cost.py) can compare the original controller (`core`), asset bindings alone (`pinned`), 16 selected subjects (`focus`), 240 controls (`all`) and all controls with marker observations (`instrumented`). Pass a new output directory, `--project`, `--manifest` and `--measure standard compact`. Every variant keeps the entire roster. Each fresh output and any derived media must stay private.

### Scheduled gaze qualification

Use a completed unrestricted run as the comparison. Keep both inventory and SDK fixed. The following steps add only numerical measurements to the local report.

```sh
python3 -B tests/attention_roster.py --project "$PRIVATE_GAME" --manifest "$PRIVATE_INVENTORY" --control "$PRIVATE_RUN" --out "$SCHEDULED_RUN" --webgpu
python3 -B tests/evidence.py "$OUTPUT" --roster "$PRIVATE_RUN/numerical.json" --scheduled "$SCHEDULED_RUN/numerical.json"
python3 -B tests/review.py "$OUTPUT"
```

The collector checks the unrestricted and scheduled guest hashes independently. A report can use an earlier unrestricted baseline only when its hash matches the scheduler's explicit reference. The page identifies both guests. If the runs use the same guest, the same digest appears twice. The generated twelve-person transfer check also covers five-tick complementary activation weights and snapshot replay.

The optional scheduler was added after the preceding measurements. The scheduled guest is 145,206 bytes at SHA-256 `d8b78d79cd816d0ceac85048ecf4fe2e6a455f7647a9888281e63bc5e5c04405`. On the same core-176 SDK, a 12-slot plan reserved a rider and mount, focused on the moving rider, and selected 14 different actors across eight sampled ticks. Its 84 full-weight head markers had a median error of zero and a maximum error of 0.340 mm relative to the unrestricted reference. The two reserved actors matched exactly. The 240 submitted markers agreed with the expected core or controlled pose on 20 browser views. A restore at tick 8 reproduced tick 70. This functional comparison does not establish a release frame rate for scheduled play.

The scheduled guest also passed all six functional groups on the same pin. The contact, selection, retargeting, shared movement and speech checks ran alongside the new transfer test. On that twelve-person route, reducing steady controls to three kept the reserved actor exact and bounded the error across 41 full-weight marker comparisons to 0.031 mm. A five-tick transfer briefly raised the control count to four. Restoring tick 18 reproduced tick 57. The original 240-character generated scene passed all 24 matched browser captures. Removing the package restored the earlier clip and runtime hashes.

The moving-deck route reproduced the shot at both frame rates. Across 20 matched live and baked captures, the largest joint error was 0.000180 mm and every measured facial weight matched. The two WebM deliveries decoded to 36 and 90 frames with 72,000 stereo sample frames each. The public adapter measured zero peak waveform offset and a minimum correlation above 0.9999. These short movies use the original synthetic voice. The separate 30-second dialogue proof delivered 120 live and 120 baked events with zero baked sample error.

Before scheduling, disabling marker observations for all 240 controls yielded 28 Standard frames and 21 Compact frames in eight seconds. A fixed 16-actor selection produced 302 and 288. The unmodified game produced 428 and 292. Only the unmodified Compact run passed all release budgets. These are separate, noisy controls and all retain 200 people and 40 mounts. Run `tests/roster_cost.py --summary` on a completed set to collect frame, simulation and GPU metrics without copying private media.

Human review of gesture timing, expression and natural motion is pending. The generated fixtures do not substitute for that review.
