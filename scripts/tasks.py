#!/usr/bin/env python3
"""Hidden-test agent benchmark runner for PsychoEngine (`tasks/`).

Subcommands:
  list                       List all tasks in `tasks/` with their kind and summary.
  prove [task|all]           Free CI check: confirm each hidden `check.py` FAILS
                             on the starter project and PASSES after `solution.venom`.
  try <task|all> <agent-cmd> Run an external headless CLI agent in an isolated
                             workspace (no `tasks/`, no `solution.venom`, no `check.py`,
                             no `.git`), then grade with hidden `check.py` and write
                             a scorecard (pass rate & false-done rate) under
                             `target/tasks/<timestamp>/`.
"""

from __future__ import annotations

import argparse
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
TASKS_DIR = ROOT / "tasks"
if str(ROOT / "scripts") not in sys.path:
    sys.path.insert(0, str(ROOT / "scripts"))
import player_sources
import release_env


def discover_tasks() -> list[Path]:
    out = []
    if not TASKS_DIR.is_dir():
        return out
    for entry in sorted(TASKS_DIR.iterdir()):
        if not entry.is_dir() or entry.name.startswith("_") or entry.name.startswith("."):
            continue
        if (entry / "ask.md").is_file() and (entry / "check.py").is_file():
            out.append(entry)
    return out


def select_tasks(selector: str) -> list[Path]:
    all_tasks = discover_tasks()
    if selector == "all":
        return all_tasks
    names = [s.strip() for s in selector.split(",") if s.strip()]
    by_name = {t.name: t for t in all_tasks}
    chosen = []
    for name in names:
        if name not in by_name:
            raise SystemExit(f"Unknown task '{name}'. Available: {', '.join(sorted(by_name))}")
        chosen.append(by_name[name])
    return chosen


def find_task_script(task_dir: Path, stem: str) -> Path | None:
    for suffix in (".venom", ".psy"):
        cand = task_dir / f"{stem}{suffix}"
        if cand.is_file():
            return cand
    return None


def task_summary(task_dir: Path) -> tuple[str, str]:
    kind = "fix" if find_task_script(task_dir, "setup") is not None else "author"
    first = ""
    for line in (task_dir / "ask.md").read_text(encoding="utf-8").splitlines():
        s = line.strip().lstrip("#").strip()
        if s:
            first = s
            break
    return kind, first


def resolve_engine_bin(explicit: str | None) -> Path:
    if explicit:
        p = Path(explicit).resolve()
        if not p.is_file():
            raise SystemExit(f"Engine binary not found: {p}")
        return p
    target = Path(os.environ.get("PE_TARGET_DIR", ROOT / "target"))
    bin_name = "engine.exe" if os.name == "nt" else "engine"
    cand = target / "release" / bin_name
    if cand.is_file():
        return cand
    print("==> Building Pure-Venom `engine` binary (`pe.main`)...", flush=True)
    env = release_env.tool_environment(os.environ)
    venom = env["VENOM_BIN"]
    if not Path(venom).is_file():
        raise SystemExit(f"Venom compiler not found at VENOM_BIN={venom} (run scripts/get-venom.sh)")
    if not Path(env["BLOOD_STD_STORE"]).is_dir():
        raise SystemExit(f"Venom std-store not found at BLOOD_STD_STORE={env['BLOOD_STD_STORE']}")
    db_dir = Path(env.get("VENOM_DB") or (target / "venom-db"))
    cand.parent.mkdir(parents=True, exist_ok=True)
    db_dir.mkdir(parents=True, exist_ok=True)
    tmp_bin = cand.with_name(cand.name + ".new")
    tmp_bin.unlink(missing_ok=True)
    sources = player_sources.digests(ROOT)
    proc = subprocess.run(
        [venom, "build", "pe.main", "--release", "--fp-strict", "--db", str(db_dir), "-o", str(tmp_bin)],
        cwd=ROOT,
        env=env,
    )
    if proc.returncode != 0 or not tmp_bin.is_file():
        raise SystemExit("Failed to build Pure-Venom `engine` binary.")
    player_sources.mark(tmp_bin, sources, ROOT)
    release_env.host(tmp_bin)
    os.replace(tmp_bin, cand)
    cand.chmod(0o755)
    return cand


def pe_call(bin_path: Path, state_dir: Path, op: str, args: dict, session: str | None = None) -> dict:
    cmd = [str(bin_path)]
    if session:
        cmd.extend(["--session", session])
    cmd.extend([op, json.dumps(args)])
    env = os.environ.copy()
    env["ENGINE_STATE"] = str(state_dir)
    proc = subprocess.run(cmd, capture_output=True, text=True, env=env, timeout=180)
    out = proc.stdout.strip()
    if proc.returncode != 0:
        raise RuntimeError(f"pe {op} failed (rc={proc.returncode}): {out or proc.stderr.strip()}")
    data = json.loads(out)
    if isinstance(data, dict) and data.get("ok") is False and "error" in data:
        raise RuntimeError(f"pe {op} error: {data['error']}")
    return data


def init_workspace(bin_path: Path, work_dir: Path, task_dir: Path) -> tuple[Path, Path, str, str]:
    state_dir = work_dir / "state"
    project_dir = work_dir / "project"
    state_dir.mkdir(parents=True, exist_ok=True)
    created = pe_call(
        bin_path,
        state_dir,
        "project.create",
        {"path": str(project_dir), "template": "blank", "requestKey": f"{task_dir.name}-create"},
    )
    opened = pe_call(
        bin_path,
        state_dir,
        "session.open",
        {
            "project": str(project_dir),
            "branch": "main",
            "requestKey": f"{task_dir.name}-open",
        },
    )
    sid = opened["session"]
    rev = opened["revision"]
    setup = find_task_script(task_dir, "setup")
    if setup is not None:
        pe_call(
            bin_path,
            state_dir,
            "script.run",
            {
                "source": setup.read_text(encoding="utf-8"),
                "requestKey": f"{task_dir.name}-setup",
            },
            session=sid,
        )
        attached = pe_call(bin_path, state_dir, "session.attach", {}, session=sid)
        rev = attached["revision"]
        pe_call(
            bin_path,
            state_dir,
            "workspace.sync",
            {"base": rev, "requestKey": f"{task_dir.name}-sync-setup"},
            session=sid,
        )
    else:
        rev = created["revision"]
    return state_dir, project_dir, sid, rev


def run_hidden_check(
    bin_path: Path,
    state_dir: Path,
    project_dir: Path,
    sid: str,
    task_dir: Path,
    timeout: int,
    salt: str = "chk",
) -> tuple[bool, str, dict]:
    attached = pe_call(bin_path, state_dir, "session.attach", {}, session=sid)
    env = os.environ.copy()
    env.update(
        {
            "PE_BIN": str(bin_path),
            "ENGINE_STATE": str(state_dir),
            "TASK_PROJECT": str(project_dir),
            "TASK_SESSION": sid,
            "TASK_REVISION": attached["revision"],
            "TASK_CHECK_SALT": salt,
            "PYTHONPATH": str(TASKS_DIR),
            "PYTHONDONTWRITEBYTECODE": "1",
        }
    )
    proc = subprocess.run(
        [sys.executable, "-B", str(task_dir / "check.py")],
        cwd=project_dir,
        env=env,
        capture_output=True,
        text=True,
        timeout=timeout,
    )
    raw = (proc.stdout or "").strip()
    payload = {}
    if raw:
        try:
            payload = json.loads(raw.splitlines()[-1])
        except json.JSONDecodeError:
            payload = {"raw": raw}
    passed = proc.returncode == 0 and payload.get("pass") is True
    detail = payload.get("reason") or (proc.stderr.strip() if proc.stderr else raw)
    return passed, detail, payload


def cmd_list() -> int:
    tasks = discover_tasks()
    for t in tasks:
        kind, summary = task_summary(t)
        print(f"{t.name:28s} [{kind:6s}] {summary}")
    print(f"Total: {len(tasks)} tasks")
    return 0


def cmd_prove(selector: str, engine_arg: str | None, timeout: int) -> int:
    bin_path = resolve_engine_bin(engine_arg)
    tasks = select_tasks(selector)
    failed = 0
    t_all = time.monotonic()
    for task_dir in tasks:
        sol = find_task_script(task_dir, "solution")
        if sol is None:
            print(f"FAIL   {task_dir.name}: missing solution.venom", file=sys.stderr)
            failed += 1
            continue
        t0 = time.monotonic()
        with tempfile.TemporaryDirectory(prefix=f"pe-prove-{task_dir.name}-") as tmp:
            state_dir, project_dir, sid, _ = init_workspace(bin_path, Path(tmp), task_dir)
            pre_pass, pre_msg, _ = run_hidden_check(bin_path, state_dir, project_dir, sid, task_dir, timeout, salt="pre")
            if pre_pass:
                print(
                    f"FAIL   {task_dir.name}: hidden check PASSED BEFORE {sol.name} (trivial check!)",
                    file=sys.stderr,
                )
                failed += 1
                continue
            try:
                pe_call(
                    bin_path,
                    state_dir,
                    "script.run",
                    {
                        "source": sol.read_text(encoding="utf-8"),
                        "requestKey": f"{task_dir.name}-solution",
                    },
                    session=sid,
                )
            except Exception as exc:
                print(f"FAIL   {task_dir.name}: {sol.name} failed: {exc}", file=sys.stderr)
                failed += 1
                continue
            post_pass, post_msg, _ = run_hidden_check(bin_path, state_dir, project_dir, sid, task_dir, timeout, salt="post")
            dt = time.monotonic() - t0
            if not post_pass:
                print(
                    f"FAIL   {task_dir.name}: hidden check FAILED AFTER {sol.name} ({dt:.2f}s): {post_msg}",
                    file=sys.stderr,
                )
                failed += 1
            else:
                print(f"PROVEN {task_dir.name:28s} (pre=fail, post=pass, {dt:.2f}s)")
    elapsed = time.monotonic() - t_all
    print(f"Task proofs: {len(tasks) - failed}/{len(tasks)} proven in {elapsed:.1f}s.")
    return 0 if failed == 0 else 1


def cmd_try(selector: str, agent_cmd: str, engine_arg: str | None, timeout: int, out_dir: str | None) -> int:
    bin_path = resolve_engine_bin(engine_arg)
    tasks = select_tasks(selector)
    stamp = datetime.now(timezone.utc).strftime("%Y%m%d-%H%M%S")
    base_target = Path(os.environ.get("PE_TARGET_DIR", ROOT / "target"))
    report_dir = Path(out_dir).resolve() if out_dir else (base_target / "tasks" / stamp)
    report_dir.mkdir(parents=True, exist_ok=True)

    rows = []
    for task_dir in tasks:
        t0 = time.monotonic()
        with tempfile.TemporaryDirectory(prefix=f"pe-try-{task_dir.name}-") as tmp:
            work = Path(tmp)
            state_dir, project_dir, sid, rev = init_workspace(bin_path, work, task_dir)
            # Isolated agent workspace: contains ONLY ask.md and project/ — never tasks/ or .git.
            prompt_text = (
                (task_dir / "ask.md").read_text(encoding="utf-8").strip()
                + "\n\n## Environment\n"
                + f"- Engine CLI binary: `{bin_path}` (`$PE_BIN`)\n"
                + f"- State directory: `{state_dir}` (`$ENGINE_STATE`)\n"
                + f"- Project path: `{project_dir}` (`$TASK_PROJECT`)\n"
                + f"- Open session on branch `main`: `{sid}` (`$TASK_SESSION`, base revision `{rev}`)\n"
                + "- Write the scene with `scene.build`, game scripts with `script.set` in `scene.patch`, and the interface with `ui.set`, in the session `$TASK_SESSION`.\n"
            )
            ask_path = work / "ask.md"
            ask_path.write_text(prompt_text, encoding="utf-8")

            # Expose `pe` shim on PATH inside the isolated temp bin directory.
            bin_dir = work / "bin"
            bin_dir.mkdir()
            pe_shim = bin_dir / "pe"
            pe_shim.write_text(
                f"#!/bin/sh\nexec {shlex.quote(str(bin_path))} \"$@\"\n",
                encoding="utf-8",
            )
            pe_shim.chmod(0o755)

            env = os.environ.copy()
            env.update(
                {
                    "PE_BIN": str(bin_path),
                    "ENGINE_STATE": str(state_dir),
                    "TASK_PROJECT": str(project_dir),
                    "TASK_SESSION": sid,
                    "TASK_REVISION": rev,
                    "PATH": f"{bin_dir}:{env.get('PATH', '')}",
                }
            )

            formatted = agent_cmd.replace("{prompt_file}", str(ask_path)).replace(
                "{project}", str(project_dir)
            )
            uses_placeholder = "{prompt_file}" in agent_cmd or "{project}" in agent_cmd
            try:
                proc = subprocess.run(
                    formatted,
                    shell=True,
                    cwd=work,
                    env=env,
                    input=None if uses_placeholder else prompt_text,
                    capture_output=True,
                    text=True,
                    timeout=timeout,
                )
                agent_rc = proc.returncode
                agent_out = proc.stdout or ""
                agent_err = proc.stderr or ""
                timed_out = False
            except subprocess.TimeoutExpired as exc:
                agent_rc = 124
                agent_out = (exc.stdout or "") if isinstance(exc.stdout, str) else ""
                agent_err = (exc.stderr or "") if isinstance(exc.stderr, str) else ""
                timed_out = True

            # Sync any on-disk edits the agent may have made directly if needed.
            passed, detail, payload = run_hidden_check(bin_path, state_dir, project_dir, sid, task_dir, timeout)
            dt = time.monotonic() - t0
            false_done = (agent_rc == 0) and (not passed)

            task_log = report_dir / f"{task_dir.name}.log"
            task_log.write_text(
                f"=== AGENT STDOUT ===\n{agent_out}\n=== AGENT STDERR ===\n{agent_err}\n=== CHECK ===\n{json.dumps(payload, indent=2)}\n",
                encoding="utf-8",
            )
            rows.append(
                {
                    "task": task_dir.name,
                    "passed": passed,
                    "agentExitCode": agent_rc,
                    "timedOut": timed_out,
                    "falseDone": false_done,
                    "seconds": round(dt, 2),
                    "detail": detail,
                }
            )
            tag = "PASS" if passed else ("FALSE-DONE" if false_done else "FAIL")
            print(f"{tag:10s} {task_dir.name:28s} (agent_rc={agent_rc}, {dt:.1f}s) {'' if passed else detail}")

    passed_n = sum(1 for r in rows if r["passed"])
    false_done_n = sum(1 for r in rows if r["falseDone"])
    summary = {
        "timestamp": stamp,
        "agentCmd": agent_cmd,
        "total": len(rows),
        "passed": passed_n,
        "passRate": round(passed_n / len(rows), 4) if rows else 0.0,
        "falseDone": false_done_n,
        "falseDoneRate": round(false_done_n / len(rows), 4) if rows else 0.0,
        "tasks": rows,
    }
    (report_dir / "summary.json").write_text(json.dumps(summary, indent=2) + "\n", encoding="utf-8")
    md_lines = [
        f"# Agent Benchmark Report ({stamp})",
        "",
        f"- Command: `{agent_cmd}`",
        f"- First-try pass rate: **{passed_n}/{len(rows)}** ({summary['passRate']*100:.1f}%)",
        f"- False-done rate: **{false_done_n}/{len(rows)}** ({summary['falseDoneRate']*100:.1f}%)",
        "",
        "| Task | Result | Agent RC | False Done | Time (s) | Note |",
        "|---|---|---:|---|---:|---|",
    ]
    for r in rows:
        res = "PASS" if r["passed"] else "FAIL"
        md_lines.append(
            f"| `{r['task']}` | {res} | {r['agentExitCode']} | {'yes' if r['falseDone'] else 'no'} | {r['seconds']} | {r['detail'].replace('|', '/')[:100]} |"
        )
    (report_dir / "summary.md").write_text("\n".join(md_lines) + "\n", encoding="utf-8")
    print(f"\nReport written to {report_dir / 'summary.md'}")
    print(f"First-try pass: {passed_n}/{len(rows)} | False-done: {false_done_n}/{len(rows)}")
    return 0 if passed_n == len(rows) else 1


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="cmd", required=True)

    sub.add_parser("list", help="List all benchmark tasks.")

    p_prove = sub.add_parser("prove", help="Verify hidden checks fail before solution.venom and pass after.")
    p_prove.add_argument("task", nargs="?", default="all", help="Task name, comma list, or 'all'.")
    p_prove.add_argument("--engine", help="Path to built engine binary.")
    p_prove.add_argument("--timeout", type=int, default=120, help="Per-check timeout in seconds.")

    p_try = sub.add_parser("try", help="Run a headless CLI agent in an isolated workspace and grade it.")
    p_try.add_argument("task", help="Task name, comma list, or 'all'.")
    p_try.add_argument("agent_cmd", help="Shell command for the headless agent (reads prompt on stdin or {prompt_file}).")
    p_try.add_argument("--engine", help="Path to built engine binary.")
    p_try.add_argument("--timeout", type=int, default=300, help="Per-task agent timeout in seconds.")
    p_try.add_argument("--out", help="Directory for summary.json, summary.md and logs.")

    args = parser.parse_args()
    if args.cmd == "list":
        return cmd_list()
    if args.cmd == "prove":
        return cmd_prove(args.task, args.engine, args.timeout)
    if args.cmd == "try":
        return cmd_try(args.task, args.agent_cmd, args.engine, args.timeout, args.out)
    return 2


if __name__ == "__main__":
    raise SystemExit(main())
