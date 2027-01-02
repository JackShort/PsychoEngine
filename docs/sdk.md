# Authoring gameplay in Venom

A project defines its controls, components, events, behavior bindings and visual interface. The engine validates write requests and advances fixed ticks at 60 Hz. Authoring calls change the project. A gameplay module is a Venom file with functions that the engine calls in a tick. Its only persistent data is engine-owned state, references, timers, inputs, messages, components and random streams.

See [shared libraries](libraries.md) for reusable gameplay functions and the inventory, ability, dialogue and quest kit, and [Composable Scene Graph](scene-graph.md) for nested multi-entity prefabs, hierarchy traversal, `sendUp`/`sendDown` events, and uniform subtree simulation.

## Build a working example

Run these from the engine directory after building the CLI and Wasm player. Choose an unused output directory. The Python client sends the same operations exposed over MCP. `scripts/author.py` expands shared project files, calls `project.create` with the blank template, submits a Venom program to `script.run`, installs UI via `ui.set`, syncs the workspace, builds, verifies, exports and plays the project's routes.

```sh
python3 scripts/author.py tests/fixtures/echo.venom --out target/example-echo --browser
python3 tests/e2e/sdk.py --folder target/gate-12
```

The [project](../tests/fixtures/echo.venom) binds one pressure-plate behavior to two pads. Its [game script](../tests/fixtures/echo.game.venom) records motion, allocates a copy and sends it the path. A [rewind behavior](../tests/fixtures/echo.modules/rewind.venom) consumes positions in reverse, holds for a configurable duration and expires. The [interface](../tests/fixtures/echo.ui/game.jsx) shows the remaining time and the state of each pad. The project's scripts own the rule for opening the gate. Hold Space, move right with D, stop on the far switch and release Space.

The full test copies one host and player into a temporary directory to keep its two exports on the same inputs. It compares the SHA-256 hashes of the CLI, Wasm module, browser scripts and supporting files before and after the test. See `sdk-proof.json`, `wasm.json`, `evidence.json` and `controls/` under your chosen folder. `--native` skips the browser portions.

## Install rules and behaviors

Store a world script with `script.set`. The game’s `rules` field selects it. It has a public `State` and a `step`:

```venom
@derive(std.Json)
pub struct State { pub open: bool = false }

pub fn step(mut s: State, mut f: pe.Frame) {
    if f.pressed("record") { s.open = !s.open }
    f.set_visible("gate", !s.open)
}
```

Install a typed configuration at `game.play.sdk`, with a positive version and maps of `components`, `events` and `behaviors`. The example uses object, array, boolean, number, integer, reference and vector schemas. Defaults initialize omitted fields. An invalid value aborts the tick. Omit absent properties or use an allowed null.

The example's scripts have the other form that the engine takes: `step(state: str, input: str) -> Result<str, str>`, which gets JSON and returns JSON. It is what a new project starts with. An interpreter runs it, so it has only a part of Venom: `let`, `if`, `for` over ranges and lists, arithmetic, constants, texts of every kind, and reading its input with `std.json.Cursor` or `std.json.Value`. It has no functions of its own. A game does not start with anything else in such a script, and `qa.check` and `run.start` name the line. The rest of this page uses the form above, in which the compiler checks every name and type. The functions of `pe.Frame` are in [`packages/pe-play/src`](../packages/pe-play/src).

Each behavior maps a module name to an installed script and declares the callbacks, params, private state, component read/write lists, event publish/subscribe lists, update interval, priority, batch mode and work limit. A Driver attaches a named binding to an actor, with a module and its params. Multiple actors can share one module. See [linkage.venom](../plugins/modeler/src/linkage.venom) for a batched example.

```venom
@derive(std.Json)
pub struct State { pub down: bool = false }

@derive(std.Json)
struct Plate { player: bool, copy: bool }

pub fn on_trigger(mut me: pe.Own<State, pe.Plain>, mut f: pe.Frame, hit: pe.Contact) {
    if f.is(hit.other_name, "player") { me.state.down = hit.phase != pe.PHASE_END }
}

pub fn on_batch(mut all: Vec<pe.Own<State, pe.Plain>>, mut f: pe.Frame) {
    for i in 0u64..all.len() {
        f.speak_for(all[i].owner)
        f.write(f.me(), "Plate", Plate { player: all[i].state.down, copy: false })
    }
}
```

Set `"batch": true` on the behavior, declare the component `Plate` with its two boolean fields, and give the behavior write access to it when adapting this fragment. A behavior with settings has a `pub struct Params` and takes `pe.Own<State, Params>`. The runnable project uses both actor roles and suppresses redundant changes.

## Preserve binary32 values

A script says how wide each number is. An `f32` field of a state, a component or a message keeps its exact bits when it is stored and read again, so small offsets, weights and velocities reach a simulation plugin unchanged. For example `-0.01158689334988594` keeps its binary32 bits across a component write and read. A true zero and a small nonzero signal such as `1e-10` remain distinct. A project may still have `game.play.sdk.preserveF32`. It changes nothing.

## Choose the world actor view

A script reads the actors in place. `f.pose(who)`, `f.body(who)` and `f.look(who)` look at one row, and nothing is prepared or copied for an actor that the script does not ask for. So there is no view to choose. A project may still have `game.play.sdk.actorView`. The engine accepts it, and it changes nothing.

Set `game.play.sdk.jointReadings` to `false` when no script reads `f.joint` or `f.joints`. The engine then does not measure the named joints. `f.joints()` is empty and `f.joint(id)` is `.None`. Every ragdoll in a scene has 15 of them, awake or not, so this adds up in a battle with many soldiers. Broken joints are still reported, and scripts can still tune, add and remove joints.

Use `run.profile` to compare `rows[].scriptMs` and `rows[].instructions` of the modules.

### Without the SDK

A world script of a game without `game.play.sdk` can read and move every actor as well. `game.play.actorView` is accepted too, and changes nothing.

## Execution contract

[`pe.Frame.physics_time_scale`](physics.md#slow-or-hold-rigid-bodies-in-venom) slows or holds rigid bodies for one tick while camera and input stay responsive.

- The world entry is `step(mut s: State, mut f: pe.Frame)`. A `start() -> State` may make the first state. Read `f.tick`, `f.dt`, `f.input(name)`, `f.pressed(name)`, `f.released(name)`, `f.ui_events<T>()`, `f.weather<T>()` and, when the player has stored some, [`f.progress<T>()`](progress.md). Analog actions use normalized values. Only the world script can call `f.ui`, `f.camera`, `f.views`, `f.set_weather`, `f.rumble` and `f.set_progress`. Every script can move actors, play sounds and [sequences](cutscenes.md), and call `f.event` and `f.finish`. See [controllers and rumble](multi-view.md#rumble) and [split screen](multi-view.md#split-screen). Start with [scene.venom](../examples/programs/lib/scene.venom) for authoring helpers.
- `f.subtick(name)` tells the world script and behaviors when in the tick an action began, from 0 to 1. It is `.None` in a tick where the platform measured nothing. Pass it on as `subtick` of a `pe.Ray` to test against bodies where they stood at that moment.
- Entity callbacks include `on_spawn`, `on_start`, `on_enable`, `on_disable`, `on_destroy`, `on_tick`, `on_batch`, `on_message`, `on_timer`, `on_contact`, `on_trigger`, `on_marker`, [`on_sequence`](cutscenes.md), `on_decide` and `on_decide_batch`. The list `hooks` of a behavior has the same names as `onSpawn`, `onTick` and so on. Decision cadence can differ from ordinary updates. Contacts come from committed physics. Each callback gets its own `me.state` and `me.params`, and `f.me()` is its actor.
- What a function keeps in a local value is gone after the call, so keep things in the state. A script has no global variables.
- Read a component with `f.read<pe.Id, T>(id, name)` or `f.read_many<T>(ids, name)`. `T` is a struct with `@derive(std.Json)` and the fields that the script needs. Use `f.query(pe.Query { near: .Some([0.0f32, 0.0f32, 0.0f32]), radius: .Some(5.0f32), limit: 12u32 })` for distance-ordered rows with deterministic ID tie breaks. Query results describe a frozen world. Apply changes through `f.write`, `f.add`, `f.remove`, `f.change`, `f.enable` and the `f.set_…` functions. The host checks declared access, schema and target generation. Give a `radius`, `min` or `max` where many behaviors search: such a query looks only at the actors nearby.
- A prefab pool reserves a bounded number of slots in the build. Slots are sorted by ID. A request consumes its slot for the remainder of that staged tick, including other modules and later batches. A failed tick releases every reservation. `f.spawn(pool)`, `f.spawn_at(pool, place)` and `f.spawn_with(pool, fields, components)` return a generational reference, and `f.destroy_me()` retires its owner. Check `f.valid(id)` before using old references. Exhaustion aborts the tick, so ask `f.free(pool)` first. Spawned actors need a declared pool, so an unbounded runtime object store is unavailable.
- Use `f.emit(name, data)` for subscribers, `f.send(who, name, data)` for the bindings of an actor that subscribe, `f.send_to(who, binding, name, data)` for one binding and `f.send_world(name, data)` for the game. Schedule by tick with `f.schedule(key, delay, data)` or `f.schedule_every(key, delay, interval, data)`. Use `f.cancel(key)` and `on_timer` for cancellation and delivery. `pe.Plain {}` stands for no data. `f.draw()` and `f.draw_from(stream)` advance one saved random stream.
- A binding can name actors to `watch`: `"bindings": {"rams": {"module": "rams", "watch": ["digger.boom", "digger.stick"]}}`. Its `on_tick`, or `on_batch` in batch mode, then waits for a tick in which one of them moves, because its body has a speed or because something put it elsewhere in the tick before. The check is made outside the script, so any number of bindings that watch things at rest cost next to nothing. Messages, timers and contacts still arrive. Schedule a timer for the next tick if something is left to do once they have stopped.
- Change an actor's animation through the Animation or presentation data, respond to markers, and use `f.sound(cue, options)` for timestamped playback. `f.emit_sound` supplies NPC hearing. The simulation never needs permission to open an audio device.
- Override individual material slots on any actor at 60 Hz with `f.set_field(who, "materials", value)` (or by writing `materials` through the `Visual` component). Target slots by authored material name (e.g. `"hands"`, `"screen"`), piece index (`"0"`..`"31"`), or wildcard (`"*"`), patching `tint`, `emission`, `emissionColor`, `opacity`, `roughness`, `metallic`, `wetness`, `uvOffset`, and `uvScale`. Pass null for a slot to remove its override or null for an individual field to reset it. See [Dynamic per-instance material overrides](materials.md#dynamic-per-instance-material-overrides).
- A reload may supply `migrate(old: std.json.Value, from: u32) -> State` and `on_reload`. Migrations must be pure. A failed migration leaves the active simulation and input ledger in place. Keep both module revisions when replaying an epoch change.

### Names a script cannot use

Gameplay scripts must give the same result on every machine and in every replay, so the engine refuses what could break that:

- `std.time`, `std.perf`, `std.rand` and `std.uuid`. Use `f.tick` for time and `f.draw()` or `f.draw_from(stream)` for randomness.
- Files, the network, threads and the machine: every part of `std` other than numbers, text, bytes, JSON, collections and sorting. Of `std.mem`, `replace`, `take` and `swap` are allowed.
- `unsafe`, `extern`, `provide`, `asm`, `dbg`, `black_box`, `allow_ffi`, `namespace`, `test`, `Package` and `Workspace`, and attributes other than `@derive`, `@inline`, `@overflow`, `@caller`, `@deterministic`, `@repr`, `@must_use` and `@cold`.

The error comes from `script.set`, with the script and the line: ``script 'game': Line 5: a script may not use `std.time`: count f.tick, since a game runs in the same way at any speed``.

The words are free in comments and in the text of a string. Code inside `${}` is checked like any other code.

`ui/game.jsx` is not Venom. It runs in an interpreter for a [part of JavaScript](portable-ui.md#formatting-and-resources) without a clock, random numbers or timers.

### Where a script can keep values

Keep every value that must last beyond the tick in the script's `State` or in components. Seek, replay, save and load restore those and nothing else. A script has constants and functions at the top of its file, and no variables there: the compiler refuses `priv let kept: u32 = 0u32`. Put helpers in the same file or in [another script of the game](libraries.md).

### Composable Scene Graph (`sdk.sceneGraph`)

Set `game.play.sdk.sceneGraph: true` (or `game.play.sdk.version >= 2`) to opt in to uniform subtree simulation while keeping existing v1 games and recordings bit-identical. When enabled:

- Child entities compose authoritative world transforms top-down from their parent chain and host live `Driver` behaviors, kinematic/static `Body` colliders & sensors, `Light`s, and `Emitter`s uniformly. Writes to a child's `Transform` are applied in parent-relative local space.
- The frame has deterministic read-only tree traversal (`f.parent(who)`, `f.children(who)`, `f.ancestors(who)`, `f.descendants(who, pe.Below {})`, `f.find_child(who, name_or_tag)`) over the frozen tick view, and behaviors automatically have control over descendants in their own subtree without hardcoded entity IDs.
- Hierarchy-scoped events bubble up ancestors via `f.send_up(name, data, reach)` and broadcast deterministically down descendants via `f.send_down(name, data, pe.Reach { max_depth: .Some(2u32), tags: ["lamp"] })`, subject to the same schema and publish/subscribe checks as `f.send` / `f.emit`.
- Prefab pools backed by nested prefab trees (`prefab.define` with `tree` + `prefab.pool`) reserve multi-entity subtrees; `f.spawn_with(pool, fields, overrides)` atomically activates the entire hierarchy with per-node overrides and returns the root handle, while `f.destroy_me()` atomically retires the whole subtree. See [Composable Scene Graph](scene-graph.md) for full details and examples.

### Spawning in a batch

The engine processes owners in stable order. A later owner's lifecycle hooks, timers, messages, contacts, animation markers or decisions can consume a pool slot before its update. When a module can spawn, the scheduler can therefore split `on_batch` at these boundaries. Iterate over every supplied row in order. Tick-only rows can run together. Do not derive identity from the number of callbacks or the size of a batch.

```venom
@derive(std.Json)
pub struct State { pub latest: Option<pe.Id> = .None }

@derive(std.Json)
struct Heat { amount: f64 }

pub fn on_start(mut me: pe.Own<State, pe.Plain>, mut f: pe.Frame) {
    let child = f.spawn_at("spark", [1.0f32, 2.0f32, 3.0f32])
    f.write(child, "Heat", Heat { amount: 42.0f64 })
    f.send_to(child, "burn", "ignite", 42.0f64)
    me.state.latest = .Some(child)
}
```

Declare `spark` as a pool, give its prefab a `Heat` component and a `burn` binding subscribed to `ignite`, and declare the creator's spawn, write, publish and state schemas. A `pe.Id` has the number of an actor and its generation. A copy preserves identity. Editing a copy cannot redirect an already submitted command.

Within the spawning tick only the creating context may address the new generation. It may submit authorized writes, send a message, or retire that generation. Reads still describe the last commit. In that view `f.valid(child)` is false and `f.read<pe.Id, Heat>(child, "Heat")` is `.None`. After commit the ordinary controls and component grants apply, including for the creator.

An entity created and retired in the same tick never enters a committed view. It consumes its generation and reservation, receives no lifecycle callbacks, and leaves no pending deliveries. Duplicate retirement aborts the whole tick. See the [serial and batch checks](../packages/world/src/script_rule_tests.blood).

### Calls on several threads

The scripts of a tick run one after another on one thread. The world script runs first. Then each behavior gets one call for all of its owners, by `priority` and then by name. Every call reads the state from before the tick, so a behavior does not see what another one did in the same tick. Commands are checked and carried out after the last call, in the order of the calls. Only the free slots of a pool change in between: a slot that an earlier call took is gone for the later ones.

A batch has up to 128 owners. It saves work when the owners share a query or a table. Its step budget is for the whole batch, and a single call has the budget for itself. With a few hundred owners or more, measure both.

A script with many units of its own, such as the fighters of a crowd, can share the work on them out with `f.each`:

```venom
f.each(mut me.state.units, |i, mut unit, mut f| march(mut unit, plan, mut f))
```

Each row can change only itself and sees everything else as it was before the call. So copy what the rows need to know of each other first. The work can read, cast rays, ask and give commands. These join the tick in the order of the rows, which makes the result the same on 1 thread and on 8. Draw random numbers, spawn and call another `each` before or after it: within the work they end the tick with an error. Questions to the engine, such as rays, wait for each other, so a step that does little else gets no faster. A tick with a counted step budget runs the rows one after another.

## Query a committed view

A behavior declares each readable component. Spatial filters also require `Transform`. What `f.read`, `f.read_many` and `f.query` return is a copy. Editing it does not affect a later query in the same batch. Use `f.write` to stage a validated change. Spawned handles become readable in the next committed view.

```venom
@derive(std.Json)
pub struct State { pub nearest: Option<pe.Id> = .None, pub height: f64 = 0.0f64 }

pub fn on_tick(mut me: pe.Own<State, pe.Plain>, mut f: pe.Frame) {
    let group = f.query(pe.Query {
        tag: .Some("runner"), near: .Some([1.0f32, 0.0f32, -4.0f32]), radius: .Some(12.0f32)
        has: ["Transform"], limit: 3u32
        measures: [
            pe.Measure { name: "height", path: ["Transform", "translation", "1"] }
            pe.Measure { name: "speedY", path: ["Body", "velocity", "1"] }
        ]
    })
    me.state.nearest = if group.rows.len() > 0u64 { .Some(group.rows[0].id) } else { .None }
    me.state.height = group.totals[0].mean
}
```

This query reads `Transform` and `Body`. `count` covers all matches. `rows` has up to three, with distance in metres and ties broken by ID. `truncated` reports whether more rows exist. `limit: 0u32` requests only the summary. `measures` run over the entire selection before the limit. `totals` has one entry for each of them, in their order, with `samples`, `missing`, `sum`, `min`, `max` and `mean`. Without samples the statistics are 0, so look at `samples` first. A component that is absent on a particular actor adds to `missing`. An unreadable component, non-numeric present value, malformed bound or unknown filter fails the tick with `invalid_query`.

A path has at most eight segments. The row limit is from 0 to 65536. Omitted limit is 64. Use `f.request` and read `f.result<T>(key)` on the next tick for host physics, terrain, water and navigation queries.

### Continue a page across transports

Keep the same run, committed tick, filters, field order and limit when continuing `play.actors` with a returned `cursor`. The order of object properties in JSON can change when switching between CLI, MCP and authoring scripts. Array order and the values still matter. If the game advances, start a new query. The transport regression checks all 24 orders and stale cursors.

## Debug and verify

Use `search`, `describe` and `guide` from the current engine. Inspect a particular tick with `play.inspect`, `play.actors`, `play.bindings`, `run.events` and `run.profile`. Mark workload regions with `f.span_begin("movement")` and `f.span_end("movement")`, and record numbers with `f.gauge`, `f.track` and `f.counter`. Native replay profiles attribute script time, call counts, steps and commands to modules. A step is one round of a loop or one call of a function.

Use `run.snapshot`, `run.restore`, `run.seek`, `run.fork` and `run.reload` at committed boundaries. Send the observed `expectedTick` with each mutation and a unique `requestKey`. Replay the identical key and arguments after an uncertain response. Branch before applying a different input. Keep every call bounded. The `budget` of a behavior is at least 64 steps per dispatch, including a batch, and 50,000 if it says nothing. The world host also limits the steps that all calls of a tick reserve, serialized data and result counts. A failing callback pauses at the previous committed tick. Its partial component writes, audio requests and events do not enter the ledger. A loop without end stops the tick with `the script did not end after its steps`, the owner and the line.
