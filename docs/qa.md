# Autonomous QA & Preflight Audits

PsychoEngine provides two headless, deterministic QA operations that require no browser or GPU:

- `qa.check`: Static preflight audit of a project revision.
- `qa.playtest`: Deterministic multi-seed autonomous headless explorer modeled on `run.sweep`.

Both operations are exposed through the `pe` CLI, Psychoscript `call(...)`, and the MCP `qa` toolset (`qa_check`, `qa_playtest`).

---

## `qa.check` — Static Preflight Audit

`qa.check` inspects an immutable revision without executing a full playtest or launching a browser. It returns deterministic, stably sorted structured issues (`severity`, `kind`, `target`, `message`, `hint`), per-category check summaries, and an overall `verdict` (`"pass"`, `"warn"`, or `"fail"`).

### Categories validated

1. **Reference Integrity (`checks.references`)**:
   - Entity `parent`, `Light.whenComplete`, `Light.emissive`, prefab bindings, `Driver.bindings[*].controls`, navigation blockers/links, NPC agents/targets, and `ui.presentation` camera references.
   - Missing or corrupted asset payloads (`Prop.asset`, `Visual.asset`, WAV files, UI fonts/images).
   - Missing animation clips on `Visual.clip` and `play.animation.graphs` against model `motion` metadata, plus unreachable animation states.
   - Missing or invalid audio cues, procedural graphs, WAV sample references, `play.audio.events` mappings, and cue names in scripts. A name built at run time, such as `'step-' + surface` or `` `${kind}-hit` ``, is an error only when no declared cue has that start and end. It is reported as `step-*` or `*-hit`.
   - Missing gameplay/library/behavior scripts, scripts that do not compile or load (each is loaded as the runtime loads it, unused ones too, and only the game script must return `step` or `orders`), unknown SDK behavior modules, and uninstalled plugin references.
   - A game that stores [progress](progress.md) and never reads it (`progress_never_read`, a warning).
2. **Navigation Reachability (`checks.navigation`)**:
   - When `play.navigation` is configured (or planar battle navigation is active), bakes the navigation mesh and checks for empty meshes (`navigation_empty`), disconnected walkable islands (`disconnected_nav_region`), one-way traps (`one_way_nav_trap`), and spawns/actors placed off the walkable mesh or unable to reach other regions (`unreachable_spawn`, `unreachable_nav_region`).
3. **Control Bindings (`checks.controls`)**:
   - Resolves `play.controls` / `ui.presentation.controls` via `interface::controls`, catching conflicting or invalid bindings (`control_binding_error`), declared actions/axes with zero bound keys/buttons/mouse/axes (`unmapped_control_action`), and gameplay scripts reading inputs that are not mapped in declared controls.
4. **Portable UI Interactive Nodes (`checks.ui`)**:
   - Compiles and mounts the portable `crates/interface` surface across `menu` and `playing` phases.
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

A part that this version cannot play is the error `not_playable_yet`, apart from `schema_validation` for a value that is wrong. `checks.play` has the ticks that were played and the digest of the end. With `includeWarnings: false` the answer lists errors only. The verdict and the counts stay the same.

### Example

```sh
./pe --session "$SID" qa.check '{"includeWarnings": true}'
```

---

## `qa.playtest` — Deterministic Multi-Seed Headless Playtester

`qa.playtest` fans any number of seeds across scoped worker threads (one per core, or fewer when [free memory](parallel-simulation.md#limits) is short, or 1–1,024 with `workers`; identical reports for any worker count, excluding `execution` timing metadata). Large runs (or `background: true`) automatically queue as durable background jobs inspectable with `job.status` and `job.wait`.

### Autonomous exploration

Each seed runs a deterministic exploration policy seeded strictly from `(seed, simulationFingerprint)`:
- **Portable UI transitions**: Mounts `interface::Surface`, tests visible interactive controls, follows `start` transitions into active play, and forwards emitted `input` axes and `uiEvents` into gameplay ticks.
- **Control sweep & exploration**: Systematically exercises every declared axis (`+1`/`-1`) and action press/release (plus inputs read in scripts).
- **Navigation goal-seeking**: When `play.navigation` is configured, samples reachable waypoints from the baked navigation mesh and steers movement axes toward waypoints, rotating targets upon arrival or stagnation.

### Detectors

1. **Soft-locks (`soft_lock`)**: Computes an authoritative progress digest per tick (state, quantized actor positions, UI data, active level, and outcome — excluding the monotonic tick counter) and flags stagnation lasting `stagnationWindow` consecutive ticks (default `90`, set `0` to disable).
2. **Script faults & tick aborts (`script_fault`)**: Catches Psychoscript throws, invariant rejections, and tick aborts at their exact failing tick.
3. **Dead UI controls (`dead_ui_control`)**: Flags interactive portable UI nodes that never change state, screen contents, or emit commands when activated.
4. **Audio issues**:
   - `audio_unused_cue`: Declared audio cues/graphs/soundEvents never triggered across any seed (excluding continuous music/ambient beds).
   - `audio_voice_overflow`: Concurrent active voices exceeding `play.audio.voiceLimits.active` / `graphMix.voices`, or tick aborts exceeding the per-tick sound limit.
   - `audio_invalid_trigger`: Undeclared cue names or invalid sound event/stream/parameter triggers.

### Minimal deterministic reproducers

Every finding includes a `reproducer` object containing:
- `seed`, `seat`, `revision`, `failureTick`, `lastValidTick`, `digest`
- `inputs`: A delta-debugged, minimal `Command` input ledger (`trimmedInputs <= originalInputs`) verified (`verified: true`) to replay cleanly to the exact `failureTick` via `run.start` + `run.input` + `run.step`.
- `uiInputs`: Present on `dead_ui_control` findings for direct replay with `ui.test`.
- `run`: Present when `persist: true` is passed, providing an immediately inspectable `run` handle for `run.inspect`, `run.profile`, or `profile.triage`.

### Example

```sh
./pe --session "$SID" qa.playtest '{
  "seeds": [1, 2, 3, 4],
  "ticks": 300,
  "stagnationWindow": 90,
  "workers": 4,
  "persist": true,
  "requestKey": "qa-playtest-01"
}'
```


---

## Planted Faults (`scripts/check-faults.py`)

Core crates embed deliberate regressions behind `--cfg fault="<name>"` (never Cargo features, so release builds contain zero fault branches). Run:

```sh
python3 -B scripts/check-faults.py --list
python3 -B scripts/check-faults.py --no-gpu   # CPU-only faults
python3 -B scripts/check-faults.py            # All CPU + GPU faults
```

The runner scans `crates/` to ensure every `#[cfg(fault = "...")]` is registered, confirms each baseline test passes, and verifies that enabling each fault compiles cleanly and causes its mapped test to fail (`test result: FAILED.`).

---

## Hidden-Test Agent Benchmarks (`tasks/` + `scripts/tasks.py`)

End-to-end agent tasks live under `tasks/<name>/` (`ask.md`, optional `setup.psy`, reference `solution.psy`, and hidden behavioral grader `check.py`).

```sh
# Free CI check: prove every hidden check fails before solution.psy and passes after
python3 -B scripts/tasks.py prove all

# Grade any headless CLI agent in an isolated temp workspace (tasks/ and .git stripped)
python3 -B scripts/tasks.py try all 'claude -p --dangerously-skip-permissions'
```

Scorecards (`summary.json`, `summary.md`, and per-task logs) are written under `target/tasks/<timestamp>/` tracking first-try pass rate and false-done rate.
