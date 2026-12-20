# NPC perception, memory and decisions

An NPC can be any scripted actor with a `Driver` or `Body`. The engine schedules observations, checks geometry and light, transports gameplay sounds, stores typed facts and keeps traces for inspection. Psychoscript decides what an observation means and which action to take. Queries use the authoritative 60 Hz world in headless runs, real-time play and replays.

In [side-view or top-down play](physics-planar.md), distances, sight lines, lighting and hearing use the active plane. A forward vector perpendicular to that plane falls back to local +X. The default −Z uses this fallback in a side view. Target and sound records preserve the source actor and its original world position, including sprite depth.

## Try a four-tick observation

Start with a blank project. Include the following `scene.patch` operations together with a `script.set` operation for the `game` module below.

```json
[
  {"op":"game.set","field":"play","value":{"npc":{
    "profiles":{"observer":{"range":12,"fov":120,"hearing":16,"obstruction":0.4}},
    "agents":{"watcher":{"profile":"observer","targets":["player"]}},
    "facts":{"lastSeen":{"type":"position","ttl":3}},
    "traceDepth":6
  }}},
  {"op":"create","id":"watcher","at":[0,1,0],"components":{
    "Driver":{},"Body":{"kind":"kinematic","shape":{"type":"sphere","radius":0.25}}}},
  {"op":"create","id":"player","at":[0,1,-4],"components":{
    "Driver":{},"Body":{"kind":"kinematic","shape":{"type":"sphere","radius":0.25}}}},
  {"op":"create","id":"stone","at":[2,1,-2],"components":{
    "Body":{"kind":"static","shape":{"type":"box","halfExtents":[0.25,1,0.25]}}}}
]
```

```js
function step(f) {
  const watch = f.npc.agents.watcher
  const seen = watch.visible.length > 0
  const heard = watch.heard.length > 0
  const memory = watch.facts.lastSeen
  const selected = seen ? "follow" : heard ? "investigate" : memory ? "recall" : "rest"
  const npc = {decisions:[]}
  if (watch.decide) {
    npc.decisions.push({
      agent:"watcher", selected,
      conditions:[{name:"sight",passed:seen},{name:"noise",passed:heard}],
      inputs:{count:watch.visible.length},
      rejected:seen ? ["rest"] : [{name:"follow",reason:"no sight"}]
    })
    if (seen) {
      npc.write = [{agent:"watcher",key:"lastSeen",value:watch.visible[0].position,
                    subject:"player",confidence:0.9}]
    }
  }
  const actors = {}
  if (f.tick === 1) actors.player = {translation:[4,1,-4],visible:false}
  if (f.tick === 2) npc.sounds = [{source:"player",category:"step",intensity:0.8}]
  if (f.tick === 3) actors.player = {visible:true}
  return {npc,actors,state:{selected,remembered:!!memory,heard}}
}
return {step}
```

Advance with `run.step`. Use `play.actors` with `id:"watcher"` and `fields:["npc"]`. Read `rows[0].npc`. The same lookup works through the MCP tool `play_actors` or an authoring script's `await call("play.actors", …)`.

| Tick | Observations available to policy | Selected action |
| --- | --- | --- |
| 1 | The actor is 4 m ahead. The policy writes a position and then hides the actor. | `follow` |
| 2 | The actor is hidden. The position remains. A step is emitted behind the obstacle. | `recall` |
| 3 | A sound from tick 2 reaches the listener. Its blocker is `stone`. | `investigate` |
| 4 | The position expires. The actor is visible to the renderer but blocked from the observer. | `rest` |

A snapshot at tick 2 includes the pending sound and the fact's original expiration. Restore it and advance two ticks to reproduce the tick 4 decision. No speaker cue is needed.


## Configure shared senses

In `game.play.npc`, define `profiles` by name and `agents` by actor ID. An agent has a `profile` and optional `targets`, `team` and `phase`. A profile can supply a shared target list. Without either list, agents use the keys in the optional global `targets` map. With no targets declared, agents can still hear.

| Profile field | Default | Meaning |
| --- | --- | --- |
| `range`, `fov` | 20, 120 | Maximum visual distance in metres and full cone angle in degrees. Zero disables that visual channel. |
| `eye`, `forward` | `[0,0,0]`, `[0,0,-1]` | Actor-local sample offset and sight direction. Actor rotation changes facing. |
| `proximity` | 0 | Independent radius in metres around the actor origin. Includes active hidden targets. |
| `occlusion`, `terrain` | true, true | Check Body shapes and optionally terrain along sight and hearing paths. Sensor volumes and the two endpoints are excluded. |
| `layer`, `mask` | All bits | Physics collision filtering for sight and hearing. |
| `minExposure` | 0 | Lowest accepted light exposure. |
| `hearing`, `threshold` | 20, 0.001 | Hearing radius in metres and minimum received intensity. |
| `obstruction` | 0.35 | Remaining fraction of sound intensity behind a blocker. |
| `categories` | `[]` | Accepted gameplay sound names. An empty list accepts every category. |
| `senseEvery`, `decideEvery` | 1, 1 | Independent positive tick intervals. |
| `stagger` | false | Spread due ticks by a deterministic hash of actor ID. Explicit agent `phase` takes precedence. |
| `maxSignals` | 12 | Retained results per channel, from 1 to 32. |

### Light and visibility

`targets:{player:{offset:[0,1.5,0],exposure:0.8}}` aims at a local point and scales the actor's exposure. The returned `position` is the actor origin. `sample` is the point tested. Use `eye` and `offset` to query around shoulder height. Hidden, transparent, disabled and retired actors cannot produce a positive visual observation. Proximity and gameplay sounds remain separate cues.

Gameplay light is a deterministic approximation that works without a graphics device. Set `ambient` on the NPC configuration, default 1. Add a directional `sun:{direction:[0,1,0],intensity:0.4,distance:256}` or named local `lights:{lamp:{origin:[2,3,-6],radius:8,intensity:2}}`. A moving lamp takes `source` instead of `origin`, optional local `offset` and the source actor's visibility, opacity and emission. Local lights cast shadows by default. Use `shadows:false` to disable them. Both light types accept a physics `mask`.

Light contributions use squared linear falloff inside the radius. The engine sums ambient and unobstructed contributions, scales by target exposure and opacity and clamps to 0–64. It reuses a target's lighting across observing actors in the same tick. This model is independent of renderer GI, display exposure and GPU quality settings. Author matching game lights when those visuals should influence decisions.

### Hearing

Return `npc.sounds` with a `category` and either a live `source` or a world `origin`. Supply both to associate a sound with a specific actor and point. `intensity` defaults to 1. Optional `range` can shorten the listener's radius. Emission samples frozen poses and obstruction before actor movement. The received intensity is the emitted value times `(1 − distance / radius)²` inside range, times `obstruction` if blocked. Self-originated sounds are ignored.

A heard event retains origin, source, generation, category, emission tick, sequence, distance, emitted and received intensity, attenuation and blocker. Events queue until the next sense pass and remain available through the next decision. The strongest events survive capacity pressure, then newer events and stable sequence order. `droppedSounds` counts overflow. Audible playback uses the separate top-level `sounds` field. Muting playback leaves `npc.sounds` intact.


## Facts and sharing

Declare `facts` by key. Each declaration requires `type` chosen from `boolean`, `integer`, `number`, `string`, `position` and `entity`. An optional `ttl` bounds lifetime in ticks. An omitted TTL persists until overwritten, forgotten or invalidated by retirement of a referenced actor.

```js
const npc = {
  write:[{agent:"scout",key:"lastSeen",value:[1,1,-3],subject:"player",confidence:0.8}],
  share:[{agent:"scout",key:"lastSeen",to:["partner"]}],
  forget:[{agent:"partner",key:"route"}]
}
```

A write accepts a shorter `ttl`, `confidence` from zero to one and an optional `subject`. Entity values and subjects accept an actor ID or a live SDK handle. The fact stores the resolved generation. An old handle cannot bind to a reused slot. Read `value`, `type`, `author`, `tick`, `received`, `expires`, `confidence` and optional `reference`, `subject` or `sharedBy`. A fact written at tick T with TTL N is removed before sampling at T + N.

The declaration's `share` field defaults to `private`. Use `team` for transfers between actors on the same named team, or `all` for explicit cross-team transfers. Sharing copies the original timestamp, author and expiry. Local writes and forget operations take precedence. The engine resolves simultaneous incoming transfers by freshness, confidence and stable author and sender IDs. Recipients can relay on a later tick. Conflicting writes by the same owner fail the entire staged tick.

## Scheduling, decisions and inspection

`f.npc.sense` and `f.npc.decide` list due actor IDs in stable order. Each `f.npc.agents[id]` contains `sense` and `decide` booleans, `senseTick`, `visible`, `proximity`, `heard`, `facts` and the profile and team. Vision and proximity snapshots stay available between sense passes. Check `senseTick` for freshness. The default first pass is tick 1. For interval I, an actor is due when `(tick − 1) % I` equals `phase % I`.

Submit one optional `decisions` entry per due actor. Include `selected`, optional `reason`, named `conditions` with `passed` and optional `value` and `expected`, `rejected` alternatives and any additional `inputs` used by the policy. The engine adds the tick and exact pre-write `observed` snapshot. It retains `traceDepth` entries per actor, default 4 and maximum 16. Set zero to disable retention.

Inspection adds `traces`, `probes`, `pendingSounds` and `droppedSounds`. Up to 64 probes explain visibility outcomes including range, cone, darkness and obstruction. Rejection probes are available to inspection separately from the accepted observations sent to behavior code.

For a 3D agent pursuing a [navigation goal](navigation.md), request `fields:["npc","navigation"]` together in `play.actors`. Inspect `navigation.target`, `navigation.next` and the decision at the corresponding tick. Use `navigation.query` with `run` and `query:{type:"inspect",actor:"watcher"}` to review the active `follower.path` and route ticket.

## SDK behavior bindings

A behavior with `read:["Npc"]` receives its owner's observation as `c.npc`. Its binding has no direct access to another owner's private facts. Grant `write:["Npc"]` to submit owner-scoped `remember`, `forget`, `shareFact`, `decide` and `emitSound` intents. The world policy can still read the aggregate and return changes from `step`.

```js
function choose(c) {
  const present = c.npc.visible.length > 0
  c.remember("alert",present)
  c.decide(present ? "approach" : "wait",{
    conditions:[{name:"visible",passed:present}]
  })
}
return {
  onDecide:choose,
  onDecideBatch(context,rows) {
    for (const actor of rows) choose(actor)
  }
}
```

Declare the `alert` fact as `boolean` for this module. Decision callbacks follow `decideEvery` independently of the binding's ordinary `interval`. With `batch:true`, each invocation groups up to 128 owners of a shared module in stable order. When a batch handler is absent the SDK uses the individual handler. All callbacks read the same frozen world. Effects commit after the pass. Validated commands cannot impersonate another owner.

## Bounds and verification

A plan supports up to 64 profiles, 512 agents, 512 named targets, 65,536 directed target pairs, 32 local lamps and 64 fact keys. A tick allows 2,048 NPC intents, 2,048 total sharing recipients, 64 emitted sounds and 512 decisions. The NPC view has a 1 MiB limit. The SDK additionally meters its complete frame and invocations. Use selective targets, lower `maxSignals` and staggered intervals for crowds.

Run `cargo test -p world --lib npc` for generation safety, visibility, controlled sharing, transaction rollback, replay and batch equivalence. Run `python3 tests/npc.py --engine target/debug/engine` for the executable example, actor inspection through CLI, MCP and Psychoscript, snapshot restoration and verified recording replay. Add `--client target/client --trace target/debug/examples/trace` to exercise a built WebAssembly player against the native state ledger.

