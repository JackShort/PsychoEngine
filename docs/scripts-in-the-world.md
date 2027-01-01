# Scripts in `Arcade` and `Run`

How the world calls the scripts of a game, for whoever writes that call. It closes row 3 of the [list of what is ported](port-status.md), and what is true of the call then stays here.

Everything named here is in `packages/world/src/script_*.blood` (namespace `world`), `packages/pe-play` (namespace `pe`) and
`packages/pe-script` (namespace `pe_script`). `script_stage.blood` is the small adapter that does all of it
for a world without an engine: read `ScriptStage.go`, `carry_out`, `keep`, `back` and `step_with` as the model.

## 1. At the start of a game

| Step | Call |
| --- | --- |
| The part `play.sdk` | `ScriptConfig.parse(text) -> Result<ScriptConfig, str>`, then `config.missing(scripts, plugins) -> Option<str>` |
| Every entity | `ScriptActor.of(id)`, fill `name, parent, tags, body, dynamic, layer, light, emitter, pose (in the world), velocity, angular_velocity, visible, nodes`. `driven = false` without a `driver`, else `a.drive(driver_json) -> Result<(), str>` |
| The plan | `ScriptPlan.new(world_id, move config, actors, limits: ResolvedSimulationBudgets) -> Result<ScriptPlan, str>` |
| What the engine cannot do yet | `plan.lacks([...])`, see 5 |
| The library | `pe_script.compile_game(opts, GameScripts.of(config, files)) -> Result<CompiledGame, str>`, then `GameLibrary.load(path) -> Result<GameLibrary, str>` (needs `GameDlRaw, std.Unsafe`, so the program provides them) |
| The run | `ScriptRun.start<P>(move plan, move program, seed: u32, move methods: Vec<ScriptMethod>) -> Result<ScriptRun<P>, str>` |
| Names in rows | `run.term(name) -> u32` for every clip, surface, hit region, bone and part, and for bodies that are no actors. Rows carry that number. A ray can bring back only names that were told before the tick |

`P` is `GameLibrary`, or `pe.BuiltIn<G>` for a game that is compiled into the program.

`world_id` is the id of the project: the log names it in every handle.

The number of an actor (`pe.Id.index`, `CommandRow.target.index`, all lists of `ScriptSeen`) is its place in `run.plan.actors`. That is the order in
which the actors were given to `ScriptPlan.new`. `Arcade.wish_actor` wants the place in `sdk.actors`. If both lists do not come from
the same loop, make a table once with `plan.names` (name to number).

## 2. Before the scripts of a tick: `ScriptSeen`

One value `seen: ScriptSeen` stays with the `Arcade` (`ScriptSeen.of(plan)` at the start). Only what changed has to be written.
The scripts see the world from before the tick, with the input of the tick.

| Field | From | Note |
| --- | --- | --- |
| `tick`, `seat` | the tick that runs now, the seat | A seat is a `u32` from 0 to 1023, or `world.PLAYER_NONE` if nobody plays the run. A script reads 255 in `Frame.seat` for nobody. Only in a game with a seat 255 does it need `Frame.is_played()` to tell the two apart |
| `poses[i]: pe.Pose` | `Arcade.poses[id]` | in the world, for parts of other actors too |
| `bodies[i]: pe.Body` | `Physics` | `velocity, angular_velocity, mass, enabled, sleeping, grounded, support` (number of an actor or `pe.NONE`) |
| `looks[i]: pe.Look` | `ActorPose` | `clip` is the number that `run.term(clip)` gave, or `pe.NONE` |
| `parts[i]` | `pe.ACTOR_BODY`, `ACTOR_LIGHT`, `ACTOR_EMITTER` | what the actor has now |
| `stirs[i]` | `dispatch.rs::stirs` | body enabled, awake and with a speed, or pose other than one tick before. Only read for bindings with `watch` |
| `contacts: Vec<SeenContact>` | `physics.pending_contacts()` | in the order of the physics. `normal` from `b` toward `a`. `a`/`b` are `pe.NONE` for a body that is no actor, and `other_a`/`other_b` the `run.term` of its name. So are `part_a` … `surface_b` |
| `controls: Vec<SeenControl>` | `controls.blood` | `controls.rows(seat)`: one row for a name (and seat). `flags`: `CONTROL_HELD`, `_PRESSED`, `_RELEASED`, `_TIMED` (then `subtick` counts) |
| `values: Vec<SeenValue>` | see below | JSON, only for what is there in this tick |
| `markers: Vec<SeenRow>` | clips | those of an actor stand together |
| `people: Vec<SeenRow>`, `deciding: Vec<u32>` | `frame.npc.agents[id]` | one row for a person |

`SeenValue { area, key, data }`. `key` is an empty text except for the three areas that say so. `data` has the text that `main` puts into the frame:

| `area` | Field of `main` | | `area` | Field of `main` |
| --- | --- | --- | --- | --- |
| `VALUE_WEATHER` | `weather` | | `VALUE_CAMERA` | `camera` |
| `VALUE_LEVEL` | `level` | | `VALUE_JOINTS` | `joints[key]`, a row for each |
| `VALUE_NPC` | `npc`, for the world script | | `VALUE_JOINT_BREAKS` | `jointBreaks` |
| `VALUE_PROGRESS` | `progress` = `arcade.progress.handed` | | `VALUE_SOUND_CURSORS` | `soundCursors[key]`, a row for each |
| `VALUE_PARAMS` | `params` | | `VALUE_SOUND_PARAMETERS` | `soundParameters[key]`, a number |
| `VALUE_TRIGGERS` | `triggers` | | `VALUE_SEQUENCE` | `sequenceState` |
| `VALUE_UI_EVENTS` | `uiEvents` | | `VALUE_SEQUENCE_EVENTS` | one entry of `sequenceEvents`, a row for each |
| `VALUE_XR` | `xr` | | `VALUE_HITS` | `hits` |

`VALUE_RESULTS` needs only the answers to `f.queries`, a row for each with its name as the key. The store does the rest. `VALUE_MARKERS` is not to be filled: `markers` does it.

## 3. The tick

```
let (world, result) = run.step<P, W>(move world, mut seen)
```

- Call it where `main` calls `sdk::step`: after the input, before the clocks, plugins and physics of the tick.
- `W` answers questions while the scripts run. It moves in and comes back, also after an error. It is a struct that holds what the
  answers need (the physics, the terrain, the plugins), so take these out of the `Arcade` with `std.mem.replace` and put them back.
- `mut seen` is only a rule of the compiler for lent rows. Nothing in it changes.

`trait ScriptWorld`, which `W` implements:

| Function | Meaning | `main` |
| --- | --- | --- |
| `component(mut w, plan, actor: u32, name) -> str` | `Transform`, `Visual`, … as JSON, or an empty text | `entities[id][name]` |
| `scene(mut w, plan, query: Value) -> Result<str, str>` | one query with a `type`. Must change nothing | `scene::answer` |
| `cast(mut w, plan, row: pe.CastRow, mut names) -> Result<Vec<pe.RayHit>, str>` | a ray with plain numbers, nearest first. Names of surfaces, regions and bones go into `names`, their place plus 1 into the hit | `scene`, type `ray` |
| `plugin_query(mut w, plugin, method, args) -> Result<str, str>` | a method that changes nothing | `nativePlugin` query |
| `plugin_rows(mut w, plugin, method, args) -> Result<(u32, Vec<u8>), str>` | the same with plain rows and the size of one. `Err` if a plugin has none | new |
| `plugin_command(mut w, plugin, method, args) -> Result<str, str>` | carried out at the commit. The answer reaches the script in the next tick | `request` with `nativePlugin` |
| `request(mut w, plan, query: Value) -> Result<str, str>` | `route`, `path`, `spots`, `water`, a delayed ray … | `commit.rs::request` |
| `sequence_fault(w, order: Value) -> str` | an empty text if the order is right | `sequence::check` |

`ScriptMethod { plugin, name, command }`: all methods of all plugins that scripts may call, given at the start.

`result` is `Err(text)` in the words of `main`, or `ScriptChanges`. **Nothing is carried out before that.** After an `Err` the run waits for `back`.
The engine must also undo `plugin_command` of a tick that failed, as it must for the rest of the world.

`run.costs` and `run.told` hold the costs of the calls and the marks for the profile of the last tick.

## 4. What to do with `ScriptChanges { rows, data, log }`

Here the part of the scripts ends. `changes.text(span)` gives a text of a row. All checks of names, rights, limits and conflicts are done. The rows stand in this order:

1. For every actor that changes, in the order of the actors: `OP_SPAWN` if it was born, its `OP_SET` rows, at most one per field, named expression and material parameter, and
   `OP_DESTROY` if it left. The rows that hide it (`visible false`, `snap`, `enabled false`) are ordinary `OP_SET` rows before that.
   For an actor that came and left in the same tick there is no `OP_SPAWN`.
2. `OP_PUT`, one for an area.
3. `OP_JOINT`, `OP_EVENT`, `OP_SOUND`, `OP_NPC`, `OP_SEQUENCE`, `OP_FINISH` in the order in which they were asked for.

`log` has the entries of the scripts themselves (`message.sent`, `timer.cancelled`, `entity.spawn`, `entity.destroy`) for `Run.events`. Put them before the `OP_EVENT` rows, whose kind is `game.` and `key`.

**`OP_SET` to `ActorChange`.** All rows of an actor stand together: collect them into one `ActorChange` and call `wish_actor` once. `script_field_kind(row.field)` says where the value is:

| Kind | Value |
| --- | --- |
| `VALUE_ONE` | `at[0]` |
| `VALUE_THREE`, `VALUE_FOUR` | `at[0..3]`, `at` |
| `VALUE_FLAG` | `at[0] != 0` |
| `VALUE_BITS` | `number` |
| `VALUE_JSON` | `changes.text(row.data)`: `clip` and `frame` are JSON texts, the others objects or lists |

An animation row with `pe.ROW_EXPRESSION` carries a UTF-8 control name in `key` and its numeric weight in `at[0]`. Apply these rows after any full animation edit and before taking the snap baseline. See [named expression controls](characters.md#expressions-and-casting).

A `materials` row with `pe.ROW_PARAM` sets one parameter of one slot. `key` is the name of the slot, a zero byte and the name of the parameter, and `at` has its `number` values. Apply these rows after any full `materials` edit.

With `row.flags & pe.ROW_NULL != 0` the field goes back to the project's: `.Some(.None)`. That happens only for `flight, roughness, metallic, wetness, wetnessDirect, layerBlend, layerBlendOffset, frame`. For the others null never arrives. `tint` is numbers already, also if the script gave `"#RRGGBB"`. All numbers are finite.
The place of a part of another actor is seen from that one, as in `main`. `flight` belongs to `translation` of the same actor.

**`OP_SPAWN`** (`target`): the actor is again as the project says in all that shows (place, visible, colour, opacity, light, emitter, clip, section mask, materials) and in the mass of its body. Its body stands still at the new place and `previous` is the same as `poses`, so nothing is drawn on the way. The `OP_SET` rows after it come on top. Actors below a pooled one have `OP_SPAWN` rows of their own. `main` does this in `commit.rs::spawn` with `poses.insert(base)`.

**`OP_PUT`** carries the output area in `field`. Physics time scale uses a numeric row. The other areas carry JSON in `data`.

| Area | To |
| --- | --- |
| `PUT_CAMERA` | `Lens.from_json(text)`, then `wish_camera`. It takes `eye`, `target`, `fov`, `roll`, `cut` and `focus`. What else `main` has (`up`, `nearMeters`, `viewmodelFov` …) is an error, since nothing draws it yet |
| `PUT_UI` | `ui_json`. `main` refuses the tick here with `ui must be an object` and, with limits, `ui must be an object up to 32 KiB` (times `vm_scale()`) |
| `PUT_PROGRESS` | `wish_progress(text)` |
| `PUT_PHYSICS_TIME_SCALE` | `at[0]` supplies the [fraction of a tick to integrate](physics.md#slow-or-hold-rigid-bodies-in-venom) |
| the others | not there yet, see 5 |

**`OP_JOINT`**: `key` is the name, `data` the change, or `null` to remove it. A joint that is not there yet is added. **`OP_SOUND`**: `data` as in `main`, options merged. **`OP_NPC`**: `key` is `write`, `forget`, `share`, `decisions`, `claims`, `releases` or `sounds`. **`OP_SEQUENCE`**: the order. **`OP_FINISH`**: `{"win":true,"reason":"…"}`.

## 5. What the engine cannot do yet

`plan.lacks(names)` makes the tick fail with `this version of the engine cannot change a.flight yet` or `… cannot carry out weather yet`. On 26 December the list for the branch `windows-drafts-11` is:

```
plan.lacks([
    "flight", "animation", "materials", "light", "emitter", "navigate", "actions"
    "mass", "inertia", "inertiaOrientation", "centerOfMass", "massProperties"
    "level", "distant", "npc", "weather", "params", "triggers", "rumble", "views", "renderTargets", "queries"
    "materialParams", "passes", "decals", "bends", "debug", "joint", "sequence"
])
```

Take a name out when the engine can do it. `materials` stands for the field and for the output, `npc` for the output and for `remember`, `forget`, `share_fact`, `decide`, `claim_spot`. `sound`, `event` and `finish` have names too. Whether `joint`, `sequence`, `sound` and `finish` work on that branch is not known. Check these four.

An error while the engine carries the rows out (such as `cannot set both layerBlend and layerBlendOffset in the same change`) has to undo the scripts too: go on as in 6.

What nobody fills in `seen` is not covered by `lacks`: `f.weather()` then answers nothing. That is what `main` answers in a game without weather.

## 6. Going back, saves and changed scripts

The states live inside of the library. So a snapshot of the `Arcade` does not contain them.

| Call | Where |
| --- | --- |
| `run.keep() -> Result<ScriptKept, str>` | when the `Run` keeps a copy of the `Arcade` for seeking or for undoing. It copies all states (22 to 53 µs for 5,000 instances) |
| `run.back(kept) -> bool` | when the `Run` returns to that copy. `kept` stays good |
| `run.forget(move kept)` | when that copy is dropped, or memory grows |
| `run.save() -> Result<str, str>` | `{"state":…,"sdk":{…}}` for `snapshot_json()` and for `digest()` |
| `run.restore(text) -> Option<str>` | a save of the same scripts |
| `run.state_of(owner) -> Result<(str, str), str>` | state and streams of one owner, for an inspection. `plan.owner_named("a/move")` gives the number |
| `run.reload(move plan, move program, move world, mut seen) -> (W, Option<str>)` | changed scripts between two ticks. On `Some(why)` the old ones go on. On `None` every `ScriptKept` from before is void: keep again, because old copies belong to the old library |
| `run.close()` | at the end of a game. Dropping a `ScriptRun` does not unload the library |

**A tick that fails** has changed the states inside of the library already. `main` drops its copy of the store then. Here the engine keeps a copy now and then (the stage does it every 60 ticks), and after an `Err` it calls `back` on the scripts, takes the copy of the `Arcade` from the same tick and runs the recorded inputs from there again, without the one that failed. So a normal tick pays for no copy.

## 7. Unified Venom Scripting: Auto-Discovery, State Modes, and Compiled Menus

Single `.venom` files, multi-file `scripts/` trees, multi-package `package.blood` games, and compiled `venom:<pkg>` menus share ONE unified compiler, confinement, hot-reload, and static-linking pipeline (`packages/pe-script/src/dev_link.blood`, `packages/pe-script/src/dev_discover.blood`, and `scripts/link_game.py`). Three independent choices are never forced together:

1. **Source organization (auto-discovered, zero manifest required):**
   - **Single `.venom` file (`scripts/game.venom` or `game.json`'s `play.script`):** Requires no `link.json` and no `package.blood`.
   - **Multi-file `scripts/` (`scripts/game.venom` + sibling `.venom`/`.blood` helpers):** Splitting gameplay across multiple files under `scripts/` (excluding `*_tests.blood` / `*_tests.venom`) requires zero gameplay API changes and zero manifest. Files declaring an explicit non-reserved `namespace <id>` keep it; unqualified helpers join the entry namespace automatically, while qualified helpers (`combat.damage(...)`) and registered behavior scripts use their stem namespace. Adding, editing, or deleting any file under `scripts/` triggers automatic incremental hot-reload.
   - **Multi-package `package.blood` + compiled `venom:<pkg>` menus:** `pe_script.DevLink.discover` (and `scripts/link_game.py`) apply a single 4-tier precedence:
     1. Explicit override: `--dev-game <path>` / `PE_DEV_GAME=<path>` (accepts a `link.json` file or directory containing `link.json`, `package.blood`, or `game.json`).
     2. Project manifest: `<project>/link.json` or `<project>/scripts/link.json` (zero env var needed).
     3. Convention package discovery: scans local pure-Venom `package.blood` directories under `<project>` (depth ≤ 3, skipping `target/`, `.engine/`, `.git/`, `node_modules/`), matching the gameplay package (`// @linked <pkg>`, `play.package`/`play.script`, or single gameplay package exporting `step`/`enter_recorded`) and any compiled UI menu package matching `ui/config.json`'s `"entry": "venom:<pkg>"`.
     4. Multi-file / single-file `scripts/` auto-package (combining seamlessly with a convention `menu/package.blood` if present).
2. **State management (independent of source layout):**
   - **JSON state (`DevStateMode.Json`):** Serializable `@derive(std.Json) pub struct State` + `pub fn step(mut s: State, mut f: pe.Frame)` (plus optional `start`, `migrate`, `on_reload`, `on_timer`, `on_message`, `on_sequence`, and `play.sdk` behaviors). Runs via `pe.World.enter` (`pe_game_recording_only() == 0`) and hot-reloads **in-place** preserving live JSON state across v1 → v2 edits in single-file, multi-file, AND multi-package `package.blood` projects.
   - **Recorded / private state (`DevStateMode.Recorded`):** Private non-JSON `State` with `pub fn enter_recorded` / `pub fn start` + `pub fn step` + optional `pub fn report` and optional zero-copy `pub fn level() -> Level`. Runs via `pe.World.enter_recorded` (`pe_game_recording_only() == 1`), strips `Level` on `pe_game_copy` (`take_level`/`put_level`) and transfers it on `pe_game_back`, and hot-reloads **atomically via input-tape replay** (`0..target_tick`) across single-file `.venom`, multi-file `scripts/`, AND multi-package projects. Auto-detected from source signatures (`pub fn enter_recorded`, `pub fn level`, `pub fn report`, non-JSON `State`) unless explicitly overridden via `"state": "json" | "recorded"` in `link.json`.
3. **Execution mode (one dev command, static link for production):**
   - **Development:** Run `pe play [project] --edit` or `psychoengine-player [project]` directly (no `PE_DEV_GAME` or `--dev-game` required). Every discovered `.venom`, `.blood`, `package.blood`, and `link.json` is validated as pure Venom (`caps: []`, no `ffi:`/`allow_ffi:`), compiled into BLAKE3-cached incremental `cdylib`s (`compile_dev_game` / `compile_dev_menu`), and polled every 250 ms for selective game/menu hot-reload. Compiled `venom:<pkg>` menus bridge into pure-Venom `packages/pe-menu` (`caps: []`, `std.Storable`, Wasm32-clean) via `pe_menu.DynamicMenuHost`.
   - **Runs of the engine:** `run.*`, routes, sweeps, replays, stills and films find the packages in the same order (`pe_script.ProgramPlace`). The scripts come from the revision that is played and the packages from the folder of the project or from `PE_DEV_GAME` of the engine process, see [Games in packages](daemon.md#games-in-packages).
   - **Production:** `pe export` links a game whose rules are in packages into players of its own (see [Run a game as a desktop program](native-player.md#unified-venom-scripting-dev-auto-discovery-vs-production-linking)). By hand, point `PE_LINK_GAME` at either the project directory (or `<project>/game.json`) or an explicit `link.json` when running `scripts/native.sh` / `scripts/wasm.sh`; `scripts/link_game.py` applies the exact same auto-discovery and pure-Venom confinement rules to statically link desktop and Wasm32 release players.

## 8. Known differences from `main`

- `on_batch` and all other hooks run in one pass before the physics, as in `main`. If the engine calls `run.step` after the physics, contacts and poses are one step newer and digests differ from `main`.
- Contacts reach the scripts in the tick after they happened, as in `main`.
- Changes of a part of another actor arrive as rows. The branch does not carry them out (`Arcade.change_actor` writes the world pose). It should refuse them or write `locals`.
- `play.sdk.actorView`, `preserveF32` and `stateSchema` are accepted and change nothing: rows are read in place, numbers have types, and the state is a type of the script.
