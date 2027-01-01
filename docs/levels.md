# Scripted levels

Use `level.configure` to partition a scripted game's scene into independent levels. A transition replaces gameplay, navigation, rigid bodies, actor bindings and scenery at one fixed tick. The outgoing level keeps running during prefetch. The game script decides how to unlock a destination, which values to transfer and when to restart.

For integer cell coordinates, directional prefetch, rebasing and mission progress while unloaded, see [World cells and distant activity](cells.md). To keep a bridge deck or barrier collidable through a handoff, see [Physical crossings between world cells](cell-collision.md).

## A two-room example

In a blank project send these `scene.patch` operations together with a `script.set` for the `game` module below. The existing opening camera and one actor are shared. Press Space to collect a pass, E to travel, R to restart the current room or Q to cancel a pending transition.

```json
[
  {"op":"game.set","field":"play","value":{
    "state":{"pass":false},"controls":{"move":false,"actions":[
      {"id":"collect","key":"Space"},{"id":"travel","key":"KeyE"},
      {"id":"restartRoom","key":"KeyR"},{"id":"back","key":"KeyQ"}]}}},
  {"op":"create","id":"hero","at":[0,1,4],"components":{
    "Driver":{},"Body":{"kind":"kinematic"},
    "Visual":{"kind":"box","size":[0.7,1.8,0.7],"color":"#EDE7BD"}}},
  {"op":"create","id":"key","at":[0,2.5,-1],"components":{
    "Driver":{},"Collider":{"radius":1.2},
    "Visual":{"kind":"box","size":[7,5,1.4],"color":"#E55525","bevel":0.25}}},
  {"op":"create","id":"gate","tags":["vault"],"at":[0,3,-1],"components":{
    "Driver":{},"Body":{"kind":"static"},"Collider":{"radius":2},
    "Visual":{"kind":"sphere","size":[6,6,6],"color":"#138AD0","segments":32}}},
  {"op":"level.configure","value":{
    "version":1,"initial":"shore","shared":["camera","hero"],
    "references":["hero","key","gate"],"leadTicks":3,"cancelInput":"back",
    "scenes":{
      "shore":{"state":{"place":"Shore"}},
      "vault":{"tags":["vault"],"state":{"place":"Vault"},
        "terrain":{"elevation":0.3,"turf":"#315B6D"},
        "environment":{"vegetation":0,"fog":0.12,"sun":[0.3,0.8,-0.5]}}
    }
  }}
]
```

```venom
@derive(std.Json)
pub struct State { pub pass: bool = false }

@derive(std.Json)
struct Reference { status: str }

@derive(std.Json)
struct Refs { gate: Reference }

@derive(std.Json)
struct Pending { to: str }

@derive(std.Json)
struct Level { id: str, pending: Option<Pending> = .None, refs: Refs }

@derive(std.Json)
struct Hud { room: str, pass: bool, gate: str }

@derive(std.Json)
struct Restart { to: str }

@derive(std.Json)
struct Carry { entities: Vec<str>, state: Vec<str> }

@derive(std.Json)
struct Spot { translation: [f32; 3], stop: bool }

@derive(std.Json)
struct Place { hero: Spot }

@derive(std.Json)
struct Travel { to: str, carry: Carry, place: Place }

pub fn step(mut s: State, mut f: pe.Frame) {
    let .Some(level) = f.level<Level>() else { return }
    let here = level.id
    let shore = here == "shore"
    if shore && f.pressed("collect") { s.pass = true }
    f.ui(Hud { room: here.clone(), pass: s.pass, gate: level.refs.gate.status.clone() })
    if level.pending is .Some(_) { return }
    if f.pressed("restartRoom") {
        f.level_to(Restart { to: here })
    } else if (s.pass || !shore) && f.pressed("travel") {
        f.level_to(Travel {
            to: if shore { "vault" } else { "shore" }
            carry: Carry { entities: ["hero"], state: ["pass"] }
            place: Place { hero: Spot { translation: [1.0f32, 1.4f32, 4.0f32], stop: true } }
        })
    }
}
```

In a headless run send `collect:1` on tick 1 and `travel:1` on tick 2. The request becomes pending at tick 2. Tick 5 is the first tick of the vault. Both `play.inspect` and `run.inspect` expose the active level. Check `level.refs.key.status` for `unloaded`, `level.refs.gate.status` for `loaded` and `state.pass` for the transferred value.

## Authoring and inspection

- The version 1 catalog lives at `game.play.levels`. Use `level.configure` to replace it, `level.set` to replace one definition, `level.remove` to remove a definition or `level.clear` to return to one combined scene. A catalog can have 1–32 levels. The project retains its usual stable entity IDs and asset references.
- A level selects scene roots using `roots` or any matching `tags`. Children follow their root. Unassigned roots belong to `initial`. Shared roots exist in every level as fresh templates. A root cannot belong to conflicting sets. Removing a level sends its unassigned roots back to the opening level. When [`game.play.sdk.sceneGraph`](scene-graph.md) is enabled (or `sdk.version >= 2`), child entities inside a level's roots may host live `Driver` behaviors, kinematic/static `Body` colliders, `Light`s, and `Emitter`s uniformly.
- `camera` selects an active Camera by ID. Otherwise the first level-local camera wins, followed by a shared camera. `terrain` and `environment` are optional complete overrides with their ordinary schema defaults. `state` overlays the opening game state by top-level field. Rules, typed schemas, controls, UI and sound banks are common to the project.
- `level.inspect` reports counts, required assets, scripts and package folders. Supply `source:true` for the configuration. `level.members` pages through the effective hierarchy of one `id`. `terrain.sample`, `navigation.path`, `geometry.query`, `geometry.sample` and the authored [3D navigation operations](navigation.md) take an optional `level`, defaulting to the opening level. `play.actors`, `navigation.query` and `physics.query` inspect the actual resident run. Route expectations support `"level":"vault"`, `"level/refs/key/status":"unloaded"` and `"events/level.loaded":1`.
- Each level uses its own collision and navigation scope. A level with no `navigation` block inherits `play.navigation`. Call `navigation.configure` with a `level` to override the bake. A held `navigate` goal can name a destination in another level with `toLevel`. See [destinations in another level](navigation.md#destinations-in-another-level). Joints need two co-resident bodies. Light links must remain local or shared. An opening camera, valid initial state and valid physical layout are checked before publication. A changed scene assignment is part of recording compatibility.

## Runtime contract

`f.level<T>()` reads the current level into a type of the script, with the fields `id`, `serial`, `entered`, `pending`, `last` and `refs` that it names. On the initial level, `serial` is 1 and `entered` is 0. A request chooses `to` and may set `leadTicks` from 1 to 600. The default is two ticks. The first destination tick is `requested + leadTicks`. The world script makes the request with `f.level_to(request)`. Send one request per passage. Send a request with `cancel: true` before activation to withdraw it. An optional positive `cancelInput` axis also cancels on the boundary itself. It is recorded as normal player input.

Use the current ID to restart a level. By default it receives fresh actors and opening state. A request may transfer up to 128 active shared actor IDs in `carry.entities` and 128 top-level fields in `carry.state`. The engine samples their values at the end of the last source tick. A name in `carry.state` that the state doesn't have stops the tick of the request with an error. Optional `place` entries give carried actors a new world-space `translation`, XYZW `rotation` or `stop:true` to clear linear and angular velocity. Placing an uncarried actor fails.

Carried actors preserve pose, animation, active physical motion, SDK components, generations, binding state, private random streams, owned timers and still-valid NPC facts. Contacts, support surfaces, pending sounds, query results and uncarried actor data are discarded. Pending SDK messages survive only between two carried owners. Set `carry.camera`, `carry.weather`, `carry.worldTimers` or `carry.worldStreams` to preserve those world-level values. Held controls and the simulation clock continue across the boundary. Without them the new level has its own weather, the world script has no timers and its random streams begin anew. A game that is compiled into the player with a [private state](daemon.md) keeps that state itself, so it has to reset what belongs to a level when `level.entered` changes.

The `references` list tracks up to 128 entity IDs, including unloaded ones. Each entry of `refs` has `id`, owning `level` or null for shared roots, `status` and an optional typed `handle`. Static decor has no actor handle. A pooled actor can be `inactive`. Handles survive transfer. A recreated actor gets a fresh generation, so an old reference stays stale after a return visit. Behaviors can read `f.level<T>()` with `read:["Level"]` and request a transfer using `f.request("travel", …)` with the value `{"type":"transition","value":{"to":"vault"}}` and `write:["Level"]`. Multiple requests in one tick conflict.

The engine emits `level.requested`, `level.unloaded`, `level.loaded`, `level.cancelled` or `level.failed`. Failed destination initialization and transfer checks keep the entire outgoing world available. `last` gives the source, destination, tick, status and optional reason. A gameplay script exception stops the tick before publication and leaves the previous committed clock, poses and navigation intact.

## Loading, cancellation and recovery

A request at tick `t` commits on `t + leadTicks`. The default lead is two ticks. A request can override that value with any integer from 1 through 600 within the run's limit. A headless run starts one native worker to prepare the next level. On browsers the game worker prepares the CPU state while it fetches the required scenery. Either host can reconstruct the candidate from the same immutable catalog when replaying. The loader and its wall-clock measurements stay outside the recording. A run that starts over takes its opening level as it was, if the world is streamed or the run has not left that level yet. A menu that starts play this way costs little.

The static export contains a small `levels.json` index. Scene descriptions, validated plugin bytes, input rules and other replay dependencies stay in `world.json` and `orders.venom`. Each level has a separate foundation mesh, material set, optional sky and detail pages. Only the opening level contributes those resources to startup transfer. The browser validates lengths and SHA-256 hashes before staging WebGPU resources. A successful swap drops the old gameplay and navigation, frees outgoing GPU resources and discards obsolete page responses. Checkpoints still keep the state needed for bounded backward seeks.

If a required file is late, the player continues displaying the old world at the tick before activation. The simulation accumulates no missed ticks. File attempts time out after ten seconds and retry with delays capped at eight seconds. The same holds for up to a minute while pipelines that the new level opens with are still compiling. That can happen soon after the game starts, and for the first level with simulated cloth or hair, because every surface pipeline is then compiled again. The player begins as soon as the level's scenery file has arrived. The first level with 1K or 2K maps or with streamed tiles does not wait: it draws from its 512 maps until those pipelines are ready. A failed fetch or GPU allocation never selects another quest branch. A positive `cancelInput` at the boundary cancels the transition even while waiting. The input appears in the replay like any other action. Before that boundary a script can cancel the request. Set a cancel binding on games that need an escape from prolonged outages.

Portable interfaces can display `v.game.level.id`, `v.game.level.pending` and `v.game.level.last`. Named camera commands use the resident level's lenses. Save restore and seek prepare a private recorder cursor, then replace the old view after the required resources arrive. A corrupt save or failed restore keeps the outgoing recorder, presentation and camera. Use `inspect().persistence.error` to check why a saved game failed to load. The next restore request clears that error. Background stream retries instead appear in `inspect().errors` and the `retrying` event. Replay starts at tick zero and stops at the saved horizon.

- Call `runtime.query` with `parts:["gameplay","entities"]` to inspect the playing world. `runtime.capture` records the live frame. Use `view.diagnose` with a sealed build, recorded run and target tick to inspect a transition without moving the live recorder.
- The browser player's `inspect().metrics.levels` holds recent loading phases, destination ID, attempt number, activation tick, wait time and GPU preparation time. Timings are observations only. Bound external tests by a wall-clock timeout.
- For a custom Wasm host, read `Game.levelStatus()` and `Game.levelHeader()`. Use `Game.prepareLevel()` during prefetch. Stage the destination with `Renderer.prepareLevel` before the activation tick. Commit with `Renderer.commitLevel` after the active serial changes. It returns true if everything loaded stays, as in [another region of a streamed world](#streamed-worlds). Material requests then go on, and the coarse materials and the sky need no upload. See `web/levels.mjs` for disposal, cancellation, held frames and restore handling. Finish active offline film capture before swapping level resources.

### Desktop level previews

In a desktop source project, send a platform command named `menu` with the destination ID in `data.level` to preview a discrete level. Send `start` to play it. A preview opens the level at tick zero without advancing its simulation.

While the player prepares a requested preview in the background, `game.level.id` still names the visible level. Show the selection using `game.loadingLevel ?? game.level.id`. The optional `loadingLevel` field names only an explicit request. A newer preview replaces that request. Pressing Start during the wait launches the requested level when ready.

With enough graphics memory, a compatible discrete GPU can keep the current stage and one previous stage. A two-level menu can prepare its only other choice before a click. Larger menus prepare a destination on demand. After choosing three different levels, returning to the first may require another load. Each launch starts a fresh simulation and restores [saved progress](progress.md).

## Streamed worlds

A cell grid with `cells.stream` turns the catalogue into one continuous world. Cells near the focus load and release by distance in a single runtime, and travel needs no transition. The `id` of the level stays the cell the region opened at. Its `stream` reports the frame origin, the focus cell, live, pending and released cells with reasons, parked actors and counts of rebases. A request accepts any named or implicit cell in `to` (`c{x}_{y}_{z}`) and opens a fresh region there. References to cell-owned actors read `loaded` while their actor is present. `cells.stream.stamps` accepts both flat and nested [Scene Graph prefabs](scene-graph.md) and composes static child colliders automatically into per-cell streamed navmesh tiles. See [streamed worlds](streaming.md).

The browser keeps the verified scenery, foundation, base materials and sky for the current streamed world. Selecting another region with the same shell, including returning to the initial region, prepares the destination from those bytes. It commits on the recorded tick and requests the new cells. The renderer keeps the models, textures and sky it has loaded, in both players, and renews only what depends on the place: lamps, shadows, fog, clouds, particles and bounce light. The level report counts decoded package bytes even when `reused` is true and `fetchMs` is zero. Distinct package folders still fetch their own content. Reloading the page starts a new worker.

## Verification

Run `./scripts/with-env venom test --release packages/world/src/cell_clocks_tests.blood packages/world/src/level_plan_tests.blood packages/world/src/world_tick_tests.blood` and `node tests/unit/levels.test.mjs`. The first ones exercise which level owns an entity, carried actors and cameras, explicit placement, timers, cancellation and replay. The worker tests exercise timeout, late responses, allocation rejection and rollback.
