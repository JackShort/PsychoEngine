# Autonomous QA & Preflight Audits

PsychoEngine provides two headless, deterministic QA operations that require no browser or GPU:

- `qa.check`: Reads a project revision, follows everything that it names, and plays its first second.
- `qa.playtest`: Plays the game with random input for several seeds.

Both operations are exposed through the `pe` CLI, authoring scripts, and the MCP `qa` toolset (`qa_check`, `qa_playtest`).

---

## `qa.check` — Preflight Audit

`qa.check` inspects an immutable revision and plays its first 60 ticks without input. It needs no browser. It returns deterministic, stably sorted structured issues (`severity`, `kind`, `target`, `message`, `hint`), per-category check summaries, and an overall `verdict` (`"pass"`, `"warn"`, or `"fail"`).

### Categories validated

1. **Reference Integrity (`checks.references`)**:
   - Entity `parent`, `Light.whenComplete`, `Light.emissive`, prefab bindings, `Driver.bindings[*].controls`, navigation blockers/links, NPC agents/targets, and `ui.presentation` camera references.
   - Missing or corrupted asset payloads (`Prop.asset`, `Visual.asset`, WAV files, UI fonts/images).
   - Missing animation clips on `Visual.clip` and `play.animation.graphs` against the `motion` in the record of the model, plus unreachable animation states. A clip that is only in the file of the model is the warning `unrecorded_clip`: it is drawn, and the rules do not know it.
   - Missing or invalid audio cues, procedural graphs, WAV sample references, `play.audio.events` mappings, and cue names in scripts. A name built at run time, such as `"step-${surface}"` or `"${kind}-hit"`, is an error only when no declared cue has that start and end. It is reported as `step-*` or `*-hit`.
   - Missing gameplay/library/behavior scripts, scripts that do not compile or load (each is loaded as the runtime loads it, unused ones too, and only the game script must have a `step`), unknown SDK behavior modules, and uninstalled plugin references.
   - A game that stores [progress](progress.md) and never reads it (`progress_never_read`, a warning).
2. **The floor (`checks.navigation`)**:
   - When `play.navigation` is there, looks at the walking mesh that the run walks on, with floors above each other, stairs, drops, jumps and links. Who walks is every agent of `play.npc`, and everybody with a `Driver` and a capsule or sphere that moves and is there from the start. Lights, gates, crates and figures that start hidden are driven too, and need no floor.
   - `navigation_bake_failed`: the mesh cannot be made. `navigation_empty`: a profile finds no floor. `broken_nav_link`: no profile can use an entry of `play.navigation.links`, with the reason.
   - `unreachable_spawn`: somebody who walks stands on no floor. Only the profiles count that fit the body.
   - `disconnected_nav_region`: somebody stands on a part of the floor that no way connects with the rest. `unconnected_floor`: nobody stands there either. It is no fault but an `info` with the places, since the roof of a house may be meant to stay out of reach.
   - `one_way_nav_trap`: one gets there and never away. `unreachable_nav_region`: one only gets away from there. Both are warnings.
   - Bodies that move do not count as walls, and neither does the closed door of a link or a lift that is somewhere else. For each profile the answer has `freeCells`, `regions`, `islands` and `unreachedCells`. Of many parts the eight largest are told.
3. **Control Bindings (`checks.controls`)**:
   - Resolves the controls as the players do: `ui.presentation.controls`, or else `play.controls`. If both are there, `unread_controls` warns that nobody reads the second.
   - Catches conflicting or invalid bindings (`control_binding_error`), fields that no player knows (`unread_control_field`), declared actions/axes with zero bound keys/buttons/mouse/axes (`unmapped_control_action`), and gameplay scripts reading inputs that are not mapped in declared controls.
4. **Portable UI Interactive Nodes (`checks.ui`)**:
   - Opens the [portable interface](portable-ui.md) with its own fonts and pictures in the phases `menu`, `loading`, `playing`, `paused` and `result`, and presses up to 64 controls in each, at most four one after another. `menu` and `loading` get the state that the project opens with, the others what the rules show after the second that the check has played. `screens` has the number of screens that it saw, `checked` the number of controls on them. `unopened` names what it did not get to with the reason: a phase after the start whose view fails, which can be right as long as nobody has played, one with too many controls to press, and a control in the code that is on none of the screens.
   - A [menu in a package](portable-ui.md#compiled-venom-menus-venompkg) is built, loaded and opened in the same way. The check finds it where the player does: beside the project or in `link.json`. One that cannot be built is the error `ui_compile_error` at `ui/config.json`.
   - `dead_ui_control`: a control has no handler, or a press gives no command and changes nothing in any phase. `ui_runtime_error`: the code fails on a first screen or after a press.
   - `occluded_ui_node`, `zero_area_ui_node`, `unfocusable_ui_node`: something covers a control, it takes no room, or the keyboard does not get to it. A control that is right on one of the screens is not told.
   - `ui_missing_label`: a control has no text and no `aria-label`.
   - Draws each screen at pixel ratios 1, 2 and 3 and warns about those that lose text (`ui_dropped_draws`, at `ui/PHASE/SCREEN`). See [text lost to full pages](portable-ui.md#text-lost-to-full-pages).
   - Controls on screens that it does not get to are only read in the code. A compiled menu has no such code, so of its later screens only the phases can be named.

### What a warning stands for

Some parts are not checked yet, and sometimes a mistake keeps the check from looking at the rest. Each of them is a warning, so a project with one never gets `"pass"`:

- `not_played`: the first second was not played, or not with the rules, or it stopped early. It says why. What shows only in a run has not been looked at then.
- `interface_unchecked`: the code of the interface was read and not run, because its fonts or pictures cannot be read. Or its menu is a package that is not there, or the check runs in a host without the compiler, and then nobody has looked at it at all. Buttons without a handler, out of reach of the keyboard or without a label are found where the code writes them down. Buttons that a loop or a value makes are not.
- `navigation_unchecked`: the levels are streamed, and each gets its floor while somebody plays. Check one at a time with `level`.
- `script_unchecked`: nobody has compiled the script, because this host has no compiler, or it is no `.venom` script.
- `sound_unchecked`: a sound graph or sound event. The recordings that a graph names are checked.
- `sequence_unchecked`: of a sequence only the clips and sounds are checked.
- `scene_unchecked`, `play_unchecked`: a scene that the game does not start with, and `play.params` or `play.triggers`.

Scripts whose world script is `step(mut s: State, mut f: pe.Frame)`, and those of a game with behaviors or libraries, are compiled together, since they use each other. A mistake is `script_compile_error` at `script/ID:LINE`. Older scripts, which turn the text of a state into another one, are compiled one by one.

A part that this version cannot play is the error `not_playable_yet`, apart from `schema_validation` for a value that is wrong. `checks.play` has the ticks that were played and the digest of the end. With `includeWarnings: false` the answer lists errors only. The verdict and the counts stay the same.

### The first second

`qa.check` starts the game as `run.start` does and plays 60 ticks, with its compiled rules, its packages and its world plugins. What breaks there is `script_fault` at `tick N`, and `not_played` says how many of the 60 ticks the check has seen. A host without the compiler plays the world alone and warns with `not_played`. Longer runs with input are the matter of `qa.playtest`.

One mistake does not hide the others. A field that nobody knows is told, and the game is played as if it was not there. A mistake that no run starts with leaves out the second, and everything else is still looked at.

A project with a scene and without rules, a time limit and scripts is the one error `no_game`. What its scene names is checked all the same.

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
| `dead_ui_control` | A button of the interface has no handler, or nothing happens when it is pressed. |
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
