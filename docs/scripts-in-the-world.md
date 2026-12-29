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
| `tick`, `seat` | the tick that runs now, the seat | |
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

`VALUE_RESULTS` and `VALUE_MARKERS` are not to be filled: the store and `markers` do it.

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

1. For every actor that changes, in the order of the actors: `OP_SPAWN` if it was born, its `OP_SET` rows, at most one per field and named expression, and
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

## 7. Dynamic multi-package games and menus (`PE_DEV_GAME`)

Multi-package pure-Venom games that use a `link.json` manifest (the same manifest accepted by `scripts/link_game.py` for `PE_LINK_GAME`) can run on the stock unlinked desktop player without rebuilding the player binary:

- **Manifest & pure-Venom confinement (`pe_script.DevLink.load`):** Parses `game`, `rules`, `package`, `namespace`, optional `level: bool`, optional `menu: { package, namespace }`, and `packages: { name: rel_path }`. Every declared package (and every staged pure-Venom engine dependency) is validated for `caps: []`, zero `ffi:`/`allow_ffi:`, valid identifiers, matching `Package { name: "..." }`, and non-empty non-test `src/**/*.blood`. Computes deterministic whole-manifest, game-closure (`game_digest`), and menu-closure (`menu_digest`) SHA-256 digests.
- **Dynamic game package (`pe_script.compile_dev_game` -> `GameLibrary.load`):** Compiles only the game package closure into a BLAKE3-cached incremental `cdylib` exporting `pe_game_*` with `pe.World.enter_recorded` and `pe_game_recording_only() -> 1u32`. `GameLibrary.recording_only()` returns `true` so private non-JSON `State` structs stay inside the library while `report` publishes compact read-only state and saves/seeks replay from tick 0.
- **Zero-copy immutable `Level` (`"level": true`):** Generated `pe_game_copy` strips `Level` (`take_level`) before cloning `Session` and restores it (`put_level`) on the original, and generated `pe_game_back` transfers the live `Level` from the outgoing instance into the restored checkpoint instead of cloning `Level` or re-running `level()`.
- **Compiled `venom:<pkg>` menu (`pe_script.compile_dev_menu` -> `MenuLibrary.load`):** Compiles the optional `menu` package into a separate BLAKE3-cached `cdylib` (`pe_menu_entry`, `pe_menu_view`, `pe_menu_handle`, fuel-metered) and bridges it into pure-Venom `packages/pe-menu` (`caps: []`, zero FFI / `std.Storable` / Wasm32-clean) via the `pe_menu.DynamicMenuHost` trait (`UiScriptRuntime.from_package_with_menu`, `eval_view_with`, `eval_handle_with`, `draw_frame_with`).

## 8. Known differences from `main`

- `on_batch` and all other hooks run in one pass before the physics, as in `main`. If the engine calls `run.step` after the physics, contacts and poses are one step newer and digests differ from `main`.
- Contacts reach the scripts in the tick after they happened, as in `main`.
- Changes of a part of another actor arrive as rows. The branch does not carry them out (`Arcade.change_actor` writes the world pose). It should refuse them or write `locals`.
- `play.sdk.actorView`, `preserveF32` and `stateSchema` are accepted and change nothing: rows are read in place, numbers have types, and the state is a type of the script.
