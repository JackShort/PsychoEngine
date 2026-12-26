# PsychoEngine Hidden-Test Agent Benchmark (`tasks/`)

Each subdirectory under `tasks/` is a self-contained game-authoring or debugging task with:

- `ask.md` — natural-language prompt given to the agent.
- `setup.venom` *(optional)* — starter scene/state applied before the task begins (used for bug-fix tasks).
- `solution.venom` — reference pure-Venom script solution used only by `prove` to verify the task is solvable and fair.
- `check.py` — hidden behavioral grading script run against the finished project; never exposed to the agent during `try`.

## Usage

```bash
# List all tasks
python3 -B scripts/tasks.py list

# Free CI check (no LLM): verify every hidden check FAILS before solution.venom and PASSES after
python3 -B scripts/tasks.py prove all

# Run any headless CLI agent against a task or the full suite in an isolated temp workspace
# (contains only ask.md + starter project — no tasks/, no check.py, no solution.venom, no .git)
python3 -B scripts/tasks.py try all 'claude -p --dangerously-skip-permissions'
python3 -B scripts/tasks.py try fix_floating_and_overlap 'codex exec - < {prompt_file}'
```

Reports (`summary.json`, `summary.md`, and per-task stdout/stderr logs) are written to `target/tasks/<timestamp>/` and track both **first-try pass rate** and **false-done rate** (agent exits `0` while hidden behavioral checks fail).
