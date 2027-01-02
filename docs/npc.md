# NPC perception, memory and decisions

An NPC can be any scripted actor with a `Driver` or `Body`. The engine schedules observations, checks geometry and light, transports gameplay sounds, stores typed facts and keeps traces for inspection. A script decides what an observation means and which action to take. Queries use the authoritative 60 Hz world in headless runs, real-time play and replays.

In [side-view or top-down play](physics-planar.md), distances, sight lines, lighting and hearing use the active plane. A forward vector perpendicular to that plane falls back to local +X. The default −Z uses this fallback in a side view. Target and sound records preserve the source actor and its original world position, including sprite depth.

## Try a four-tick observation

This is the `scene()` of `recipes/main.scene.venom` in a blank project, [written in code](scene-recipes.md). The module `game` is below.

```venom
pub fn scene() needs { Scene } {
    game("Watcher", script: "game")
    senses("observer", range: 12.0, fov: 120.0, hearing: 16.0, obstruction: 0.4)
    npc("watcher", "observer", targets: ["player"])
    fact("lastSeen", "position", ticks: 3.0)
    npcs(trace: 6.0)
    place("watcher", steered(ball(0.25)), [0.0, 1.0, 0.0], with: [driver()])
    place("player", steered(ball(0.25)), [0.0, 1.0, -4.0], with: [driver()])
    place("stone", solid(box([0.5, 2.0, 0.5])), [2.0, 1.0, -2.0])
}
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

`senses` says what a kind of NPC sees and hears, under a name. `npc` gives them to a thing of the scene, with optional `targets`, `team` and `phase`. All of it goes into `game.play.npc`.

```venom
senses("guard", range: 24.0, fov: 110.0, eye: [0.0, 0.7, 0.0], hearing: 14.0, sounds: ["step", "shot"], sense_every: 3.0, decide_every: 6.0, stagger: true)
npc("watchman", "guard", targets: ["player"], team: "red")
```

The targets can also stand in the senses, for everyone who has them. Without either list, an NPC looks for the things that `npc_target` names. With no targets at all, it can still hear. Senses with the name `default` are used where none are named.

The table has the names as they are stored. A word in brackets is the option of `senses`, where it differs.

| Profile field | Default | Meaning |
| --- | --- | --- |
| `range`, `fov` | 20, 120 | Maximum visual distance in metres and full cone angle in degrees. Zero disables that visual channel. |
| `eye`, `forward` | `[0,0,0]`, `[0,0,-1]` | Actor-local sample offset and sight direction. Actor rotation changes facing. |
| `proximity` | 0 | Independent radius in metres around the actor origin. Includes active hidden targets. |
| `occlusion`, `terrain` (`through_walls: true` and `through_ground: true` turn them off) | true, true | Check Body shapes and optionally terrain along sight and hearing paths. Sensor volumes and the two endpoints are excluded. |
| `layer`, `mask` | All bits | Physics collision filtering for sight and hearing. |
| `minExposure` (`min_light`) | 0 | Lowest accepted light exposure. |
| `hearing`, `threshold` | 20, 0.001 | Hearing radius in metres and minimum received intensity. |
| `obstruction` | 0.35 | Remaining fraction of sound intensity behind a blocker. |
| `categories` (`sounds`) | `[]` | Accepted gameplay sound names. An empty list accepts every category. |
| `senseEvery`, `decideEvery` (`sense_every`, `decide_every`) | 1, 1 | Independent positive tick intervals. |
| `stagger` | false | Spread due ticks by a deterministic hash of actor ID. Explicit agent `phase` takes precedence. |
| `maxSignals` (`most`) | 12 | Retained results per channel, from 1 to 32. |

### Light and visibility

`npc_target("player", at: [0.0, 1.5, 0.0], exposure: 0.8)` aims at a local point and scales the actor's exposure. The returned `position` is the actor origin. `sample` is the point tested. Use `eye` and `at` to query around shoulder height. Hidden, transparent, disabled and retired actors cannot produce a positive visual observation. Proximity and gameplay sounds remain separate cues.

Gameplay light is a deterministic approximation that works without a graphics device. `npcs` sets the light that is everywhere, 1 if not given, and a sun. `npc_light` adds a lamp, at a place or on a thing:

```venom
npcs(ambient: 0.3, sun: [0.0, 1.0, 0.0], sun_strength: 0.4, sun_distance: 256.0)
npc_light("lamp", 8.0, at: [2.0, 3.0, -6.0], strength: 2.0)
npc_light("lantern", 6.0, on: "player", at: [0.3, 0.5, 0.0])
```

A lamp on a thing moves with it and takes its visibility, opacity and emission. `at` is then a point of the thing. Lamps cast shadows unless they have `through_walls: true`. Both the sun and the lamps accept a physics `mask`; for the sun write it with `setting("play.npc.sun.mask", "1")`.

Light contributions use squared linear falloff inside the radius. The engine sums ambient and unobstructed contributions, scales by target exposure and opacity and clamps to 0–64. It reuses a target's lighting across observing actors in the same tick. This model is independent of renderer GI, display exposure and GPU quality settings. Author matching game lights when those visuals should influence decisions.

### Hearing

Put `sounds` in what `f.set_npc` gets, each with a `category` and either a live `source` or a world `origin`. Supply both to associate a sound with a specific actor and point. `intensity` defaults to 1. Optional `range` can shorten the listener's radius. Emission samples frozen poses and obstruction before actor movement. The received intensity is the emitted value times `(1 − distance / radius)²` inside range, times `obstruction` if blocked. Self-originated sounds are ignored.

A heard event retains origin, source, generation, category, emission tick, sequence, distance, emitted and received intensity, attenuation and blocker. Events queue until the next sense pass and remain available through the next decision. The strongest events survive capacity pressure, then newer events and stable sequence order. `droppedSounds` counts overflow. Audible playback uses `f.sound` instead. Muting playback leaves the sounds of `f.set_npc` intact.


## Facts and sharing

`fact` declares what an NPC can remember: a name and one of the kinds `boolean`, `integer`, `number`, `string`, `position` and `entity`. `ticks` is its lifetime, the TTL. Without it a fact persists until overwritten, forgotten or invalidated by retirement of a referenced actor.

```venom
fact("lastSeen", "position", ticks: 600.0, share: "team")
fact("health", "number")
fact("alarm", "boolean", share: "all")
```

A script writes the facts:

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

`share` is `private` if not given. Use `team` for transfers between actors on the same named team, or `all` for explicit cross-team transfers. Sharing copies the original timestamp, author and expiry. Local writes and forget operations take precedence. The engine resolves simultaneous incoming transfers by freshness, confidence and stable author and sender IDs. Recipients can relay on a later tick. Conflicting writes by the same owner fail the entire staged tick.

## Scheduling, decisions and inspection

`f.npc` reads what the NPCs see into a type of your own. Its `sense` and `decide` list due actor IDs in stable order. Each entry of `agents` contains `sense` and `decide` booleans, `senseTick`, `visible`, `proximity`, `heard`, `facts` and the profile and team. Vision and proximity snapshots stay available between sense passes. Check `senseTick` for freshness. The default first pass is tick 1. For interval I, an actor is due when `(tick − 1) % I` equals `phase % I`.

Submit one optional `decisions` entry per due actor. Include `selected`, optional `reason`, named `conditions` with `passed` and optional `value` and `expected`, `rejected` alternatives and any additional `inputs` used by the policy. The engine adds the tick and exact pre-write `observed` snapshot. It retains 4 entries per actor. `npcs(trace: 8.0)` keeps another number, up to 16, and zero disables retention.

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

A policy, or behavior, is a small state machine: the modes of an NPC and when it changes from one to another. It is flat and strictly validated, modeled on [animation graphs](animation-graph.md), and can also choose by scores. Write it with `behavior`:

```venom
fact("health", "number")
behavior("sentry", [
    mode("patrol", data: fields().number("speed", 1.5)).to("chase", [sees()], why: "spotted")
    mode("chase", data: fields().number("speed", 4.0), at_least: 30.0, cooldown: 60.0).to("search", [sees().not()])
    mode("search", data: fields().number("speed", 2.0))
        .to("chase", [hears(what: "step", within: 8.0)])
        .after(180.0, "patrol")
    mode("flee", data: fields().number("speed", 5.0), at_least: 120.0).to("patrol", [sees().not(), known("health").at_least(40.0)])
    any_mode().to("flee", [known("health").below(20.0)], interrupts: true, priority: 10.0)
])
```

They begin in the first mode, or in the one that `first:` names. The engine picks the mode. What a mode does is up to the script, which reads its name and `data`.

Give the behavior to a thing in the scene:

```venom
place("guard", steered(capsule(0.3, 1.8)), [0.0, 1.0, 0.0], with: [driver(), thinks("sentry", senses: "observer", targets: ["player"], team: "north")])
```

`npc("guard", "observer", targets: ["player"], behavior: "sentry")` does the same for a thing that stands in the scene already. `thinks` is a part of the thing (the component `Policy`), so it also works for things that the game makes later. Without `senses:` it has those with the name `default`. A thing can carry a whole policy of its own under `inline` in place of a name: `component("Policy", r#"{"inline":{…}}"#)`.

| Mode | Meaning |
| --- | --- |
| `data:` | Anything for the script, up to 64 KiB. |
| `at_least:` | Ticks that it stays before it may change. |
| `cooldown:` | Ticks before it can be entered again. |
| `priority:` | A whole number, ±1,000,000. Of two equal scores the higher goes first. |
| `interrupts:` | This mode may end another one of a lower priority before its `at_least` is over. |
| `uninterrupted:` | Nothing may end it before its `at_least` is over. |
| `score:`, `stay:` | What it is worth by itself, and what is added while it is the mode. |

| Way out | Meaning |
| --- | --- |
| `.to("chase", [sees()])` | Changes when all of the conditions are true, up to 64. Options are `why:`, `priority:` and `interrupts:`. |
| `.after(180.0, "patrol")` | Changes after so many ticks. Options are `when:`, for conditions that must be true too, `why:` and `priority:`. |
| `any_mode().to(…)` | A way out of every mode. |

Ways are tried by priority, then in the order in which they are written. At most one is taken in a decision. A behavior has up to 1,024 modes and 4,096 ways.

| Condition | True when |
| --- | --- |
| `sees()`, `is_near()` | It sees a target, or one is within its `proximity`. `who: "player"` asks for one of them, `within: 5.0` for metres. |
| `hears()` | It hears something. `what: "step"` asks for a kind of sound, `within: 9.0` for metres. |
| `has_spot("cover")` | It has claimed a [spot](#entity-owned-claimable-spots-and-3d-squad-slots) with this tag. |
| `waited(120.0)` | It has been in the mode for so many ticks. |
| `knows("lastSeen")` | It remembers this fact. |
| `known("health").below(20.0)` | The value of a fact compares so: `above`, `at_least`, `below`, `at_most`, `equals`, `says` for text, `is_on` and `is_off`. |
| `known("lastSeen", "age").at_most(60.0)` | The same for its `age` in ticks or its `confidence`. |
| `sensed("visibleCount").at_least(2.0)` | The same for any sensor. |

`.not()` turns a condition around and `.named("close")` names it in the trace. The sensors are `hasVisible`, `visibleCount`, `nearestVisibleDistance`, `maxVisibleExposure`, `hasProximity`, `proximityCount`, `nearestProximityDistance`, `hasHeard`, `heardCount`, `maxHeardIntensity`, `nearestHeardDistance`, `hasClaim`, `claimCount` and `ticksInMode`. Narrow them with `who:`, `what:` or `tag:`.

### Choosing by scores

Where no way out is due, the mode with the highest score is taken. `.scored` adds to it: a reading from the first number to the second adds 0 to `weight`.

```venom
behavior("medic", [
    mode("wait", score: 0.2)
    mode("heal", at_least: 60.0).scored(known("health"), 0.0, 100.0, curve: "inverse", weight: 1.4)
    mode("flee", priority: 10.0, interrupts: true).scored(sensed("hasProximity", who: "player"), 0.0, 1.0, weight: 2.0)
])
```

The curves `linear`, `inverse`, `smooth`, `quadratic` and `step` use portable IEEE arithmetic (`+`, `-`, `*`, `/`), so native and WebAssembly builds decide the same. `missing:` is what counts while nobody knows the value. A mode can have up to 64 of them. A mode without any score cannot win against one that has one, so give all of them a score, or none.

### What the script gets

On each `decideEvery` tick, the engine evaluates the policy against frozen `Observation` + `facts`, updates the compact saved cursor exposed as `policy` of the agent in `f.npc` (`mode`, `since`, `ticksInMode`, `serial`, `previousMode`, `reason`, `score`, `cooldowns`, `scores`, `data`), and **automatically records a trace** (`selected`, `reason`, `conditions`, `rejected`, `inputs`). The script owns action execution (navigation, animation, claims) and can still submit an explicit `decisions` entry or `f.decide` override on any tick. `npc.policy.inspect` shows a policy with the facts that it asks for and who has it.

## Entity-owned claimable spots and 3D squad slots

A spot is a place for an NPC, such as cover behind a wall. Give it to any thing, in its local space:

```venom
place("wall", solid(box([3.0, 1.2, 0.4])), [6.0, 0.6, 0.0], with: [spot(["cover", "low"], at: [0.0, -0.6, 0.9], facing: [0.0, 0.0, -1.0], room: 2.0, ticks: 300.0, on_ground: true, walker: "walk")])
```

`room` is for how many it has place, and `ticks` how long a claim lasts. `on_ground` puts it on the navigation mesh of `walker`, at most `within` metres away. `name` names it, and `closed: true` keeps it shut until the script opens it. A spot that belongs to no thing has a `position` in the world: `setting("play.npc.spots", r#"{"corner":{"position":[1,0,1],"tags":["cover"]}}"#)`. Entity-owned spots inherit their owning entity's live or static world transform hierarchy, so moving squad leaders, vehicles and nested cover-bunker prefabs carry their slots automatically. With `on_ground: true` and a [navigation mesh](navigation.md), each spot's world position snaps onto the 3D navigation mesh (`snapped` and `navValid` flags).

Reserve and release spots deterministically through `claims` and `releases` in what `f.set_npc` gets in the world's `step`, or with `f.claim_spot(spot, options)` (`priority`, `leaseTicks`, `preempt`) and `f.release_spot(spot)` in behaviors:

- Ownership is generation-safe (`Handle {world, id, generation}`): retiring or recycling a pooled actor automatically releases its claims.
- Leases expire deterministically at `claimedAt + leaseTicks` before observation on that tick. Re-claiming an already held spot renews its lease without consuming extra capacity.
- Simultaneous contention resolves deterministically by highest `priority`, then ascending stable actor ID.
- Active claims are exposed in `f.npc` as `claims` of the agent (with updated world `position` and `facing`), and as `spots` in the world script. A behavior asks for one with `has_spot("cover")`.

## Scored spatial queries (`type: "spots"`)

Evaluate composable EQS-style candidate generation and scoring through `f.request` with a value of `type` `"spots"`, immediate `f.scene` with the same value, `f.queries`, or offline/live inspection with `npc.spots`:

- **Generators (`from`):** `navRing` (concentric navmesh-snapped rings using portable arithmetic), `navGrid` (row-major navmesh-snapped grid), `spots` (claimable spots filtered by `tags`, `unclaimed`, `includeOwned`, `owner`, `maxDistance`, `requireNavValid`), and `actors` (filtered by `tag`, `team`, `excludeSelf`, `maxDistance`).
- **Criteria (`criteria`, up to 128):** `reachable` and `pathCost` (against the navigation mesh), `coverFrom` and `lineOfSight` (against the physics bodies), `exposure` (against the deterministic `npc` light model), `distance`, `facing`/`dot` (target flanking via `of` or spot alignment via `to`), and `spacing` (clearance from allies and optional `includeClaimedSpots`). Each criterion supports hard filtering (`filter: true`) and weighted scoring (`weight`).
- **Determinism & budgets:** Bounded by `maxCandidates` (1–4,096), `limit` (1–1,024), `navBudget` (1–262,144 shared A* expansions) and 16,384 rays per query. Ties break deterministically by total score descending, stable ID ascending, quantized millimetre position, then generator index. Each returned candidate includes a per-criterion `breakdown`.

## Bounds and verification

Profiles, agents and targets have no fixed limit. A policy holds up to 1,024 modes and 4,096 transitions, and a spot has a capacity of 1 to 1,024. Use selective targets, a lower `most` and staggered intervals for crowds.

Run `./scripts/with-env venom test --release plugins/npc/src/npc_tests.blood` for generation safety, visibility, controlled sharing, declarative policies, interrupts, utility scoring, automatic traces, claimable spots, world-transform inheritance and rollback. Run `./scripts/with-env venom test --release plugins/npc/src/world_plugin_tests.blood` for 3D navmesh squad slots, scored `spots` queries, replay, `npc.policy.*` and offline and live `npc.spots`. Run `python3 tests/e2e/npc_ai.py` for the executable example, actor inspection through the CLI, MCP and a script, snapshot restoration and verified recording replay.

