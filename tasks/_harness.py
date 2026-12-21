"""Shared grading helper imported by hidden `tasks/<name>/check.py` scripts."""

import json
import os
from pathlib import Path
import subprocess
import sys


def _env(key: str) -> str:
    val = os.environ.get(key)
    if not val:
        raise RuntimeError(f"missing required environment variable {key}")
    return val


def pe(op: str, args: dict | None = None, *, session: str | None = None) -> dict:
    """Invoke the engine CLI and return parsed JSON output."""
    bin_path = _env("PE_BIN")
    state_dir = _env("ENGINE_STATE")
    sid = session if session is not None else os.environ.get("TASK_SESSION")
    cmd = [bin_path]
    if sid and op not in ("project.create", "session.open", "session.list", "guide", "search", "describe", "capabilities"):
        cmd.extend(["--session", sid])
    cmd.append(op)
    if args is not None:
        payload = dict(args)
        salt = os.environ.get("TASK_CHECK_SALT", "")
        if salt and isinstance(payload.get("requestKey"), str):
            payload["requestKey"] = f"{salt}-{payload['requestKey']}"
        cmd.append(json.dumps(payload))
    env = os.environ.copy()
    env["ENGINE_STATE"] = state_dir
    proc = subprocess.run(cmd, capture_output=True, text=True, env=env, timeout=120)
    out = proc.stdout.strip()
    if proc.returncode != 0:
        raise RuntimeError(
            f"pe {op} failed (rc={proc.returncode}): {out or proc.stderr.strip()}"
        )
    try:
        data = json.loads(out)
    except json.JSONDecodeError as exc:
        raise RuntimeError(f"pe {op} returned invalid JSON: {out[:400]}") from exc
    if isinstance(data, dict) and data.get("ok") is False and "error" in data:
        raise RuntimeError(f"pe {op} returned engine error: {data['error']}")
    return data


def attach() -> dict:
    return pe("session.attach")


def start_run(revision: str | None = None, seed: int = 1, seat: int = 0, key: str = "chk-start") -> str:
    args = {"seed": seed, "seat": seat, "requestKey": key}
    if revision is not None:
        args["revision"] = revision
    return pe("run.start", args)["run"]


def input_run(run_id: str, expected_tick: int, command: dict, key: str) -> dict:
    return pe(
        "run.input",
        {
            "run": run_id,
            "expectedTick": expected_tick,
            "command": command,
            "requestKey": key,
        },
    )


def step_run(run_id: str, expected_tick: int, ticks: int, key: str) -> dict:
    return pe(
        "run.step",
        {
            "run": run_id,
            "expectedTick": expected_tick,
            "ticks": ticks,
            "requestKey": key,
        },
    )


def stop_run(run_id: str, expected_tick: int, key: str = "chk-stop") -> None:
    pe(
        "run.stop",
        {"run": run_id, "expectedTick": expected_tick, "requestKey": key},
    )


def pass_check(details: dict | None = None) -> int:
    print(json.dumps({"pass": True, "details": details or {}}))
    return 0


def fail_check(reason: str, details: dict | None = None) -> int:
    print(json.dumps({"pass": False, "reason": reason, "details": details or {}}))
    return 1


def project_dir() -> Path:
    return Path(_env("TASK_PROJECT"))


def run_check(fn) -> None:
    try:
        details = fn()
        raise SystemExit(pass_check(details if isinstance(details, dict) else {}))
    except AssertionError as exc:
        raise SystemExit(fail_check(str(exc) or "assertion failed"))
    except Exception as exc:
        raise SystemExit(fail_check(f"{type(exc).__name__}: {exc}"))
