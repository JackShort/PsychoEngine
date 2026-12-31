# NPC perception, memory and decisions

An NPC can be any scripted actor with a `Driver` or `Body`. The engine schedules observations, checks geometry and light, transports gameplay sounds, stores typed facts and keeps traces for inspection. A script decides what an observation means and which action to take. Queries use the authoritative 60 Hz world in headless runs, real-time play and replays.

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

```venom
@derive(std.Json)
pub struct State { pub selected: str = "", pub remembered: bool = false, pub heard: bool = false }

@derive(std.Json)
struct Sight { position: [f32; 3] }

@derive(std.Json)
struct Noise { category: str }

@derive(std.Json)
struct Fact { tick: u32 }

@derive(std.Json)
struct Facts { lastSeen: Option<Fact> = .None }

@derive(std.Json)
struct Watcher { decide: bool, visible: Vec<Sight>, heard: Vec<Noise>, facts: Facts }

@derive(std.Json)
struct Agents { watcher: Watcher }

@derive(std.Json)
struct Npc { agents: Agents }

@derive(std.Json)
struct Condition { name: str, passed: bool }

@derive(std.Json)
struct Inputs { count: u64 }

@derive(std.Json)
struct Rejected { name: str, reason: str }

@derive(std.Json)
struct Decision { agent: str, selected: str, conditions: Vec<Condition>, inputs: Inputs, rejected: Vec<Rejected> }

@derive(std.Json)
struct Write { agent: str, key: str, value: [f32; 3], subject: str, confidence: f32 }

@derive(std.Json)
struct Sound { source: str, category: str, intensity: f32 }

@derive(std.Json)
struct Changes { decisions: Vec<Decision> = [], write: Vec<Write> = [], sounds: Vec<Sound> = [] }

pub fn step(mut s: State, mut f: pe.Frame) {
    let .Some(npc) = f.npc<Npc>() else { return }
    let watch = npc.agents.watcher
    let seen = watch.visible.len() > 0u64
    let heard = watch.heard.len() > 0u64
    let remembered = watch.facts.lastSeen is .Some(_)
    let selected = if seen { "follow" } else if heard { "investigate" } else if remembered { "recall" } else { "rest" }
    let changes = Changes {}
    if watch.decide {
        changes.decisions.push(Decision {
            agent: "watcher", selected: selected.clone()
            conditions: [Condition { name: "sight", passed: seen }, Condition { name: "noise", passed: heard }]
            inputs: Inputs { count: watch.visible.len() }
            rejected: if seen { [] } else { [Rejected { name: "follow", reason: "no sight" }] }
        })
        if seen {
            changes.write.push(Write {
                agent: "watcher", key: "lastSeen", value: watch.visible[0].position, subject: "player", confidence: 0.9f32
            })
        }
    }
    if f.tick == 1u32 {
        f.set_translation("player", [4.0f32, 1.0f32, -4.0f32])
        f.set_visible("player", false)
    }
    if f.tick == 2u32 { changes.sounds.push(Sound { source: "player", category: "step", intensity: 0.8f32 }) }
    if f.tick == 3u32 { f.set_visible("player", true) }
    f.set_npc(changes)
    s.selected = selected
    s.remembered = remembered
    s.heard = heard
}
```

Advance with `run.step`. Use `play.actors` with `id:"watcher"` and `fields:["npc"]`. Read `rows[0].npc`. The same lookup works through the MCP tool `play_actors` or as a call that an authoring script returns.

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

Put `sounds` in what `f.set_npc` gets, each with a `category` and either a live `source` or a world `origin`. Supply both to associate a sound with a specific actor and point. `intensity` defaults to 1. Optional `range` can shorten the listener's radius. Emission samples frozen poses and obstruction before actor movement. The received intensity is the emitted value times `(1 − distance / radius)²` inside range, times `obstruction` if blocked. Self-originated sounds are ignored.

A heard event retains origin, source, generation, category, emission tick, sequence, distance, emitted and received intensity, attenuation and blocker. Events queue until the next sense pass and remain available through the next decision. The strongest events survive capacity pressure, then newer events and stable sequence order. `droppedSounds` counts overflow. Audible playback uses `f.sound` instead. Muting playback leaves the sounds of `f.set_npc` intact.


## Facts and sharing

Declare `facts` by key. Each declaration requires `type` chosen from `boolean`, `integer`, `number`, `string`, `position` and `entity`. An optional `ttl` bounds lifetime in ticks. An omitted TTL persists until overwritten, forgotten or invalidated by retirement of a referenced actor.

```venom
@derive(std.Json)
pub struct State {}

@derive(std.Json)
struct Write { agent: str, key: str, value: [f32; 3], subject: str, confidence: f32 }

@derive(std.Json)
struct Share { agent: str, key: str, to: Vec<str> }

@derive(std.Json)
struct Forget { agent: str, key: str }

@derive(std.Json)
struct Changes { write: Vec<Write>, share: Vec<Share>, forget: Vec<Forget> }

pub fn step(mut s: State, mut f: pe.Frame) {
    f.set_npc(Changes {
        write: [Write { agent: "scout", key: "lastSeen", value: [1.0f32, 1.0f32, -3.0f32], subject: "player", confidence: 0.8f32 }]
        share: [Share { agent: "scout", key: "lastSeen", to: ["partner"] }]
        forget: [Forget { agent: "partner", key: "route" }]
    })
}
```

A write accepts a shorter `ttl`, `confidence` from zero to one and an optional `subject`. Entity values and subjects accept an actor ID or a live handle. The fact stores the resolved generation. An old handle cannot bind to a reused slot. Read `value`, `type`, `author`, `tick`, `received`, `expires`, `confidence` and optional `reference`, `subject` or `sharedBy`. A fact written at tick T with TTL N is removed before sampling at T + N.

The declaration's `share` field defaults to `private`. Use `team` for transfers between actors on the same named team, or `all` for explicit cross-team transfers. Sharing copies the original timestamp, author and expiry. Local writes and forget operations take precedence. The engine resolves simultaneous incoming transfers by freshness, confidence and stable author and sender IDs. Recipients can relay on a later tick. Conflicting writes by the same owner fail the entire staged tick.

## Scheduling, decisions and inspection

`f.npc` reads what the NPCs see into a type of your own. Its `sense` and `decide` list due actor IDs in stable order. Each entry of `agents` contains `sense` and `decide` booleans, `senseTick`, `visible`, `proximity`, `heard`, `facts` and the profile and team. Vision and proximity snapshots stay available between sense passes. Check `senseTick` for freshness. The default first pass is tick 1. For interval I, an actor is due when `(tick − 1) % I` equals `phase % I`.

Submit one optional `decisions` entry per due actor. Include `selected`, optional `reason`, named `conditions` with `passed` and optional `value` and `expected`, `rejected` alternatives and any additional `inputs` used by the policy. The engine adds the tick and exact pre-write `observed` snapshot. It retains `traceDepth` entries per actor, default 4 and maximum 16. Set zero to disable retention.

Inspection adds `traces`, `probes`, `pendingSounds` and `droppedSounds`. Up to 64 probes explain visibility outcomes including range, cone, darkness and obstruction. Rejection probes are available to inspection separately from the accepted observations sent to behavior code.

For a 3D agent pursuing a [navigation goal](navigation.md), request `fields:["npc","navigation"]` together in `play.actors`. Inspect `navigation.target`, `navigation.next` and the decision at the corresponding tick. Use `navigation.query` with `run` and `query:{type:"inspect",actor:"watcher"}` to review the active `follower.path` and route ticket.

## Behavior bindings

A behavior with `read:["Npc"]` receives its owner's observation from `f.npc`, including `policy` (when a declarative policy is attached) and `claims`. Its binding has no direct access to another owner's private facts. Grant `write:["Npc"]` to submit owner-scoped `f.remember`, `f.forget`, `f.share_fact`, `f.decide`, `f.emit_sound`, `f.claim_spot` and `f.release_spot` intents. The world policy can still read the aggregate and change it with `f.set_npc` in `step`.

```venom
@derive(std.Json)
pub struct State { pub choice: str = "" }

@derive(std.Json)
struct Sight { position: [f32; 3] }

@derive(std.Json)
struct Mind { visible: Vec<Sight> }

@derive(std.Json)
struct Condition { name: str, passed: bool }

@derive(std.Json)
struct Why { conditions: Vec<Condition> }

fn choose(mut me: pe.Own<State, pe.Plain>, mut f: pe.Frame) {
    let .Some(mind) = f.npc<Mind>() else { return }
    let present = mind.visible.len() > 0u64
    let choice = if present { "approach" } else { "wait" }
    f.remember("alert", present, pe.Plain {})
    f.decide(choice, Why { conditions: [Condition { name: "visible", passed: present }] })
    me.state.choice = choice
}

pub fn on_decide(mut me: pe.Own<State, pe.Plain>, mut f: pe.Frame) { choose(mut me, mut f) }

pub fn on_decide_batch(mut all: Vec<pe.Own<State, pe.Plain>>, mut f: pe.Frame) {
    for i in 0u64..all.len() {
        f.speak_for(all[i].owner)
        choose(mut all[i], mut f)
    }
}
```

Declare the `alert` fact as `boolean` for this module. Decision callbacks follow `decideEvery` independently of the binding's ordinary `interval`. With `batch:true`, each invocation groups up to 128 owners of a shared module in stable order. When a batch handler is absent the engine uses the individual handler. All callbacks read the same frozen world. Effects commit after the pass. Validated commands cannot impersonate another owner.

## Declarative NPC policies

A declarative policy is a flat, strictly validated state and utility machine modeled on [animation graphs](animation-graph.md). Store shared policies under `game.play.npc.policies` with `npc.policy.set` (or `scene.patch`), or attach a `Policy` component directly to any root actor entity for self-contained NPC prefabs without global ID wiring.

```json
[
  {"op":"npc.policy.set","id":"sentry","value":{
    "entry":"patrol",
    "modes":{
      "patrol":{"data":{"speed":1.5}},
      "chase":{"minTicks":30,"cooldown":60,"data":{"speed":4.0}},
      "search":{"timeout":180,"data":{"speed":2.0}},
      "flee":{"interrupt":true,"priority":10,"score":[
        {"fact":"health","range":[0,100],"curve":"inverse","weight":1.4}
      ]}
    },
    "transitions":[
      {"from":"patrol","to":"chase","when":[{"sensor":"hasVisible"}],"reason":"spotted"},
      {"from":"chase","to":"search","when":[{"sensor":"hasVisible","value":false}]},
      {"from":"search","to":"patrol","onTimeout":true}
    ]
  }}
]
```

Attach a policy either through `game.play.npc.agents.<id>.policy` or directly on an entity:

```json
{"op":"create","id":"guard","at":[0,1,0],"components":{
  "Driver":{},
  "Body":{"kind":"kinematic","shape":{"type":"capsule","radius":0.3,"halfHeight":0.6}},
  "Policy":{"policy":"sentry","profile":"observer","targets":["player"],"team":"north"}
}}
```

Entities can also carry an `"inline"` policy object instead of `"policy"` (and omit `"profile"` to use the default perception profile), keeping prefabs self-contained.

| Policy field | Meaning |
| --- | --- |
| `entry` | Initial mode name. Can be overridden per entity via `Policy.entry`. |
| `modes` | 1 to 1,024 named modes. Optional `minTicks` (hysteresis lock), `timeout` (60 Hz ticks before `onTimeout`), `cooldown` (ticks before re-entry after leaving), `priority` (±1,000,000), `interrupt` (may break `minTicks`), `interruptible` (default true), `baseScore`, `stayBonus`, `data` (up to 64 KiB exposed to scripts) and up to 64 utility `score` terms. |
| `transitions` | Up to 4,096 ordered edges (`from` mode or `"*"`, destination `to`, `when` with up to 64 conditions, optional `onTimeout`, `interrupt`, `priority`, `reason`). Evaluated by `(priority desc, declaration order)`; at most one transition fires per decision tick. |

Conditions and utility `score` terms read frozen perception sensors (`hasVisible`, `visibleCount`, `nearestVisibleDistance`, `maxVisibleExposure`, `hasProximity`, `proximityCount`, `nearestProximityDistance`, `hasHeard`, `heardCount`, `maxHeardIntensity`, `nearestHeardDistance`, `hasClaim`, `claimCount`, `ticksInMode`, with optional `category`, `target` or `tag` filters) or typed `facts` (`value`, `exists`, `confidence`, `age`). Utility curves (`linear`, `inverse`, `smooth`, `quadratic`, `step`) use portable IEEE arithmetic (`+`, `-`, `*`, `/`) for bit-identical native and WebAssembly evaluation.

On each `decideEvery` tick, the engine evaluates the policy against frozen `Observation` + `facts`, updates the compact saved cursor exposed as `policy` of the agent in `f.npc` (`mode`, `since`, `ticksInMode`, `serial`, `previousMode`, `reason`, `score`, `cooldowns`, `scores`, `data`), and **automatically records a trace** (`selected`, `reason`, `conditions`, `rejected`, `inputs`). The script owns action execution (navigation, animation, claims) and can still submit an explicit `decisions` entry or `f.decide` override on any tick. Author and verify policies with `npc.policy.set`, `npc.policy.inspect` (checking declared facts and bound agents), and `npc.policy.remove`.

## Entity-owned claimable spots and 3D squad slots

Attach a `Spot` component to any entity in local space (`offset`, `facing`, `tags`, `capacity`, `leaseTicks`, `snapToNav`, `navProfile`, `snapRadius`, `enabled`), or declare spots in `game.play.npc.spots`. Entity-owned spots inherit their owning entity's live or static world transform hierarchy, so moving squad leaders, vehicles and nested cover-bunker prefabs carry their slots automatically. When `snapToNav: true` and `play.navigation` is configured, each spot's world position snaps onto the 3D navigation mesh (`snapped` and `navValid` flags).

Reserve and release spots deterministically through `claims` and `releases` in what `f.set_npc` gets in the world's `step`, or with `f.claim_spot(spot, options)` (`priority`, `leaseTicks`, `preempt`) and `f.release_spot(spot)` in behaviors:

- Ownership is generation-safe (`Handle {world, id, generation}`): retiring or recycling a pooled actor automatically releases its claims.
- Leases expire deterministically at `claimedAt + leaseTicks` before observation on that tick. Re-claiming an already held spot renews its lease without consuming extra capacity.
- Simultaneous contention resolves deterministically by highest `priority`, then ascending stable actor ID.
- Active claims are exposed in `f.npc` as `claims` of the agent (with updated world `position` and `facing`), and as `spots` in the world script. Declarative policies can directly test `{"sensor":"hasClaim","tag":"cover"}`.

## Scored spatial queries (`type: "spots"`)

Evaluate composable EQS-style candidate generation and scoring through `f.request` with a value of `type` `"spots"`, immediate `f.scene` with the same value, `f.queries`, or offline/live inspection with `npc.spots`:

- **Generators (`from`):** `navRing` (concentric navmesh-snapped rings using portable arithmetic), `navGrid` (row-major navmesh-snapped grid), `spots` (claimable spots filtered by `tags`, `unclaimed`, `includeOwned`, `owner`, `maxDistance`, `requireNavValid`), and `actors` (filtered by `tag`, `team`, `excludeSelf`, `maxDistance`).
- **Criteria (`criteria`, up to 128):** `reachable` and `pathCost` (against the navigation mesh), `coverFrom` and `lineOfSight` (against the physics bodies), `exposure` (against the deterministic `npc` light model), `distance`, `facing`/`dot` (target flanking via `of` or spot alignment via `to`), and `spacing` (clearance from allies and optional `includeClaimedSpots`). Each criterion supports hard filtering (`filter: true`) and weighted scoring (`weight`).
- **Determinism & budgets:** Bounded by `maxCandidates` (1–4,096), `limit` (1–1,024), `navBudget` (1–262,144 shared A* expansions) and 16,384 rays per query. Ties break deterministically by total score descending, stable ID ascending, quantized millimetre position, then generator index. Each returned candidate includes a per-criterion `breakdown`.

## Bounds and verification

Profiles, agents and targets have no fixed limit. A policy holds up to 1,024 modes and 4,096 transitions, and a spot has a capacity of 1 to 1,024. Use selective targets, lower `maxSignals` and staggered intervals for crowds.

Run `./scripts/with-env venom test --release plugins/npc/src/npc_tests.blood` for generation safety, visibility, controlled sharing, declarative policies, interrupts, utility scoring, automatic traces, claimable spots, world-transform inheritance and rollback. Run `./scripts/with-env venom test --release plugins/npc/src/world_plugin_tests.blood` for 3D navmesh squad slots, scored `spots` queries, replay, `npc.policy.*` and offline and live `npc.spots`. Run `python3 tests/e2e/npc_ai.py` for the executable example, actor inspection through the CLI, MCP and a script, snapshot restoration and verified recording replay.

