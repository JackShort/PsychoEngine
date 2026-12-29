#!/usr/bin/env python3
"""Static & structural performance-fault CI guardrails for Pure-Venom PsychoEngine.

Prevents systemic Venom memory/copy faults (such as 45fa6c9bf, 96e448fee, per-tick
snapshot/restore storms, PluginSet table-handoff drift, O(n^2) Vec.remove(0) loops,
and large @derive(Copy) structs) from ever silently regressing into the codebase.

Guards:
  1. Venom Lint Performance Ratchets (`venom lint --format=json` or `--lint-json`):
       - `errors == 0` across {packages, plugins, ffi, targets}
       - `warnings == 0`, `remove_front_in_loop == 0`, and
         `large_copy_struct >= 104 B == 0` on `targets/` (locking W5-4 permanently)
       - Zero-new-regression ratchets across {packages, plugins, ffi} (frozen per-def
         allowlist for the 17 legacy `remove_front_in_loop` sites and per-package
         ceilings for the 299 legacy `large_copy_struct >= 104 B` structs; pass
         `--strict-workspace-lint` to enforce 0 workspace-wide)
  2. Box Value-Copy Trap Scanner (catches 45fa6c9bf & 96e448fee):
       - Flags `let <ident> = <expr>.view_of()[0u64]` / `[0]` (and `let <ident>: view T =
         <expr>.view_of()[0u64]` single-step binds, which also copy in Venom) across all
         non-test `.blood` files under {packages, plugins, ffi, targets}
       - Flags two-step `let v = <box>.view_of(); let x = v[0u64]` without `: view`
         when `<box>` is a `std.Box<...>` or boxed slot/handle
       - Audits `plugins/*/src/world_plugin.blood`, `packages/pe-stock/src/plugins.blood`,
         `targets/player-web/src/web_plugins.blood`, and `targets/pe/src/world_plugins.blood`
         copy helpers (`clone_*`, `*without_tables*`, `*duplicate*`, `move_tables`)
  3. Forbidden Snapshot/Restore or JSON Re-parse Inside Per-Tick Plugin Copy:
       - Scans `plugins/*/src/world_plugin.blood` inside `fn duplicate(`,
         `fn without_tables(`, and `fn clone_state(` (and `fn clone_sim(` / `Clone.clone`
         under `--strict-plugins`) for `PluginState.snapshot`, `PluginState.restore`,
         `rebuild_session`, `Value.parse`, or `json.parse`
  4. Cross-Player `PluginSet` Table-Handoff Parity Check:
       - Discovers every plugin in `plugins/*/src/world_plugin.blood` implementing
         `fn without_tables(` and verifies ALL THREE shipping `PluginSet`s
         (`DesktopPluginSet`, `WebPluginSet`, `PeWorldPluginSet`) wire every such plugin
         into BOTH `*copy_slots_without_tables` AND `fn move_tables(`
       - Verifies `targets/pe/src/custom_player.blood` (and `custom_player_text.blood`)
         detect and wire `without_tables` cleanly
  5. Zero-Alloc & Struct-Layout Static Check (`blood-lint.json`):
       - Verifies `blood-lint.json` does not suppress `remove_front_in_loop`,
         `large_copy_struct`, `needless_clone`, `redundant_self_copy`,
         `clone_then_clear`, or `eager_front_compact`
"""

from __future__ import annotations

import argparse
from collections import Counter
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
from typing import Any

sys.dont_write_bytecode = True

SCRIPT_DIR = Path(__file__).resolve().parent
DEFAULT_ROOT = SCRIPT_DIR.parent

SCAN_ROOTS = ("packages", "plugins", "ffi", "targets")

# ---------------------------------------------------------------------------
# Guard 1 baselines (frozen from HEAD after W5-4 cleaned targets/ to 0)
# ---------------------------------------------------------------------------
LARGE_COPY_LIMIT_BYTES = 104

# Exact legacy `(file, def_name) -> count` baseline for `remove_front_in_loop`
# outside `targets/`. Any new site anywhere in {packages,plugins,ffi,targets}
# fails immediately; fixing legacy sites lowers the count and always passes.
LEGACY_REMOVE_FRONT_IN_LOOP: dict[tuple[str, str], int] = {
    ("packages/art/src/pack_files.blood", "art.Lane.take"): 1,
    ("packages/engine/src/draft_files.blood", "engine.SqliteProjectStore.save_drafts"): 2,
    ("packages/engine/src/live_draft.blood", "engine.DraftStore.tidy"): 1,
    ("packages/render/src/path_tracer_bake.blood", "pe_render.BakeAgain.fill"): 1,
    ("packages/render/src/path_tracer_bake.blood", "pe_render.BakeAgain.new"): 2,
    ("packages/render/src/path_tracer_bake.blood", "pe_render.BakeAgain.settle"): 1,
    ("packages/render/src/path_tracer_bake.blood", "pe_render.BakeState.absorb"): 2,
    ("packages/render/src/path_tracer_bake.blood", "pe_render.BakeState.fill"): 1,
    ("packages/world/src/action_queue.blood", "world.ActionQueue.commit"): 2,
    ("plugins/cloth/src/live_detail.blood", "pe_cloth.LiveSurfaces.fit_fine"): 1,
    ("plugins/network/src/client_session.blood", "pe_network.PatchJournal.advance"): 1,
    ("plugins/network/src/predict.blood", "pe_network.ReplicaPredictor.advance"): 1,
    ("plugins/network/src/predict.blood", "pe_network.ReplicaPredictor.reconcile"): 1,
}

# Frozen per-package ceilings for `large_copy_struct >= 104 B`.
# Any package NOT listed here (including ALL `targets/*`, `packages/pe-stock`,
# `ffi/*`, `plugins/audio`, `plugins/navigation`, `plugins/npc`, `plugins/ui`,
# etc.) has a hard ceiling of 0.
LEGACY_LARGE_COPY_104_BY_PKG: dict[str, int] = {
    "packages/art": 14,
    "packages/engine": 1,
    "packages/interface": 1,
    "packages/kernel": 22,
    "packages/pe-gpu-abi": 1,
    "packages/pe-play": 2,
    "packages/pe-plugin": 1,
    "packages/pe-script": 1,
    "packages/pe-stage": 4,
    "packages/pe-walk": 2,
    "packages/recipe": 4,
    "packages/render": 113,
    "packages/sound": 6,
    "packages/world": 47,
    "plugins/atmosphere": 7,
    "plugins/character-animation": 3,
    "plugins/cloth": 7,
    "plugins/crowds": 5,
    "plugins/destruction": 5,
    "plugins/fluid-studio": 4,
    "plugins/fluids": 7,
    "plugins/importers": 1,
    "plugins/light-baker": 3,
    "plugins/modeler": 12,
    "plugins/ocean": 6,
    "plugins/pcg": 3,
    "plugins/vehicles": 3,
    "plugins/vfx": 14,
}

# Pre-W6-1/W6-2 known plugin duplicate violations (only exempted when caller
# explicitly passes `--allow-known-plugin-dups`; NEVER exempted by default).
KNOWN_PLUGIN_DUPS = frozenset({
    "audio",
    "character-animation",
    "cloth",
    "ui",
    "vehicles",
})

# Small primitive types whose Box<T> copy would be trivial (still noted as info).
PRIMITIVE_TYPES = frozenset({
    "u8", "u16", "u32", "u64", "usize",
    "i8", "i16", "i32", "i64", "isize",
    "f32", "f64", "bool", "char",
})

# Well-known large structs to label clearly in Box-copy diagnostics.
LARGE_STRUCT_HINTS = (
    "SimState", "World", "Run", "Arcade", "Painter", "Scene", "Project",
    "RunningScene", "WebScenePainter", "WebPlayerSession", "PweFilmPrevious",
    "DesktopPluginSlots", "WebPluginSlots", "PeWorldPluginSlots",
    "Physics", "Poses", "Terrain", "Keeper", "Mesh", "Model",
)

# Guard 3 forbidden per-tick copy patterns.
FORBIDDEN_COPY_PATTERNS: tuple[tuple[str, re.Pattern[str]], ...] = (
    ("PluginState.snapshot", re.compile(r"\bPluginState\.snapshot\s*\(")),
    ("PluginState.restore", re.compile(r"\bPluginState\.restore\s*\(")),
    ("rebuild_session", re.compile(r"\brebuild_session[A-Za-z0-9_]*\s*\(")),
    ("Value.parse", re.compile(r"\bValue\.parse\s*\(")),
    ("json.parse", re.compile(r"\b(?:std\.)?json(?:\.parse|_parse)\s*\(")),
)

# Guard 4 shipping PluginSet definitions.
SHIPPING_PLUGIN_SETS: tuple[dict[str, str], ...] = (
    {
        "name": "DesktopPluginSet",
        "path": "packages/pe-stock/src/plugins.blood",
        "slots_struct": "DesktopPluginSlots",
        "copy_fn": "dp_copy_slots_without_tables",
    },
    {
        "name": "WebPluginSet",
        "path": "targets/player-web/src/web_plugins.blood",
        "slots_struct": "WebPluginSlots",
        "copy_fn": "copy_slots_without_tables",
    },
    {
        "name": "PeWorldPluginSet",
        "path": "targets/pe/src/world_plugins.blood",
        "slots_struct": "PeWorldPluginSlots",
        "copy_fn": "pe_copy_slots_without_tables",
    },
)

# Guard 5 protected lint rules that must never be suppressed in blood-lint.json.
PROTECTED_LINT_RULES: tuple[str, ...] = (
    "remove_front_in_loop",
    "large_copy_struct",
    "needless_clone",
    "redundant_self_copy",
    "clone_then_clear",
    "eager_front_compact",
)

LARGE_COPY_BYTES_RE = re.compile(r"\bis\s+(\d+)\s+bytes\b")


# ---------------------------------------------------------------------------
# Venom / Blood lexical & structural helpers (comment & string safe)
# ---------------------------------------------------------------------------

def _is_ident_char(ch: str) -> bool:
    return ch.isalnum() or ch == "_"


# Fast token boundary finder for the `${ ... }` interpolation-aware Venom lexer.
_OUTER_TOK_RE = re.compile(r'//|/\*|r#"|b?"|[{}]')
_STR_TOK_RE = re.compile(r'\\[\s\S]|"|\$\{')


def _spaces_keep_newlines(s: str) -> str:
    if "\n" not in s:
        return " " * len(s)
    return re.sub(r"[^\n]", " ", s)


def strip_blood_comments_and_strings(text: str) -> str:
    """Replace comments and string literal bodies with spaces, preserving newlines.

    Handles `//` line comments, nested `/* ... */` block comments, `r#"..."#` raw strings,
    `b"..."` byte strings, and `"..."` interpolated strings including nested `${ ... }`
    expressions containing quotes or braces. Line numbers and offsets remain 1:1.
    """
    n = len(text)
    out: list[str] = []
    pos = 0
    depth = 0
    str_stack: list[int] = []
    in_str = False

    while pos < n:
        if in_str:
            m = _STR_TOK_RE.search(text, pos)
            if not m:
                out.append(_spaces_keep_newlines(text[pos:]))
                break
            if m.start() > pos:
                out.append(_spaces_keep_newlines(text[pos:m.start()]))
            tok = m.group(0)
            if tok[0] == "\\":
                out.append(_spaces_keep_newlines(tok))
                pos = m.end()
            elif tok == '"':
                out.append('"')
                in_str = False
                pos = m.end()
            else:  # `${`
                out.append("  ")
                str_stack.append(depth)
                depth += 1
                in_str = False
                pos = m.end()
            continue

        m = _OUTER_TOK_RE.search(text, pos)
        if not m:
            out.append(text[pos:])
            break
        if m.start() > pos:
            out.append(text[pos:m.start()])
        tok = m.group(0)
        start = m.start()
        if tok == "//":
            nl = text.find("\n", m.end())
            if nl == -1:
                out.append(" " * (n - start))
                break
            out.append(" " * (nl - start))
            pos = nl
        elif tok == "/*":
            cdepth = 1
            i = m.end()
            while i < n and cdepth > 0:
                nxt_open = text.find("/*", i)
                nxt_close = text.find("*/", i)
                if nxt_close == -1:
                    i = n
                    break
                if nxt_open != -1 and nxt_open < nxt_close:
                    cdepth += 1
                    i = nxt_open + 2
                else:
                    cdepth -= 1
                    i = nxt_close + 2
            out.append(_spaces_keep_newlines(text[start:i]))
            pos = i
        elif tok == 'r#"':
            if start > 0 and _is_ident_char(text[start - 1]):
                out.append("r#")
                out.append('"')
                in_str = True
                pos = m.end()
                continue
            end_raw = text.find('"#', m.end())
            if end_raw == -1:
                out.append('"' + _spaces_keep_newlines(text[start + 1:]))
                break
            end_pos = end_raw + 2
            inner = text[start + 1:end_pos - 1]
            out.append('"' + _spaces_keep_newlines(inner) + '"')
            pos = end_pos
        elif tok == 'b"':
            if start > 0 and _is_ident_char(text[start - 1]):
                out.append("b")
                out.append('"')
                in_str = True
                pos = m.end()
                continue
            # Byte strings have no `${...}` interpolation
            out.append(' "')
            i = m.end()
            while i < n:
                ch = text[i]
                if ch == "\\" and i + 1 < n:
                    out.append(_spaces_keep_newlines(text[i:i + 2]))
                    i += 2
                    continue
                if ch == '"':
                    out.append('"')
                    i += 1
                    break
                out.append("\n" if ch == "\n" else " ")
                i += 1
            pos = i
        elif tok == '"':
            out.append('"')
            in_str = True
            pos = m.end()
        elif tok == "{":
            depth += 1
            out.append("{")
            pos = m.end()
        else:  # `}`
            if depth > 0:
                depth -= 1
            if str_stack and str_stack[-1] == depth:
                str_stack.pop()
                out.append(" ")
                in_str = True
            else:
                out.append("}")
            pos = m.end()

    return "".join(out)


def find_matching_brace(masked: str, open_idx: int) -> int:
    """Return index immediately after matching `}` for `{` at `open_idx` in masked text."""
    n = len(masked)
    depth = 0
    i = open_idx
    while i < n:
        ch = masked[i]
        if ch == "{":
            depth += 1
        elif ch == "}":
            depth -= 1
            if depth <= 0:
                return i + 1
        i += 1
    return n


def find_fn_body_span(masked: str, fn_start: int) -> tuple[int, int] | None:
    """Return `(body_open_brace, body_end_exclusive)` for function starting at `fn_start`.

    Skips parameter list `(...)`, return type, and any `needs { ... }` / `fails { ... }`
    effect clauses before locating the opening `{` of the function body.
    """
    n = len(masked)
    paren = masked.find("(", fn_start)
    if paren == -1:
        return None
    pdepth = 0
    i = paren
    while i < n:
        ch = masked[i]
        if ch == "(":
            pdepth += 1
        elif ch == ")":
            pdepth -= 1
            if pdepth <= 0:
                i += 1
                break
        i += 1
    last_word = ""
    while i < n:
        ch = masked[i]
        if ch in " \t\r\n":
            i += 1
            continue
        if _is_ident_char(ch):
            ws = i
            while i < n and _is_ident_char(masked[i]):
                i += 1
            last_word = masked[ws:i]
            continue
        if ch == "{":
            if last_word in ("needs", "fails"):
                i = find_matching_brace(masked, i)
                last_word = ""
                continue
            return (i, find_matching_brace(masked, i))
        if ch == ";":
            return None
        last_word = ""
        i += 1
    return None


def extract_named_functions(
    text: str,
    masked: str,
    name_pattern: str,
) -> list[dict[str, Any]]:
    """Extract all functions matching `name_pattern` with exact line numbers and body slices."""
    fn_re = re.compile(
        r"(?:^|\n)[ \t]*(?:@[A-Za-z0-9_]+(?:\([^)]*\))?[ \t]*\n[ \t]*)*"
        r"(?:pub[ \t]+|priv[ \t]+)?fn[ \t]+((?:[A-Za-z0-9_]+\.)?"
        + name_pattern
        + r")[ \t]*(?:<[^>]*>)?[ \t]*\("
    )
    results: list[dict[str, Any]] = []
    for m in fn_re.finditer(masked):
        fn_pos = masked.find("fn", m.start())
        span = find_fn_body_span(masked, fn_pos)
        if span is None:
            continue
        body_open, body_end = span
        sig_end = body_open
        start_line = text.count("\n", 0, fn_pos) + 1
        body_start_line = text.count("\n", 0, body_open) + 1
        results.append({
            "name": m.group(1),
            "start": fn_pos,
            "sig": text[fn_pos:sig_end],
            "body_open": body_open,
            "body_end": body_end,
            "body_masked": masked[body_open:body_end],
            "body_raw": text[body_open:body_end],
            "line": start_line,
            "body_line": body_start_line,
        })
    return results


def extract_struct_body(masked: str, struct_name: str) -> str | None:
    """Extract the brace-delimited body of `struct <struct_name> { ... }`."""
    m = re.search(
        rf"\b(?:pub\s+|priv\s+)?struct\s+{re.escape(struct_name)}\b[^{{;]*\{{",
        masked,
    )
    if not m:
        return None
    open_brace = m.end() - 1
    end = find_matching_brace(masked, open_brace)
    return masked[open_brace:end]


# ---------------------------------------------------------------------------
# Toolchain resolution
# ---------------------------------------------------------------------------

def resolve_venom_toolchain(
    root: Path,
    venom_bin_arg: str | None,
    db_arg: str | None,
) -> tuple[str, dict[str, str], Path]:
    """Resolve `venom` binary, environment (including `BLOOD_STD_STORE`), and DB dir."""
    env = dict(os.environ)
    venom_bin = (venom_bin_arg or env.get("VENOM_BIN", "")).strip()
    std_store = env.get("BLOOD_STD_STORE", "").strip()

    pin_path = root / "scripts" / "venom.pin"
    if not pin_path.is_file():
        pin_path = DEFAULT_ROOT / "scripts" / "venom.pin"

    if (not venom_bin or not std_store) and pin_path.is_file():
        pin_text = pin_path.read_text(encoding="utf-8", errors="replace")
        for line in pin_text.splitlines():
            if line.startswith("name="):
                name = line[5:].strip()
                home = Path(env.get("HOME") or env.get("USERPROFILE") or Path.home())
                tc = home / ".blood" / "toolchains" / name
                exe = "venom.exe" if os.name == "nt" else "venom"
                if not venom_bin:
                    venom_bin = str(tc / exe)
                if not std_store:
                    std_store = str(tc / "std-store")
                break

    if not venom_bin:
        venom_bin = "venom"
    if std_store:
        env["BLOOD_STD_STORE"] = std_store
    env["VENOM_BIN"] = venom_bin
    env.setdefault("ENGINE_HOME", str(root))

    db_dir = Path(db_arg) if db_arg else Path(env.get("VENOM_DB") or (root / "target" / "venom-db"))
    return venom_bin, env, db_dir


# ---------------------------------------------------------------------------
# Guard 1: Venom Lint Performance Ratchets
# ---------------------------------------------------------------------------

def _pkg_of(rel_path: str) -> str:
    parts = rel_path.replace("\\", "/").split("/")
    if len(parts) >= 2:
        return f"{parts[0]}/{parts[1]}"
    return parts[0] if parts else ""


def guard_venom_lint(
    root: Path,
    venom_bin: str | None = None,
    db_dir: str | None = None,
    lint_json_path: str | None = None,
    lint_data: dict[str, Any] | None = None,
    strict_workspace: bool = False,
) -> dict[str, Any]:
    """Enforce Venom lint performance ratchets from JSON lint output."""
    violations: list[dict[str, Any]] = []
    notes: list[str] = []

    if lint_data is None:
        if lint_json_path:
            raw = Path(lint_json_path).read_text(encoding="utf-8")
            lint_data = json.loads(raw)
        else:
            vbin, env, resolved_db = resolve_venom_toolchain(root, venom_bin, db_dir)
            resolved_db.mkdir(parents=True, exist_ok=True)
            cmd = [
                vbin, "lint", "--db", str(resolved_db), "--format=json",
                "packages/", "plugins/", "ffi/", "targets/",
            ]
            try:
                proc = subprocess.run(
                    cmd, cwd=str(root), env=env, capture_output=True, text=True, check=False,
                )
            except OSError as exc:
                return {
                    "guard": "1_venom_lint_ratchets",
                    "ok": False,
                    "violations": [{
                        "rule": "venom_lint_exec",
                        "message": f"failed to run {' '.join(cmd)}: {exc}",
                    }],
                    "notes": [],
                    "stats": {},
                }
            if not proc.stdout.strip():
                return {
                    "guard": "1_venom_lint_ratchets",
                    "ok": False,
                    "violations": [{
                        "rule": "venom_lint_empty",
                        "message": (
                            f"venom lint produced empty stdout (exit={proc.returncode}); "
                            f"stderr: {proc.stderr.strip()[:400]}"
                        ),
                    }],
                    "notes": [],
                    "stats": {},
                }
            try:
                lint_data = json.loads(proc.stdout)
            except json.JSONDecodeError as exc:
                return {
                    "guard": "1_venom_lint_ratchets",
                    "ok": False,
                    "violations": [{
                        "rule": "venom_lint_json",
                        "message": f"invalid JSON from venom lint: {exc}",
                    }],
                    "notes": [],
                    "stats": {},
                }

    findings = lint_data.get("findings", [])
    reported_errors = int(lint_data.get("errors", 0))
    reported_warnings = int(lint_data.get("warnings", 0))
    reported_advice = int(lint_data.get("advice", 0))

    # 1a. Workspace-wide errors == 0
    error_findings = [f for f in findings if f.get("severity") == "error"]
    if reported_errors > 0 or error_findings:
        for e in error_findings[:30]:
            span = e.get("span") or {}
            violations.append({
                "rule": "lint_error",
                "file": span.get("file", ""),
                "line": span.get("line", 0),
                "def_name": e.get("def_name", ""),
                "message": f"[{e.get('rule')}] {e.get('message', '')}",
            })
        if not error_findings:
            violations.append({
                "rule": "lint_error",
                "message": f"venom lint reported errors={reported_errors}",
            })

    # 1b. Zero warnings on shipping targets/
    target_warnings = [
        f for f in findings
        if f.get("severity") == "warning"
        and (f.get("span") or {}).get("file", "").replace("\\", "/").startswith("targets/")
    ]
    for w in target_warnings:
        span = w.get("span") or {}
        violations.append({
            "rule": "targets_warning",
            "file": span.get("file", ""),
            "line": span.get("line", 0),
            "def_name": w.get("def_name", ""),
            "message": f"warning on shipping target [{w.get('rule')}]: {w.get('message', '')}",
        })

    # 1c. remove_front_in_loop ratchet
    rfl_findings = [f for f in findings if f.get("rule") == "remove_front_in_loop"]
    rfl_targets = [
        f for f in rfl_findings
        if (f.get("span") or {}).get("file", "").replace("\\", "/").startswith("targets/")
    ]
    rfl_by_key: Counter[tuple[str, str]] = Counter()
    for f in rfl_findings:
        span = f.get("span") or {}
        fp = span.get("file", "").replace("\\", "/")
        def_name = f.get("def_name", "")
        rfl_by_key[(fp, def_name)] += 1

    if strict_workspace:
        for f in rfl_findings:
            span = f.get("span") or {}
            violations.append({
                "rule": "remove_front_in_loop",
                "file": span.get("file", ""),
                "line": span.get("line", 0),
                "def_name": f.get("def_name", ""),
                "message": f.get("message", "Vec.remove(0) inside loop"),
            })
    else:
        # Hard 0 on targets/
        for f in rfl_targets:
            span = f.get("span") or {}
            violations.append({
                "rule": "remove_front_in_loop",
                "file": span.get("file", ""),
                "line": span.get("line", 0),
                "def_name": f.get("def_name", ""),
                "message": f"targets/ must have 0 remove_front_in_loop: {f.get('message', '')}",
            })
        # Zero new regressions anywhere in {packages,plugins,ffi}
        seen_per_key: Counter[tuple[str, str]] = Counter()
        for f in rfl_findings:
            span = f.get("span") or {}
            fp = span.get("file", "").replace("\\", "/")
            if fp.startswith("targets/"):
                continue
            def_name = f.get("def_name", "")
            key = (fp, def_name)
            seen_per_key[key] += 1
            limit = LEGACY_REMOVE_FRONT_IN_LOOP.get(key, 0)
            if seen_per_key[key] > limit:
                violations.append({
                    "rule": "remove_front_in_loop",
                    "file": fp,
                    "line": span.get("line", 0),
                    "def_name": def_name,
                    "message": (
                        f"NEW remove_front_in_loop regression (baseline={limit}, got={rfl_by_key[key]}): "
                        f"{f.get('message', '')}"
                    ),
                })
        legacy_rfl_cap = sum(LEGACY_REMOVE_FRONT_IN_LOOP.values())
        if len(rfl_findings) < legacy_rfl_cap and not violations:
            notes.append(
                f"remove_front_in_loop improved: {len(rfl_findings)}/{legacy_rfl_cap} "
                f"(tighten LEGACY_REMOVE_FRONT_IN_LOOP in scripts/check-perf-guards.py)"
            )

    # 1d. large_copy_struct >= 104 B ratchet
    lcs_all = [f for f in findings if f.get("rule") == "large_copy_struct"]
    lcs_ge_104: list[tuple[int, dict[str, Any]]] = []
    lcs_targets_ge_104: list[tuple[int, dict[str, Any]]] = []
    lcs_by_pkg: Counter[str] = Counter()
    unparsed_lcs = 0

    for f in lcs_all:
        msg = f.get("message", "")
        m = LARGE_COPY_BYTES_RE.search(msg)
        if not m:
            unparsed_lcs += 1
            span = f.get("span") or {}
            violations.append({
                "rule": "large_copy_struct_parse_error",
                "file": span.get("file", ""),
                "line": span.get("line", 0),
                "def_name": f.get("def_name", ""),
                "message": f"could not parse byte size from large_copy_struct message: {msg!r}",
            })
            continue
        size_b = int(m.group(1))
        if size_b >= LARGE_COPY_LIMIT_BYTES:
            lcs_ge_104.append((size_b, f))
            fp = (f.get("span") or {}).get("file", "").replace("\\", "/")
            pkg = _pkg_of(fp)
            lcs_by_pkg[pkg] += 1
            if fp.startswith("targets/"):
                lcs_targets_ge_104.append((size_b, f))

    if strict_workspace:
        for size_b, f in sorted(lcs_ge_104, key=lambda x: -x[0]):
            span = f.get("span") or {}
            violations.append({
                "rule": "large_copy_struct",
                "file": span.get("file", ""),
                "line": span.get("line", 0),
                "def_name": f.get("def_name", ""),
                "bytes": size_b,
                "message": f"large_copy_struct >= {LARGE_COPY_LIMIT_BYTES} B ({size_b} B): {f.get('message', '')}",
            })
    else:
        # Hard 0 on targets/
        for size_b, f in sorted(lcs_targets_ge_104, key=lambda x: -x[0]):
            span = f.get("span") or {}
            violations.append({
                "rule": "large_copy_struct",
                "file": span.get("file", ""),
                "line": span.get("line", 0),
                "def_name": f.get("def_name", ""),
                "bytes": size_b,
                "message": (
                    f"targets/ must have 0 large_copy_struct >= {LARGE_COPY_LIMIT_BYTES} B "
                    f"(got {size_b} B): {f.get('message', '')}"
                ),
            })
        # Per-package zero-regression ratchet for {packages,plugins,ffi}
        for pkg, count in sorted(lcs_by_pkg.items()):
            if pkg.startswith("targets/"):
                continue
            cap = LEGACY_LARGE_COPY_104_BY_PKG.get(pkg, 0)
            if count > cap:
                # Report the largest structs in the regressing package for immediate actionability
                pkg_items = sorted(
                    (
                        (sz, f) for sz, f in lcs_ge_104
                        if _pkg_of((f.get("span") or {}).get("file", "").replace("\\", "/")) == pkg
                    ),
                    key=lambda x: -x[0],
                )
                sample = ", ".join(
                    f"{f.get('def_name', '?')} ({sz}B)" for sz, f in pkg_items[:5]
                )
                violations.append({
                    "rule": "large_copy_struct",
                    "file": pkg,
                    "line": 0,
                    "message": (
                        f"package `{pkg}` regressed on large_copy_struct >= {LARGE_COPY_LIMIT_BYTES} B: "
                        f"got {count} > baseline {cap} (largest: {sample})"
                    ),
                })
        legacy_lcs_cap = sum(LEGACY_LARGE_COPY_104_BY_PKG.values())
        if len(lcs_ge_104) > legacy_lcs_cap and not any(v["rule"] == "large_copy_struct" for v in violations):
            violations.append({
                "rule": "large_copy_struct",
                "message": (
                    f"workspace large_copy_struct >= {LARGE_COPY_LIMIT_BYTES} B regressed: "
                    f"{len(lcs_ge_104)} > {legacy_lcs_cap}"
                ),
            })
        elif len(lcs_ge_104) < legacy_lcs_cap and not violations:
            notes.append(
                f"large_copy_struct >= {LARGE_COPY_LIMIT_BYTES} B improved: "
                f"{len(lcs_ge_104)}/{legacy_lcs_cap} (tighten LEGACY_LARGE_COPY_104_BY_PKG)"
            )

    return {
        "guard": "1_venom_lint_ratchets",
        "ok": len(violations) == 0,
        "violations": violations,
        "notes": notes,
        "stats": {
            "errors": max(reported_errors, len(error_findings)),
            "warnings": reported_warnings,
            "advice": reported_advice,
            "targets_warnings": len(target_warnings),
            "targets_remove_front_in_loop": len(rfl_targets),
            "workspace_remove_front_in_loop": len(rfl_findings),
            "workspace_remove_front_in_loop_cap": 0 if strict_workspace else sum(LEGACY_REMOVE_FRONT_IN_LOOP.values()),
            "targets_large_copy_ge_104": len(lcs_targets_ge_104),
            "workspace_large_copy_ge_104": len(lcs_ge_104),
            "workspace_large_copy_ge_104_cap": 0 if strict_workspace else sum(LEGACY_LARGE_COPY_104_BY_PKG.values()),
            "unparsed_large_copy": unparsed_lcs,
        },
    }


# ---------------------------------------------------------------------------
# Guard 2: Box Value-Copy Trap Scanner (catches 45fa6c9bf & 96e448fee)
# ---------------------------------------------------------------------------

# Single-step value bind of `.view_of()[0u64]` / `.view_of()[0]` / `.view_of_mut()[0u64]`:
#   let d = b.view_of()[0u64]
#   let previous: view PweFilmPrevious = boxed.view_of()[0u64]   (ALSO copies in Venom!)
# Does NOT match slice ranges like `.view_of()[0u64..n]` or field projections like `.view_of()[0u64].tick`.
DIRECT_LET_VIEW0_RE = re.compile(
    r"\blet[ \t]+(?:mut[ \t]+)?([A-Za-z_][A-Za-z0-9_]*)[ \t]*"
    r"(?::[ \t]*([^=\n]+?))?[ \t]*=[ \t]*"
    r"([^;=\n]*?\.view_of(?:_mut)?\(\)[ \t]*\[[ \t]*0(?:u64)?[ \t]*\])"
    r"(?=[ \t]*(?:$|;|\}|\n))"
)

# Bare reassignment `x = expr.view_of()[0u64]` without field/method projection.
DIRECT_ASSIGN_VIEW0_RE = re.compile(
    r"(?:^|[;\{\n])[ \t]*([A-Za-z_][A-Za-z0-9_]*)[ \t]*=[ \t]*"
    r"([^;=\n]*?\.view_of(?:_mut)?\(\)[ \t]*\[[ \t]*0(?:u64)?[ \t]*\])"
    r"(?=[ \t]*(?:$|;|\}|\n))"
)

# Two-step: `let sl = <expr>.view_of()` followed by `let x = sl[0u64]` (WITHOUT `: view`).
STEP1_VIEW_BIND_RE = re.compile(
    r"\blet[ \t]+([A-Za-z_][A-Za-z0-9_]*)[ \t]*=[ \t]*"
    r"([A-Za-z0-9_.\[\]]+)\.view_of(?:_mut)?\(\)[ \t]*(?:$|;|\n)"
)

BOX_TYPE_DECL_RE = re.compile(r"\b(?:std\.)?Box\s*<\s*([A-Za-z0-9_.]+)\s*>")
KNOWN_BOX_VAR_NAMES = frozenset({
    "boxed", "prior", "running", "scene_painter", "pack_box",
    "sb", "spb", "gb", "pb", "rsb", "bb", "sample",
})

PLUGIN_HELPER_FILES = frozenset({
    "packages/pe-stock/src/plugins.blood",
    "targets/player-web/src/web_plugins.blood",
    "targets/pe/src/world_plugins.blood",
})


def _classify_box_target(
    var_name: str,
    annot: str | None,
    context_text: str,
) -> tuple[str, bool]:
    """Return `(type_label, is_small_primitive)` by inspecting annotation & surrounding scope."""
    if annot:
        clean = annot.strip()
        if clean.startswith("view "):
            clean = clean[5:].strip()
        if clean in PRIMITIVE_TYPES:
            return (clean, True)
        return (clean, False)

    # Check if the surrounding function mentions `Box<T>` for this variable or parameter.
    decl_pat = re.compile(
        rf"\b{re.escape(var_name)}\s*:\s*(?:Option\s*<\s*)?(?:std\.)?Box\s*<\s*([A-Za-z0-9_.]+)\s*>"
    )
    m = decl_pat.search(context_text)
    if m:
        inner = m.group(1)
        return (f"Box<{inner}>", inner in PRIMITIVE_TYPES)

    take_pat = re.compile(
        rf"\.Some\(\s*{re.escape(var_name)}\s*\)\s*=\s*std\.hot\.try_box_take\s*<\s*(?:std\.)?Box\s*<\s*([A-Za-z0-9_.]+)\s*>"
    )
    m = take_pat.search(context_text)
    if m:
        inner = m.group(1)
        return (f"Box<{inner}>", inner in PRIMITIVE_TYPES)

    for hint in LARGE_STRUCT_HINTS:
        if re.search(rf"\b{hint}\b", context_text):
            return (f"large-struct ({hint})", False)

    return ("Box/value (unannotated)", False)


def _is_box_source(src_expr: str, fn_context: str, rel_path: str) -> bool:
    """True when `src_expr` in `let sl = src_expr.view_of()` is likely a `std.Box<T>`."""
    leaf = src_expr.split(".")[-1]
    if leaf in KNOWN_BOX_VAR_NAMES:
        return True
    if rel_path in PLUGIN_HELPER_FILES or rel_path.endswith("/world_plugin.blood"):
        if re.search(rf"\.Some\(\s*{re.escape(leaf)}\s*\)", fn_context):
            return True
    # Explicit `Box<T>` param or `try_box_take<std.Box<T>>` in the same function
    if re.search(rf"\b{re.escape(leaf)}\s*:\s*(?:mut\s+)?(?:Option\s*<\s*)?(?:std\.)?Box\s*<", fn_context):
        return True
    if re.search(rf"\.Some\(\s*{re.escape(leaf)}\s*\)\s*=\s*std\.hot\.try_box_take\s*<", fn_context):
        return True
    if re.search(rf"\blet\s+{re.escape(leaf)}\b[^\n]*\bBox\.new\s*\(", fn_context):
        return True
    # Field on a struct whose type in this file is `Box<...>` (non-primitive)
    if "." in src_expr:
        if re.search(rf"\b{re.escape(leaf)}\s*:\s*(?:Option\s*<\s*)?(?:std\.)?Box\s*<", fn_context):
            return True
    return False


def guard_box_value_copy(root: Path) -> dict[str, Any]:
    """Scan all non-test `.blood` files for Box value-copy traps (45fa6c9bf & 96e448fee)."""
    violations: list[dict[str, Any]] = []
    infos: list[dict[str, Any]] = []
    scanned_files = 0
    seen_keys: set[tuple[str, int, str]] = set()

    blood_files: list[Path] = []
    for sub in SCAN_ROOTS:
        base = root / sub
        if not base.is_dir():
            continue
        for p in sorted(base.rglob("*.blood")):
            if p.name.endswith("_tests.blood"):
                continue
            blood_files.append(p)

    for path in blood_files:
        scanned_files += 1
        rel = path.relative_to(root).as_posix()
        text = path.read_text(encoding="utf-8", errors="replace")
        if ".view_of" not in text:
            continue
        is_plugin_helper = rel in PLUGIN_HELPER_FILES or rel.endswith("/world_plugin.blood")
        has_view0 = ".view_of()[0" in text or ".view_of_mut()[0" in text
        has_step1 = bool(STEP1_VIEW_BIND_RE.search(text))
        if not has_view0 and not has_step1 and not is_plugin_helper:
            continue
        masked = strip_blood_comments_and_strings(text)
        lines = text.splitlines()
        masked_lines = masked.splitlines()

        # 2a & 2b. Direct single-step `let x = expr.view_of()[0u64]` & bare assignment (line-scoped for O(n) speed)
        if has_view0:
            for idx, mline in enumerate(masked_lines):
                if ".view_of" not in mline:
                    continue
                line_no = idx + 1
                raw_line = lines[idx].strip() if idx < len(lines) else ""
                m = DIRECT_LET_VIEW0_RE.search(mline)
                if m:
                    lhs = m.group(1)
                    annot = m.group(2)
                    rhs = m.group(3).strip()
                    if ".." not in rhs:
                        # Grab surrounding context window (approx 30 lines before, 10 after)
                        ctx = "\n".join(lines[max(0, idx - 30):min(len(lines), idx + 10)])
                        base_var = rhs.split(".view_of", 1)[0].strip().split(".")[-1]
                        type_label, is_prim = _classify_box_target(base_var, annot, ctx)
                        key = (rel, line_no, "direct_let_view0")
                        if key not in seen_keys:
                            seen_keys.add(key)
                            rec = {
                                "rule": "box_view_of_value_copy",
                                "file": rel,
                                "line": line_no,
                                "binding": lhs,
                                "type_hint": type_label,
                                "snippet": raw_line,
                                "message": (
                                    f"single-step `{lhs} = {rhs}` copies the entire boxed `{type_label}` by value "
                                    f"(45fa6c9bf/96e448fee trap); bind `let held = box.view_of()` then "
                                    f"`let {lhs}: view T = held[0u64]` or borrow inline"
                                ),
                            }
                            if is_prim:
                                infos.append(rec)
                            else:
                                violations.append(rec)
                    continue

                m_asgn = DIRECT_ASSIGN_VIEW0_RE.search(mline)
                if m_asgn:
                    lhs = m_asgn.group(1)
                    rhs = m_asgn.group(2).strip()
                    if ".." not in rhs and (rel, line_no, "direct_let_view0") not in seen_keys:
                        prefix = mline[max(0, m_asgn.start(1) - 8):m_asgn.start(1)]
                        if not re.search(r"\blet\s+$", prefix):
                            ctx = "\n".join(lines[max(0, idx - 30):min(len(lines), idx + 10)])
                            base_var = rhs.split(".view_of", 1)[0].strip().split(".")[-1]
                            type_label, is_prim = _classify_box_target(base_var, None, ctx)
                            key = (rel, line_no, "direct_assign_view0")
                            if key not in seen_keys:
                                seen_keys.add(key)
                                rec = {
                                    "rule": "box_view_of_value_copy",
                                    "file": rel,
                                    "line": line_no,
                                    "binding": lhs,
                                    "type_hint": type_label,
                                    "snippet": raw_line,
                                    "message": (
                                        f"assignment `{lhs} = {rhs}` copies boxed `{type_label}` by value; "
                                        f"borrow via two-step `view` binding instead"
                                    ),
                                }
                                if is_prim:
                                    infos.append(rec)
                                else:
                                    violations.append(rec)

        # 2c. Two-step `let held = box.view_of()` -> `let x = held[0u64]` WITHOUT `: view`
        if has_step1 and STEP1_VIEW_BIND_RE.search(masked):
            all_fns = extract_named_functions(text, masked, r"[A-Za-z_][A-Za-z0-9_]*")
        else:
            all_fns = []
        for fn in all_fns:
            body_m = fn["body_masked"]
            if "view_of" not in body_m:
                continue
            fn_ctx = fn["sig"] + "\n" + fn["body_raw"]
            for m1 in STEP1_VIEW_BIND_RE.finditer(body_m):
                slice_var = m1.group(1)
                src_expr = m1.group(2)
                if not _is_box_source(src_expr, fn_ctx, rel):
                    continue
                tail = body_m[m1.end():]
                step2_re = re.compile(
                    rf"\blet[ \t]+(?:mut[ \t]+)?([A-Za-z_][A-Za-z0-9_]*)[ \t]*"
                    rf"(?::[ \t]*([^=\n]+?))?[ \t]*=[ \t]*"
                    rf"{re.escape(slice_var)}[ \t]*\[[ \t]*0(?:u64)?[ \t]*\]"
                    rf"(?=[ \t]*(?:$|;|\}}|\n))"
                )
                for m2 in step2_re.finditer(tail):
                    lhs = m2.group(1)
                    annot = (m2.group(2) or "").strip()
                    # Safe idiom from 96e448fee: `let previous: view T = held[0u64]`
                    if annot.startswith("view "):
                        continue
                    abs_pos = fn["body_open"] + m1.end() + m2.start()
                    line_no = text.count("\n", 0, abs_pos) + 1
                    raw_line = lines[line_no - 1].strip() if line_no <= len(lines) else ""
                    base_var = src_expr.split(".")[-1]
                    type_label, is_prim = _classify_box_target(base_var, annot or None, fn_ctx)
                    key = (rel, line_no, "two_step_no_view")
                    if key in seen_keys:
                        continue
                    seen_keys.add(key)
                    rec = {
                        "rule": "box_two_step_missing_view",
                        "file": rel,
                        "line": line_no,
                        "binding": lhs,
                        "type_hint": type_label,
                        "snippet": raw_line,
                        "message": (
                            f"`let {lhs} = {slice_var}[0u64]` copies `{type_label}` out of "
                            f"`{src_expr}.view_of()` by value; annotate `let {lhs}: view T = {slice_var}[0u64]`"
                        ),
                    }
                    if is_prim:
                        infos.append(rec)
                    else:
                        violations.append(rec)

        # 2d. PluginSet & world_plugin helper audit: forbid ANY `let ... = <expr>.view_of()[0u64]`
        # inside `clone_*`, `*without_tables*`, `*duplicate*`, `move_tables` helpers.
        if rel in PLUGIN_HELPER_FILES or rel.endswith("/world_plugin.blood"):
            helper_fns = extract_named_functions(
                text,
                masked,
                r"(?:clone_[A-Za-z0-9_]*|[A-Za-z0-9_]*without_tables[A-Za-z0-9_]*|"
                r"[A-Za-z0-9_]*duplicate[A-Za-z0-9_]*|move_tables)",
            )
            helper_let_re = re.compile(
                r"\blet[ \t]+(?:mut[ \t]+)?([A-Za-z_][A-Za-z0-9_]*)[ \t]*(?::[ \t]*[^=\n]+)?="
                r"[ \t]*[^;=\n]*\.view_of(?:_mut)?\(\)[ \t]*\[[ \t]*0(?:u64)?[ \t]*\]"
            )
            for fn in helper_fns:
                for m in helper_let_re.finditer(fn["body_masked"]):
                    abs_pos = fn["body_open"] + m.start()
                    line_no = text.count("\n", 0, abs_pos) + 1
                    if (rel, line_no, "direct_let_view0") in seen_keys:
                        continue
                    key = (rel, line_no, "plugin_helper_let_view0")
                    if key in seen_keys:
                        continue
                    seen_keys.add(key)
                    raw_line = lines[line_no - 1].strip() if line_no <= len(lines) else ""
                    violations.append({
                        "rule": "plugin_helper_box_view_let",
                        "file": rel,
                        "line": line_no,
                        "fn": fn["name"],
                        "snippet": raw_line,
                        "message": (
                            f"plugin copy helper `{fn['name']}` binds `let {m.group(1)} = ...view_of()[0u64]`; "
                            f"pass `b.view_of()[0u64]` directly to borrowed params or use two-step `view`"
                        ),
                    })

    return {
        "guard": "2_box_value_copy_trap",
        "ok": len(violations) == 0,
        "violations": violations,
        "notes": [f"primitive-box info hits: {len(infos)}"] if infos else [],
        "infos": infos,
        "stats": {
            "scanned_files": scanned_files,
            "violations": len(violations),
            "primitive_infos": len(infos),
        },
    }


# ---------------------------------------------------------------------------
# Guard 3: Forbidden Snapshot/Restore or JSON Re-parse Inside Per-Tick Copy
# ---------------------------------------------------------------------------

def guard_plugin_copy_purity(
    root: Path,
    strict_plugins: bool = False,
    allow_known_plugin_dups: bool = False,
) -> dict[str, Any]:
    """Ensure no plugin's per-tick copy path calls snapshot/restore/rebuild_session/json.parse."""
    violations: list[dict[str, Any]] = []
    advisories: list[dict[str, Any]] = []
    checked_plugins: list[str] = []

    plugins_dir = root / "plugins"
    world_plugin_files = sorted(plugins_dir.glob("*/src/world_plugin.blood")) if plugins_dir.is_dir() else []

    always_fn_pat = r"(?:duplicate|without_tables|clone_state)"
    strict_extra_pat = r"(?:clone_sim|clone)"

    for path in world_plugin_files:
        plugin_name = path.parent.parent.name
        checked_plugins.append(plugin_name)
        rel = path.relative_to(root).as_posix()
        text = path.read_text(encoding="utf-8", errors="replace")
        masked = strip_blood_comments_and_strings(text)
        lines = text.splitlines()

        fns = extract_named_functions(text, masked, always_fn_pat)
        extra_fns = extract_named_functions(text, masked, strict_extra_pat)

        for fn, is_extra in [(f, False) for f in fns] + [(f, True) for f in extra_fns]:
            body_m = fn["body_masked"]
            for pat_name, pat_re in FORBIDDEN_COPY_PATTERNS:
                for m in pat_re.finditer(body_m):
                    abs_pos = fn["body_open"] + m.start()
                    line_no = text.count("\n", 0, abs_pos) + 1
                    raw_line = lines[line_no - 1].strip() if line_no <= len(lines) else ""
                    rec = {
                        "rule": "forbidden_plugin_tick_copy",
                        "plugin": plugin_name,
                        "file": rel,
                        "line": line_no,
                        "fn": fn["name"],
                        "call": pat_name,
                        "snippet": raw_line,
                        "message": (
                            f"plugin `{plugin_name}` calls `{pat_name}` inside per-tick copy "
                            f"helper `{fn['name']}` (use direct field copy / `without_tables`)"
                        ),
                    }
                    if is_extra and not strict_plugins:
                        advisories.append(rec)
                    elif allow_known_plugin_dups and plugin_name in KNOWN_PLUGIN_DUPS:
                        advisories.append({**rec, "exempted_by": "--allow-known-plugin-dups"})
                    else:
                        violations.append(rec)

    return {
        "guard": "3_plugin_tick_copy_purity",
        "ok": len(violations) == 0,
        "violations": violations,
        "advisories": advisories,
        "notes": [
            f"advisory: {a['plugin']} ({a['fn']} -> {a['call']}) at {a['file']}:{a['line']}"
            for a in advisories
        ],
        "stats": {
            "plugins_scanned": len(checked_plugins),
            "violations": len(violations),
            "advisories": len(advisories),
            "strict_plugins": strict_plugins,
        },
    }


# ---------------------------------------------------------------------------
# Guard 4: Cross-Player `PluginSet` Table-Handoff Parity Check
# ---------------------------------------------------------------------------

def _parse_slots_namespace_map(slots_body: str) -> dict[str, str]:
    """Parse `*PluginSlots` struct fields -> `{namespace: field_name}`."""
    ns_to_field: dict[str, str] = {}
    field_re = re.compile(
        r"\b(?:pub\s+)?([A-Za-z_][A-Za-z0-9_]*)\s*:\s*Option\s*<\s*"
        r"(?:(?:std\.)?Box\s*<\s*)?([A-Za-z_][A-Za-z0-9_]*)\.SimState\s*>?"
    )
    for m in field_re.finditer(slots_body):
        field_name, ns = m.group(1), m.group(2)
        ns_to_field[ns] = field_name
    return ns_to_field


def _check_copy_without_tables_wiring(
    copy_fn_body: str,
    full_text: str,
    full_masked: str,
    slots_struct: str,
    field: str,
) -> tuple[bool, str]:
    """Verify `field:` inside `*copy_slots_without_tables` uses `without_tables`."""
    # Find the returned struct literal `<SlotsStruct> { ... }`
    struct_lit = re.search(rf"\b{re.escape(slots_struct)}\s*\{{", copy_fn_body)
    if not struct_lit:
        return (False, f"could not locate `{slots_struct} {{ ... }}` in copy_slots_without_tables")
    lit_open = struct_lit.end() - 1
    lit_end = find_matching_brace(copy_fn_body, lit_open)
    lit_body = copy_fn_body[lit_open + 1:lit_end - 1]
    prelude = copy_fn_body[:struct_lit.start()]

    # Find `<field>: <expr>` line/entry in struct literal
    fmatch = re.search(rf"(?:^|[\n,])[ \t]*{re.escape(field)}[ \t]*:[ \t]*([^\n,}}]+)", lit_body)
    if not fmatch:
        return (False, f"field `{field}` missing from `{slots_struct}` literal")
    rhs = fmatch.group(1).strip()

    # Case 1: direct call mentioning `without_tables` (state_without_tables, without_tables_box,
    # without_tables_or_clone_box, PluginServices.without_tables, etc.)
    if "without_tables" in rhs:
        return (True, f"direct: `{field}: {rhs}`")

    # Case 2: local variable `move <var>` or `<var>` bound in prelude with `st.<field>` + `without_tables`
    m_var = re.match(r"(?:move\s+)?([A-Za-z_][A-Za-z0-9_]*)$", rhs)
    if m_var:
        var = m_var.group(1)
        let_m = re.search(rf"\blet\s+{re.escape(var)}\b[^=]*=", prelude)
        if let_m:
            # Slice up to the next top-level `let ` or end of prelude
            next_let = re.search(r"\n[ \t]*let\s+", prelude[let_m.end():])
            binding_expr = prelude[let_m.start():let_m.end() + next_let.start()] if next_let else prelude[let_m.start():]
            if f".{field}" in binding_expr and "without_tables" in binding_expr:
                return (True, f"local `{var}` uses without_tables")

    # Case 3: helper call `helper_fn(st.<field>)` — inspect helper body in same file
    m_call = re.match(r"([A-Za-z_][A-Za-z0-9_]*)\s*\(", rhs)
    if m_call:
        helper_name = m_call.group(1)
        helpers = extract_named_functions(full_text, full_masked, re.escape(helper_name))
        if helpers and "without_tables" in helpers[0]["body_masked"]:
            return (True, f"helper `{helper_name}` uses without_tables")

    return (False, f"`{field}: {rhs}` does not wire `without_tables`")


def _check_move_tables_wiring(move_fn_body: str, field: str) -> tuple[bool, str]:
    """Verify `fn move_tables` hands over tables for `field`."""
    # Pattern A: `hand_tables` / `hand_tables_box` referencing `.<field>` twice (dst & src)
    hand_re = re.compile(
        rf"\b(?:world\.)?hand_tables(?:_box)?\s*\([^)]*\.{re.escape(field)}\b[^)]*\.{re.escape(field)}\b"
    )
    if hand_re.search(move_fn_body):
        return (True, "hand_tables")

    # Pattern B: explicit `std.mem.replace` / `std.mem.take` on `.<field>` paired with `take_tables` / `receive_tables`
    take_block_re = re.compile(
        rf"\bstd\.mem\.(?:replace|take)\s*\([^)]*\.{re.escape(field)}\b"
    )
    for m in take_block_re.finditer(move_fn_body):
        # Find enclosing `{ ... }` of the `if ... is .Some(...) { ... }`
        brace = move_fn_body.find("{", m.end())
        if brace == -1:
            continue
        end = find_matching_brace(move_fn_body, brace)
        block = move_fn_body[m.start():end]
        if f".{field}" in block[m.end() - m.start():] and (
            "take_tables" in block or "receive_tables" in block
        ):
            return (True, "take_tables")

    return (False, f"`fn move_tables` does not hand over `.{field}` via hand_tables/hand_tables_box/take_tables")


def guard_pluginset_parity(root: Path) -> dict[str, Any]:
    """Verify all 3 shipping PluginSets + custom_player wire every `without_tables` plugin."""
    violations: list[dict[str, Any]] = []
    notes: list[str] = []

    # 1. Discover every plugin implementing `fn without_tables(`
    plugins_dir = root / "plugins"
    wt_plugins: list[dict[str, str]] = []
    if plugins_dir.is_dir():
        for path in sorted(plugins_dir.glob("*/src/world_plugin.blood")):
            plugin_name = path.parent.parent.name
            text = path.read_text(encoding="utf-8", errors="replace")
            masked = strip_blood_comments_and_strings(text)
            ns_m = re.search(r"(?:^|\n)[ \t]*namespace[ \t]+([A-Za-z_][A-Za-z0-9_]*)", masked)
            ns = ns_m.group(1) if ns_m else f"pe_{plugin_name.replace('-', '_')}"
            wt_fns = extract_named_functions(text, masked, r"without_tables")
            if wt_fns:
                take_fns = extract_named_functions(text, masked, r"take_tables")
                if not take_fns:
                    violations.append({
                        "rule": "without_tables_missing_take_tables",
                        "file": path.relative_to(root).as_posix(),
                        "line": wt_fns[0]["line"],
                        "plugin": plugin_name,
                        "message": (
                            f"plugin `{plugin_name}` implements `fn without_tables` but is missing "
                            f"`fn take_tables` in {path.relative_to(root).as_posix()}"
                        ),
                    })
                wt_plugins.append({"plugin": plugin_name, "namespace": ns})

    # 2. Check all three shipping PluginSets
    wired_summary: dict[str, list[str]] = {}
    for spec in SHIPPING_PLUGIN_SETS:
        pset_name = spec["name"]
        pset_path = root / spec["path"]
        if not pset_path.is_file():
            violations.append({
                "rule": "pluginset_file_missing",
                "file": spec["path"],
                "message": f"shipping PluginSet file missing: {spec['path']}",
            })
            continue
        text = pset_path.read_text(encoding="utf-8", errors="replace")
        masked = strip_blood_comments_and_strings(text)

        slots_body = extract_struct_body(masked, spec["slots_struct"])
        if slots_body is None:
            violations.append({
                "rule": "pluginset_slots_missing",
                "file": spec["path"],
                "message": f"could not locate struct `{spec['slots_struct']}` in {spec['path']}",
            })
            continue
        ns_to_field = _parse_slots_namespace_map(slots_body)

        copy_fns = extract_named_functions(text, masked, re.escape(spec["copy_fn"]))
        move_fns = extract_named_functions(text, masked, r"move_tables")
        if not copy_fns:
            violations.append({
                "rule": "pluginset_copy_fn_missing",
                "file": spec["path"],
                "message": f"missing `{spec['copy_fn']}` in {spec['path']}",
            })
            continue
        if not move_fns:
            violations.append({
                "rule": "pluginset_move_fn_missing",
                "file": spec["path"],
                "message": f"missing `fn move_tables` in {spec['path']}",
            })
            continue

        copy_body = copy_fns[0]["body_masked"]
        move_body = move_fns[0]["body_masked"]
        wired_list: list[str] = []

        for entry in wt_plugins:
            ns = entry["namespace"]
            plugin_name = entry["plugin"]
            field = ns_to_field.get(ns)
            if field is None:
                # Author-only plugin not hosted in shipping PluginSlots
                notes.append(f"{pset_name}: skipping non-slot plugin `{plugin_name}` ({ns})")
                continue

            ok_copy, detail_copy = _check_copy_without_tables_wiring(
                copy_body, text, masked, spec["slots_struct"], field
            )
            if not ok_copy:
                violations.append({
                    "rule": "pluginset_copy_without_tables_drift",
                    "pluginset": pset_name,
                    "plugin": plugin_name,
                    "field": field,
                    "file": spec["path"],
                    "line": copy_fns[0]["line"],
                    "message": (
                        f"{pset_name} ({spec['path']}): `{plugin_name}` implements `fn without_tables`, "
                        f"but `{spec['copy_fn']}` does not wire `.{field}` ({detail_copy})"
                    ),
                })

            ok_move, detail_move = _check_move_tables_wiring(move_body, field)
            if not ok_move:
                violations.append({
                    "rule": "pluginset_move_tables_drift",
                    "pluginset": pset_name,
                    "plugin": plugin_name,
                    "field": field,
                    "file": spec["path"],
                    "line": move_fns[0]["line"],
                    "message": (
                        f"{pset_name} ({spec['path']}): `{plugin_name}` implements `fn without_tables`, "
                        f"but `fn move_tables` does not wire `.{field}` ({detail_move})"
                    ),
                })

            if ok_copy and ok_move:
                wired_list.append(plugin_name)
        wired_summary[pset_name] = wired_list

    # 3. Verify targets/pe/src/custom_player.blood (& custom_player_text.blood if present)
    custom_player = root / "targets/pe/src/custom_player.blood"
    if not custom_player.is_file():
        violations.append({
            "rule": "custom_player_missing",
            "file": "targets/pe/src/custom_player.blood",
            "message": "targets/pe/src/custom_player.blood is missing",
        })
    else:
        cp_text = custom_player.read_text(encoding="utf-8", errors="replace")
        cp_masked = strip_blood_comments_and_strings(cp_text)
        detect_fns = extract_named_functions(cp_text, cp_masked, r"detect_clone_kind")
        if not detect_fns:
            violations.append({
                "rule": "custom_player_detect_missing",
                "file": "targets/pe/src/custom_player.blood",
                "message": "missing `fn detect_clone_kind` in targets/pe/src/custom_player.blood",
            })
        else:
            raw_body = detect_fns[0]["body_raw"]
            if "without_tables(" not in raw_body or "WithoutTablesCloneTables" not in raw_body:
                violations.append({
                    "rule": "custom_player_without_tables_detection",
                    "file": "targets/pe/src/custom_player.blood",
                    "line": detect_fns[0]["line"],
                    "message": (
                        "`detect_clone_kind` in targets/pe/src/custom_player.blood must detect "
                        "`fn without_tables(` and handle `.WithoutTablesCloneTables`"
                    ),
                })

    custom_text = root / "targets/pe/src/custom_player_text.blood"
    if custom_text.is_file():
        ct_text = custom_text.read_text(encoding="utf-8", errors="replace")
        ct_masked = strip_blood_comments_and_strings(ct_text)
        ls_fns = extract_named_functions(ct_text, ct_masked, r"linked_set_for")
        if not ls_fns:
            violations.append({
                "rule": "custom_player_linked_set_missing",
                "file": "targets/pe/src/custom_player_text.blood",
                "message": "missing `fn linked_set_for` in targets/pe/src/custom_player_text.blood",
            })
        else:
            raw_body = ls_fns[0]["body_raw"]
            missing_bits = [
                tok for tok in (
                    "state_without_tables",
                    "PluginServices.without_tables",
                    "world.hand_tables",
                )
                if tok not in raw_body
            ]
            if missing_bits:
                violations.append({
                    "rule": "custom_player_linked_set_wiring",
                    "file": "targets/pe/src/custom_player_text.blood",
                    "line": ls_fns[0]["line"],
                    "message": (
                        f"`linked_set_for` in targets/pe/src/custom_player_text.blood is missing "
                        f"table-handoff wiring: {', '.join(missing_bits)}"
                    ),
                })

    return {
        "guard": "4_pluginset_table_handoff_parity",
        "ok": len(violations) == 0,
        "violations": violations,
        "notes": notes,
        "stats": {
            "without_tables_plugins": [p["plugin"] for p in wt_plugins],
            "wired_by_pluginset": wired_summary,
        },
    }


# ---------------------------------------------------------------------------
# Guard 5: Zero-Alloc & Struct-Layout Static Check (`blood-lint.json`)
# ---------------------------------------------------------------------------

def guard_blood_lint_config(root: Path) -> dict[str, Any]:
    """Ensure `blood-lint.json` never suppresses critical perf lint rules."""
    violations: list[dict[str, Any]] = []
    cfg_path = root / "blood-lint.json"
    if not cfg_path.is_file():
        return {
            "guard": "5_blood_lint_config",
            "ok": False,
            "violations": [{
                "rule": "blood_lint_json_missing",
                "file": "blood-lint.json",
                "message": "blood-lint.json not found at repository root",
            }],
            "notes": [],
            "stats": {},
        }
    try:
        data = json.loads(cfg_path.read_text(encoding="utf-8"))
    except json.JSONDecodeError as exc:
        return {
            "guard": "5_blood_lint_config",
            "ok": False,
            "violations": [{
                "rule": "blood_lint_json_invalid",
                "file": "blood-lint.json",
                "message": f"blood-lint.json is invalid JSON: {exc}",
            }],
            "notes": [],
            "stats": {},
        }

    if not isinstance(data, dict):
        return {
            "guard": "5_blood_lint_config",
            "ok": False,
            "violations": [{
                "rule": "blood_lint_json_type",
                "file": "blood-lint.json",
                "message": "blood-lint.json top-level value must be a JSON object",
            }],
            "notes": [],
            "stats": {},
        }

    suppressed: set[str] = set()
    for list_key in ("allow", "disabled", "suppress", "ignore"):
        val = data.get(list_key)
        if isinstance(val, list):
            for item in val:
                if isinstance(item, str):
                    suppressed.add(item)

    rules_map = data.get("rules")
    if isinstance(rules_map, dict):
        for rule_name, setting in rules_map.items():
            if isinstance(setting, str) and setting.lower() in ("allow", "off", "ignore", "disabled"):
                suppressed.add(rule_name)
            elif setting is False:
                suppressed.add(rule_name)

    for protected in PROTECTED_LINT_RULES:
        if protected in suppressed:
            violations.append({
                "rule": "blood_lint_perf_rule_suppressed",
                "file": "blood-lint.json",
                "suppressed_rule": protected,
                "message": (
                    f"blood-lint.json suppresses protected performance lint rule `{protected}`"
                ),
            })

    return {
        "guard": "5_blood_lint_config",
        "ok": len(violations) == 0,
        "violations": violations,
        "notes": [],
        "stats": {
            "allowed_rules": sorted(suppressed),
            "protected_rules_checked": len(PROTECTED_LINT_RULES),
        },
    }


# ---------------------------------------------------------------------------
# Fail-First Self-Test Suite (`--self-test`)
# ---------------------------------------------------------------------------

def _write_tree(base: Path, files: dict[str, str]) -> None:
    for rel, content in files.items():
        p = base / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(content, encoding="utf-8")


def _clean_synthetic_repo() -> dict[str, str]:
    """Minimal clean synthetic workspace where all 5 guards pass 100%."""
    return {
        "blood-lint.json": json.dumps({"allow": ["silent_catch", "clone_in_loop"]}, indent=2),
        "plugins/destruction/src/world_plugin.blood": """
namespace pe_destruction
pub struct SimState { pub n: u64 }
priv fn fmt_msg(x: str) -> str { "label=${x.replace("a", "b")}" }
impl world.PluginServices for SimState {
    fn without_tables(s: SimState) -> Option<SimState> { .Some(SimState { n: s.n }) }
    fn take_tables(mut s: SimState, mut from: SimState) { s.n = from.n }
}
""",
        "plugins/audio/src/world_plugin.blood": """
namespace pe_audio
pub struct SimState { pub n: u64 }
pub fn SimState.duplicate(s: SimState) -> SimState { SimState { n: s.n } }
""",
        "packages/pe-stock/src/plugins.blood": """
namespace pe_stock
pub struct DesktopPluginSlots {
    pub destruction: Option<pe_destruction.SimState>
    pub audio: Option<pe_audio.SimState>
}
priv fn dp_copy_slots_without_tables(st: DesktopPluginSlots) -> DesktopPluginSlots {
    DesktopPluginSlots {
        destruction: world.state_without_tables(st.destruction)
        audio: st.audio.clone()
    }
}
impl world.PluginSet for DesktopPluginSet {
    fn move_tables(mut s: DesktopPluginSet, mut from: DesktopPluginSet) {
        world.hand_tables(mut s.slots[0u64].destruction, mut from.slots[0u64].destruction)
    }
}
""",
        "targets/player-web/src/web_plugins.blood": """
namespace pe_player_web
pub struct WebPluginSlots {
    pub destruction: Option<std.Box<pe_destruction.SimState>>
    pub audio: Option<std.Box<pe_audio.SimState>>
}
priv fn copy_slots_without_tables(st: WebPluginSlots) -> WebPluginSlots {
    WebPluginSlots {
        destruction: without_tables_box(st.destruction)
        audio: clone_audio_state(st.audio)
    }
}
impl world.PluginSet for WebPluginSet {
    fn move_tables(mut s: WebPluginSet, mut from: WebPluginSet) {
        hand_tables_box(mut s.slots[0u64].destruction, mut from.slots[0u64].destruction)
    }
}
""",
        "targets/pe/src/world_plugins.blood": """
namespace pe
pub struct PeWorldPluginSlots {
    pub destruction: Option<pe_destruction.SimState>
    pub audio: Option<pe_audio.SimState>
}
priv fn pe_copy_slots_without_tables(st: PeWorldPluginSlots) -> PeWorldPluginSlots {
    PeWorldPluginSlots {
        destruction: world.state_without_tables(st.destruction)
        audio: st.audio.clone()
    }
}
impl world.PluginSet for PeWorldPluginSet {
    fn move_tables(mut s: PeWorldPluginSet, mut from: PeWorldPluginSet) {
        world.hand_tables(mut s.slots[0u64].destruction, mut from.slots[0u64].destruction)
    }
}
""",
        "targets/pe/src/custom_player.blood": """
namespace pe
fn detect_clone_kind(files: Map, namespace_name: str) -> SimCloneKind {
    let has_without_tables = false
    let has_clone_tables = false
    if text.contains("fn without_tables(") { has_without_tables = true }
    if text.contains(".clone_tables(") { has_clone_tables = true }
    if has_without_tables && has_clone_tables { return .WithoutTablesCloneTables }
    .StdClone
}
""",
        "targets/pe/src/custom_player_text.blood": """
namespace pe
fn linked_set_for(ns: str, linked: [LinkedPluginSpec]) -> str {
    let a = "world.state_without_tables(s.slots[0u64].p@I)"
    let b = "world.PluginServices.without_tables(st)"
    let c = "world.hand_tables(mut s.slots[0u64].p@I, mut from.slots[0u64].p@I)"
    a
}
""",
        "targets/player-desktop/src/preview_worker.blood": """
namespace pe_player_desktop
priv fn render_motion(prior: Option<std.Box<PweFilmPrevious>>) {
    if prior is .Some(boxed) {
        // Safe two-step view idiom from 96e448fee:
        let held = boxed.view_of()
        let previous: view PweFilmPrevious = held[0u64]
        use_prev(previous)
    }
}
""",
    }


def run_self_tests(as_json: bool = False) -> int:
    """Run synthetic fail-first tests proving all 5 guards catch injected faults."""
    cases: list[dict[str, Any]] = []

    def check(name: str, condition: bool, detail: str = "") -> None:
        cases.append({"case": name, "ok": bool(condition), "detail": detail})

    with tempfile.TemporaryDirectory(prefix="pe-perf-guards-selftest-") as tmp:
        tmp_root = Path(tmp)

        # 0. Clean baseline passes Guards 2, 3, 4, 5 + clean Lint JSON passes Guard 1
        clean_dir = tmp_root / "clean"
        _write_tree(clean_dir, _clean_synthetic_repo())
        clean_lint = {
            "schema_version": 1, "count": 1, "errors": 0, "warnings": 0, "advice": 1,
            "findings": [{
                "rule": "large_copy_struct", "tier": "perf", "severity": "advice",
                "def_name": "pe_player_desktop.NativeDispatchStats",
                "span": {"file": "targets/player-desktop/src/native_backend.blood", "line": 8},
                "message": "`@derive(Copy)` struct `pe_player_desktop.NativeDispatchStats` is 96 bytes (limit 64 bytes)",
            }],
        }
        r1_ok = guard_venom_lint(clean_dir, lint_data=clean_lint)
        r2_ok = guard_box_value_copy(clean_dir)
        r3_ok = guard_plugin_copy_purity(clean_dir)
        r4_ok = guard_pluginset_parity(clean_dir)
        r5_ok = guard_blood_lint_config(clean_dir)
        check("baseline_clean_g1_allows_96B_in_targets", r1_ok["ok"], str(r1_ok["violations"]))
        check("baseline_clean_g2_allows_two_step_view", r2_ok["ok"], str(r2_ok["violations"]))
        check("baseline_clean_g3_allows_direct_copy", r3_ok["ok"], str(r3_ok["violations"]))
        check("baseline_clean_g4_allows_wired_pluginsets", r4_ok["ok"], str(r4_ok["violations"]))
        check("baseline_clean_g5_allows_clean_lint_cfg", r5_ok["ok"], str(r5_ok["violations"]))

        # 1a. Guard 1 catches lint error
        lint_err = {
            "schema_version": 1, "count": 1, "errors": 1, "warnings": 0, "advice": 0,
            "findings": [{
                "rule": "bad_code", "tier": "correctness", "severity": "error",
                "def_name": "world.foo",
                "span": {"file": "packages/world/src/foo.blood", "line": 10},
                "message": "hard lint error",
            }],
        }
        g1_err = guard_venom_lint(clean_dir, lint_data=lint_err)
        check("g1_catches_lint_error", not g1_err["ok"] and any(v["rule"] == "lint_error" for v in g1_err["violations"]))

        # 1b. Guard 1 catches remove_front_in_loop in targets/ AND new site in packages/
        lint_rfl_target = {
            "schema_version": 1, "count": 1, "errors": 0, "warnings": 0, "advice": 1,
            "findings": [{
                "rule": "remove_front_in_loop", "tier": "perf", "severity": "advice",
                "def_name": "pe_player_web.WebFrameClock.look",
                "span": {"file": "targets/player-web/src/frame_clock.blood", "line": 42},
                "message": "`std.Vec.remove(0)` inside a loop shifts every remaining element (O(n^2))",
            }],
        }
        g1_rfl_t = guard_venom_lint(clean_dir, lint_data=lint_rfl_target)
        check("g1_catches_remove_front_in_loop_targets", not g1_rfl_t["ok"] and any(v["rule"] == "remove_front_in_loop" for v in g1_rfl_t["violations"]))

        lint_rfl_pkg = {
            "schema_version": 1, "count": 1, "errors": 0, "warnings": 0, "advice": 1,
            "findings": [{
                "rule": "remove_front_in_loop", "tier": "perf", "severity": "advice",
                "def_name": "world.NewQueue.drain",
                "span": {"file": "packages/world/src/new_queue.blood", "line": 12},
                "message": "`std.Vec.remove(0)` inside a loop shifts every remaining element (O(n^2))",
            }],
        }
        g1_rfl_p = guard_venom_lint(clean_dir, lint_data=lint_rfl_pkg)
        check("g1_catches_new_remove_front_in_loop_packages", not g1_rfl_p["ok"] and any(v["rule"] == "remove_front_in_loop" for v in g1_rfl_p["violations"]))

        # 1c. Guard 1 catches large_copy_struct >= 104 B in targets/ AND zero-cap package AND strict workspace
        lint_lcs_target = {
            "schema_version": 1, "count": 1, "errors": 0, "warnings": 0, "advice": 1,
            "findings": [{
                "rule": "large_copy_struct", "tier": "perf", "severity": "advice",
                "def_name": "pe_player_web.FatPass",
                "span": {"file": "targets/player-web/src/scene_render.blood", "line": 99},
                "message": "`@derive(Copy)` struct `pe_player_web.FatPass` is 104 bytes (limit 64 bytes)",
            }],
        }
        g1_lcs_t = guard_venom_lint(clean_dir, lint_data=lint_lcs_target)
        check("g1_catches_large_copy_104B_targets", not g1_lcs_t["ok"] and any(v["rule"] == "large_copy_struct" for v in g1_lcs_t["violations"]))

        lint_lcs_stock = {
            "schema_version": 1, "count": 1, "errors": 0, "warnings": 0, "advice": 1,
            "findings": [{
                "rule": "large_copy_struct", "tier": "perf", "severity": "advice",
                "def_name": "pe_stock.FatCache",
                "span": {"file": "packages/pe-stock/src/plugins.blood", "line": 12},
                "message": "`@derive(Copy)` struct `pe_stock.FatCache` is 256 bytes (limit 64 bytes)",
            }],
        }
        g1_lcs_s = guard_venom_lint(clean_dir, lint_data=lint_lcs_stock)
        check("g1_catches_large_copy_256B_zero_cap_pkg", not g1_lcs_s["ok"] and any(v["rule"] == "large_copy_struct" for v in g1_lcs_s["violations"]))

        lint_lcs_strict = {
            "schema_version": 1, "count": 1, "errors": 0, "warnings": 0, "advice": 1,
            "findings": [{
                "rule": "large_copy_struct", "tier": "perf", "severity": "advice",
                "def_name": "world.WideContactBlock",
                "span": {"file": "packages/world/src/physics/wide.blood", "line": 141},
                "message": "`@derive(Copy)` struct `world.WideContactBlock` is 2944 bytes (limit 64 bytes)",
            }],
        }
        g1_strict = guard_venom_lint(clean_dir, lint_data=lint_lcs_strict, strict_workspace=True)
        check("g1_strict_workspace_catches_legacy_large_copy", not g1_strict["ok"])

        # 2a. Guard 2 catches 45fa6c9bf (`let d = b.view_of()[0u64]` in web_plugins.blood)
        g2_45 = tmp_root / "g2_45fa6c9bf"
        files = _clean_synthetic_repo()
        files["targets/player-web/src/web_plugins.blood"] += """
priv fn destruction_without_tables_box(o: Option<std.Box<pe_destruction.SimState>>) -> Option<std.Box<pe_destruction.SimState>> {
    match o {
        .Some(b) => {
            let d = b.view_of()[0u64]
            .Some(std.Box.new(d.copy_for_step()))
        }
        .None => .None
    }
}
"""
        _write_tree(g2_45, files)
        r2_45 = guard_box_value_copy(g2_45)
        check("g2_catches_45fa6c9bf_let_d_view_of_0", not r2_45["ok"] and len(r2_45["violations"]) >= 1, str(r2_45["violations"]))

        # 2b. Guard 2 catches 96e448fee (`let previous = boxed.view_of()[0u64]` AND single-step `: view T`)
        g2_96 = tmp_root / "g2_96e448fee"
        files = _clean_synthetic_repo()
        files["targets/player-desktop/src/preview_worker.blood"] = """
namespace pe_player_desktop
priv fn render_motion(prior: Option<std.Box<PweFilmPrevious>>) {
    if prior is .Some(boxed) {
        let previous = boxed.view_of()[0u64]
        use_prev(previous)
    }
}
"""
        _write_tree(g2_96, files)
        r2_96 = guard_box_value_copy(g2_96)
        check("g2_catches_96e448fee_let_previous_view_of_0", not r2_96["ok"] and len(r2_96["violations"]) == 1, str(r2_96["violations"]))

        # 2c. Guard 2 catches two-step without `: view` on Box
        g2_twostep = tmp_root / "g2_twostep"
        files = _clean_synthetic_repo()
        files["targets/player-desktop/src/preview_worker.blood"] = """
namespace pe_player_desktop
priv fn render_motion(prior: Option<std.Box<PweFilmPrevious>>) {
    if prior is .Some(boxed) {
        let held = boxed.view_of()
        let previous = held[0u64]
        use_prev(previous)
    }
}
"""
        _write_tree(g2_twostep, files)
        r2_ts = guard_box_value_copy(g2_twostep)
        check("g2_catches_two_step_missing_view_annot", not r2_ts["ok"] and any(v["rule"] == "box_two_step_missing_view" for v in r2_ts["violations"]), str(r2_ts["violations"]))

        # 2d. Guard 2 ignores comments, strings, and primitive Box<u64>
        g2_safe = tmp_root / "g2_safe"
        files = _clean_synthetic_repo()
        files["packages/world/src/safe_box.blood"] = """
namespace world
// let d = b.view_of()[0u64]
priv fn read_u64(b: std.Box<u64>) -> u64 {
    let msg = "let d = b.view_of()[0u64]"
    let v: u64 = b.view_of()[0u64]
    v
}
"""
        _write_tree(g2_safe, files)
        r2_safe = guard_box_value_copy(g2_safe)
        check("g2_ignores_comments_strings_and_primitive_box", r2_safe["ok"] and r2_safe["stats"]["primitive_infos"] == 1, str(r2_safe))

        # 2e. Guard 2 catches single-step `: view T = boxed.view_of()[0u64]` (also copies in Venom!)
        g2_sview = tmp_root / "g2_sview"
        files = _clean_synthetic_repo()
        files["targets/player-desktop/src/preview_worker.blood"] = """
namespace pe_player_desktop
priv fn render_motion(prior: Option<std.Box<PweFilmPrevious>>) {
    if prior is .Some(boxed) {
        let previous: view PweFilmPrevious = boxed.view_of()[0u64]
        use_prev(previous)
    }
}
"""
        _write_tree(g2_sview, files)
        r2_sv = guard_box_value_copy(g2_sview)
        check("g2_catches_single_step_view_annot_copy", not r2_sv["ok"] and len(r2_sv["violations"]) == 1, str(r2_sv["violations"]))

        # 3a. Guard 3 catches PluginState.snapshot/restore in duplicate()
        g3_snap = tmp_root / "g3_snap"
        files = _clean_synthetic_repo()
        files["plugins/audio/src/world_plugin.blood"] = """
namespace pe_audio
pub struct SimState { pub audio: AudioState }
pub fn SimState.duplicate(s: SimState) -> SimState {
    let raw = pe_plugin.PluginState.snapshot(s.audio)
    let fresh = AudioState.default()
    let _ = try pe_plugin.PluginState.restore(mut fresh, raw.view_of())
    SimState { audio: move fresh }
}
"""
        _write_tree(g3_snap, files)
        r3_snap = guard_plugin_copy_purity(g3_snap)
        calls = {v["call"] for v in r3_snap["violations"]}
        check("g3_catches_snapshot_and_restore_in_duplicate", not r3_snap["ok"] and calls == {"PluginState.snapshot", "PluginState.restore"}, str(calls))

        # 3b. Guard 3 catches rebuild_session & json.parse / Value.parse in duplicate() / without_tables()
        g3_ui = tmp_root / "g3_ui"
        files = _clean_synthetic_repo()
        files["plugins/ui/src/world_plugin.blood"] = """
namespace pe_ui
pub struct SimState { pub n: u64 }
pub fn SimState.duplicate(s: SimState) -> SimState {
    let sess = rebuild_session_for(s, "", [0, 0])
    let v = std.json.Value.parse("{}")
    SimState { n: s.n }
}
"""
        _write_tree(g3_ui, files)
        r3_ui = guard_plugin_copy_purity(g3_ui)
        calls_ui = {v["call"] for v in r3_ui["violations"]}
        check("g3_catches_rebuild_session_and_json_parse", not r3_ui["ok"] and calls_ui == {"rebuild_session", "Value.parse"}, str(calls_ui))

        # 3c. Guard 3 ignores PluginState.snapshot inside fn snapshot() (not duplicate/without_tables/clone_state)
        g3_ok = tmp_root / "g3_ok"
        files = _clean_synthetic_repo()
        files["plugins/audio/src/world_plugin.blood"] += """
impl pe_plugin.PluginState for SimState {
    fn snapshot(s: SimState) -> Vec<u8> { pe_plugin.PluginState.snapshot(s.audio) }
    fn restore(mut s: SimState, bytes: [u8]) fails { pe_plugin.PluginError } {
        pe_plugin.PluginState.restore(mut s.audio, bytes)?
    }
}
"""
        _write_tree(g3_ok, files)
        r3_ok2 = guard_plugin_copy_purity(g3_ok)
        check("g3_allows_snapshot_in_PluginState_impl", r3_ok2["ok"], str(r3_ok2["violations"]))

        # 4a. Guard 4 catches unwired copy_slots_without_tables in WebPluginSet
        g4_copy = tmp_root / "g4_copy"
        files = _clean_synthetic_repo()
        files["targets/player-web/src/web_plugins.blood"] = files["targets/player-web/src/web_plugins.blood"].replace(
            "destruction: without_tables_box(st.destruction)",
            "destruction: clone_box_state(st.destruction)",
        )
        _write_tree(g4_copy, files)
        r4_copy = guard_pluginset_parity(g4_copy)
        check("g4_catches_unwired_copy_slots_without_tables", not r4_copy["ok"] and any(v["rule"] == "pluginset_copy_without_tables_drift" for v in r4_copy["violations"]), str(r4_copy["violations"]))

        # 4b. Guard 4 catches unwired move_tables in DesktopPluginSet
        g4_move = tmp_root / "g4_move"
        files = _clean_synthetic_repo()
        files["packages/pe-stock/src/plugins.blood"] = files["packages/pe-stock/src/plugins.blood"].replace(
            "world.hand_tables(mut s.slots[0u64].destruction, mut from.slots[0u64].destruction)",
            "// forgot to hand over destruction tables",
        )
        _write_tree(g4_move, files)
        r4_move = guard_pluginset_parity(g4_move)
        check("g4_catches_unwired_move_tables", not r4_move["ok"] and any(v["rule"] == "pluginset_move_tables_drift" for v in r4_move["violations"]), str(r4_move["violations"]))

        # 4c. Guard 4 catches broken custom_player without_tables detection
        g4_cp = tmp_root / "g4_cp"
        files = _clean_synthetic_repo()
        files["targets/pe/src/custom_player.blood"] = """
namespace pe
fn detect_clone_kind(files: Map, namespace_name: str) -> SimCloneKind {
    .StdClone
}
"""
        _write_tree(g4_cp, files)
        r4_cp = guard_pluginset_parity(g4_cp)
        check("g4_catches_custom_player_missing_without_tables", not r4_cp["ok"] and any(v["rule"] == "custom_player_without_tables_detection" for v in r4_cp["violations"]), str(r4_cp["violations"]))

        # 5. Guard 5 catches suppressed perf rules in blood-lint.json
        g5_bad = tmp_root / "g5_bad"
        files = _clean_synthetic_repo()
        files["blood-lint.json"] = json.dumps({"allow": ["silent_catch", "large_copy_struct", "remove_front_in_loop", "needless_clone"]})
        _write_tree(g5_bad, files)
        r5_bad = guard_blood_lint_config(g5_bad)
        sup = {v["suppressed_rule"] for v in r5_bad["violations"]}
        check("g5_catches_suppressed_perf_rules", not r5_bad["ok"] and sup == {"large_copy_struct", "remove_front_in_loop", "needless_clone"}, str(sup))

    passed = sum(1 for c in cases if c["ok"])
    failed = len(cases) - passed
    if as_json:
        print(json.dumps({"ok": failed == 0, "passed": passed, "failed": failed, "cases": cases}, indent=2))
    else:
        for c in cases:
            tag = "PASS" if c["ok"] else "FAIL"
            extra = f" ({c['detail']})" if (not c["ok"] and c["detail"]) else ""
            print(f"[{tag}] {c['case']}{extra}")
        print(f"self-test: {passed}/{len(cases)} passed")
    return 0 if failed == 0 else 1


# ---------------------------------------------------------------------------
# CLI Entrypoint
# ---------------------------------------------------------------------------

def _print_human_report(results: list[dict[str, Any]]) -> None:
    for res in results:
        guard = res["guard"]
        status = "PASS" if res["ok"] else "FAIL"
        stats = res.get("stats", {})
        if guard == "1_venom_lint_ratchets":
            summary = (
                f"errors={stats.get('errors', '?')}, "
                f"targets(warn={stats.get('targets_warnings', '?')}, "
                f"rfl={stats.get('targets_remove_front_in_loop', '?')}/0, "
                f"lcs>=104B={stats.get('targets_large_copy_ge_104', '?')}/0), "
                f"workspace(rfl={stats.get('workspace_remove_front_in_loop', '?')}/{stats.get('workspace_remove_front_in_loop_cap', '?')}, "
                f"lcs>=104B={stats.get('workspace_large_copy_ge_104', '?')}/{stats.get('workspace_large_copy_ge_104_cap', '?')}, "
                f"warnings={stats.get('warnings', '?')}, advice={stats.get('advice', '?')})"
            )
        elif guard == "2_box_value_copy_trap":
            summary = (
                f"scanned={stats.get('scanned_files', 0)} files, "
                f"violations={stats.get('violations', 0)}, "
                f"primitive_infos={stats.get('primitive_infos', 0)}"
            )
        elif guard == "3_plugin_tick_copy_purity":
            summary = (
                f"plugins={stats.get('plugins_scanned', 0)}, "
                f"violations={stats.get('violations', 0)}, "
                f"advisories={stats.get('advisories', 0)}"
            )
        elif guard == "4_pluginset_table_handoff_parity":
            wt = ", ".join(stats.get("without_tables_plugins", []))
            summary = f"without_tables plugins=[{wt}], PluginSets=3 + custom_player"
        elif guard == "5_blood_lint_config":
            summary = f"protected_rules={stats.get('protected_rules_checked', 0)}"
        else:
            summary = str(stats)
        print(f"[{status}] {guard}: {summary}")
        for note in res.get("notes", []):
            print(f"       note: {note}")
        for v in res.get("violations", []):
            loc = ""
            if v.get("file"):
                loc = f"{v['file']}:{v['line']} " if v.get("line") else f"{v['file']} "
            print(f"  FAIL {loc}[{v.get('rule', 'violation')}] {v.get('message', '')}", file=sys.stderr)
            if v.get("snippet"):
                print(f"       > {v['snippet']}", file=sys.stderr)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Static & structural performance-fault CI guardrails for PsychoEngine."
    )
    parser.add_argument("--root", type=Path, default=DEFAULT_ROOT, help="Repository root directory")
    parser.add_argument("--venom-bin", default=None, help="Path to Venom compiler binary")
    parser.add_argument("--db", default=None, help="Path to Venom incremental DB directory")
    parser.add_argument("--lint-json", default=None, help="Pre-generated `venom lint --format=json` file")
    parser.add_argument("--skip-lint", action="store_true", help="Skip Guard 1 (venom lint)")
    parser.add_argument("--json", action="store_true", help="Emit structured JSON report")
    parser.add_argument(
        "--strict-plugins",
        action="store_true",
        help="Guard 3: also enforce `clone_sim` / `Clone.clone` across author-only plugins (e.g. terrain)",
    )
    parser.add_argument(
        "--strict-workspace-lint",
        action="store_true",
        help="Guard 1: enforce 0 remove_front_in_loop and 0 large_copy_struct >= 104 B workspace-wide",
    )
    parser.add_argument(
        "--allow-known-plugin-dups",
        action="store_true",
        help="Guard 3 escape hatch (off by default): downgrade pre-W6-1/W6-2 known plugin dups to advisories",
    )
    parser.add_argument(
        "--self-test",
        action="store_true",
        help="Run fail-first synthetic fault-injection tests for all 5 guards and exit",
    )
    args = parser.parse_args(argv)

    if args.self_test:
        return run_self_tests(as_json=args.json)

    root = args.root.resolve()
    results: list[dict[str, Any]] = []

    if not args.skip_lint:
        results.append(
            guard_venom_lint(
                root=root,
                venom_bin=args.venom_bin,
                db_dir=args.db,
                lint_json_path=args.lint_json,
                strict_workspace=args.strict_workspace_lint,
            )
        )
    results.append(guard_box_value_copy(root))
    results.append(
        guard_plugin_copy_purity(
            root,
            strict_plugins=args.strict_plugins,
            allow_known_plugin_dups=args.allow_known_plugin_dups,
        )
    )
    results.append(guard_pluginset_parity(root))
    results.append(guard_blood_lint_config(root))

    all_ok = all(r["ok"] for r in results)
    if args.json:
        print(json.dumps({"ok": all_ok, "root": str(root), "guards": results}, indent=2))
    else:
        _print_human_report(results)
        passed = sum(1 for r in results if r["ok"])
        print(f"perf-guards: {passed}/{len(results)} guards passed")
    return 0 if all_ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
