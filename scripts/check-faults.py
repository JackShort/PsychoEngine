#!/usr/bin/env python3
"""Mutation-testing guard for Venom `pe-verify` fail-first `verify.breaks(...)` gates.

Every planted bug negative control in `packages/pe-verify/src/` injects a deliberate
model fault into an exhaustive BFS state-machine exploration and asserts via
`verify.breaks("<name>", verdict, ...)` + `verify.assert_all_break(...)` that the exact
expected `(op, FailureId)` invariant violation is deterministically caught.

This script:
  1. Scans `packages/pe-verify/src/*.blood` for every `verify.breaks("...", ...)`
     declaration and validates 1:1 parity with the `FAULTS` manifest below (`8/8`).
  2. Executes the mapped `pe-verify` test targets via `$VENOM_BIN test --release` with
     `BLOOD_NO_VERDICT_CACHE=1` so every fail-first mutation gate executes fresh.
"""

from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import time

sys.dont_write_bytecode = True
import release_env

ROOT = Path(__file__).resolve().parents[1]
PE_VERIFY_SRC = ROOT / "packages/pe-verify/src"
BREAKS_RE = re.compile(r'verify\.breaks\(\s*"([a-z0-9_-]+)"')

# 1:1 manifest of all 8 fail-first `verify.breaks` negative controls in `pe-verify`.
FAULTS = [
    {
        "name": "store-drop-conflict",
        "package": "pe-verify",
        "test": "M-STORE-1..6",
        "op": "scene.patch",
        "failure_id": "M-STORE-1:revision_conflict_dropped",
        "gpu": False,
        "summary": "Scene store drops stale-revision CAS conflict on scene.patch",
    },
    {
        "name": "net-stale-gen",
        "package": "pe-verify",
        "test": "M-NET-1..6",
        "op": "network.input",
        "failure_id": "M-NET-2:stale_gen_accepted",
        "gpu": False,
        "summary": "Multiplayer room accepts input carrying a stale reconnect generation",
    },
    {
        "name": "world-skip-spot-cap",
        "package": "pe-verify",
        "test": "M-WORLD-1..5",
        "op": "npc.claim_s1",
        "failure_id": "M-WORLD-1:spot_capacity_exceeded",
        "gpu": False,
        "summary": "NPC spot reservation skips per-spot capacity enforcement",
    },
    {
        "name": "ui-stale-text-node",
        "package": "pe-verify",
        "test": "M-UI-1..4",
        "op": "ui.update_model",
        "failure_id": "M-UI-1:stale_text_node",
        "gpu": False,
        "summary": "Retained UI reconciler leaves stale text node after model update",
    },
    {
        "name": "corrupt-seek-digest",
        "package": "pe-verify",
        "test": "M-CINEMA-1..3",
        "op": "run.seek",
        "failure_id": "M-RUNNER-1:corrupt_seek_digest",
        "gpu": False,
        "summary": "Deterministic runner seek fails to reproduce exact tick state digest",
    },
    {
        "name": "render-skip-dirty-cascade",
        "package": "pe-verify",
        "test": "M-CINEMA-1..3",
        "op": "shadows.step",
        "failure_id": "M-RENDER-1:stale_cascade_skipped",
        "gpu": False,
        "summary": "Shadow cascade scheduler skips redrawing a dirty cascade",
    },
    {
        "name": "pkg-skip-tamper-check",
        "package": "pe-verify",
        "test": "M-CINEMA-1..3",
        "op": "pkg.install_helper",
        "failure_id": "M-PKG-1:tampered_bundle_accepted",
        "gpu": False,
        "summary": "Package installer accepts a bundle with a tampered checksum",
    },
    {
        "name": "mcp-drop-tool-sync",
        "package": "pe-verify",
        "test": "M-CINEMA-1..3",
        "op": "mcp.tools_list",
        "failure_id": "M-DAEMON-2:stale_toolset_after_close",
        "gpu": False,
        "summary": "MCP daemon returns stale toolset after session close",
    },
]


def discover_source_faults() -> dict[str, list[str]]:
    found: dict[str, list[str]] = {}
    if not PE_VERIFY_SRC.is_dir():
        return found
    for src in sorted(PE_VERIFY_SRC.rglob("*.blood")):
        text = src.read_text(encoding="utf-8", errors="replace")
        for m in BREAKS_RE.finditer(text):
            name = m.group(1)
            rel = str(src.relative_to(ROOT))
            found.setdefault(name, [])
            if rel not in found[name]:
                found[name].append(rel)
    return found


def validate_manifest(discovered: dict[str, list[str]]) -> list[str]:
    errors = []
    registered = {f["name"] for f in FAULTS}
    for name, files in sorted(discovered.items()):
        if name not in registered:
            errors.append(f"unregistered verify.breaks fault '{name}' found in {', '.join(files)}")
    for f in FAULTS:
        if f["name"] not in discovered:
            errors.append(f"manifest fault '{f['name']}' not found in packages/pe-verify/src/")
    return errors


def run_venom_tests(
    test_filters: list[str],
    timeout: int,
) -> tuple[int, float, dict | None, str]:
    env = release_env.tool_environment(os.environ)
    env["BLOOD_NO_VERDICT_CACHE"] = "1"
    store_args = release_env.venom_store_args(env, slot="test")
    venom = env["VENOM_BIN"]
    cmd = [
        venom,
        "test",
        "--release",
        *store_args,
        "--format=json",
        "packages/pe-verify",
    ]
    for tf in test_filters:
        cmd.extend(["-k", tf])
    t0 = time.monotonic()
    proc = subprocess.run(
        cmd,
        cwd=ROOT,
        env=env,
        capture_output=True,
        text=True,
        timeout=timeout,
    )
    dt = time.monotonic() - t0
    stdout = proc.stdout or ""
    stderr = proc.stderr or ""
    parsed: dict | None = None
    if stdout.strip():
        try:
            parsed = json.loads(stdout)
        except json.JSONDecodeError:
            parsed = None
    combined = stdout + "\n" + stderr
    return proc.returncode, dt, parsed, combined


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--list", action="store_true", help="List all planted faults and exit.")
    parser.add_argument(
        "--filter",
        action="append",
        default=[],
        help="Substring filter on fault name, op, or failure_id (may be repeated).",
    )
    parser.add_argument("--no-gpu", action="store_true", help="Skip GPU faults (all 8 Venom faults are CPU).")
    parser.add_argument("--gpu-only", action="store_true", help="Run only GPU faults.")
    parser.add_argument("--skip-baseline", action="store_true", help="Accepted for CLI compatibility.")
    parser.add_argument("--timeout", type=int, default=300, help="Per-invocation timeout in seconds.")
    parser.add_argument("--json", dest="json_out", help="Optional path to write structured JSON report.")
    args = parser.parse_args()

    discovered = discover_source_faults()
    manifest_errors = validate_manifest(discovered)
    if manifest_errors:
        for err in manifest_errors:
            print(f"MANIFEST ERROR: {err}", file=sys.stderr)
        return 2

    selected = []
    for f in FAULTS:
        if args.no_gpu and f["gpu"]:
            continue
        if args.gpu_only and not f["gpu"]:
            continue
        if args.filter and not any(
            pat in f["name"] or pat in f["op"] or pat in f["failure_id"] or pat in f["test"]
            for pat in args.filter
        ):
            continue
        selected.append(f)

    if args.list:
        for f in selected:
            files = ", ".join(discovered.get(f["name"], []))
            print(f"{f['package']:10s} cpu  {f['name']:28s} {files}")
            print(f"           test: {f['test']}  op={f['op']}  id={f['failure_id']}")
            print(f"           note: {f['summary']}")
        print(f"Total: {len(selected)} faults")
        return 0

    if not selected:
        print("No faults matched selection.", file=sys.stderr)
        return 2

    # Deduplicate test executions and run all selected tests in a single Venom invocation.
    by_test: dict[str, list[dict]] = {}
    for f in selected:
        by_test.setdefault(f["test"], []).append(f)

    results = []
    failed = 0
    t_start = time.monotonic()

    print(f"==> Verifying {len(selected)} fail-first Venom verify.breaks mutation gate(s)...")
    test_filters = list(by_test.keys())
    rc, dt, parsed, out = run_venom_tests(test_filters, args.timeout)
    choices = parsed.get("choices", []) if isinstance(parsed, dict) else []
    batch_ok = (
        rc == 0
        and isinstance(parsed, dict)
        and int(parsed.get("failed", 0)) == 0
        and int(parsed.get("refused", 0)) == 0
        and int(parsed.get("executed", 0)) >= len(test_filters)
    )
    printed_batch_tail = False

    for test_filter, group in by_test.items():
        matched = [c for c in choices if test_filter in str(c.get("name", ""))]
        if matched:
            ok = all(
                not c.get("refusal")
                and isinstance(c.get("observation"), dict)
                and c["observation"].get("stop") == "Complete"
                and int(c["observation"].get("ran", 0)) >= 1
                for c in matched
            ) and (batch_ok or rc == 0)
        else:
            ok = False

        for f in group:
            status = "caught" if ok else "failed"
            results.append(
                {
                    "name": f["name"],
                    "package": f["package"],
                    "test": f["test"],
                    "op": f["op"],
                    "failureId": f["failure_id"],
                    "gpu": f["gpu"],
                    "status": status,
                    "seconds": round(dt, 2),
                }
            )
            if ok:
                print(f"  CAUGHT [{f['package']}] {f['name']:26s} ({f['failure_id']}, {dt:.1f}s)")
            else:
                failed += 1
                print(f"  FAIL   [{f['package']}] {f['name']} (rc={rc}, {dt:.1f}s)", file=sys.stderr)
        if not ok:
            detail_lines = []
            for c in matched:
                if c.get("refusal"):
                    detail_lines.append(f"refused: {c['refusal']}")
                obs = c.get("observation") or {}
                for field in ("detail", "stderr", "stdout"):
                    val = str(obs.get(field) or "").strip()
                    if val:
                        detail_lines.extend(val.splitlines()[-10:])
            if detail_lines:
                for line in detail_lines[-15:]:
                    print(f"    | {line}", file=sys.stderr)
            elif not printed_batch_tail:
                printed_batch_tail = True
                for line in out.strip().splitlines()[-15:]:
                    print(f"    | {line}", file=sys.stderr)

    elapsed = time.monotonic() - t_start
    print(f"Fault check complete: {len(selected) - failed}/{len(selected)} caught in {elapsed:.1f}s.")
    if args.json_out:
        Path(args.json_out).write_text(
            json.dumps(
                {
                    "toolchain": "venom",
                    "total": len(selected),
                    "caught": len(selected) - failed,
                    "results": results,
                },
                indent=2,
            )
            + "\n",
            encoding="utf-8",
        )
    return 0 if failed == 0 else 1


if __name__ == "__main__":
    raise SystemExit(main())
