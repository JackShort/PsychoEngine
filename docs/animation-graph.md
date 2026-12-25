# Animation graphs

An animation graph is an authored state machine that chooses and blends a character's clips from gameplay parameters. It lives in the project under `play.animation.graphs`, next to the game's other authored data. An actor binds a graph by name. The fixed 60 Hz simulation then owns every clock, transition and crossfade, and stores the whole cursor in the actor's state. A seek, a restored snapshot and a replay all reproduce it exactly.

Each tick the simulation resolves the graph to a short list of weighted clip samples (or a single destination sample plus cut-boundary metadata for `inertialize` transitions). The headless evaluator and the WebGPU player evaluate that state and need no graph definition. Layers, morphs, corrective facial expressions, look targets, two-bone IK, multi-effector FBIK, post-pose rig constraints, plugin joint writes and active/partial-body ragdolls apply on top in deterministic order.

## Author a state machine

A graph works with any model that has the clips it names. Inspect the clip names first with `models.inspect` and `table:"clips"`. This `scene.patch` adds a graph called `hero` to a project that already has `game.play`.

```json
[
  {"op":"animation.set","id":"hero","value":{
    "parameters":{
      "speed":{"type":"float"},
      "grounded":{"type":"bool","default":true},
      "jump":{"type":"trigger"}
    },
    "entry":"idle",
    "states":{
      "idle":{"clip":"idle"},
      "walk":{"clip":"walk"},
      "jump":{"clip":"jump","looping":false}
    },
    "transitions":[
      {"from":"*","to":"jump","when":[{"parameter":"jump"},{"parameter":"grounded"}],"blend":0.1},
      {"from":"jump","to":"idle","exit":1,"blend":0.2},
      {"from":"idle","to":"walk","when":[{"parameter":"speed","op":">","value":0.1}],"blend":0.2},
      {"from":"walk","to":"idle","when":[{"parameter":"speed","op":"<=","value":0.1}],"blend":0.2}
    ]
  }}
]
```

`animation.set` creates or replaces one graph and `animation.remove` deletes it. Both are ordinary staged edits with `base`, `dryRun` and revision history. An invalid graph leaves the stored one unchanged, and the error names the state or transition at fault. `game.set` on `play.animation` replaces the whole library.

`animation.inspect` lists stored graphs, or checks an inline `value` without storing it. Add `model` to verify a graph against one model's clips.

```js
const report = await call("animation.inspect", {revision:ctx.revision, id:"hero", model:"walker"})
if (report.verdict !== "ok") throw new Error("Missing clips: " + report.graphs[0].missing.join(", "))
return report.graphs[0].states.map(s => [s.state, s.clip, s.seconds, s.to])
```

| Graph field | Meaning |
|---|---|
| `parameters` | Up to 512 named inputs. `float` takes a number within ±1e6 and an optional `default`. `bool` takes true or false. `trigger` is a bool that a transition consumes. |
| `entry` | The state a newly bound actor starts in. |
| `states` | 1 to 512 states by name. Each plays one `clip` or one `blend`. `speed` from 0 to 32 scales playback, default 1. `speedParameter` names a float that multiplies it every tick. `looping` defaults to true. A finite state holds its last frame. |
| `blends` | Up to 512 named [blend trees](#blend-trees) that states can play. |
| `events` | Extra [markers](#animation-events) by clip name, as arrays of `{name, time}` in clip seconds. |
| `transitions` | Up to 4,096, in priority order. |

| Transition field | Meaning and default |
|---|---|
| `from`, `to` | State names. `from:"*"` applies in every state except `to`. |
| `when` | Up to eight conditions, all of which must hold. A float needs `op` (`>`, `>=`, `<`, `<=`, `==`, `!=`) and a number. A bool compares with `value`, default true. A trigger takes only its name. |
| `exit` | Earliest progress of the source state, counted in plays of its clip. A finite state reaches 1 on its last frame. A looping state keeps counting, so 2.5 means half way through the third loop. Omit it to leave at any time. |
| `blend` | Crossfade or inertialization decay duration in seconds, 0 to 60, default 0. In `blend` mode the source keeps playing while it fades out. |
| `mode` | `blend` (two-pose crossfade, the default) or `inertialize` (single-pose velocity-preserving C² quintic decay after the cut without double clip evaluation). |
| `curve` | `smooth` (smoothstep, the default) or `linear` (used by `blend` mode). |
| `offset` | Where the destination starts, as a share of one play from 0 to 1. Default 0. |

A transition needs at least one condition or an exit time. The first listed transition that qualifies is taken, and at most one is taken per tick.

## Drive it from gameplay

Use a `Driver` or `Body` with a direct top-level model `Visual`. Send `animation.graph` with the graph `id` once, then only what changes. The request persists like any other animation control.

```js
function step(f) {
  const hero = f.actors.hero
  const graph = hero.animation ? hero.animation.graph : null
  const speed = f.input.move ? 1.2 : 0
  const request = {id:"hero", set:{speed, grounded:!!hero.grounded}, fire:f.pressed.jump ? ["jump"] : []}
  const landed = graph && graph.state === "idle" && graph.since === f.tick - 1
  return {
    state:{landings:(f.state.landings || 0) + (landed ? 1 : 0)},
    actors:{hero:{animation:{graph:request}}}
  }
}
return {step}
```

| Request field | Meaning |
|---|---|
| `id` | Graph to bind. The same name keeps the running cursor. A different name starts that graph at its entry state. Required on the first request. |
| `set` | Parameter values that stay until replaced. Setting a trigger to false withdraws it. |
| `fire` | Trigger names to set. A trigger stays set until a transition that tests it is taken. |
| `enter` | A state name, or `{state, blend, offset, mode}`, to enter on this tick regardless of transitions. Skipped clip time produces no root motion. |
| `reset` | Start again at the entry state with default parameters. |
| `enabled` | `false` releases the graph. The actor keeps its last clip and clock. |

A graph and `animation.locomotion` both own the base pose, so one actor can use only one of them. Clear the other first. While a graph is bound, the actor's own `clip` and `seconds` follow the destination state every tick, and the Visual's `speed` and `looping` are ignored in favour of the state's. An unknown graph, parameter or state, a value of the wrong type, or a model without a named clip fails the tick with the actor's ID and commits nothing.

Gameplay reads the cursor back as `f.actors.<id>.animation.graph` on the next tick.

| Reported field | Meaning |
|---|---|
| `state`, `since`, `serial` | Current state, the tick it was entered on, and a counter of state entries. |
| `clock`, `cycles`, `ended` | Seconds into the current play, completed loops, and whether a finite state has reached its last frame. A blend state reports `clock` as the share of one play, from 0 to 1. |
| `params` | Every declared parameter with its current value. |
| `fades` | Source states that are still fading out, oldest first, with `elapsed` and `duration` in seconds. Empty during an `inertialize` transition. |
| `inertialize` | Active single-pose inertialization cut record (`serial`, `elapsed`, `duration`, `from`, `to`, optional chained `prior`), when `mode:"inertialize"` is decaying. |
| `samples` | The resolved clips: `clip`, `seconds`, `weight`, `looping`, the clip time covered this tick as `step`, and a stable `key`. Weights sum to 1. |
| `events` | [Markers](#animation-events) passed during the last tick. |
| `root` | Model-space root displacement of the last tick. |

The existing actor fields keep working. `clip`, `clipTime`, `clipDuration` and `clipEnded` describe the destination state. `rootDelta` is the weighted sum over every sample in world axes, ready for the [character sweep](physics.md). `markers` lists the names of the events fired.

## Blend trees

A state can play a blend tree in place of a single clip. The tree weights its clips by one or two float parameters, so a gait can follow the character's speed without a transition per pace. Declare trees under `blends` and reference one with `blend` on a state.

```json
{"op":"animation.set","id":"mover","value":{
  "parameters":{"speed":{"type":"float"},"x":{"type":"float"},"z":{"type":"float"},"aim":{"type":"bool"}},
  "entry":"travel",
  "states":{"travel":{"blend":"gait"},"aim":{"blend":"strafe"}},
  "blends":{
    "gait":{"kind":"1d","parameter":"speed","children":[
      {"clip":"idle","at":0},{"clip":"walk","at":1.2},{"clip":"run","at":3.1}]},
    "strafe":{"kind":"2d","parameters":["x","z"],"children":[
      {"clip":"idle","at":[0,0]},
      {"clip":"forward","at":[0,1.2]},{"clip":"back","at":[0,-1]},
      {"clip":"left","at":[-1,0]},{"clip":"right","at":[1,0]}]}
  },
  "transitions":[
    {"from":"travel","to":"aim","when":[{"parameter":"aim"}],"blend":0.2},
    {"from":"aim","to":"travel","when":[{"parameter":"aim","value":false}],"blend":0.2}
  ]
}}
```

| Kind | Fields | Weights |
|---|---|---|
| `1d` | `parameter` and 1 to 128 `children` of `{clip, at}` in ascending order of `at`. | Linear between the two neighbouring children. A value outside the range plays the first or last child alone. |
| `2d` | `parameters` as two names and 1 to 128 `children` of `{clip, at:[x,y]}` at distinct positions. | Gradient bands. A child's share falls off linearly toward every other child and its smallest share wins, then shares are normalized. A child plays alone at its own position. The result is continuous for any placement and uses no trigonometry. |

Put `at` in the units gameplay measures, such as metres per second, and send that measurement as the parameter. Weights always lie in 0 to 1 and sum to 1.

The children of a tree stay in phase. The state clock counts plays instead of seconds. One play lasts the weighted mean of the children's lengths, and each child shows the same share of its own clip. A 1 second walk and a 0.5 second run at equal weight complete one stride together every 0.75 seconds. Changing a parameter changes the shares and the rate on that tick and never the phase. Author clips of one tree with the same foot leading at time zero.

`looping`, `speed`, `exit` and `offset` treat the tree as one clip. A fading tree keeps following its parameters under the fade weight. A child with no share is not sampled. Each child's root motion contributes by its share, so `rootDelta` follows the blended stride. The actor's `clip` reports the child with the largest share, and the first of equals.

## Animation events

An event is a named marker on a clip. It fires into the simulation on the tick whose clock interval contains it. Markers come from two places and are treated alike:

- `settings.markers` when a model is imported or prepared, as described under [cues and displacement](models.md#cues-and-displacement). These travel with the model.
- `events` on the graph, keyed by clip name. Use this for markers that belong to one character's logic, or on models you cannot re-import.

```json
"events":{
  "walk":[{"name":"footL","time":0.25},{"name":"footR","time":0.75}],
  "attack":[{"name":"hit","time":0.3}]
}
```

A graph event must name a clip that some state plays. A time past the end of the clip is rejected when the graph first binds to a model. Each clip takes up to 512 graph events.

Gameplay receives events on the next tick in two forms. `f.actors.<id>.markers` lists the names, exactly as for a plain clip, and SDK modules that read `Animation` get the same list. `f.actors.<id>.animation.graph.events` adds one row per event:

| Field | Meaning |
|---|---|
| `name`, `clip`, `state` | The marker, its clip and the state that played it. |
| `time` | The marker's time on its clip in seconds. |
| `at` | Position inside the tick, above 0 and up to 1. The marker passed at `tick − 1 + at` ticks, which places a sound or an impact between two simulation steps. |
| `weight` | The clip's share of the pose at the end of the tick. |

```js
function step(f) {
  const hero = f.actors.hero
  const events = hero.animation && hero.animation.graph ? hero.animation.graph.events || [] : []
  const sounds = events
    .filter(e => (e.name === "footL" || e.name === "footR") && e.weight > 0.3)
    .map(e => ({cue:"step", at:hero.translation}))
  const hits = (f.state.hits || 0) + hero.markers.filter(n => n === "hit").length
  return {state:{hits}, sounds, actors:{hero:{animation:{graph:{id:"hero"}}}}}
}
return {step}
```

Timing is exact and never duplicated.

- Intervals are half open in playback direction. A marker on a tick boundary fires on the tick that reaches it, with `at` equal to 1, and not again on the next. A marker at 0.25 s on a clip that starts on tick 1 fires on tick 16.
- A marker on the loop seam fires once per loop. A marker at time 0 also fires on entering the state.
- A fast clip that passes a marker several times in one tick reports every pass, earliest first. One actor reports at most 512 events per tick.
- A finished clip holds its last frame and does not repeat its end marker. A stopped clock fires nothing.

Under blending the rule is that only clips the character is committed to can fire.

- The current state fires. A source that is fading out keeps animating but never fires, like the outgoing clip of a plain crossfade. Put an exit time after any marker that must fire before a state is left.
- On the tick a transition is taken, the state that played through the tick still reports what it passed, and the state entered reports a marker that sits exactly on its starting time.
- `enter`, a transition `offset` and `reset` jump the clock. Markers in the skipped range do not fire. A marker exactly on the entry point does.
- In a blend tree the child with the largest share fires, and the first of equals. Set `"events":"all"` on the tree to report every child with a share, each with its `weight`, or `"none"` to silence the tree. With the default, a stride of walk and run markers is reported once per step and not once per clip. When the largest share passes from one child to another between their two marker times, that marker can fire from both or from neither. Use `all` and filter by weight where that matters.

Events are part of the saved cursor for one tick. A seek or a restored snapshot replays them on the same ticks with the same `at`. Freezing animation holds the cursor, and gameplay sees each event only on the tick after it fired.

## Ragdoll blending

A ragdoll is a physics pose blended over the animated one. This engine splits it in two. Physics simulates bodies and constraints and reports where each bone is. The animation side, described here, blends those bones in, holds them when the simulation lets go, and blends back out through a get-up state of the graph. The animation side is tested with synthetic poses. A physics ragdoll listed under `game.play.physics.ragdolls` feeds it through [this contract](#what-physics-provides), as [the physics guide](physics.md#switch-an-animated-character-into-its-ragdoll) describes. Gameplay can also supply the bones itself.

A physics pose is a list of bones in world space.

```json
{"node":"hips","rotation":[-0.7071068,0,0,0.7071068],"translation":[4.2,0.2,1.0]}
```

| Field | Meaning |
|---|---|
| `node` | A rig node by unique name, or `#index`. |
| `rotation` | World rotation of the node's frame as a unit XYZW quaternion. |
| `translation` | Optional world position of the node's origin in metres. Without it the bone keeps its animated offset from its parent, which preserves bone lengths. Give it for the root bone at least. |

A pose takes up to 128 bones and names each node once. Bones that are not listed keep their animated pose relative to their parent, so supplying one arm makes a partial ragdoll.

Gameplay controls the blend under `animation.ragdoll`.

| Field | Meaning |
|---|---|
| `active` | `true` starts the ragdoll, or keeps it going. `false` lets go and starts the recovery. Omit to arm `impactTrigger` / `drive` / `weights` without entering physics yet. |
| `bones` | This tick's pose, when gameplay supplies it. Ignored during the recovery. |
| `blendIn` | Seconds to ease from the animated pose into the physics pose, 0 to 10. The default 0 switches at once, which suits a hit. |
| `blendOut` | Seconds to ease back to animation after letting go, 0 to 10. The default is 0.4. |
| `drive` | Optional powered-ragdoll motor spring profile `{frequency, dampingRatio, maxAcceleration?, regions?, bones?}` (or `null` to return to limp). Pulls simulated ragdoll joints dynamically toward the animated pose. |
| `weights` | Optional per-bone / per-region physics blend weights `{default, regions?, bones?}` in `0..=1`, multiplied by the ragdoll's overall `weight` for partial-body hit reactions or limp limbs while other regions stay animated. |
| `impactTrigger` | Optional deterministic contact impulse trigger `{impulse, regions?, bones?, blendIn?, drive?, weights?, impulseScale?}` (or `null` to disarm). Automatically enters ragdoll with inherited bone velocities and emits a `ragdoll.impact` event when an accepted contact impulse exceeds `impulse` N·s. |
| `getUp` | With `active:false`. Chooses the state to recover through. |
| `enabled` | `false` drops the ragdoll with no blend. |

`getUp` reads how the body lies from one supplied bone.

| Field | Meaning |
|---|---|
| `node` | The reference bone, usually the pelvis. It must be in the pose. |
| `axis` | The bone's local axis that points out of the chest. The default is `[0,0,1]`. |
| `spine` | The bone's local axis toward the head. The default is `[0,1,0]`. |
| `up`, `down` | Graph states to enter when the chest faces the sky or the ground. Either can be left out. |

On the tick gameplay lets go, the last physics pose is frozen, the graph enters the chosen state at its start with no fade, and the frozen pose eases out over `blendOut`. The get-up clip therefore plays from its first frame underneath the blend, and the graph's own transitions carry on from there, for example with an exit time back to `idle`.

```json
"states":{"rise":{"clip":"getUpBack","looping":false},"roll":{"clip":"getUpFront","looping":false}},
"transitions":[
  {"from":"rise","to":"idle","exit":1,"blend":0.2},
  {"from":"roll","to":"idle","exit":1,"blend":0.2}
]
```

Gameplay reads the blend in `f.actors.<id>.animation.ragdoll`. The bones themselves stay out of the frame.

| Field | Meaning |
|---|---|
| `phase` | `armed` when waiting for an `impactTrigger`, `simulated` while physics drives the bones, `recovering` after letting go. |
| `weight` | Share of the physics pose, 0 to 1. |
| `elapsed`, `blendIn`, `blendOut` | Seconds in the current phase and the two blend times. |
| `drive`, `weights`, `impactTrigger` | Active motor drive profile, per-region/per-bone blend weights, and armed impact trigger, if configured. |
| `lastImpact` | Deterministic record `{tick, other, impulse, region?, node?, point, normal}` of the contact that triggered the ragdoll. |
| `recovery` | After letting go: `faceUp`, the `state` entered, the reference bone's world `position`, and `heading`, the world XZ direction from hips to head. |

The ragdoll leaves the actor's state on the tick after its weight reaches zero.

```js
function step(f) {
  const hero = f.actors.hero
  const ragdoll = hero.animation ? hero.animation.ragdoll : null
  const animation = {graph:{id:"hero"}}
  const down = f.state.down || 0
  if (f.state.hit) animation.ragdoll = {active:true}
  if (ragdoll && ragdoll.phase === "simulated" && down > 90)
    animation.ragdoll = {active:false, blendOut:0.5, getUp:{node:"hips", up:"rise", down:"roll"}}
  // Stand the actor where the body came to rest before the clip moves it.
  const rest = ragdoll && ragdoll.recovery ? ragdoll.recovery.position : null
  const translation = rest ? [rest[0], 0, rest[2]] : hero.translation
  return {state:{down:ragdoll ? down + 1 : 0}, actors:{hero:{translation, animation}}}
}
return {step}
```

Three rules keep the result predictable.

- The physics pose applies last, after layers, look targets, IK and joint writes. At full weight a supplied bone sits where physics put it. The blend is a shortest-arc rotation and a straight line for position, in the frame of the bone's final parent.
- Bones are in world space, so moving the actor does not move a simulated or frozen body. Move the actor to `recovery.position` on the tick after letting go, and turn it by `heading` if the get-up clips need a direction. Keep the actor near the body while it is simulated, because bounds, shadows and cameras follow the actor.
- The graph keeps running under a ragdoll. Its clocks, transitions, events and `rootDelta` continue. Enter a quiet state when the ragdoll starts, or ignore `rootDelta` while `phase` is `simulated`.

The supplied pose is part of the actor's saved state. A seek, a restored snapshot and a replay reproduce the blend without rerunning physics, and freezing animation holds the blend where it is. Between two ticks the renderer moves each bone and the weight along the path from the previous tick.

### What physics provides

The hookup is one trait and one call. Both live in `crates/world/src/visual/ragdoll.rs`, which has no dependency on the physics module.

```rust
pub trait PoseSource {
    /// Write this tick's bones for `actor` into `out` and return true.
    /// Return false to leave the actor's last supplied pose in place.
    fn bones(&self, actor: &str, out: &mut Vec<Bone>) -> bool;
}
pub fn supply(poses: &mut BTreeMap<String, Presentation>, source: &dyn PoseSource, locks: &Locks) -> Result<usize>;
pub fn capture(rig: &Rig, pose: &Pose, model: Mat4, nodes: impl IntoIterator<Item = &str>, out: &mut Vec<Bone>) -> usize;
```

The physics side has to do five things.

1. Implement `PoseSource` for its ragdoll set. For each simulated bone report the rig node, the world rotation of the node's frame and the world position of the node's origin. A body's frame is rarely the node's frame, so multiply by the fixed body-to-node offset recorded when the bodies were created. The position is the node origin, not the centre of mass. Report the root bone with a position. The others may omit it to keep bone lengths exact under joint drift. Rotations must be unit quaternions within 1 percent, positions within ±100000, at most 128 bones, each node once. Return `false` for an actor with no bodies.
2. Call `supply(&mut game.poses, &source, &locks)?` once per tick in `script_tick` in `crates/world/src/arcade.rs`, after `step_bodies` and before `stage.timelines.locomote`. It writes only to actors whose ragdoll is in the `simulated` phase and are not frozen. An error names the actor and leaves its stored pose alone.
3. Create the bodies when `animation.ragdoll.active` turns true, from the animated pose. `capture` converts an evaluated `Pose` and the actor's model matrix to the same world-space bones, so the first physics pose equals the animated one. Two captures one tick apart give starting velocities. The simulation host already evaluates final poses in `crates/world/src/visual/bones.rs`.
4. Remove or disable the bodies when the ragdoll's `phase` becomes `recovering` or the ragdoll is gone. The animation side holds the last pose by itself.
5. Keep the bones a deterministic result of the physics step. They are stored in state and hashed with it.

`physics::ragdoll::Link` and `physics::ragdoll::Bones` implement this for ragdolls listed in `game.play.physics.ragdolls`. For step 3 the simulation evaluates the actor's model through its pose binding (`plugin.animation.bind`) on the tick the ragdoll starts and on the tick before, so the bodies start on the animated bones with their velocities. A model without a binding starts the bodies from the skeleton's rest pose.

Model scale must be uniform, and bone scale is never driven. Entity-level ragdoll defaults can also be authored directly on the scene entity under `components.Ragdoll` (with `drive`, `weights`, `impactTrigger`, `blendIn` and `blendOut`) as described in [the physics guide](physics.md#active-powered-ragdolls-partial-body-blending-and-impact-triggers).

## Inertialization transitions

Setting `mode:"inertialize"` on a graph transition or `enter` request, `transitionMode:"inertialize"` on `animation.locomotion` (motion matching), or `fadeMode:"inertialize"` on plain clip changes replaces two-pose crossfading with velocity-preserving C² quintic inertialization. A plain clip change can set `seconds` in the same tick, and the blend then leads to that time in the new clip.

At the cut tick the simulation records the outgoing and incoming cut-boundary clip descriptors (`serial`, `elapsed`, `duration`, `from`, `to`, and up to two chained `prior` cuts for rapid interruptions). After the cut, only the destination clip evaluates each frame. The evaluator computes the initial local translation, rotation (via portable `glam` log/exp axis-angle maps), scale and morph offsets plus velocities once per cut boundary, caches them keyed by the cut signature, and decays them smoothly to zero over `duration` with zero overshoot on approach. Because the cut boundary and elapsed time live in serializable actor state, seeking, restoring snapshots and native vs WebAssembly runs produce bit-identical poses.

## Multi-effector full-body IK (`animation.fbik`)

`animation.fbik` runs a deterministic damped FABRIK/CCD full-body solver after two-bone `ik`, supporting up to 128 effectors and 1,024 bone angular limits with pelvis shift and twist so multi-limb goals (two-handed weapon/prop grips, planted feet, torso reach) stay cohesive without limb-to-torso popping.

```json
{
  "fbik": {
    "root": "hips",
    "iterations": 10,
    "damping": 0.65,
    "pelvisShift": 0.35,
    "pelvisTwist": 0.45,
    "effectors": [
      {"node":"hand_l","chainRoot":"hips","target":[-0.3,1.4,0.5],"pole":[-0.4,1.2,-0.3],"weight":1},
      {"node":"hand_r","chainRoot":"hips","target":[0.3,1.4,0.5],"pole":[0.4,1.2,-0.3],"weight":1}
    ],
    "limits": [
      {"node":"spine","swing":0.5,"twistAxis":[0,1,0],"twist":[-0.4,0.4],"stiffness":0.3},
      {"node":"elbow_l","hingeAxis":[0,1,0],"hinge":[-0.05,2.2]}
    ]
  }
}
```

Pass `{"fbik":{"enabled":false}}` to clear it. `iterations` ranges `1..=32`, `damping` `0.05..=1`, `pelvisShift` `0..=2` m, `pelvisTwist` `0..=π/2` rad, `weight` `0..=1`, and each effector accepts optional `chainRoot`, `rotation` (unit XYZW), `rotationWeight`, `pole`, `pull` and `priority` (`0..=10`).

## Post-pose rig constraints (`animation.constraints`)

`animation.constraints` is an ordered, flat stack of up to 32 deterministic post-pose rig constraints evaluated right after `fbik` (and before post-IK plugin writes and ragdoll blending):

| `type` | Fields | Behaviour |
|---|---|---|
| `aim` | `node`, `target` (`[x,y,z]` or `{node, offset?}`), `axis`, `upAxis?`, `worldUp?`, `limit`, `weight` | Swings `node`'s local `axis` toward `target` with optional up-axis twist stabilization. |
| `parentSpace` | `node`, `parent` (rig node or `"@world"`), `offsetTranslation`, `offsetRotation`, `translate`, `rotate`, `scale`, `weight` | Dynamically reparents `node` into another node's frame (or world space) without modifying rig hierarchy. |
| `twist` | `node`, `source`, `axis`, `factor` (`-2..=2`), `additive`, `weight` | Extracts twist about `axis` from `source`'s delta relative to rest and distributes a fraction onto `node` (forearm/upperarm twist bones). |
| `copyTransform` | `node`, `source`, `space` (`local` or `model`), `translate`, `rotate`, `scale`, `additive`, `weight` | Copies or adds `source`'s transform to `node` in local or model space. |
| `clamp` | `node`, `minTranslation?`, `maxTranslation?`, `minScale?`, `maxScale?`, `maxSwing?`, `twistAxis?`, `twist?`, `weight` | Clamps local translation, scale, cone swing and axial twist relative to rest pose. |

## Corrective and combination facial expressions (`animation.expressions`)

Corrective and combination rules evaluate deterministically after explicit `animation.morphs` and before hierarchy composition, using either rig-baked rules (for example compiled at import time from a MetaHuman `.dna` file into `rig.expressions`) or runtime inline rules under `animation.expressions`.

```json
{
  "expressions": {
    "controls": {"jawOpen": 0.5, "smileL": 0.8, "blinkL": 0.5},
    "useRig": true,
    "rules": [
      {
        "name": "smile_blink_corrective",
        "inputs": [{"source":"smileL"}, {"source":"blinkL"}],
        "combine": "multiply",
        "morphs": [{"node":"head","target":"smileL_blinkL_corrective","weight":1.0}]
      }
    ]
  }
}
```

Each rule (`<= 4096` per rig/actor) combines `1..=32` inputs (`from`, `to`, `curve`: `linear`, `smooth`, `square`, `cube`) using `multiply`, `min`, `max` or `sum`, multiplies by `gain`, clamps to `[min, max]`, and drives up to 256 `morphs` (additive or override) and up to 256 arc-preserving `joints` (quaternion rotation deltas scaled along the true circular arc plus local translation/scale deltas). Pass `{"expressions":{"enabled":false}}` to clear runtime overrides.

## How a tick resolves

1. Gameplay changes apply, including the graph request. Physics and controllers move the actor.
2. Every playing state advances by `animation.rate × speed` ticks. Integral rates keep exact tick boundaries: a 1 second loop wraps on tick 60, and a 0.5 second jump ends on tick 30.
3. Fades advance by one tick and finished sources leave the blend.
4. A pending `enter` applies. Otherwise the first qualifying transition is taken. The old state becomes a fading source and the destination starts at its offset with no weight until the next tick.
5. Weights follow the order of entry. Each newer state covers the running mix of all older ones by the progress of its own fade. Up to 16 sources can fade at once. A further interruption drops the oldest. At most 128 samples reach the evaluator, and the smallest shares are dropped first.

The evaluator folds samples in order, each by its share of the running total. That is a weighted mean for translation and scale, and a sequence of shortest-arc interpolations for rotation. Between two ticks the renderer moves each clock back by the unused part of `step` and each weight toward its previous value, so a wrapped loop and a starting fade stay smooth at any display rate.

Freezing animation or one actor with `run.intervene` holds the cursor and reports no root motion until it resumes. The graph uses only addition, multiplication, division, floor and comparison on IEEE numbers, and the ragdoll blend adds a square root. Native and WebAssembly builds therefore produce the same state bits, which [a parity run](#checks) confirms.

## Checks

Run `cargo test --locked -p world --features compiler --lib graph` for validation, exact transition ticks, interrupted fades, the evaluator blend, subframe sampling, a scripted run with seek and restore, and the animation freeze. The same filter covers blend weights at and between children, the shared phase through parameter changes and fades, and a scripted blend replayed after a seek. For events alone use `cargo test --locked -p world --features compiler --lib graph::tests::events`: boundary and seam markers, sub-tick positions, rate changes, transitions, jumps, blend modes, and one delivery per event through seek, restore and freeze. Run `cargo test --locked -p world --features compiler --lib ragdoll` for ragdoll requests and their errors, exact blend ticks, the get-up choice, world-space bones through the evaluator under a moved and turned actor, the capture round trip, a synthetic `PoseSource`, and a scripted fall that recovers through the graph and replays after seek and restore. Run `cargo test --locked -p engine --lib animation::` for the authoring commands.

Run `scripts/animation-parity.sh` to compare native and WebAssembly. It runs `crates/world/examples/animation_parity.rs` natively and as a `wasm32-unknown-unknown` module under Node, and requires byte-identical reports. The example steps one actor for 300 ticks through a state machine with both crossfade and `inertialize` transitions, a 1D blend at a changing rate, graph events, multi-effector FBIK with pelvis shift/twist and bone limits, all five post-pose rig constraints, corrective and arc-preserving facial expressions, and an active partial-body ragdoll with `drive`, `weights`, `impactTrigger` and get-up recovery. At 19 checkpoints it hashes the saved actor state, evaluated skeleton matrices, morph weights and evaluator stats at three points of the frame, and the skeleton once more from [packed clips](models.md#packed-clips). It then restores four saved snapshots (ticks 40, 95, 160 and 200) and replays each to the same hashes. It needs Node and the `wasm32-unknown-unknown` target, and no `wasm-bindgen`. The example makes the same calls per actor as the simulation tick but does not run a gameplay script, because the script runtime needs browser glue for its clock. Scripted runs are covered natively by the tests above.
