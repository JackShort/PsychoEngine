# Autonomous QA & Preflight Audits

PsychoEngine provides two headless, deterministic QA operations that require no browser or GPU:

- `qa.check`: Static preflight audit of a project revision.
- `qa.playtest`: Plays the game with random input for several seeds.

Both operations are exposed through the `pe` CLI, authoring scripts, and the MCP `qa` toolset (`qa_check`, `qa_playtest`).

---

## `qa.check` — Static Preflight Audit

`qa.check` inspects an immutable revision without executing a full playtest or launching a browser. It returns deterministic, stably sorted structured issues (`severity`, `kind`, `target`, `message`, `hint`), per-category check summaries, and an overall `verdict` (`"pass"`, `"warn"`, or `"fail"`).

### Categories validated

1. **Reference Integrity (`checks.references`)**:
   - Entity `parent`, `Light.whenComplete`, `Light.emissive`, prefab bindings, `Driver.bindings[*].controls`, navigation blockers/links, NPC agents/targets, and `ui.presentation` camera references.
   - Missing or corrupted asset payloads (`Prop.asset`, `Visual.asset`, WAV files, UI fonts/images).
   - Missing animation clips on `Visual.clip` and `play.animation.graphs` against model `motion` metadata, plus unreachable animation states.
   - Missing or invalid audio cues, procedural graphs, WAV sample references, `play.audio.events` mappings, and cue names in scripts. A name built at run time, such as `"step-${surface}"` or `"${kind}-hit"`, is an error only when no declared cue has that start and end. It is reported as `step-*` or `*-hit`.
   - Missing gameplay/library/behavior scripts, scripts that do not compile or load (each is loaded as the runtime loads it, unused ones too, and only the game script must have a `step`), unknown SDK behavior modules, and uninstalled plugin references.
   - A game that stores [progress](progress.md) and never reads it (`progress_never_read`, a warning).
2. **Navigation Reachability (`checks.navigation`)**:
   - When `play.navigation` is configured (or planar battle navigation is active), bakes the navigation mesh and checks for empty meshes (`navigation_empty`), disconnected walkable islands (`disconnected_nav_region`), one-way traps (`one_way_nav_trap`), and spawns/actors placed off the walkable mesh or unable to reach other regions (`unreachable_spawn`, `unreachable_nav_region`).
3. **Control Bindings (`checks.controls`)**:
   - Resolves `play.controls` / `ui.presentation.controls` and catches conflicting or invalid bindings (`control_binding_error`), declared actions/axes with zero bound keys/buttons/mouse/axes (`unmapped_control_action`), and gameplay scripts reading inputs that are not mapped in declared controls.
4. **Portable UI Interactive Nodes (`checks.ui`)**:
   - Compiles and mounts the [portable interface](portable-ui.md) across `menu` and `playing` phases.
   - Detects interactive nodes lacking handlers (`dead_ui_control`), enabled buttons/controls whose activation produces zero commands, state changes, or screen transitions (`dead_ui_control`), non-focusable interactive nodes (`unfocusable_ui_node`), zero-area/fully-clipped controls (`unfocusable_ui_node`), occluded controls with no reachable hit point (`occluded_ui_node`), and missing accessible labels (`ui_missing_label`).
   - Opens the screens reachable from each phase at pixel ratios 1, 2 and 3 and warns about those that lose text (`ui_dropped_draws`). See [text lost to full pages](portable-ui.md#text-lost-to-full-pages).

### What a warning stands for

Some parts are not checked yet. Each of them is a warning, so a project with one never gets `"pass"`:

- `interface_unchecked`: the code of the interface was read and not run. Buttons without a handler, out of reach of the keyboard or without a label are found where the code writes them down. Buttons that a loop or a value makes are not.
- `script_unchecked`: nobody has compiled the script, because this host has no compiler, or it is no `.venom` script.
- `sound_unchecked`: a sound graph or sound event. The recordings that a graph names are checked.
- `sequence_unchecked`: of a sequence only the clips and sounds are checked.
- `scene_unchecked`, `controls_unchecked`, `play_unchecked`: a scene that the game does not start with, controls in `ui.presentation`, and `play.params` or `play.triggers`.

Scripts whose world script is `step(mut s: State, mut f: pe.Frame)`, and those of a game with behaviors or libraries, are compiled together, since they use each other. A mistake is `script_compile_error` at `script/ID:LINE`. Older scripts, which turn the text of a state into another one, are compiled one by one.

The walking mesh is not baked yet, so nothing says whether every place can be reached: `play.navigation` is `not_playable_yet`. `progress_never_read` and `level` are missing.

A part that this version cannot play is the error `not_playable_yet`, apart from `schema_validation` for a value that is wrong. `checks.play` has the ticks that were played and the digest of the end. It plays the scene without its scripts: `qa.playtest` plays those. With `includeWarnings: false` the answer lists errors only. The verdict and the counts stay the same.

### Example

```sh
./pe --session "$SID" qa.check '{"includeWarnings": true}'
```

---

## `qa.playtest` — Play with Random Input

`qa.playtest` plays a revision with random input and looks for what goes wrong. It plays the compiled scripts and the world plugins as `run.step` does, without a window. The same seeds always give the same report. The seeds are played one after another, so `workers` changes nothing. With `background: true` it runs as a job for `job.status` and `job.wait`.

### Random input

The input follows from the seed alone. Every `actionEvery` ticks (default `15`) it pushes one of the axes to one end, and presses one of the buttons or lets it go. It uses the controls of `play.controls` and the inputs that scripts read by name. A game that needs a route or the buttons of its interface to get going needs a `route.play` instead.

### What it finds

| Kind | Meaning |
| --- | --- |
| `script_fault` | A tick failed. Every run with the same input stops there. |
| `soft_lock` | The state, the actors, the interface and the level did not change for `stagnationWindow` ticks (default `90`, `0` turns it off). Only for games with input. |
| `dead_ui_control` | A button of the interface has no handler. This reads the code of the interface and does not press it. |
| `audio_voice_overflow`, `audio_invalid_trigger` | A tick failed because of too many sounds or a wrong one. |

`coverage` lists the controls that were used and the sounds that were heard, next to those that the game declares.

### The shortest input that shows it

Every finding has a `reproducer` with:
- `seed`, `seat`, `revision`, `failureTick`, `lastValidTick`, `digest`
- `inputs`: The fewest inputs that still show it, `trimmedInputs` of the `originalInputs`. `verified: true` says that they were played again and failed at the same `failureTick`. Play them yourself with `run.start`, `run.input` and `run.step`.

With `persist: true` the report lists the runs with a finding in `persisted`. `run.inspect`, `play.inspect` and `run.profile` open them as any other run.

### Example

```sh
./pe --session "$SID" qa.playtest '{
  "seeds": [1, 2, 3, 4],
  "ticks": 300,
  "stagnationWindow": 90,
  "persist": true,
  "requestKey": "qa-playtest-01"
}'
```

---

## Planted Faults (`scripts/check-faults.py`)

`packages/pe-verify` checks models of the engine with deliberate regressions, each named in a `verify.breaks("<name>", ...)`. No fault is in the engine itself. Run:

```sh
python3 -B scripts/check-faults.py --list
python3 -B scripts/check-faults.py
```

The runner scans `packages/pe-verify/src` to ensure every fault is registered, then runs the mapped tests, which fail unless each fault is caught at the expected operation.

---

## Hidden-Test Agent Benchmarks (`tasks/` + `scripts/tasks.py`)

End-to-end agent tasks live under `tasks/<name>/` (`ask.md`, optional `setup.venom`, reference `solution.venom`, and hidden behavioral grader `check.py`).

```sh
# Free CI check: prove every hidden check fails before solution.venom and passes after
python3 -B scripts/tasks.py prove all

# Grade any headless CLI agent in an isolated temp workspace (tasks/ and .git stripped)
python3 -B scripts/tasks.py try all 'claude -p --dangerously-skip-permissions'
```

Scorecards (`summary.json`, `summary.md`, and per-task logs) are written under `target/tasks/<timestamp>/` tracking first-try pass rate and false-done rate.
