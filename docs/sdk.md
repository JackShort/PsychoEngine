# Authoring gameplay with Psychoscript

A project defines its controls, components, events, behavior bindings and visual interface. The Rust runtime validates write requests and advances fixed ticks at 60 Hz. The authoring VM submits async tool calls. A gameplay module returns synchronous handlers. Its only persistent data is engine-owned state, references, timers, inputs, messages, components and random streams.

See [shared libraries](libraries.md) for reusable gameplay functions and the inventory, ability, dialogue and quest kit, and [Composable Scene Graph](scene-graph.md) for nested multi-entity prefabs, hierarchy traversal, `sendUp`/`sendDown` events, and uniform subtree simulation.

## Build a working example

Run these from the engine directory after building the CLI and Wasm player. Choose an unused output directory. The Python client sends the same operations exposed over MCP. `scripts/author.py` expands shared project files, calls `project.create` with the blank template, submits a Psychoscript program to `script.run`, installs UI via `ui.set`, syncs the workspace, builds, verifies, exports and plays the project's routes.

```sh
python3 scripts/author.py tests/fixtures/echo.psy --out target/example-echo --browser
python3 tests/e2e/sdk.py --folder target/gate-12
```

The [project](../tests/fixtures/echo.psy) binds one pressure-plate behavior to two pads. Its [game script](../tests/fixtures/echo.game.psy) records motion, allocates a copy and sends it the path. A [rewind behavior](../tests/fixtures/echo.modules/rewind.psy) consumes positions in reverse, holds for a configurable duration and expires. The [interface](../tests/fixtures/echo.ui/game.jsx) shows the remaining time and the state of each pad. The project's scripts own the rule for opening the gate. Hold Space, move right with D, stop on the far switch and release Space.

The full test copies one host and player into a temporary directory to keep its two exports on the same inputs. It compares the SHA-256 hashes of the CLI, Wasm module, browser scripts and supporting files before and after the test. See `sdk-proof.json`, `wasm.json`, `evidence.json` and `controls/` under your chosen folder. `--native` skips the browser portions.

## Install rules and behaviors

Store a world script with `script.set`. The game’s `rules` field selects it. Install a typed configuration at `game.play.sdk`, with a positive version, optional `stateSchema`, and maps of `components`, `events` and `behaviors`. The example uses object, array, boolean, number, integer, reference and vector schemas. Defaults initialize omitted fields. An invalid value aborts the tick. Omit absent properties or use an allowed null. `undefined` is not a serializable value.

Each behavior maps a module name to an installed script and declares the callbacks, params, private state, component read/write lists, event publish/subscribe lists, update interval, priority, batch mode and work limit. A Driver attaches a named binding to an actor, with a module and its params. Multiple actors can share one module. See [plate.psy](../tests/fixtures/echo.modules/plate.psy) for a batched example.

```js
function onTrigger(c, hit) {
  if (hit.otherId === "player") c.state.down = hit.phase !== "end"
}
function onBatch(frame, rows) {
  for (const c of rows) c.write(c.me, "Plate", { player:c.state.down, copy:false })
}
return { onTrigger, onBatch }
```

Declare the boolean field `down` with default false and write access to `Plate` when adapting this fragment. The runnable project uses both actor roles and suppresses redundant changes.

## Preserve binary32 values

Set `game.play.sdk.preserveF32` to `true` for scripts that exchange small offsets, weights, velocities or other binary32 values with simulation plugins. The option applies to gameplay replies, behavior state and synchronous scene requests in the same invocation. It is a project setting. A script cannot change the conversion policy in the middle of a step.

By default the engine rounds ordinary fractional results to eight decimal places to suppress last-digit arithmetic differences. With the option enabled it preserves an exact binary32 input. When decimal rounding would give a different binary32 number it uses the nearest binary32 value. Other results keep the original normalization. Integer identity, finite checks, number bounds and input budgets stay unchanged. For example `-0.01158689334988594` keeps its original binary32 bits across a component write and read. A true zero and a small nonzero signal such as `1e-10` remain distinct. The option is absent from serialized configurations when disabled, so an unchanged game keeps its previous behavior.

## Choose the world actor view

By default `step(f)` gets the full snapshot for receiving actors. Set `game.play.sdk.actorView` to request a narrower view. This can reduce input conversion when a world script drives many characters.

| Selection | What `f.actors` contains |
|---|---|
| `"none"` | An empty object. The world can still write actors by known ID and call compiled plugins. Use this mode for clocks and orchestration that need no actor reads. |
| `"handles"` | Handle, tags, layer and an empty component map. Allows identity and tag queries. |
| `{"ids":["courier"],"fields":["translation"],"components":[]}` | Only the active courier with its identity and position. |
| `{"fields":["translation","clip"],"components":[]}` | The same identity information plus selected top-level fields when available. |
| `{"fields":["velocity","worldCenterOfMass"],"components":["Transform","Vitals"]}` | Fields from the body, a built-in component and a declared game component. Requesting `Transform` also supplies translation for spatial queries. |

The optional `ids` list intersects the normal receiving set with up to 512 distinct actor IDs. Omit it for all receivers or use `[]` for none. Order has no effect. An inactive ID appears when it becomes active. A typo in a syntactically valid ID therefore returns no match. Invalid, duplicate or null IDs are rejected.

The world script sees the selected IDs in `f.actors` and `f.query`. For omitted actors, `f.valid` returns false and `f.ref` and `f.read` reject an unknown actor. Return `{actors:{companion:{translation:[1,2,3]}}}` to move a known actor without reading it. Scene queries and installed extension calls by known ID retain their usual scope and validation. With no other behaviors, the engine skips the excluded actor snapshots entirely.

Add `"joints":false` when the script never reads `f.joints`. The engine then neither measures the named joints for it nor hands them over. `f.joints` is empty and `f.joint(id)` returns null. Every ragdoll in a scene has 15 of them, awake or not, so this adds up in a battle with many soldiers. Behaviors still get theirs.

Add `"contacts":false` in the same way when it never reads `f.contacts`. Every body that touches another brings contacts, each piece of rubble too. `onContact` still runs in behaviors.

A missing field stays absent. `read` returns null for a component left out of the view. Behaviors retain their own declared reads. The projection changes neither permissions nor the 512 receiving actor limit. It never reduces the authoritative data available to `play.actors`. The ABI still applies its byte budget to each script frame.

Pose fields are `translation`, `rotation`, `scale`, `visible`, `clip`, `seconds`, `tint`, `emission`, `opacity`, `materials`, `sectionMask` and `data`. The engine skips the full physics and animation snapshot for roots using only these fields and no behaviors. Other supported fields include `animation`, `clipDuration`, `clipTime`, `clipEnded`, `markers`, `rootDelta`, `light`, `emitter`, `velocity`, `angularVelocity`, `mass`, `inertia`, `centerOfMass`, `worldCenterOfMass`, `autoInertia`, `grounded`, `enabled`, `movement`, `support`, `sleeping`, `wheels` and `navigation`. Complex projections still prepare the relevant complete snapshot before filtering.

Use `run.profile` to compare `rows[].inputBytes` and `vmTotals`. Omit the setting for existing games. The field was added after Core 176.

### Without the SDK

A game without `game.play.sdk` sets the same view as `game.play.actorView`. The values, the names of the fields, `ids`, `joints` and `contacts` are the ones above. `components` must stay empty, because these actors have none, and a project cannot set both places.

```json
{"play": {"actorView": {"fields": ["translation"]}}}
```

- Each actor in `f.actors` then has only the fields named, and its `handle` where the game has levels. Everything else about the frame stays as it is, `f.npc` and `f.hits` too.
- The engine does not prepare or copy what the view leaves out. For 1,000 walking characters whose script reads `translation` alone, handing the actors over and running the script took 14 to 15 ms a tick with all fields and 5 with one. For 100 it was 2.2 and 0.8 ms.
- The build refuses a script that reads a field it did not name, and says where: `game/main.psy:4:31 actors have no velocity here: add "velocity" to game.play.actorView.fields`. It follows `f.actors` of `step(f)` through constants and `const {translation} = f.actors.hero`. It cannot follow an actor into another function or a `let`. There the field is absent, as in the SDK.

## Execution contract

- The world entry is `step(f)`. Read `f.tick`, `dt`, `input`, `pressed`, `released`, `uiEvents`, `weather`, `state` and, when the player has stored some, [`progress`](progress.md). Analog actions use normalized values. A returned object can include `actors`, `ui`, `camera`, `views`, `weather`, `sounds`, `rumble`, `events`, `progress`, [`sequence`](cutscenes.md) and `finish`. See [controllers and rumble](multi-view.md#rumble) and [split screen](multi-view.md#split-screen). Start with [scene.psy](../examples/programs/lib/scene.psy) for authoring helpers.
- `subtick` tells the world script and behaviors when in the tick an action began, from 0 to 1, as in `c.subtick?.fire`. It is only there in a tick where the platform measured one. Pass it on as `filter.subtick` of a scene query to test against bodies where they stood at that moment.
- Entity callbacks include `onSpawn`, `onStart`, `onEnable`, `onDisable`, `onDestroy`, `onTick`, `onBatch`, `onMessage`, `onTimer`, `onContact`, `onTrigger`, `onMarker`, [`onSequence`](cutscenes.md), `onDecide` and `onDecideBatch`. Decision cadence can differ from ordinary updates. Contacts come from committed physics. Each context exposes private `state`, `params`, `me` and the tick's inputs.
- The context `c` is a new object in every call. What a script writes to it is gone afterwards, so keep things in `c.state`. The functions on it are the engine's own and are kept between calls. They can be taken off it, as in `const {change} = c`, or replaced on it for the rest of the call. A property set on one of them, as in `c.change.count = 1`, ends the call with a `TypeError`.
- Read a component with `c.read(handle, name)` or `c.readMany(handles, name)`. Use `c.query({near:[0,0,0], radius:5, columns:["Transform"], limit:12})` for distance-ordered rows with deterministic ID tie breaks. Query results describe a frozen world. Apply changes through `write`, `add`, `remove`, `change` and `enable`. The host checks declared access, schema and target generation. Give a `radius`, `min` or `max` where many behaviors search: such a query looks only at the actors nearby.
- A prefab pool reserves a bounded number of slots in the build. Slots are sorted by ID. A request consumes its slot for the remainder of that staged tick, including other modules and later batches. A failed tick releases every reservation. `c.spawn(pool, pose, components)` returns a generational reference and `c.destroy()` retires its owner. Check `c.valid(ref)` before using old references. Exhaustion aborts the tick. Spawned actors need a declared pool, so an unbounded runtime object store is unavailable.
- Use `c.emit(name, data)` for subscribers, `c.send(target, name, data, binding)` for one binding and `c.send("world", name, data)` for the game. Schedule by tick with `c.schedule(key, delay, data, interval)`. Use `c.cancel(key)` and `onTimer` for cancellation and delivery. `c.draw(stream)` advances one saved random stream.
- A binding can name actors to `watch`: `"bindings": {"rams": {"module": "rams", "watch": ["digger.boom", "digger.stick"]}}`. Its `onTick`, or `onBatch` in batch mode, then waits for a tick in which one of them moves, because its body has a speed or because something put it elsewhere in the tick before. The check is made outside the script, so any number of bindings that watch things at rest cost next to nothing. Messages, timers and contacts still arrive. Schedule a timer for the next tick if something is left to do once they have stopped.
- Change an actor's animation through the Animation or presentation data, respond to markers, and use `c.sound(cue, options)` for timestamped playback. `c.emitSound` supplies NPC hearing. The simulation never needs permission to open an audio device.
- Override individual material slots on any actor at 60 Hz by returning `actors.<id>.materials` (or writing `materials` through the `Visual` component in SDK behaviors). Target slots by authored material name (e.g. `"hands"`, `"screen"`), piece index (`"0"`..`"31"`), or wildcard (`"*"`), patching `tint`, `emission`, `emissionColor`, `opacity`, `roughness`, `metallic`, `wetness`, `uvOffset`, and `uvScale`. Pass `null` for a slot to remove its override or `null` for an individual field to reset it. See [Dynamic per-instance material overrides](materials.md#dynamic-per-instance-material-overrides).
- A reload may supply `migrate(state, fromVersion, version)` and `onReload(c)`. Migrations must be pure. A failed migration leaves the active simulation and input ledger in place. Keep both module revisions when replaying an epoch change.

### Names a script cannot use

Gameplay scripts and `ui/game.jsx` must give the same result on every machine and in every replay, so the compiler refuses these names: `Date`, `random`, `crypto`, `console`, `eval`, `Function`, `RegExp`, `Promise`, `async`, `await`, `import`, `export`, `globalThis`, `setTimeout`, `Atomics`, `WebAssembly`, `SharedArrayBuffer`, `constructor`, `prototype` and `__proto__`. The error gives the file, line and column where you wrote the name, such as `scripts/orders.psy:12:7 unsupported gameplay identifier Date`. Use `f.tick` for time and `c.draw(stream)` or `f.draw(stream)` for randomness.

The words are free in strings, template text, JSX text, attribute values and comments: `<button id="console-tab">Random date</button>` is accepted. Three uses are still refused:

- Code inside `${}` or a JSX `{}`, which is checked like any other code.
- A quoted property key, such as `x["Date"]`, `{"random": 1}` or `x["ran" + "dom"]`.
- A string that is exactly `constructor`, `prototype` or `__proto__`, since it could be used as a key. Longer text that contains the word is accepted, and so is the word alone between interface tags, as in `<text>prototype</text>`.

Write names without `\u` escapes. `require` is refused too, unless the script declares its own.

### Where a script can keep values

Keep every value that must last beyond the tick in `f.state`, binding state or components. Seek, replay, save and load restore those and nothing else. So that nothing else can last by accident:

- Built-ins are read-only: `Math`, `JSON`, `Object`, `Array`, their prototypes and methods, and every other global. `Math.clamp = ...` is refused with its file, line and column. A write that the compiler cannot follow, such as one through a function argument, stops the script with `object is not extensible` or `read only`. Put helpers in a `const` or in a library: `const clamp = (x, a, b) => Math.min(b, Math.max(a, x))`. An object can still override what it inherits.
- Tagged templates are refused, except `String.raw`, because each one passes its function the same array every time.
- `useLibrary` runs a library again on every call when it could keep something. It reuses one frozen copy only for plain data, and for libraries of `const` and `function` declarations that write to neither. While such a library loads, it may call its own functions and the usual array, string, `Math`, `JSON` and `Object` methods, but may not make closures, iterators, regular expressions, class instances or accessors. A library that does still works. It is only slower.

### Composable Scene Graph (`sdk.sceneGraph`)

Set `game.play.sdk.sceneGraph: true` (or `game.play.sdk.version >= 2`) to opt in to uniform subtree simulation while keeping existing v1 games and recordings bit-identical. When enabled:

- Child entities compose authoritative world transforms top-down from their parent chain and host live `Driver` behaviors, kinematic/static `Body` colliders & sensors, `Light`s, and `Emitter`s uniformly. Writes to a child's `Transform` are applied in parent-relative local space.
- Behavior contexts expose deterministic read-only tree traversal (`c.parent()`, `c.children()`, `c.ancestors()`, `c.descendants()`, `c.findChild(nameOrTag)`) over the frozen tick view, and behaviors automatically have control over descendants in their own subtree without hardcoded entity IDs.
- Hierarchy-scoped events bubble up ancestors via `c.sendUp(name, data, options)` and broadcast deterministically down descendants via `c.sendDown(name, data, { maxDepth, tags })`, subject to the same schema and publish/subscribe checks as `c.send` / `c.emit`.
- Prefab pools backed by nested prefab trees (`prefab.define` with `tree` + `prefab.pool`) reserve multi-entity subtrees; `c.spawn(pool, pose, overrides)` atomically activates the entire hierarchy with per-node overrides and returns the root handle, while `c.destroy()` atomically retires the whole subtree. See [Composable Scene Graph](scene-graph.md) for full details and examples.

### Let an actor fly by itself

A shell, a rocket, a thrown piece of rubble or a spark follows a way that is known when it sets out. Say it once with `flight`, and the engine moves the actor on every tick. The script computes nothing for it, hands nothing over and keeps nothing in its state.

```js
return {actors:{
  // Thrown: a velocity in m/s and an acceleration in m/s². It starts where the actor is, or at `translation`.
  rubble:{snap:true,visible:true,translation:[0,4,0],flight:{velocity:[6,9,2],acceleration:[0,-9.8,0],seconds:1.9,spin:[9,7,5],hide:true}},
  // Or the four points of a cubic Bézier curve
  rocket:{snap:true,visible:true,flight:{curve:[from,out,over,mark],seconds:2.4,face:"way",hide:true}},
  smoke:{snap:true,flight:{curve:[from,out,over,mark],seconds:2.4,face:"way",offset:[0,0,-1.2],hide:true},emitter:{rate:60}}
}}
```

| Field | Meaning |
|---|---|
| `seconds` | How long the whole way takes, 0.001 to 3600. |
| `curve` or `velocity`, `acceleration` | The way. A curve is run through evenly in its parameter, so its points also set the speed. Actors with a parent fly in the space of that. |
| `at` | Seconds of the way that are already over. Send the flight again with it to bend a way toward a mark that moves. |
| `face` | `"way"` points +Z along the way with +Y up. `"camera"` points +Y back along the way and turns +Z toward the camera, for a card with a flame or a streak. Without it the actor keeps its rotation. |
| `spin` | Radians a second about its own axes. |
| `offset` | Metres beside the way, in the frame of `face:"way"`. It lets a light and an emitter ride behind a rocket. |
| `hide` | At the end the actor is hidden, its light goes out and its emitter stops. Particles in the air live on. Otherwise it stays where it arrived. |
| `hold` | `{flight:{hold:true}}` stops a flight that is under way, `false` lets it go on. |

`flight:null`, a `translation` without a flight, or `navigate` takes the actor off its way. A flight ends by time and knows nothing of what is in between. The script works out when a shell arrives, as it did when it chose the seconds, or casts a ray first. A kinematic body goes along as with `translation`. A dynamic one is refused, because physics moves it.

What a script costs grows with the changes it hands over. A battle with 40 rockets in the air, each with flame, light and smoke, and 200 pieces of rubble took 11.4 ms a tick on an M3 Max while its script moved them, and 10.5 ms with flights.

### Spawning in a batch

The engine processes owners in stable order. A later owner's lifecycle hooks, timers, messages, contacts, animation markers or decisions can consume a pool slot before its update. When a module can spawn, the scheduler can therefore split `onBatch` at these boundaries. Iterate over every supplied row in order. Tick-only rows can run together. Do not derive identity from the number of callbacks or the size of a batch.

```js
function start(c) {
  const child = c.spawn("spark", {translation:[1,2,3]})
  c.write({...child}, "Heat", {amount:42})
  c.send(child, "ignite", 42, "burn")
  c.state.latest = child
}
return {onStart:start}
```

Declare `spark` as a pool, give its prefab a `Heat` component and a `burn` binding subscribed to `ignite`, and declare the creator's spawn, write, publish and state schemas. An entity handle is a tuple of world, ID and generation. A copy preserves identity. Editing a copy cannot redirect an already submitted command.

Within the spawning tick only the creating context may address the new generation. It may submit authorized writes, send a message, or retire that generation. Reads still describe the last commit. In that view `valid(child)` is false and `read(child,"Heat")` is null. After commit the ordinary controls and component grants apply, including for the creator.

An entity created and retired in the same tick never enters a committed view. It consumes its generation and reservation, receives no lifecycle callbacks, and leaves no pending deliveries. Duplicate retirement aborts the whole tick. See the [serial and batch checks](../crates/world/src/sdk/lifecycle_tests.rs).

### Calls on several threads

All behavior calls of a tick read the state from before it, so outside the browser the engine makes them on several threads. A game does not notice: its state and its errors are the same on any number of threads and in the browser. The world script is one call and runs before them.

Three things need the order of the calls. The engine makes such a call again in its turn, so write them as you like, but they gain little from more threads:

- `c.spawn`, if an earlier call took the free slot.
- `route` and `routeCheck` in `c.scene`. Use `navigate` for actors that follow a route.
- `spots` and navigation reports, after a route search in the same tick.

A batch is one call with up to 128 owners. Batches save the most work, single calls spread better. With a few hundred owners or more and many threads, measure both.

## Query a committed view

A behavior declares each readable component. Spatial filters also require `Transform`. `read`, `readMany` and selection results are detached. Editing a returned object does not affect a later query in the same batch. Use `write` to stage a validated change. Spawned handles become readable in the next committed view.

```js
const group = c.query({
  tag:"runner", near:[1,0,-4], radius:12,
  has:["Transform"], columns:["Transform"], limit:3,
  aggregate:{
    height:["Transform","translation",1],
    speedY:["Body","velocity",1]
  }
})
const nearest = group.rows[0]?.ref
const averageHeight = group.aggregate.height.mean
```

This query reads `Transform` and `Body`. `count` covers all matches. `rows` returns up to three, with distance in metres and ties broken by ID. `truncated` reports whether more rows exist. `limit:0` requests only the summary. Aggregates run over the entire selection before pagination. They report `samples`, `missing`, `sum`, `min`, `max` and `mean`. An empty aggregate has null statistics. A measured zero is retained. A component that is absent on a particular actor adds to `missing`. An unreadable component, non-numeric present value, malformed bound or unknown filter fails the tick with `invalid_query`.

Use at most eight named aggregate paths with eight segments each, 32 component columns, a row limit from 0 to 256 and no more than 16,384 visits per invocation. Omitted limit is 64. The engine also bounds work and result bytes. Use `c.request` and read `c.results` on the next tick for host physics, terrain, water and navigation queries.

### Continue a page across transports

Keep the same run, committed tick, filters, field order and limit when continuing `play.actors` with a returned `cursor`. The order of object properties in JSON can change when switching between CLI, MCP and Psychoscript. Array order and the values still matter. If the game advances, start a new query. The transport regression checks all 24 orders and stale cursors.

## Debug and verify

Use `search`, `describe`, `guide` and `sdk.types` from the current engine. Inspect a particular tick with `play.inspect`, `play.actors`, `play.bindings`, `run.events` and `run.profile`. Mark workload regions with `c.span("movement", work)`, `gauge`, `track` and `counter`. Native replay profiles attribute VM time, call counts, transferred bytes, commands, heap growth and query visits to modules. The instruction budget is a configured limit. The VM does not supply an exact retired-instruction count.

Use `run.snapshot`, `run.restore`, `run.seek`, `run.fork` and `run.reload` at committed boundaries. Send the observed `expectedTick` with each mutation and a unique `requestKey`. Replay the identical key and arguments after an uncertain response. Branch before applying a different input. Keep invocations synchronous and bounded. The per-behavior VM limit ranges from 64 to 250,000 steps per dispatch, including a batch. The world host also limits reserved work, serialized data, query visits and result counts. A failing callback pauses at the previous committed tick. Its partial component writes, audio requests and events do not enter the ledger. The backtracks of a regular expression count as steps too, past the first 64 of a search. One that would search without end, such as `/(a+)+$/` on a long run of `a`, therefore stops the tick with `StepExceeded` like an endless loop.
