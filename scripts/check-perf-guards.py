#!/usr/bin/env python3
"""Static & structural performance-fault CI guardrails for Pure-Venom PsychoEngine.

Prevents systemic Venom memory/copy faults (such as 45fa6c9bf, 96e448fee, per-tick
snapshot/restore storms, plugin states copied instead of shared, O(n^2) Vec.remove(0) loops,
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
         copy helpers (`clone_*`, `*duplicate*`)
  3. Forbidden Snapshot/Restore or JSON Re-parse Inside Per-Tick Plugin Copy:
       - Scans `plugins/*/src/world_plugin.blood` inside `fn duplicate(`,
         and `fn clone_state(` (and `fn clone_sim(` / `Clone.clone` under
         `--strict-plugins`) for `PluginState.snapshot`, `PluginState.restore`,
         `rebuild_session`, `Value.parse`, or `json.parse`
  4. Shared Plugin States:
       - Every plugin state in the slots of the three shipping `PluginSet`s
         (`DesktopPluginSet`, `WebPluginSet`, `PeWorldPluginSet`) and in the text of a custom
         player is a `std.Cow`: the copies of a tick share it until one of them changes it
       - No plugin, set or world file brings back a second copy that leaves tables out and
         is handed them afterwards (`without_tables`, `take_tables`, `move_tables`, `hand_tables`)
  5. Zero-Alloc & Struct-Layout Static Check (`blood-lint.json`):
       - Verifies `blood-lint.json` does not suppress `remove_front_in_loop`,
         `large_copy_struct`, `needless_clone`, `redundant_self_copy`,
         `clone_then_clear`, `eager_front_compact`, or `temp_view_clone`
  6. Temporary `.view()[...].` Index-Projection Guard (works on both `venom-v13` & `venom-v14`):
       - Flags `<expr>.view()[<idx>].<field_or_method>` (excluding scalar conversions / `.clone()`)
         across hot packages `{packages/interface, packages/world, packages/render, plugins}`
       - Enforces hard ceiling 0 on `packages/interface` and every unlisted file, with a frozen
         per-file ratchet for pre-existing legacy sites (`--strict-temp-view` enforces 0 everywhere)
  7. Core-to-Plugin Dependency Hygiene (`AGENTS.md` Hard Invariant 1):
       - Parses every `packages/*/package.blood` (excluding `pe-stock` and `pe-verify`)
       - Forbids any `Dep` pointing to a package under `plugins/*`, with an explicit frozen
         3-item Wave B1 legacy ratchet (`pe-stage -> pe-atmosphere`, `pe-stage -> pe-cloth`,
         `sound -> pe-audio`) that tightens toward 0/0
  8. Shipped Player Manifest Purity (`AGENTS.md` Hard Invariant 3):
       - Parses `targets/player-desktop/package.blood`, `targets/player-web/package.blood`, and
         `PLAYER_NEEDS` / `WEB_PLAYER_NEEDS` in `targets/pe/src/custom_player*.blood`
       - Hard-fails if `pe.ffi.codecs` ever re-enters any shipped player manifest or const list
       - Enforces a frozen Wave B2 ratchet against author/test plugins (`pe-terrain`, `pe-pcg`,
         `pe-importers`, `pe-cinema`, `pe-modeler`, `pe-fluid-studio`, `pe-light-baker`,
         `pe-path-tracer`, `test-plugin`) so zero new author/test plugins can ever leak
  9. Custom Player `// #if pe-*` Completeness & Balance (`AGENTS.md` Hard Invariant 4):
       - Scans every `*.blood` under `packages/` and `targets/` for balanced, properly matched
         `// #if pe-<name>` / `// #endif pe-<name>` blocks (comment-only, ignoring strings)
       - Verifies every `// #if pe-<name>` tag used in `targets/player-desktop/` or
         `targets/player-web/` is handled in `targets/pe/src/custom_runtime.blood` (and any tag
         in `packages/` is handled in `custom_runtime.blood` or `custom_player.blood`)
 10. Zero-Cost Dormant Hot-Scan Guard (`AGENTS.md` Section 3):
       - Scans non-test code in `packages/pe-stage/src/` and `packages/render/src/`
       - Fails on `std.json.Value.parse(` called on `.settings` inside entity/actor/instance
         loops without an asset pre-index map built beforehand
       - Fails on new by-value `ObjectRow` copies (`let <id> = ...lists.instances[...]` without
         `: view`) inside loops (with a frozen 3-site legacy ratchet for pre-existing render sites)
 11. Folders of Tests:
       - Only `*_tests.blood` files use `test_folder`: a custom build has no packages for tests
       - No test keeps its files in a fixed place such as `/tmp/pe-my-test`, where two runs on one
         machine delete each other's files. `test_folder.fresh("my-test")` gives it a folder of its own.
         A path that is only a name goes straight into the call and is not looked at
 12. Turns at the Graphics Card:
       - A test that is given the card (`WgpuRaw`), or that starts the real player, takes a turn in the same
         `provide`: `card_turn.Shared`, or `card_turn.Alone` if it measures time. Without one it slows down
         the tests that measure, in this run and in others on the same computer
       - Such a test is in a `*_tests.blood` file: a custom build has no packages for tests
 13. Non-Regression 800-LOC File-Size Ratchet:
       - Scans every non-test, non-generated `.blood` file under `{packages, plugins, ffi, targets}`
         (excluding `*_tests.blood`, `*_test.blood`, `tests.blood`, `/tests/`, `*_files.blood`,
         `*_texts.blood`, `shaders_text.blood`, and `guide_text.blood`)
       - Hard-fails if any new/unlisted file exceeds 800 LOC or any legacy file grows past its
         frozen `LEGACY_MAX_FILE_LOC` ceiling (pass `--strict-file-loc` to enforce <= 800 LOC everywhere)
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
# outside `targets/`. Burned down to 0/0 workspace-wide in W12.
LEGACY_REMOVE_FRONT_IN_LOOP: dict[tuple[str, str], int] = {}

# Frozen per-package ceilings for `large_copy_struct >= 104 B`.
# Any package NOT listed here (including ALL `targets/*`, `packages/art`,
# `packages/kernel`, `packages/pe-stock`, `ffi/*`, `plugins/audio`,
# `plugins/modeler`, `plugins/navigation`, `plugins/npc`, `plugins/ui`,
# `plugins/vfx`, etc.) has a hard ceiling of 0.
LEGACY_LARGE_COPY_104_BY_PKG: dict[str, int] = {
    "packages/engine": 1,
    "packages/interface": 1,
    "packages/pe-gpu-abi": 1,
    "packages/pe-play": 2,
    "packages/pe-plugin": 1,
    "packages/pe-script": 1,
    "packages/pe-walk": 2,
    "packages/recipe": 4,
    "packages/render": 109,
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
    "plugins/light-baker": 2,
    "plugins/ocean": 6,
    "plugins/pcg": 3,
    "plugins/vehicles": 2,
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
    },
    {
        "name": "WebPluginSet",
        "path": "targets/player-web/src/web_plugins.blood",
        "slots_struct": "WebPluginSlots",
    },
    {
        "name": "PeWorldPluginSet",
        "path": "targets/pe/src/world_plugins.blood",
        "slots_struct": "PeWorldPluginSlots",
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
    "temp_view_clone",
)

# Guard 6 hot-package static `.view()[...].` scanner (active on both venom-v13 and venom-v14).
HOT_TEMP_VIEW_ROOTS: tuple[str, ...] = (
    "packages/interface",
    "packages/world",
    "packages/render",
    "plugins",
)

# Trivial scalar conversion / refcount-bump methods on primitive or Cow elements that are not
# struct field projections through `.view()[i].`.
TEMP_VIEW_SCALAR_METHODS = frozenset({
    "to_u8", "to_u16", "to_u32", "to_u64", "to_usize",
    "to_i8", "to_i16", "to_i32", "to_i64", "to_isize",
    "to_f32", "to_f64", "to_bits", "clone", "copy",
})

# Frozen per-file legacy baseline for `.view()[...].<member>` in HOT_TEMP_VIEW_ROOTS.
# `packages/interface` and every file NOT listed here have a hard ceiling of 0.
# Fixing any legacy site lowers its count and always passes; any new site fails immediately.
LEGACY_TEMP_VIEW_INDEX_BY_FILE: dict[str, int] = {
    "plugins/audio/src/sim.blood": 8,
    "plugins/destruction/src/schema.blood": 2,
    "plugins/fluids/src/observe.blood": 1,
    "plugins/fluids/src/sim.blood": 2,
    "plugins/terrain/src/render.blood": 2,
}

TEMP_VIEW_INDEX_PROJ_RE = re.compile(
    r"([A-Za-z0-9_.]+)\.view\(\)[ \t]*\[([^\]\n]+)\]\.([A-Za-z_][A-Za-z0-9_]*)"
)

LARGE_COPY_BYTES_RE = re.compile(r"\bis\s+(\d+)\s+bytes\b")

# ---------------------------------------------------------------------------
# Guard 7 baselines: Core-to-Plugin Dependency Hygiene (Wave B1 complete: 0/0!)
# ---------------------------------------------------------------------------
CORE_PLUGIN_HYGIENE_EXCLUDED = frozenset({"pe-stock", "pe-verify"})

LEGACY_CORE_TO_PLUGIN_DEPS: frozenset[tuple[str, str]] = frozenset()

# ---------------------------------------------------------------------------
# Guard 8 baselines: Shipped Player Manifest Purity (Wave B2 ratchet -> 0/0)
# ---------------------------------------------------------------------------
FORBIDDEN_PLAYER_CODECS = "pe.ffi.codecs"

AUTHOR_ONLY_PLUGINS = frozenset({
    "pe-terrain",
    "pe-pcg",
    "pe-importers",
    "pe-cinema",
    "pe-modeler",
    "pe-fluid-studio",
    "pe-light-baker",
    "pe-path-tracer",
    "test-plugin",
})

# Frozen Wave B2 baseline of pre-existing author/test deps in stock player manifests.
# `PLAYER_NEEDS` and `WEB_PLAYER_NEEDS` have a hard ceiling of 0.
# Wave B2-AUTHOR-WORKER permanently eliminated `test-plugin`, `pe-fluid-studio`,
# `pe-light-baker`, and `pe-path-tracer` from both shipped player manifests.
LEGACY_PLAYER_AUTHOR_DEPS: frozenset[tuple[str, str]] = frozenset({
    ("player-desktop", "pe-terrain"),
    ("player-desktop", "pe-pcg"),
    ("player-web", "pe-cinema"),
    ("player-web", "pe-terrain"),
    ("player-web", "pe-pcg"),
})

# ---------------------------------------------------------------------------
# Guard 10 baselines: Dormant Hot-Scan & ObjectRow Value-Copy Guard
# ---------------------------------------------------------------------------
DORMANT_HOT_SCAN_ROOTS: tuple[str, ...] = (
    "packages/pe-stage/src",
    "packages/render/src",
)

# Frozen baseline of pre-existing by-value `ObjectRow` copies (`let row = ...lists.instances[...]`)
# inside loops in `packages/render/src/`. Any NEW site anywhere in `packages/pe-stage/src/` or
# `packages/render/src/` fails immediately; fixing a legacy site tightens the ratchet toward 0/0.
LEGACY_OBJECT_ROW_LOOP_COPIES: dict[tuple[str, str], int] = {
    ("packages/render/src/diagnostics_gpu.blood", "Painter.extract_diag_pose_and_visuals"): 1,
    ("packages/render/src/painter_extras.blood", "Painter.ensure_vis_deferred_materials"): 1,
}

OBJECT_ROW_LOOP_COPY_RE = re.compile(
    r"\blet[ \t]+(?:mut[ \t]+)?([A-Za-z_][A-Za-z0-9_]*)[ \t]*"
    r"(?::[ \t]*([^=\n]+?))?[ \t]*=[ \t]*"
    r"([^;=\n]*?\blists\.instances[ \t]*\[[^\]\n]+\])"
    r"(?=[ \t]*(?:$|;|\}|\n))"
)

VALUE_PARSE_SETTINGS_RE = re.compile(
    r"\b(?:std\.json\.)?Value\.parse[ \t]*\([ \t]*([^)\n]*?\.settings\b[^)\n]*)\)"
)

ENTITY_LOOP_HEADER_RE = re.compile(
    r"\b(?:entities|actors|instances|placed|entity_count|actor_count|instance_count)\b"
)

ASSET_LOOP_HEADER_RE = re.compile(
    r"\b(?:assets|akeys|asset_keys|asset_ids)\b"
)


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
    last_pos = 0
    last_line = 1
    for m in fn_re.finditer(masked):
        fn_pos = masked.find("fn", m.start())
        span = find_fn_body_span(masked, fn_pos)
        if span is None:
            continue
        body_open, body_end = span
        sig_end = body_open
        last_line += text.count("\n", last_pos, fn_pos)
        last_pos = fn_pos
        start_line = last_line
        body_start_line = start_line + text.count("\n", fn_pos, body_open)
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
# Single-pass workspace file & stripped-source cache
# ---------------------------------------------------------------------------

class _BloodFileCache:
    """Single-pass walk + raw/stripped source cache shared across all static guards."""

    def __init__(self, root: Path) -> None:
        self.root = root
        self._blood_by_root: dict[str, list[tuple[Path, str]]] = {}
        self._text: dict[Path, str] = {}
        self._masked: dict[Path, str] = {}
        self._comments_stripped: dict[Path, str] = {}

    def blood_files(self, top: str, *, skip_target_dir: bool = False) -> list[tuple[Path, str]]:
        """Return sorted `(abs_path, rel_posix)` for all `*.blood` under `root / top`."""
        top_norm = top.strip("/")
        parts = top_norm.split("/")
        root_top = parts[0]
        raw_key = f"{root_top}|0"
        raw = self._blood_by_root.get(raw_key)
        if raw is None:
            base = self.root / root_top
            found: list[tuple[Path, str]] = []
            if base.is_dir():
                for dirpath, dirnames, filenames in os.walk(base):
                    dirnames.sort()
                    for fn in filenames:
                        if fn.endswith(".blood"):
                            p = Path(dirpath) / fn
                            rel = p.relative_to(self.root).as_posix()
                            found.append((p, rel))
                found.sort(key=lambda item: item[0])
            self._blood_by_root[raw_key] = found
            raw = found

        key = f"{top_norm}|{int(skip_target_dir)}"
        cached = self._blood_by_root.get(key)
        if cached is not None:
            return cached

        items = raw
        if len(parts) > 1:
            prefix = top_norm + "/"
            items = [item for item in items if item[1].startswith(prefix)]
        if skip_target_dir:
            items = [item for item in items if "target" not in item[1].split("/")]
        self._blood_by_root[key] = items
        return items

    def read_text(self, path: Path) -> str:
        text = self._text.get(path)
        if text is None:
            text = path.read_text(encoding="utf-8", errors="replace")
            self._text[path] = text
        return text

    def masked(self, path: Path) -> str:
        m = self._masked.get(path)
        if m is None:
            m = strip_blood_comments_and_strings(self.read_text(path))
            self._masked[path] = m
        return m

    def comments_stripped(self, path: Path) -> str:
        c = self._comments_stripped.get(path)
        if c is None:
            c = _strip_blood_comments_keep_strings(self.read_text(path))
            self._comments_stripped[path] = c
        return c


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
    try:
        if str(SCRIPT_DIR) not in sys.path:
            sys.path.insert(0, str(SCRIPT_DIR))
        import release_env
        env = release_env.tool_environment(env)
    except Exception:
        pass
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

    # One Venom cannot open the store of another, so each has its own.
    db_dir = Path(db_arg or env.get("VENOM_DB") or root / "target" / f"perf-guards-{Path(venom_bin).parent.name or 'venom'}")
    return venom_bin, env, db_dir


def _venom_lint_store_args(env: dict[str, str], db_arg: str | None) -> list[str]:
    if db_arg:
        p = Path(db_arg)
        p.mkdir(parents=True, exist_ok=True)
        return ["--db", str(p)]
    explicit = env.get("VENOM_DB", "").strip()
    if explicit:
        Path(explicit).mkdir(parents=True, exist_ok=True)
        return ["--db", explicit]
    return ["--slot", "test"]


# ---------------------------------------------------------------------------
# Guard 1: Venom Lint Performance Ratchets
# ---------------------------------------------------------------------------

def _pkg_of(rel_path: str) -> str:
    parts = rel_path.replace("\\", "/").split("/")
    if len(parts) >= 2:
        return f"{parts[0]}/{parts[1]}"
    return parts[0] if parts else ""


def _in_dir_prefixes(rel_path: str, prefixes: tuple[str, ...]) -> bool:
    fp = rel_path.replace("\\", "/")
    return any(fp == pref.rstrip("/") or fp.startswith(pref.rstrip("/") + "/") for pref in prefixes)


def guard_venom_lint(
    root: Path,
    venom_bin: str | None = None,
    db_dir: str | None = None,
    lint_json_path: str | None = None,
    lint_data: dict[str, Any] | None = None,
    strict_workspace: bool = False,
    enforce_clean_dirs: list[str] | tuple[str, ...] | None = None,
) -> dict[str, Any]:
    """Enforce Venom lint performance ratchets from JSON lint output."""
    violations: list[dict[str, Any]] = []
    notes: list[str] = []
    clean_dirs: tuple[str, ...] = tuple(
        dict.fromkeys(["targets/", *(d.replace("\\", "/").rstrip("/") + "/" for d in (enforce_clean_dirs or ()))])
    )

    if lint_data is None:
        if lint_json_path:
            raw = Path(lint_json_path).read_text(encoding="utf-8")
            lint_data = json.loads(raw)
        else:
            vbin, env, _ = resolve_venom_toolchain(root, venom_bin, db_dir)
            store_args = _venom_lint_store_args(env, db_dir)
            cmd = [
                vbin, "lint", *store_args, "--format=json",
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

    # A lint that did not run answers in JSON too, for example {"ok": false, "error": "host_refused"}.
    findings = lint_data.get("findings")
    if not isinstance(findings, list):
        return {
            "guard": "1_venom_lint_ratchets",
            "ok": False,
            "violations": [{
                "rule": "venom_lint_no_report",
                "message": f"venom lint gave no findings: {lint_data.get('message') or json.dumps(lint_data)[:400]}",
            }],
            "notes": [],
            "stats": {},
        }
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

    # 1b. Zero warnings on shipping targets/ (and any extra --enforce-clean-dirs)
    target_warnings = [
        f for f in findings
        if f.get("severity") == "warning"
        and _in_dir_prefixes((f.get("span") or {}).get("file", ""), clean_dirs)
    ]
    for w in target_warnings:
        span = w.get("span") or {}
        violations.append({
            "rule": "targets_warning",
            "file": span.get("file", ""),
            "line": span.get("line", 0),
            "def_name": w.get("def_name", ""),
            "message": f"warning on clean-dir target [{w.get('rule')}]: {w.get('message', '')}",
        })

    # 1c. remove_front_in_loop ratchet
    rfl_findings = [f for f in findings if f.get("rule") == "remove_front_in_loop"]
    rfl_targets = [
        f for f in rfl_findings
        if _in_dir_prefixes((f.get("span") or {}).get("file", ""), clean_dirs)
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
            if _in_dir_prefixes(fp, clean_dirs):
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

    # 1e. temp_view_clone awareness (emitted by venom-v14+; gracefully 0 on venom-v13)
    tvc_findings = [f for f in findings if f.get("rule") == "temp_view_clone"]
    tvc_targets = [
        f for f in tvc_findings
        if (f.get("span") or {}).get("file", "").replace("\\", "/").startswith("targets/")
    ]
    for f in tvc_findings:
        span = f.get("span") or {}
        fp = span.get("file", "").replace("\\", "/")
        violations.append({
            "rule": "temp_view_clone",
            "file": fp,
            "line": span.get("line", 0),
            "def_name": f.get("def_name", ""),
            "message": f.get("message", "temporary .view() projection materializes a deep clone"),
        })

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
            "targets_temp_view_clone": len(tvc_targets),
            "workspace_temp_view_clone": len(tvc_findings),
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


# Fast prefilter regexes shared by Guard 2 (every 2a/2b/2c/2d match requires `[0]` or `[0u64]`).
_ZERO_INDEX_RE = re.compile(r"\[[ \t]*0(?:u64)?[ \t]*\]")
_VIEW0_PREFILTER_RE = re.compile(r"\.view_of(?:_mut)?\(\)[ \t]*\[[ \t]*0(?:u64)?[ \t]*\]")


def _iter_step1_view_binds(text: str):
    """Yield `(slice_var, src_expr, match_end)` for `let <var> = <expr>.view_of()` lines in O(hits)."""
    pos = 0
    n = len(text)
    while True:
        idx = text.find(".view_of", pos)
        if idx == -1:
            break
        ls = text.rfind("\n", 0, idx) + 1
        le = text.find("\n", idx)
        if le == -1:
            le = n
        line = text[ls:le]
        if "let " in line or "let\t" in line:
            m = STEP1_VIEW_BIND_RE.search(line)
            if m:
                yield m.group(1), m.group(2), ls + m.end()
        pos = le + 1


def guard_box_value_copy(
    root: Path,
    file_cache: _BloodFileCache | None = None,
) -> dict[str, Any]:
    """Scan all non-test `.blood` files for Box value-copy traps (45fa6c9bf & 96e448fee)."""
    violations: list[dict[str, Any]] = []
    infos: list[dict[str, Any]] = []
    scanned_files = 0
    seen_keys: set[tuple[str, int, str]] = set()
    cache = file_cache if file_cache is not None else _BloodFileCache(root)

    blood_files: list[tuple[Path, str]] = []
    for sub in SCAN_ROOTS:
        for p, rel in cache.blood_files(sub):
            if p.name.endswith("_tests.blood"):
                continue
            blood_files.append((p, rel))

    for path, rel in blood_files:
        scanned_files += 1
        text = cache.read_text(path)
        if ".view_of" not in text:
            continue
        # Every single rule in 2a/2b/2c/2d requires indexing element `[0]` or `[0u64]`.
        if "[0" not in text and not _ZERO_INDEX_RE.search(text):
            continue
        has_view0 = bool(_VIEW0_PREFILTER_RE.search(text))
        is_plugin_helper = rel in PLUGIN_HELPER_FILES or rel.endswith("/world_plugin.blood")
        file_has_box_kw = (
            "Box" in text
            or "try_box_take" in text
            or (is_plugin_helper and ".Some(" in text)
        )
        has_step1 = False
        for slice_var, src_expr, after_pos in _iter_step1_view_binds(text):
            leaf = src_expr.split(".")[-1]
            if not (file_has_box_kw or leaf in KNOWN_BOX_VAR_NAMES):
                continue
            if re.compile(rf"\b{re.escape(slice_var)}[ \t]*\[[ \t]*0(?:u64)?[ \t]*\]").search(text, after_pos):
                has_step1 = True
                break
        if not has_view0 and not has_step1:
            continue
        masked = cache.masked(path)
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
        all_fns: list[dict[str, Any]] = []
        if has_step1:
            step1_masked = list(STEP1_VIEW_BIND_RE.finditer(masked))
            if any(
                re.search(rf"\b{re.escape(m.group(1))}[ \t]*\[[ \t]*0(?:u64)?[ \t]*\]", masked[m.end():])
                for m in step1_masked
            ):
                all_fns = extract_named_functions(text, masked, r"[A-Za-z_][A-Za-z0-9_]*")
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
        # inside `clone_*`, `*duplicate*` helpers.
        if has_view0 and (rel in PLUGIN_HELPER_FILES or rel.endswith("/world_plugin.blood")):
            helper_fns = extract_named_functions(
                text,
                masked,
                r"(?:clone_[A-Za-z0-9_]*|[A-Za-z0-9_]*duplicate[A-Za-z0-9_]*)",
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
    file_cache: _BloodFileCache | None = None,
) -> dict[str, Any]:
    """Ensure no plugin's per-tick copy path calls snapshot/restore/rebuild_session/json.parse."""
    violations: list[dict[str, Any]] = []
    advisories: list[dict[str, Any]] = []
    checked_plugins: list[str] = []
    cache = file_cache if file_cache is not None else _BloodFileCache(root)

    world_plugin_files = [
        (p, rel)
        for p, rel in cache.blood_files("plugins")
        if rel.count("/") == 3 and rel.endswith("/src/world_plugin.blood")
    ]

    always_fn_pat = r"(?:duplicate|clone_state)"
    strict_extra_pat = r"(?:clone_sim|clone)"

    for path, rel in world_plugin_files:
        plugin_name = path.parent.parent.name
        checked_plugins.append(plugin_name)
        text = cache.read_text(path)
        if (
            "PluginState.snapshot" not in text
            and "PluginState.restore" not in text
            and "rebuild_session" not in text
            and "Value.parse" not in text
            and "json" not in text
        ):
            continue
        masked = cache.masked(path)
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
                            f"helper `{fn['name']}` (share the large parts in `std.Cow` and copy the fields)"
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
# Guard 4: Shared Plugin States
# ---------------------------------------------------------------------------

HANDOVER_RE = re.compile(
    r"\bfn\s+(?:[A-Za-z_][A-Za-z0-9_]*\.)?((?:[A-Za-z0-9_]*without_tables|take_tables|move_tables|hand_tables)[A-Za-z0-9_]*)\s*[<(]"
)
STATE_FIELD_RE = re.compile(r"\b(?:pub\s+)?([A-Za-z_][A-Za-z0-9_]*)\s*:\s*([^\n,]*\.SimState\b[^\n,]*)")
SHARED_STATE_RE = re.compile(r"^Option\s*<\s*std\.Cow\s*<\s*[A-Za-z_][A-Za-z0-9_]*\.SimState\s*>\s*>$")


def guard_shared_plugin_states(
    root: Path,
    file_cache: _BloodFileCache | None = None,
) -> dict[str, Any]:
    """Every set keeps its plugin states shared, and no second way to copy them exists."""
    violations: list[dict[str, Any]] = []
    shared: dict[str, list[str]] = {}
    cache = file_cache if file_cache is not None else _BloodFileCache(root)

    for spec in SHIPPING_PLUGIN_SETS:
        path = root / spec["path"]
        body = None
        if path.is_file():
            masked = cache.masked(path)
            body = extract_struct_body(masked, spec["slots_struct"])
        if body is None:
            violations.append({
                "rule": "pluginset_slots_missing",
                "file": spec["path"],
                "message": f"could not find the struct `{spec['slots_struct']}` in {spec['path']}",
            })
            continue
        shared[spec["name"]] = []
        for m in STATE_FIELD_RE.finditer(body):
            field, kind = m.group(1), m.group(2).strip()
            if SHARED_STATE_RE.match(kind):
                shared[spec["name"]].append(field)
                continue
            violations.append({
                "rule": "plugin_state_not_shared",
                "pluginset": spec["name"],
                "field": field,
                "file": spec["path"],
                "message": (
                    f"{spec['name']} keeps `{field}: {kind}`, which is copied whole in every tick; "
                    f"use `Option<std.Cow<...SimState>>`"
                ),
            })
        if not shared[spec["name"]] and not any(v.get("pluginset") == spec["name"] for v in violations):
            violations.append({
                "rule": "pluginset_slots_missing",
                "file": spec["path"],
                "message": f"`{spec['slots_struct']}` holds no plugin state",
            })

    custom = root / "targets/pe/src/custom_player_text.blood"
    if not custom.is_file() or "Option<std.Cow<@N.SimState>>" not in cache.read_text(custom):
        violations.append({
            "rule": "custom_player_state_not_shared",
            "file": "targets/pe/src/custom_player_text.blood",
            "message": "the text of a custom player must keep its plugin states as `Option<std.Cow<@N.SimState>>`",
        })

    for top in ("packages", "plugins", "targets"):
        for path, rel in cache.blood_files(top):
            parts = rel.split("/")
            if len(parts) != 4 or parts[2] != "src":
                continue
            text = cache.read_text(path)
            if (
                "without_tables" not in text
                and "take_tables" not in text
                and "move_tables" not in text
                and "hand_tables" not in text
            ):
                continue
            masked = cache.masked(path)
            for m in HANDOVER_RE.finditer(masked):
                violations.append({
                    "rule": "table_handover",
                    "file": rel,
                    "line": masked.count("\n", 0, m.start()) + 1,
                    "fn": m.group(1),
                    "message": f"`fn {m.group(1)}` hands tables between copies; keep them in `std.Cow` instead",
                })

    return {
        "guard": "4_shared_plugin_states",
        "ok": len(violations) == 0,
        "violations": violations,
        "notes": [],
        "stats": {"shared_by_pluginset": shared},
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
# Guard 6: Temporary `.view()[...].` Index-Projection Scanner (v13 & v14)
# ---------------------------------------------------------------------------

def guard_temp_view_index_projection(
    root: Path,
    strict_temp_view: bool = False,
    file_cache: _BloodFileCache | None = None,
) -> dict[str, Any]:
    """Catch `<expr>.view()[<idx>].<field>` in hot packages (packages/interface, world, render, plugins)."""
    violations: list[dict[str, Any]] = []
    notes: list[str] = []
    scanned_files = 0
    hits_by_file: Counter[str] = Counter()
    all_hits: list[dict[str, Any]] = []
    cache = file_cache if file_cache is not None else _BloodFileCache(root)

    blood_files: list[tuple[Path, str]] = []
    for sub in HOT_TEMP_VIEW_ROOTS:
        for p, rel in cache.blood_files(sub):
            if p.name.endswith("_tests.blood"):
                continue
            blood_files.append((p, rel))

    for path, rel in blood_files:
        scanned_files += 1
        text = cache.read_text(path)
        if ".view()[" not in text and ".view() [" not in text:
            continue
        masked = cache.masked(path)
        lines = text.splitlines()
        masked_lines = masked.splitlines()
        for idx, mline in enumerate(masked_lines):
            if ".view()" not in mline:
                continue
            line_no = idx + 1
            raw_line = lines[idx].strip() if idx < len(lines) else ""
            for m in TEMP_VIEW_INDEX_PROJ_RE.finditer(mline):
                index_expr = m.group(2)
                member = m.group(3)
                if ".." in index_expr or member in TEMP_VIEW_SCALAR_METHODS:
                    continue
                hits_by_file[rel] += 1
                all_hits.append({
                    "file": rel,
                    "line": line_no,
                    "expr": m.group(0),
                    "member": member,
                    "snippet": raw_line,
                })

    if strict_temp_view:
        for h in all_hits:
            violations.append({
                "rule": "temp_view_index_projection",
                "file": h["file"],
                "line": h["line"],
                "snippet": h["snippet"],
                "message": (
                    f"temporary `.view()[...].{h['member']}` projection `{h['expr']}` risks silently "
                    f"deep-cloning the indexed element; bind `let v: view Vec<T> = ...view()` first"
                ),
            })
    else:
        seen_per_file: Counter[str] = Counter()
        for h in all_hits:
            fp = h["file"]
            seen_per_file[fp] += 1
            cap = LEGACY_TEMP_VIEW_INDEX_BY_FILE.get(fp, 0)
            if seen_per_file[fp] > cap:
                violations.append({
                    "rule": "temp_view_index_projection",
                    "file": fp,
                    "line": h["line"],
                    "snippet": h["snippet"],
                    "message": (
                        f"NEW temporary `.view()[...].{h['member']}` regression `{h['expr']}` "
                        f"(baseline={cap}, got={hits_by_file[fp]}); bind `let v: view Vec<T> = ...view()` "
                        f"first to borrow in place without deep-cloning"
                    ),
                })
        legacy_cap = sum(LEGACY_TEMP_VIEW_INDEX_BY_FILE.values())
        if len(all_hits) < legacy_cap and not violations:
            notes.append(
                f"temp_view_index_projection improved: {len(all_hits)}/{legacy_cap} "
                f"(tighten LEGACY_TEMP_VIEW_INDEX_BY_FILE in scripts/check-perf-guards.py)"
            )

    return {
        "guard": "6_temp_view_index_projection",
        "ok": len(violations) == 0,
        "violations": violations,
        "notes": notes,
        "stats": {
            "scanned_files": scanned_files,
            "total_sites": len(all_hits),
            "cap": 0 if strict_temp_view else sum(LEGACY_TEMP_VIEW_INDEX_BY_FILE.values()),
            "violations": len(violations),
            "strict_temp_view": strict_temp_view,
        },
    }


# ---------------------------------------------------------------------------
# Manifest & Comment Parsing Helpers (Guards 7, 8, 9, 10)
# ---------------------------------------------------------------------------

def _strip_blood_comments_keep_strings(text: str) -> str:
    """Replace `//` and nested `/* ... */` comments with spaces while preserving string literals."""
    n = len(text)
    out: list[str] = []
    pos = 0
    in_str = False
    depth = 0
    str_stack: list[int] = []

    while pos < n:
        if in_str:
            m = _STR_TOK_RE.search(text, pos)
            if not m:
                out.append(text[pos:])
                break
            out.append(text[pos:m.start()])
            tok = m.group(0)
            out.append(tok)
            if tok == '"':
                in_str = False
            elif tok == "${":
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
                out.append('r#"')
                in_str = True
                pos = m.end()
                continue
            end_raw = text.find('"#', m.end())
            if end_raw == -1:
                out.append(text[start:])
                break
            end_pos = end_raw + 2
            out.append(text[start:end_pos])
            pos = end_pos
        elif tok == 'b"':
            if start > 0 and _is_ident_char(text[start - 1]):
                out.append('b"')
                in_str = True
                pos = m.end()
                continue
            i = m.end()
            while i < n:
                ch = text[i]
                if ch == "\\" and i + 1 < n:
                    i += 2
                    continue
                if ch == '"':
                    i += 1
                    break
                i += 1
            out.append(text[start:i])
            pos = i
        elif tok == '"':
            out.append('"')
            in_str = True
            pos = m.end()
        elif tok == "{":
            depth += 1
            out.append("{")
            pos = m.end()
        else:
            if depth > 0:
                depth -= 1
            if str_stack and str_stack[-1] == depth:
                str_stack.pop()
                in_str = True
            out.append("}")
            pos = m.end()

    return "".join(out)


def _parse_package_manifest(text: str) -> tuple[str, list[tuple[str, int]]]:
    """Parse `(package_name, [(dep_name, line_no), ...])` from a Venom `package.blood`."""
    clean = _strip_blood_comments_keep_strings(text)
    pkg_name = ""
    pkg_m = re.search(r"\bPackage\s*\{", clean)
    if pkg_m:
        nm_m = re.search(r'\bname\s*:\s*"([^"]+)"', clean[pkg_m.end():])
        if nm_m:
            pkg_name = nm_m.group(1)

    deps: list[tuple[str, int]] = []
    for dm in re.finditer(r"\bDep\s*\{", clean):
        open_brace = dm.end() - 1
        end = find_matching_brace(clean, open_brace)
        block = clean[open_brace:end]
        nm_m = re.search(r'\bname\s*:\s*"([^"]+)"', block)
        if nm_m:
            line_no = text.count("\n", 0, open_brace + nm_m.start()) + 1
            deps.append((nm_m.group(1), line_no))
    return pkg_name, deps


def _extract_const_str_array(text: str, const_name: str) -> list[tuple[str, int]] | None:
    """Extract `[(item, line_no), ...]` from `const <const_name>: [...] = [ ... ]`."""
    clean = _strip_blood_comments_keep_strings(text)
    m = re.search(
        rf"\bconst\s+{re.escape(const_name)}\b[^=]*=\s*\[",
        clean,
    )
    if not m:
        return None
    open_br = m.end() - 1
    depth = 0
    i = open_br
    n = len(clean)
    while i < n:
        ch = clean[i]
        if ch == "[":
            depth += 1
        elif ch == "]":
            depth -= 1
            if depth <= 0:
                break
        i += 1
    body = clean[open_br + 1:i]
    items: list[tuple[str, int]] = []
    for sm in re.finditer(r'"([^"]+)"', body):
        line_no = text.count("\n", 0, open_br + 1 + sm.start()) + 1
        items.append((sm.group(1), line_no))
    return items


# ---------------------------------------------------------------------------
# Guard 7: Core-to-Plugin Dependency Hygiene (`AGENTS.md` Hard Invariant 1)
# ---------------------------------------------------------------------------

def guard_core_plugin_dependency_hygiene(
    root: Path,
    file_cache: _BloodFileCache | None = None,
) -> dict[str, Any]:
    """Ensure core `packages/*` (excl. `pe-stock`, `pe-verify`) never add deps on `plugins/*`."""
    violations: list[dict[str, Any]] = []
    notes: list[str] = []
    cache = file_cache if file_cache is not None else _BloodFileCache(root)

    plugin_names: dict[str, str] = {}
    for mp, rel in cache.blood_files("plugins"):
        if rel.count("/") == 2 and rel.endswith("/package.blood"):
            pkg_name, _ = _parse_package_manifest(cache.read_text(mp))
            if pkg_name:
                plugin_names[pkg_name] = mp.parent.name

    scanned_pkgs: set[str] = set()
    legacy_seen: set[tuple[str, str]] = set()
    for mp, rel in cache.blood_files("packages"):
        if rel.count("/") != 2 or not rel.endswith("/package.blood"):
            continue
        text = cache.read_text(mp)
        pkg_name, deps = _parse_package_manifest(text)
        if not pkg_name:
            pkg_name = mp.parent.name
        if pkg_name in CORE_PLUGIN_HYGIENE_EXCLUDED or mp.parent.name in CORE_PLUGIN_HYGIENE_EXCLUDED:
            continue
        scanned_pkgs.add(pkg_name)
        for dep_name, line_no in deps:
            if dep_name not in plugin_names:
                continue
            pair = (pkg_name, dep_name)
            if pair in LEGACY_CORE_TO_PLUGIN_DEPS:
                legacy_seen.add(pair)
                continue
            violations.append({
                "rule": "core_depends_on_plugin",
                "file": rel,
                "line": line_no,
                "package": pkg_name,
                "plugin": dep_name,
                "message": (
                    f"core package `{pkg_name}` must not depend on plugin `{dep_name}` "
                    f"(plugins/{plugin_names[dep_name]}); see AGENTS.md Hard Invariant 1 "
                    f"('Core never imports plugins' — communicate via `pe-plugin` traits/services)"
                ),
            })

    # Emit tighten notes whenever a legacy Wave B1 core->plugin dep has been eliminated.
    for core_pkg, dep_name in sorted(LEGACY_CORE_TO_PLUGIN_DEPS):
        if core_pkg in scanned_pkgs and (core_pkg, dep_name) not in legacy_seen:
            notes.append(
                f"legacy core->plugin dep eliminated: ({core_pkg} -> {dep_name}) "
                f"(tighten LEGACY_CORE_TO_PLUGIN_DEPS in scripts/check-perf-guards.py)"
            )

    return {
        "guard": "7_core_plugin_dependency_hygiene",
        "ok": len(violations) == 0,
        "violations": violations,
        "notes": notes,
        "stats": {
            "packages_scanned": len(scanned_pkgs),
            "plugin_packages_known": len(plugin_names),
            "legacy_present": len(legacy_seen),
            "legacy_cap": len(LEGACY_CORE_TO_PLUGIN_DEPS),
            "violations": len(violations),
        },
    }


# ---------------------------------------------------------------------------
# Guard 8: Shipped Player Manifest Purity (`AGENTS.md` Hard Invariant 3)
# ---------------------------------------------------------------------------

def guard_player_manifest_purity(
    root: Path,
    file_cache: _BloodFileCache | None = None,
) -> dict[str, Any]:
    """Forbid `pe.ffi.codecs` and new author/test plugins in shipped player manifests & NEEDS lists."""
    violations: list[dict[str, Any]] = []
    notes: list[str] = []
    cache = file_cache if file_cache is not None else _BloodFileCache(root)

    checked_targets: set[str] = set()
    legacy_seen: set[tuple[str, str]] = set()
    codecs_hits = 0

    def _audit_dep_list(target_id: str, rel: str, items: list[tuple[str, int]]) -> None:
        nonlocal codecs_hits
        checked_targets.add(target_id)
        for dep_name, line_no in items:
            if dep_name == FORBIDDEN_PLAYER_CODECS:
                codecs_hits += 1
                violations.append({
                    "rule": "forbidden_player_codecs",
                    "file": rel,
                    "line": line_no,
                    "target": target_id,
                    "dep": dep_name,
                    "message": (
                        f"author-only `{FORBIDDEN_PLAYER_CODECS}` must NEVER enter shipped player "
                        f"`{target_id}` (see AGENTS.md Hard Invariant 3)"
                    ),
                })
                continue
            if dep_name == "pe.ffi.net-tls" and target_id in ("PLAYER_NEEDS", "WEB_PLAYER_NEEDS"):
                violations.append({
                    "rule": "unconditional_player_net_tls",
                    "file": rel,
                    "line": line_no,
                    "target": target_id,
                    "dep": dep_name,
                    "message": (
                        f"`pe.ffi.net-tls` must NEVER appear in unconditional `{target_id}` "
                        f"(gate it strictly on `pe-network` per AGENTS.md Hard Invariant 3)"
                    ),
                })
                continue
            if dep_name in AUTHOR_ONLY_PLUGINS:
                pair = (target_id, dep_name)
                if pair in LEGACY_PLAYER_AUTHOR_DEPS:
                    legacy_seen.add(pair)
                    continue
                violations.append({
                    "rule": "player_author_plugin_leak",
                    "file": rel,
                    "line": line_no,
                    "target": target_id,
                    "dep": dep_name,
                    "message": (
                        f"author/test plugin `{dep_name}` leaked into shipped player `{target_id}` "
                        f"(see AGENTS.md Hard Invariant 3 — zero author leakage into shipped players)"
                    ),
                })

    for target_id, rel in (
        ("player-desktop", "targets/player-desktop/package.blood"),
        ("player-web", "targets/player-web/package.blood"),
    ):
        mp = root / rel
        if not mp.is_file():
            violations.append({
                "rule": "player_manifest_missing",
                "file": rel,
                "message": f"shipped player manifest `{rel}` not found",
            })
            continue
        _, deps = _parse_package_manifest(cache.read_text(mp))
        _audit_dep_list(target_id, rel, deps)

    # Also audit the root desktop binary wrapper manifest when present (hard ceiling 0).
    bin_rel = "targets/player-desktop-bin/package.blood"
    bin_mp = root / bin_rel
    if bin_mp.is_file():
        _, bin_deps = _parse_package_manifest(cache.read_text(bin_mp))
        _audit_dep_list("player-desktop-bin", bin_rel, bin_deps)

    # Parse `PLAYER_NEEDS` and `WEB_PLAYER_NEEDS` across `targets/pe/src/custom_player*.blood`.
    found_consts: set[str] = set()
    for cp, rel in cache.blood_files("targets/pe/src"):
        if rel.count("/") != 3 or not cp.name.startswith("custom_player") or cp.name.endswith("_tests.blood"):
            continue
        text = cache.read_text(cp)
        for const_name in ("PLAYER_NEEDS", "WEB_PLAYER_NEEDS"):
            if const_name not in text:
                continue
            arr = _extract_const_str_array(text, const_name)
            if arr is not None:
                found_consts.add(const_name)
                _audit_dep_list(const_name, rel, arr)

    for required_const in ("PLAYER_NEEDS", "WEB_PLAYER_NEEDS"):
        if required_const not in found_consts:
            violations.append({
                "rule": "player_needs_const_missing",
                "file": "targets/pe/src/custom_player.blood",
                "message": f"could not locate `{required_const}` in `targets/pe/src/custom_player*.blood`",
            })

    for target_id, dep_name in sorted(LEGACY_PLAYER_AUTHOR_DEPS):
        if target_id in checked_targets and (target_id, dep_name) not in legacy_seen:
            notes.append(
                f"legacy player author dep eliminated: ({target_id} -> {dep_name}) "
                f"(tighten LEGACY_PLAYER_AUTHOR_DEPS in scripts/check-perf-guards.py)"
            )

    return {
        "guard": "8_player_manifest_purity",
        "ok": len(violations) == 0,
        "violations": violations,
        "notes": notes,
        "stats": {
            "manifests_checked": len(checked_targets),
            "codecs_hits": codecs_hits,
            "legacy_author_present": len(legacy_seen),
            "legacy_author_cap": len(LEGACY_PLAYER_AUTHOR_DEPS),
            "violations": len(violations),
        },
    }


# ---------------------------------------------------------------------------
# Guard 9: Custom Player `// #if pe-*` Completeness & Balance
# ---------------------------------------------------------------------------

IFDEF_COMMENT_RE = re.compile(r"^//[ \t]*#(if|endif)[ \t]+(pe-[A-Za-z0-9_-]+)[ \t]*$")
IFDEF_MALFORMED_RE = re.compile(r"^//[ \t]*#(if|endif)\b.*pe-")


def _extract_ifdef_markers(text: str) -> list[tuple[str, str, int, str]]:
    """Return `[(kind, tag, line_no, raw_comment), ...]` for real `// #if/#endif pe-*` comments.

    Ignores string literals (`"..."`, `b"..."`, `r#"..."#`) and block comments (`/* ... */`) so
    unit-test fixtures inside string constants are never mistaken for active source markers.
    """
    n = len(text)
    pos = 0
    in_str = False
    depth = 0
    str_stack: list[int] = []
    markers: list[tuple[str, str, int, str]] = []

    while pos < n:
        if in_str:
            m = _STR_TOK_RE.search(text, pos)
            if not m:
                break
            tok = m.group(0)
            if tok == '"':
                in_str = False
            elif tok == "${":
                str_stack.append(depth)
                depth += 1
                in_str = False
            pos = m.end()
            continue

        m = _OUTER_TOK_RE.search(text, pos)
        if not m:
            break
        tok = m.group(0)
        start = m.start()
        if tok == "//":
            nl = text.find("\n", m.end())
            end_pos = n if nl == -1 else nl
            comment = text[start:end_pos].strip()
            cm = IFDEF_COMMENT_RE.match(comment)
            if cm:
                line_no = text.count("\n", 0, start) + 1
                markers.append((cm.group(1), cm.group(2), line_no, comment))
            elif IFDEF_MALFORMED_RE.match(comment):
                # Ignore documentation/prose comments that mention `#if pe-*` inside backticks/text.
                if re.match(r"^//[ \t]*#(if|endif)[ \t]+pe-", comment):
                    line_no = text.count("\n", 0, start) + 1
                    markers.append(("malformed", comment, line_no, comment))
            pos = end_pos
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
            pos = i
        elif tok == 'r#"':
            if start > 0 and _is_ident_char(text[start - 1]):
                in_str = True
                pos = m.end()
                continue
            end_raw = text.find('"#', m.end())
            pos = n if end_raw == -1 else end_raw + 2
        elif tok == 'b"':
            if start > 0 and _is_ident_char(text[start - 1]):
                in_str = True
                pos = m.end()
                continue
            i = m.end()
            while i < n:
                ch = text[i]
                if ch == "\\" and i + 1 < n:
                    i += 2
                    continue
                if ch == '"':
                    i += 1
                    break
                i += 1
            pos = i
        elif tok == '"':
            in_str = True
            pos = m.end()
        elif tok == "{":
            depth += 1
            pos = m.end()
        else:
            if depth > 0:
                depth -= 1
            if str_stack and str_stack[-1] == depth:
                str_stack.pop()
                in_str = True
            pos = m.end()

    return markers


def _parse_handled_ifdef_tags(
    root: Path,
    file_cache: _BloodFileCache | None = None,
) -> tuple[set[str], set[str], list[dict[str, Any]]]:
    """Return `(runtime_tags, extra_custom_player_tags, errors)` from `custom_runtime`/`custom_player`."""
    errors: list[dict[str, Any]] = []
    runtime_tags: set[str] = set()
    player_tags: set[str] = set()
    cache = file_cache if file_cache is not None else _BloodFileCache(root)

    cr_path = root / "targets/pe/src/custom_runtime.blood"
    if not cr_path.is_file():
        errors.append({
            "rule": "custom_runtime_missing",
            "file": "targets/pe/src/custom_runtime.blood",
            "message": "targets/pe/src/custom_runtime.blood not found",
        })
    else:
        cr_text = cache.read_text(cr_path)
        effects = _extract_const_str_array(cr_text, "OPTIONAL_RUNTIME_EFFECTS")
        if effects is None and re.search(r"\bfn runtime_for_plugins\b", cr_text):
            # The markers of any plugin are followed, so a name is right when such a plugin exists.
            for manifest, rel in cache.blood_files("plugins"):
                if rel.count("/") == 2 and rel.endswith("/package.blood"):
                    named = re.search(r'name:\s*"(pe-[A-Za-z0-9_-]+)"', cache.read_text(manifest))
                    if named:
                        runtime_tags.add(named.group(1))
        elif effects is None:
            errors.append({
                "rule": "optional_runtime_effects_missing",
                "file": "targets/pe/src/custom_runtime.blood",
                "message": "could not parse `OPTIONAL_RUNTIME_EFFECTS` array in custom_runtime.blood",
            })
        else:
            for eff, _ in effects:
                runtime_tags.add(eff if eff.startswith("pe-") else f"pe-{eff}")
        cr_clean = cache.comments_stripped(cr_path)
        # A shared rendering capability can have multiple providers and
        # no package of its own. Check only named production constants.
        runtime_tags.update(re.findall(
            r'\bconst\s+RUNTIME_CAPABILITY_[A-Z0-9_]+\s*:\s*str\s*=\s*"(pe-[A-Za-z0-9_-]+)"',
            cr_clean,
        ))
        for m in re.finditer(r'runtime_without_effect\s*\([^,\n]+,\s*"(pe-[A-Za-z0-9_-]+)"\s*\)', cr_clean):
            runtime_tags.add(m.group(1))

    cp_path = root / "targets/pe/src/custom_player.blood"
    if cp_path.is_file():
        cp_clean = cache.comments_stripped(cp_path)
        for m in re.finditer(r'runtime_without_effect\s*\([^,\n]+,\s*"(pe-[A-Za-z0-9_-]+)"\s*\)', cp_clean):
            player_tags.add(m.group(1))
        for m in re.finditer(r'"//\s*#if\s+(pe-[A-Za-z0-9_-]+)"', cp_clean):
            player_tags.add(m.group(1))

    return runtime_tags, player_tags, errors


def guard_custom_player_ifdef_completeness(
    root: Path,
    file_cache: _BloodFileCache | None = None,
) -> dict[str, Any]:
    """Verify every `// #if pe-*` block in `packages/` & `targets/` is balanced and handled."""
    violations: list[dict[str, Any]] = []
    cache = file_cache if file_cache is not None else _BloodFileCache(root)
    runtime_tags, custom_player_tags, parse_errors = _parse_handled_ifdef_tags(root, file_cache=cache)
    violations.extend(parse_errors)
    all_handled_tags = runtime_tags | custom_player_tags

    scanned_files = 0
    total_blocks = 0
    tags_used: set[str] = set()

    for top in ("packages", "targets"):
        for path, rel in cache.blood_files(top):
            scanned_files += 1
            text = cache.read_text(path)
            if "pe-" not in text or ("#if" not in text and "#endif" not in text):
                continue
            markers = _extract_ifdef_markers(text)
            if not markers:
                continue

            is_player_target = (
                rel.startswith("targets/player-desktop/")
                or rel.startswith("targets/player-web/")
            )
            stack: list[tuple[str, int]] = []
            for kind, tag, line_no, raw in markers:
                if kind == "malformed":
                    violations.append({
                        "rule": "malformed_ifdef_marker",
                        "file": rel,
                        "line": line_no,
                        "snippet": raw,
                        "message": f"malformed `// #if`/`// #endif` marker `{raw}` (expected exact `// #if pe-<name>` or `// #endif pe-<name>`)",
                    })
                    continue
                if kind == "if":
                    stack.append((tag, line_no))
                    tags_used.add(tag)
                    total_blocks += 1
                    if is_player_target and runtime_tags and tag not in runtime_tags:
                        violations.append({
                            "rule": "unhandled_player_ifdef",
                            "file": rel,
                            "line": line_no,
                            "tag": tag,
                            "snippet": raw,
                            "message": (
                                f"`// #if {tag}` in `{rel}` names no plugin that `targets/pe/src/custom_runtime.blood` "
                                f"handles (custom builds will fail to prune it)"
                            ),
                        })
                    elif not is_player_target and all_handled_tags and tag not in all_handled_tags:
                        violations.append({
                            "rule": "unhandled_package_ifdef",
                            "file": rel,
                            "line": line_no,
                            "tag": tag,
                            "snippet": raw,
                            "message": (
                                f"`// #if {tag}` in `{rel}` is not handled by `custom_runtime.blood` or "
                                f"`custom_player.blood`"
                            ),
                        })
                else:  # endif
                    if not stack:
                        violations.append({
                            "rule": "unmatched_endif",
                            "file": rel,
                            "line": line_no,
                            "tag": tag,
                            "snippet": raw,
                            "message": f"stray `// #endif {tag}` without matching opening `// #if {tag}`",
                        })
                    elif stack[-1][0] != tag:
                        open_tag, open_line = stack[-1]
                        violations.append({
                            "rule": "mismatched_endif",
                            "file": rel,
                            "line": line_no,
                            "tag": tag,
                            "expected_tag": open_tag,
                            "snippet": raw,
                            "message": (
                                f"mismatched `// #endif {tag}`: expected `// #endif {open_tag}` "
                                f"(opened at line {open_line})"
                            ),
                        })
                        stack.pop()
                    else:
                        stack.pop()

            for open_tag, open_line in stack:
                violations.append({
                    "rule": "unclosed_ifdef",
                    "file": rel,
                    "line": open_line,
                    "tag": open_tag,
                    "message": f"unclosed `// #if {open_tag}` opened at line {open_line} (missing `// #endif {open_tag}`)",
                })

    return {
        "guard": "9_custom_player_ifdef_completeness",
        "ok": len(violations) == 0,
        "violations": violations,
        "notes": [],
        "stats": {
            "scanned_files": scanned_files,
            "blocks_checked": total_blocks,
            "tags_used": sorted(tags_used),
            "runtime_handled_tags": len(runtime_tags),
            "violations": len(violations),
        },
    }


# ---------------------------------------------------------------------------
# Guard 10: Zero-Cost Dormant Hot-Scan & ObjectRow Value-Copy Guard
# ---------------------------------------------------------------------------

def _mask_inline_test_blocks(masked: str) -> str:
    """Replace inline `test "..." { ... }` blocks in masked source with spaces (keeping newlines)."""
    out = list(masked)
    for m in re.finditer(r'(?:^|\n)[ \t]*test[ \t]+"[^"\n]*"[ \t]*\{', masked):
        open_brace = m.end() - 1
        end = find_matching_brace(masked, open_brace)
        for i in range(m.start(), end):
            if out[i] != "\n":
                out[i] = " "
    return "".join(out)


def _find_loop_spans(body_masked: str) -> list[dict[str, Any]]:
    """Find every `for ... { ... }`, `while ... { ... }`, and `loop { ... }` span in a masked body."""
    loops: list[dict[str, Any]] = []
    n = len(body_masked)
    for m in re.finditer(r"\b(for|while|loop)\b", body_masked):
        kw = m.group(1)
        start = m.start()
        i = m.end()
        # Locate the opening `{` of the loop header (skipping nested parens/brackets).
        pdepth = 0
        bdepth = 0
        open_brace = -1
        while i < n:
            ch = body_masked[i]
            if ch == "(":
                pdepth += 1
            elif ch == ")":
                pdepth = max(0, pdepth - 1)
            elif ch == "[":
                bdepth += 1
            elif ch == "]":
                bdepth = max(0, bdepth - 1)
            elif ch == "{" and pdepth == 0 and bdepth == 0:
                open_brace = i
                break
            elif ch == ";" and pdepth == 0 and bdepth == 0:
                break
            i += 1
        if open_brace == -1:
            continue
        end = find_matching_brace(body_masked, open_brace)
        loops.append({
            "kind": kw,
            "start": start,
            "header": body_masked[start:open_brace],
            "body_open": open_brace,
            "end": end,
            "body": body_masked[open_brace:end],
        })
    return loops


def _has_preindexed_asset_map(fn_body_masked: str, loop_start: int, loop_prefix: str) -> bool:
    """True when `fn_body_masked[:loop_start]` pre-indexes `.assets` into a Map used in `loop_prefix`."""
    prefix = fn_body_masked[:loop_start]
    if ".assets" not in prefix:
        return False
    # Verify an asset-preindexing loop ran before this entity loop.
    pre_loops = _find_loop_spans(prefix)
    has_asset_loop = any(
        ASSET_LOOP_HEADER_RE.search(lp["header"]) or ".assets." in lp["body"]
        for lp in pre_loops
    )
    if not has_asset_loop:
        return False
    # Collect Map/SortedMap variables created in `prefix` that receive `.insert(...)` during pre-indexing.
    map_vars: set[str] = set()
    for mm in re.finditer(
        r"\blet[ \t]+(?:mut[ \t]+)?([A-Za-z_][A-Za-z0-9_]*)[ \t]*(?::[^=\n]+)?=[ \t]*"
        r"(?:std\.Map|pe_codec\.SortedMap|SortedMap)\.new\b",
        prefix,
    ):
        var = mm.group(1)
        if re.search(rf"\b{re.escape(var)}\.insert\s*\(", prefix):
            map_vars.add(var)
    if not map_vars:
        return False
    # Confirm the entity loop actually consults one of those pre-indexed asset maps before parsing!
    return any(re.search(rf"\b{re.escape(var)}\b", loop_prefix) for var in map_vars)


def guard_no_dormant_hot_scans(
    root: Path,
    strict_hot_scans: bool = False,
    file_cache: _BloodFileCache | None = None,
) -> dict[str, Any]:
    """Catch un-pre-indexed `.settings` JSON parses in entity loops and `ObjectRow` loop value copies."""
    violations: list[dict[str, Any]] = []
    notes: list[str] = []
    scanned_files = 0
    json_parse_violations = 0
    obj_row_hits_by_key: Counter[tuple[str, str]] = Counter()
    obj_row_sites: list[dict[str, Any]] = []
    cache = file_cache if file_cache is not None else _BloodFileCache(root)

    blood_files: list[tuple[Path, str]] = []
    for sub in DORMANT_HOT_SCAN_ROOTS:
        for p, rel in cache.blood_files(sub):
            if p.name.endswith("_tests.blood"):
                continue
            blood_files.append((p, rel))

    for path, rel in blood_files:
        scanned_files += 1
        text = cache.read_text(path)
        has_parse = "Value.parse" in text and ".settings" in text
        has_inst = "lists.instances[" in text or "lists.instances [" in text
        if not has_parse and not has_inst:
            continue

        masked = _mask_inline_test_blocks(cache.masked(path))
        lines = text.splitlines()
        fns = extract_named_functions(text, masked, r"[A-Za-z_][A-Za-z0-9_]*")

        seen_parse_lines: set[int] = set()
        seen_row_lines: set[int] = set()

        for fn in fns:
            body_m = fn["body_masked"]
            fn_has_parse = "Value.parse" in body_m and ".settings" in body_m
            fn_has_inst = "lists.instances" in body_m
            if not fn_has_parse and not fn_has_inst:
                continue
            loops = _find_loop_spans(body_m)
            if not loops:
                continue

            # 10(a): `Value.parse(...settings)` inside entity/actor/instance loop without pre-indexing
            if fn_has_parse:
                for lp in loops:
                    if lp["kind"] == "loop":
                        continue
                    hdr = lp["header"]
                    if not ENTITY_LOOP_HEADER_RE.search(hdr) or ASSET_LOOP_HEADER_RE.search(hdr):
                        continue
                    # Direct `Value.parse(<expr>.settings)`
                    for pm in VALUE_PARSE_SETTINGS_RE.finditer(lp["body"]):
                        abs_pos = fn["body_open"] + lp["body_open"] + pm.start()
                        line_no = text.count("\n", 0, abs_pos) + 1
                        if line_no in seen_parse_lines:
                            continue
                        loop_prefix = lp["body"][:pm.start()]
                        if _has_preindexed_asset_map(body_m, lp["start"], loop_prefix):
                            continue
                        seen_parse_lines.add(line_no)
                        json_parse_violations += 1
                        raw_line = lines[line_no - 1].strip() if line_no <= len(lines) else ""
                        violations.append({
                            "rule": "dormant_entity_loop_json_parse",
                            "file": rel,
                            "line": line_no,
                            "fn": fn["name"],
                            "snippet": raw_line,
                            "message": (
                                f"`Value.parse({pm.group(1).strip()})` called inside entity/actor/instance "
                                f"loop in `{fn['name']}` without pre-indexing `project.assets` in O(M_assets) "
                                f"first (see AGENTS.md Section 3 Rule 2)"
                            ),
                        })
                    # Indirect `let s = <expr>.settings` then `Value.parse(s)` inside the same loop
                    for sm in re.finditer(
                        r"\blet[ \t]+(?:mut[ \t]+)?([A-Za-z_][A-Za-z0-9_]*)[ \t]*(?::[^=\n]+)?="
                        r"[ \t]*[^;=\n]*\.settings\b",
                        lp["body"],
                    ):
                        svar = sm.group(1)
                        tail = lp["body"][sm.end():]
                        for pm in re.finditer(
                            rf"\b(?:std\.json\.)?Value\.parse[ \t]*\([ \t]*{re.escape(svar)}[ \t]*\)",
                            tail,
                        ):
                            abs_pos = fn["body_open"] + lp["body_open"] + sm.end() + pm.start()
                            line_no = text.count("\n", 0, abs_pos) + 1
                            if line_no in seen_parse_lines:
                                continue
                            loop_prefix = lp["body"][:sm.end() + pm.start()]
                            if _has_preindexed_asset_map(body_m, lp["start"], loop_prefix):
                                continue
                            seen_parse_lines.add(line_no)
                            json_parse_violations += 1
                            raw_line = lines[line_no - 1].strip() if line_no <= len(lines) else ""
                            violations.append({
                                "rule": "dormant_entity_loop_json_parse",
                                "file": rel,
                                "line": line_no,
                                "fn": fn["name"],
                                "snippet": raw_line,
                                "message": (
                                    f"`Value.parse({svar})` parses `.settings` inside entity/actor/instance "
                                    f"loop in `{fn['name']}` without pre-indexing `project.assets` in O(M_assets) "
                                    f"first (see AGENTS.md Section 3 Rule 2)"
                                ),
                            })

            # 10(b): By-value `ObjectRow` copy (`let <id> = ...lists.instances[...]` without `: view`) in loops
            if fn_has_inst:
                for lp in loops:
                    for rm in OBJECT_ROW_LOOP_COPY_RE.finditer(lp["body"]):
                        lhs = rm.group(1)
                        annot = (rm.group(2) or "").strip()
                        rhs = rm.group(3).strip()
                        if annot.startswith("view "):
                            continue
                        if ".." in rhs:
                            continue
                        abs_pos = fn["body_open"] + lp["body_open"] + rm.start()
                        line_no = text.count("\n", 0, abs_pos) + 1
                        if line_no in seen_row_lines:
                            continue
                        seen_row_lines.add(line_no)
                        raw_line = lines[line_no - 1].strip() if line_no <= len(lines) else ""
                        key = (rel, fn["name"])
                        obj_row_hits_by_key[key] += 1
                        obj_row_sites.append({
                            "file": rel,
                            "line": line_no,
                            "fn": fn["name"],
                            "lhs": lhs,
                            "rhs": rhs,
                            "snippet": raw_line,
                        })

    if strict_hot_scans:
        for s in obj_row_sites:
            violations.append({
                "rule": "object_row_loop_value_copy",
                "file": s["file"],
                "line": s["line"],
                "fn": s["fn"],
                "snippet": s["snippet"],
                "message": (
                    f"by-value 192 B `ObjectRow` copy `let {s['lhs']} = {s['rhs']}` inside loop in "
                    f"`{s['fn']}`; borrow with `let {s['lhs']}: view ObjectRow = {s['rhs']}` "
                    f"(AGENTS.md Section 3 Rule 4)"
                ),
            })
    else:
        seen_per_key: Counter[tuple[str, str]] = Counter()
        for s in obj_row_sites:
            key = (s["file"], s["fn"])
            seen_per_key[key] += 1
            cap = LEGACY_OBJECT_ROW_LOOP_COPIES.get(key, 0)
            if seen_per_key[key] > cap:
                violations.append({
                    "rule": "object_row_loop_value_copy",
                    "file": s["file"],
                    "line": s["line"],
                    "fn": s["fn"],
                    "snippet": s["snippet"],
                    "message": (
                        f"NEW by-value 192 B `ObjectRow` copy `let {s['lhs']} = {s['rhs']}` inside loop "
                        f"in `{s['fn']}` (baseline={cap}, got={obj_row_hits_by_key[key]}); borrow with "
                        f"`let {s['lhs']}: view ObjectRow = {s['rhs']}` (AGENTS.md Section 3 Rule 4)"
                    ),
                })
        legacy_cap = sum(LEGACY_OBJECT_ROW_LOOP_COPIES.values())
        real_repo_has_legacy_files = all((root / f).is_file() for f, _ in LEGACY_OBJECT_ROW_LOOP_COPIES)
        if real_repo_has_legacy_files and len(obj_row_sites) < legacy_cap and not violations:
            notes.append(
                f"object_row_loop_copy improved: {len(obj_row_sites)}/{legacy_cap} "
                f"(tighten LEGACY_OBJECT_ROW_LOOP_COPIES in scripts/check-perf-guards.py)"
            )

    return {
        "guard": "10_no_dormant_hot_scans",
        "ok": len(violations) == 0,
        "violations": violations,
        "notes": notes,
        "stats": {
            "scanned_files": scanned_files,
            "json_parse_violations": json_parse_violations,
            "object_row_loop_copies": len(obj_row_sites),
            "object_row_loop_copies_cap": 0 if strict_hot_scans else sum(LEGACY_OBJECT_ROW_LOOP_COPIES.values()),
            "violations": len(violations),
        },
    }


# ---------------------------------------------------------------------------
# Guard 11: Folders of Tests
# ---------------------------------------------------------------------------

# `let dir = "/tmp/..."`, `const DIR: str = "/tmp/..."`, `let (a, b) = ("/tmp/...", ...)` and `Fs.write("/tmp/...", ...)`
FIXED_TEST_PLACE = re.compile(r'(?:\b(?:let|const)\b[^="]*=\s*\(?|\bFs\.\w+\()b?"(?:/private)?/tmp/')


def guard_test_folders(
    root: Path,
    file_cache: _BloodFileCache | None = None,
) -> dict[str, Any]:
    """Tests write into folders of `test_folder`, not into fixed ones that other runs share."""
    violations: list[dict[str, Any]] = []
    scanned = 0
    cache = file_cache if file_cache is not None else _BloodFileCache(root)
    for top in SCAN_ROOTS:
        for path, rel in cache.blood_files(top, skip_target_dir=True):
            whole = in_test = path.name.endswith("_tests.blood")
            scanned += 1
            text = cache.read_text(path)
            if "/tmp/" not in text and (whole or "test_folder.fresh(" not in text):
                continue
            for number, line in enumerate(text.splitlines(), 1):
                if not whole:
                    in_test = line.startswith('test "') or in_test and line != "}"
                if in_test and not line.lstrip().startswith("//") and FIXED_TEST_PLACE.search(line):
                    violations.append({
                        "rule": "fixed_test_folder",
                        "file": rel,
                        "line": number,
                        "message": 'another run of the tests uses this place too: take `test_folder.fresh("<name>")`',
                        "snippet": line.strip()[:160],
                    })
                if not whole and "test_folder.fresh(" in line and not line.lstrip().startswith("//"):
                    violations.append({
                        "rule": "test_folder_outside_tests",
                        "file": rel,
                        "line": number,
                        "message": "a custom build has no `test_folder`: move this test into a `*_tests.blood` file",
                        "snippet": line.strip()[:160],
                    })
    return {
        "guard": "11_test_folders",
        "ok": len(violations) == 0,
        "violations": violations,
        "notes": [],
        "stats": {"scanned_files": scanned, "violations": len(violations)},
    }


# ---------------------------------------------------------------------------
# Guard 12: Turns at the Graphics Card
# ---------------------------------------------------------------------------

# What gives a test the card: the interface to the driver, or a real player as a child process
CARD_IN_TEST = re.compile(r"\bWgpuRaw\b|\bdiscover_native_player_bin\(")
CARD_TURN = re.compile(r"\bcard_turn\.(?:Shared|Alone)\b")
TEXT_OR_COMMENT = re.compile(r'""".*?"""|^[ \t]*//[^\n]*', re.DOTALL | re.MULTILINE)


def guard_card_turns(
    root: Path,
    file_cache: _BloodFileCache | None = None,
) -> dict[str, Any]:
    """Tests that draw wait for their turn, so that those which measure time can have the card alone."""
    violations: list[dict[str, Any]] = []
    tests = 0
    cache = file_cache if file_cache is not None else _BloodFileCache(root)
    for top in SCAN_ROOTS:
        for path, rel in cache.blood_files(top, skip_target_dir=True):
            raw_text = cache.read_text(path)
            if "WgpuRaw" not in raw_text and "discover_native_player_bin(" not in raw_text:
                continue
            if '\ntest "' not in raw_text and not raw_text.startswith('test "'):
                continue
            whole = path.name.endswith("_tests.blood")
            # Shaders and comments keep their line breaks and lose the rest.
            text = TEXT_OR_COMMENT.sub(lambda m: "\n" * m[0].count("\n"), raw_text)
            for test in re.finditer(r'^test "([^\n]*)" \{$.*?^\}$', text, re.DOTALL | re.MULTILINE):
                if not CARD_IN_TEST.search(test[0]):
                    continue
                tests += 1
                if whole and CARD_TURN.search(test[0]):
                    continue
                violations.append({
                    "rule": "card_without_turn" if whole else "card_outside_tests",
                    "file": rel,
                    "line": text.count("\n", 0, test.start()) + 1,
                    "message": (
                        "this test draws beside those that measure time: provide `card_turn.Shared`, or `card_turn.Alone` if it measures too"
                        if whole else
                        "a custom build has no `card_turn`: move this test into a `*_tests.blood` file"
                    ),
                    "snippet": test[1][:160],
                })
    return {
        "guard": "12_card_turns",
        "ok": len(violations) == 0,
        "violations": violations,
        "notes": [],
        "stats": {"tests_with_card": tests, "violations": len(violations)},
    }


# ---------------------------------------------------------------------------
# Guard 13: Non-Regression 800-LOC File-Size Ratchet
# ---------------------------------------------------------------------------

MAX_FILE_LOC = 800
GENERATED_BLOOD_SUFFIXES: tuple[str, ...] = ("_files.blood", "_texts.blood")
GENERATED_BLOOD_NAMES: frozenset[str] = frozenset({"shaders_text.blood", "guide_text.blood"})

# Frozen per-file LOC ceilings for pre-existing >800-LOC non-test `.blood` files.
# Every unlisted file (including ALL newly created files and all split monoliths) has a
# hard ceiling of 800 LOC. Shrinking a legacy file is always allowed and emits
# a tighten note; growing a legacy file by even 1 line or adding any new >800-LOC
# file fails immediately.
LEGACY_MAX_FILE_LOC: dict[str, int] = {
    "packages/art-cook/src/clustered_cook.blood": 3596,
    "packages/art-cook/src/pack_scene.blood": 807,
    "packages/art-cook/src/scene_cook.blood": 1484,
    "packages/art-cook/src/visual_cook.blood": 2119,
    "packages/art/src/clustered.blood": 968,
    "packages/art/src/etc2.blood": 868,
    "packages/art/src/foundation.blood": 851,
    "packages/art/src/jpeg.blood": 2577,
    "packages/art/src/landscape.blood": 1300,
    "packages/art/src/material_tiled.blood": 1031,
    "packages/art/src/mesh_optimizer.blood": 1379,
    "packages/art/src/scene.blood": 931,
    "packages/art/src/shapes.blood": 1057,
    "packages/art/src/trace_shapes.blood": 863,
    "packages/art/src/visual_pack.blood": 1387,
    "packages/art/src/visual_types.blood": 845,
    "packages/engine/src/clip.blood": 1190,
    "packages/engine/src/command_catalog.blood": 814,
    "packages/engine/src/diagnostics.blood": 2918,
    "packages/engine/src/edit_ops.blood": 2265,
    "packages/engine/src/export_cook.blood": 4739,
    "packages/engine/src/export_desktop.blood": 2690,
    "packages/engine/src/game_checks.blood": 865,
    "packages/engine/src/jobs.blood": 967,
    "packages/engine/src/kits.blood": 1004,
    "packages/engine/src/level_reads.blood": 1178,
    "packages/engine/src/live.blood": 980,
    "packages/engine/src/live_draft.blood": 1028,
    "packages/engine/src/material_rules.blood": 886,
    "packages/engine/src/materials.blood": 1046,
    "packages/engine/src/mcp.blood": 825,
    "packages/engine/src/ofpa.blood": 3562,
    "packages/engine/src/ops.blood": 1353,
    "packages/engine/src/pack.blood": 3707,
    "packages/engine/src/plugin.blood": 1206,
    "packages/engine/src/plugin_config_checks.blood": 1478,
    "packages/engine/src/plugin_contracts.blood": 1590,
    "packages/engine/src/preview.blood": 4801,
    "packages/engine/src/project.blood": 1761,
    "packages/engine/src/registry.blood": 1180,
    "packages/engine/src/run_profile.blood": 859,
    "packages/engine/src/run_reads.blood": 1047,
    "packages/engine/src/run_sweep.blood": 1555,
    "packages/engine/src/runner.blood": 4164,
    "packages/engine/src/service.blood": 7498,
    "packages/engine/src/sqlite_store.blood": 1704,
    "packages/engine/src/store.blood": 1777,
    "packages/engine/src/world_reads.blood": 1184,
    "packages/interface/src/css.blood": 1291,
    "packages/interface/src/draw.blood": 1786,
    "packages/interface/src/image_decode.blood": 1010,
    "packages/interface/src/input.blood": 1867,
    "packages/interface/src/layout.blood": 2569,
    "packages/interface/src/lib.blood": 1392,
    "packages/interface/src/localization.blood": 2077,
    "packages/interface/src/pick.blood": 2170,
    "packages/interface/src/screen_reader.blood": 1150,
    "packages/interface/src/text.blood": 917,
    "packages/interface/src/text_opentype.blood": 2225,
    "packages/interface/src/text_outline.blood": 1796,
    "packages/interface/src/tree.blood": 2326,
    "packages/pe-gpu-abi/src/device.blood": 1398,
    "packages/pe-gpu-abi/src/programs.blood": 1733,
    "packages/pe-kits/src/actions.blood": 3754,
    "packages/pe-kits/src/dialogue.blood": 1687,
    "packages/pe-kits/src/inventory.blood": 1120,
    "packages/pe-kits/src/kit_registry.blood": 875,
    "packages/pe-kits/src/quest.blood": 1235,
    "packages/pe-kits/src/saves.blood": 1237,
    "packages/pe-math/src/earcut.blood": 810,
    "packages/pe-menu/src/runtime.blood": 3328,
    "packages/pe-play/src/wishes.blood": 885,
    "packages/pe-plugin/src/render_extensions.blood": 1117,
    "packages/pe-script/src/dev_discover.blood": 1636,
    "packages/pe-script/src/dev_link.blood": 1573,
    "packages/pe-script/src/game_scripts.blood": 3395,
    "packages/pe-script/src/sdk_invoke.blood": 1100,
    "packages/pe-stage/src/presentation.blood": 871,
    "packages/pe-stage/src/running.blood": 1009,
    "packages/pe-stock/src/plugins.blood": 896,
    "packages/pe-verify/src/mbt_cinema_render_pkg_daemon.blood": 1051,
    "packages/pe-verify/src/mbt_store.blood": 922,
    "packages/pe-verify/src/plugin_gauntlet.blood": 1324,
    "packages/pe-walk/src/bake.blood": 1261,
    "packages/pe-walk/src/drive.blood": 2009,
    "packages/pe-walk/src/graph.blood": 941,
    "packages/pe-walk/src/repair.blood": 1026,
    "packages/pe-walk/src/schema.blood": 1288,
    "packages/pe-walk/src/search.blood": 2159,
    "packages/pe-walk/src/tiles.blood": 1786,
    "packages/pe-walk/src/world_adapter.blood": 2561,
    "packages/recipe/src/document.blood": 905,
    "packages/recipe/src/stock.blood": 1042,
    "packages/render/src/actor_light.blood": 987,
    "packages/render/src/cascades.blood": 914,
    "packages/render/src/cloud_text.blood": 1125,
    "packages/render/src/cut.blood": 1421,
    "packages/render/src/debug_draw.blood": 1043,
    "packages/render/src/decal_rows.blood": 1070,
    "packages/render/src/developed.blood": 824,
    "packages/render/src/diagnostics_gpu.blood": 1879,
    "packages/render/src/extensions.blood": 1773,
    "packages/render/src/far_field.blood": 4449,
    "packages/render/src/frame_graph.blood": 1364,
    "packages/render/src/game_material_programs.blood": 942,
    "packages/render/src/hair.blood": 1020,
    "packages/render/src/hdr10_display.blood": 2170,
    "packages/render/src/instance_pieces.blood": 2860,
    "packages/render/src/lamp_cells.blood": 878,
    "packages/render/src/lamp_plan.blood": 1922,
    "packages/render/src/model_visibility.blood": 866,
    "packages/render/src/page_pool.blood": 861,
    "packages/render/src/painter.blood": 2814,
    "packages/render/src/painter_extras.blood": 2909,
    "packages/render/src/particle_flights.blood": 958,
    "packages/render/src/piece_poses.blood": 1292,
    "packages/render/src/post_process.blood": 1075,
    "packages/render/src/probes.blood": 1212,
    "packages/render/src/pso_cache.blood": 1579,
    "packages/render/src/quality_tier.blood": 1328,
    "packages/render/src/rdg_aliasing.blood": 2210,
    "packages/render/src/sky_picture.blood": 984,
    "packages/render/src/substrate_dag.blood": 2497,
    "packages/render/src/sun_shadow.blood": 854,
    "packages/render/src/surfaces.blood": 859,
    "packages/render/src/texture_store.blood": 886,
    "packages/render/src/virtual_tiles.blood": 1291,
    "packages/render/src/vis_material_bin.blood": 4851,
    "packages/render/src/visbuffer.blood": 1650,
    "packages/render/src/visual_placed.blood": 1690,
    "packages/sound/src/ambisonics.blood": 1571,
    "packages/sound/src/bank_acoustics.blood": 1612,
    "packages/sound/src/bank_codec.blood": 1281,
    "packages/sound/src/bank_convolve.blood": 987,
    "packages/sound/src/bank_dsp.blood": 2885,
    "packages/sound/src/bank_mix.blood": 2668,
    "packages/sound/src/conductor.blood": 1674,
    "packages/sound/src/granular.blood": 881,
    "packages/sound/src/graph_dsp.blood": 1790,
    "packages/sound/src/mixer.blood": 1019,
    "packages/sound/src/stream.blood": 1143,
    "packages/unwrap/src/bend.blood": 1033,
    "packages/unwrap/src/grow.blood": 1063,
    "packages/world/src/actor_changes.blood": 835,
    "packages/world/src/animation.blood": 1163,
    "packages/world/src/arcade.blood": 5178,
    "packages/world/src/archetype_ecs.blood": 2343,
    "packages/world/src/audio_orders.blood": 981,
    "packages/world/src/controls.blood": 1283,
    "packages/world/src/data_tables.blood": 2739,
    "packages/world/src/emitter_births.blood": 1081,
    "packages/world/src/emitter_book.blood": 941,
    "packages/world/src/enhanced_input.blood": 2355,
    "packages/world/src/game_material_shader.blood": 825,
    "packages/world/src/levels.blood": 1538,
    "packages/world/src/locomotion.blood": 3148,
    "packages/world/src/locomotion_modes.blood": 2322,
    "packages/world/src/physics/animated.blood": 1344,
    "packages/world/src/physics/ccd.blood": 2163,
    "packages/world/src/physics/checkpoint.blood": 840,
    "packages/world/src/physics/contact_solver.blood": 1391,
    "packages/world/src/physics/fields.blood": 1869,
    "packages/world/src/physics/geometry.blood": 1418,
    "packages/world/src/physics/groups.blood": 1033,
    "packages/world/src/physics/hull_contacts.blood": 877,
    "packages/world/src/physics/hulls.blood": 932,
    "packages/world/src/physics/joint_solver.blood": 2424,
    "packages/world/src/physics/mesh.blood": 973,
    "packages/world/src/physics/query.blood": 1530,
    "packages/world/src/physics/ragdoll.blood": 1319,
    "packages/world/src/physics/softbody.blood": 2631,
    "packages/world/src/physics/solver.blood": 4802,
    "packages/world/src/physics/support.blood": 1097,
    "packages/world/src/physics/types.blood": 2489,
    "packages/world/src/physics/wide.blood": 2862,
    "packages/world/src/poses.blood": 959,
    "packages/world/src/recording_text.blood": 805,
    "packages/world/src/run.blood": 2066,
    "packages/world/src/scene_pull.blood": 1319,
    "packages/world/src/schema.blood": 1112,
    "packages/world/src/script_commit.blood": 1238,
    "packages/world/src/script_program.blood": 1495,
    "packages/world/src/script_run.blood": 1290,
    "packages/world/src/venom_script_module.blood": 4411,
    "packages/world/src/world_audio.blood": 1160,
    "packages/world/src/world_env.blood": 1017,
    "packages/world/src/world_scene.blood": 1508,
    "packages/world/src/world_tick_subsystems.blood": 1666,
    "packages/world/src/world_visual.blood": 1027,
    "plugins/atmosphere/src/author.blood": 1836,
    "plugins/atmosphere/src/edit.blood": 1371,
    "plugins/atmosphere/src/hillaire.blood": 2597,
    "plugins/atmosphere/src/render.blood": 1809,
    "plugins/atmosphere/src/schema.blood": 1866,
    "plugins/atmosphere/src/sim.blood": 846,
    "plugins/atmosphere/src/sky.blood": 1139,
    "plugins/atmosphere/src/storm_text.blood": 1689,
    "plugins/atmosphere/src/weather_surface.blood": 1734,
    "plugins/audio/src/acoustics.blood": 1909,
    "plugins/audio/src/arrange.blood": 1014,
    "plugins/audio/src/author.blood": 819,
    "plugins/audio/src/dsp.blood": 846,
    "plugins/audio/src/grid_loop.blood": 840,
    "plugins/audio/src/metasound.blood": 3478,
    "plugins/audio/src/mixer.blood": 900,
    "plugins/audio/src/modulation.blood": 1622,
    "plugins/audio/src/ray_acoustics.blood": 2424,
    "plugins/audio/src/recipe.blood": 1247,
    "plugins/audio/src/schema.blood": 1849,
    "plugins/audio/src/sim.blood": 2872,
    "plugins/audio/src/sofa_hrtf.blood": 3687,
    "plugins/audio/src/soundscape.blood": 960,
    "plugins/audio/src/synesthesia.blood": 1686,
    "plugins/audio/src/synth.blood": 1072,
    "plugins/audio/src/util.blood": 1609,
    "plugins/character-animation/src/bindings.blood": 964,
    "plugins/character-animation/src/body.blood": 1115,
    "plugins/character-animation/src/chooser_retarget.blood": 1123,
    "plugins/character-animation/src/component_json.blood": 1294,
    "plugins/character-animation/src/control_rig.blood": 2198,
    "plugins/character-animation/src/cook.blood": 1705,
    "plugins/character-animation/src/facial_dq.blood": 812,
    "plugins/character-animation/src/matcher.blood": 1351,
    "plugins/character-animation/src/math.blood": 1376,
    "plugins/character-animation/src/ml_deformer.blood": 1060,
    "plugins/character-animation/src/motion.blood": 846,
    "plugins/character-animation/src/motion_warping.blood": 1333,
    "plugins/character-animation/src/pose_search_kdtree.blood": 1295,
    "plugins/character-animation/src/pose_warping.blood": 1713,
    "plugins/character-animation/src/rig_logic.blood": 1212,
    "plugins/character-animation/src/schema.blood": 2229,
    "plugins/character-animation/src/schema_extra.blood": 804,
    "plugins/character-animation/src/sim.blood": 3446,
    "plugins/character-animation/src/ue6_runtime.blood": 3026,
    "plugins/character-animation/src/world_plugin.blood": 890,
    "plugins/cinema/src/anim_mixer.blood": 1402,
    "plugins/cinema/src/audio_mix.blood": 1629,
    "plugins/cinema/src/camera_rig.blood": 2295,
    "plugins/cinema/src/clearance.blood": 1518,
    "plugins/cinema/src/codecs.blood": 1132,
    "plugins/cinema/src/director.blood": 2758,
    "plugins/cinema/src/gameplay_cameras.blood": 2800,
    "plugins/cinema/src/inspection.blood": 1018,
    "plugins/cinema/src/livelink.blood": 1820,
    "plugins/cinema/src/media_export.blood": 3059,
    "plugins/cinema/src/render_graph.blood": 1796,
    "plugins/cinema/src/schema.blood": 2394,
    "plugins/cinema/src/sim.blood": 1413,
    "plugins/cinema/src/smpte_timecode.blood": 1167,
    "plugins/cinema/src/take_recorder.blood": 2223,
    "plugins/cinema/src/timeline.blood": 1563,
    "plugins/cinema/src/vp_protocols.blood": 2522,
    "plugins/cloth/src/author.blood": 2791,
    "plugins/cloth/src/controls.blood": 805,
    "plugins/cloth/src/hair_ties.blood": 1408,
    "plugins/cloth/src/indexed.blood": 980,
    "plugins/cloth/src/render.blood": 822,
    "plugins/cloth/src/schema.blood": 2582,
    "plugins/cloth/src/shader_text.blood": 2812,
    "plugins/cloth/src/sim.blood": 1490,
    "plugins/cloth/src/surface.blood": 912,
    "plugins/cloth/src/xpbd.blood": 3431,
    "plugins/cloth/src/xpbd_surroundings.blood": 979,
    "plugins/crowds/src/author.blood": 1670,
    "plugins/crowds/src/math.blood": 844,
    "plugins/crowds/src/orca.blood": 1692,
    "plugins/crowds/src/plan.blood": 2088,
    "plugins/crowds/src/schema.blood": 1538,
    "plugins/crowds/src/sim.blood": 2345,
    "plugins/crowds/src/steer.blood": 2301,
    "plugins/crowds/src/world_plugin.blood": 1368,
    "plugins/crowds/src/zones.blood": 1172,
    "plugins/deformer/src/corrective.blood": 931,
    "plugins/deformer/src/lib.blood": 1045,
    "plugins/destruction/src/cook.blood": 1358,
    "plugins/destruction/src/cook_solid.blood": 990,
    "plugins/destruction/src/damage.blood": 1717,
    "plugins/destruction/src/debris.blood": 849,
    "plugins/destruction/src/gpu_debris.blood": 2122,
    "plugins/destruction/src/graph.blood": 1249,
    "plugins/destruction/src/runtime_slice.blood": 2059,
    "plugins/destruction/src/schema.blood": 1675,
    "plugins/destruction/src/sim.blood": 1968,
    "plugins/destruction/src/wreck_cache.blood": 1768,
    "plugins/destruction/src/wreck_fall.blood": 4006,
    "plugins/destruction/src/wreck_table.blood": 1401,
    "plugins/fluid-studio/src/author.blood": 3028,
    "plugins/fluid-studio/src/film.blood": 978,
    "plugins/fluid-studio/src/ground.blood": 903,
    "plugins/fluid-studio/src/heterogeneous_gpu.blood": 1637,
    "plugins/fluid-studio/src/mesh.blood": 1026,
    "plugins/fluid-studio/src/multigrid.blood": 845,
    "plugins/fluid-studio/src/order_codec.blood": 1109,
    "plugins/fluid-studio/src/painter.blood": 2150,
    "plugins/fluid-studio/src/recipe_eval.blood": 2375,
    "plugins/fluid-studio/src/solver.blood": 2875,
    "plugins/fluid-studio/src/sparse_volume.blood": 2160,
    "plugins/fluids/src/author.blood": 1907,
    "plugins/fluids/src/edit.blood": 980,
    "plugins/fluids/src/heterogeneous_volume.blood": 1753,
    "plugins/fluids/src/render.blood": 2304,
    "plugins/fluids/src/schema.blood": 2604,
    "plugins/fluids/src/sim.blood": 1843,
    "plugins/fluids/src/solve.blood": 1316,
    "plugins/fluids/src/transport.blood": 1469,
    "plugins/hair/src/hair_groom.blood": 3494,
    "plugins/hair/src/stage_bridge.blood": 1124,
    "plugins/importers/src/alembic.blood": 1893,
    "plugins/importers/src/audio_mp3.blood": 990,
    "plugins/importers/src/audio_vorbis.blood": 1181,
    "plugins/importers/src/author.blood": 2092,
    "plugins/importers/src/basisu.blood": 1308,
    "plugins/importers/src/cook.blood": 1332,
    "plugins/importers/src/draco.blood": 2377,
    "plugins/importers/src/fbx.blood": 1961,
    "plugins/importers/src/gltf.blood": 2233,
    "plugins/importers/src/hair_import.blood": 875,
    "plugins/importers/src/locomotion.blood": 3332,
    "plugins/importers/src/mesh_formats.blood": 1839,
    "plugins/importers/src/model_maps.blood": 1823,
    "plugins/importers/src/model_ops.blood": 4214,
    "plugins/importers/src/pose_eval.blood": 1099,
    "plugins/importers/src/rigging.blood": 1587,
    "plugins/importers/src/scene_ir.blood": 1970,
    "plugins/importers/src/usd.blood": 3034,
    "plugins/importers/src/validate.blood": 882,
    "plugins/importers/src/zstd.blood": 1128,
    "plugins/insights/src/insights_ui.blood": 931,
    "plugins/light-baker/src/bake.blood": 2266,
    "plugins/light-baker/src/finish.blood": 913,
    "plugins/light-baker/src/gpu_chunk.blood": 1194,
    "plugins/light-baker/src/light.blood": 996,
    "plugins/light-baker/src/radiance.blood": 1446,
    "plugins/light-baker/src/room.blood": 1065,
    "plugins/modeler/src/dynamic_mesh.blood": 3150,
    "plugins/modeler/src/levels_collapse.blood": 1398,
    "plugins/modeler/src/live_hand.blood": 1346,
    "plugins/modeler/src/place.blood": 823,
    "plugins/modeler/src/stock_source.blood": 1272,
    "plugins/modeler/src/textures.blood": 1003,
    "plugins/nanite-ext/src/nanite_assemblies.blood": 2034,
    "plugins/nanite-ext/src/nanite_tessellation.blood": 1401,
    "plugins/nanite-ext/src/provider.blood": 1368,
    "plugins/navigation/src/author.blood": 1905,
    "plugins/navigation/src/sim.blood": 1150,
    "plugins/network/src/author_commands.blood": 2526,
    "plugins/network/src/framing.blood": 864,
    "plugins/network/src/http_rfc6455.blood": 917,
    "plugins/network/src/matchmaking.blood": 1487,
    "plugins/network/src/mesh_runtime.blood": 1441,
    "plugins/network/src/online_identity.blood": 1859,
    "plugins/network/src/online_services.blood": 3460,
    "plugins/network/src/predict.blood": 1386,
    "plugins/network/src/relevancy.blood": 1521,
    "plugins/network/src/rewind.blood": 1204,
    "plugins/network/src/schema.blood": 1403,
    "plugins/network/src/simulation.blood": 2146,
    "plugins/network/src/ws_host.blood": 3030,
    "plugins/npc/src/author.blood": 1445,
    "plugins/npc/src/claims.blood": 901,
    "plugins/npc/src/facts.blood": 913,
    "plugins/npc/src/perception.blood": 1298,
    "plugins/npc/src/policy.blood": 1803,
    "plugins/npc/src/schema.blood": 1226,
    "plugins/npc/src/smart_objects.blood": 1732,
    "plugins/npc/src/spots.blood": 3290,
    "plugins/npc/src/statetree.blood": 2518,
    "plugins/npc/src/world_adapter.blood": 1847,
    "plugins/npc/src/world_plugin.blood": 2365,
    "plugins/ocean/src/author.blood": 1373,
    "plugins/ocean/src/hydrology.blood": 877,
    "plugins/ocean/src/render.blood": 1653,
    "plugins/ocean/src/schema.blood": 1279,
    "plugins/ocean/src/sim.blood": 1645,
    "plugins/ocean/src/waves.blood": 948,
    "plugins/path-tracer/src/baked_eval.blood": 2591,
    "plugins/path-tracer/src/gpu_path_tracer.blood": 2918,
    "plugins/path-tracer/src/painter_path.blood": 1138,
    "plugins/path-tracer/src/path_tracer.blood": 1501,
    "plugins/path-tracer/src/path_tracer_bake.blood": 2320,
    "plugins/path-tracer/src/path_tracer_cpu.blood": 2569,
    "plugins/path-tracer/src/path_tracer_scene.blood": 1197,
    "plugins/pcg/src/author.blood": 1669,
    "plugins/pcg/src/author_ops.blood": 3476,
    "plugins/pcg/src/biome_core.blood": 1761,
    "plugins/pcg/src/fit.blood": 1334,
    "plugins/pcg/src/gpu_pcg.blood": 2161,
    "plugins/pcg/src/higen.blood": 972,
    "plugins/pcg/src/hlod.blood": 1464,
    "plugins/pcg/src/interior.blood": 1011,
    "plugins/pcg/src/json_util.blood": 1119,
    "plugins/pcg/src/pcg_graph.blood": 2139,
    "plugins/pcg/src/poly_bool.blood": 1369,
    "plugins/pcg/src/scatter.blood": 912,
    "plugins/pcg/src/vegetation_growth.blood": 1388,
    "plugins/pcg/src/world_space.blood": 1361,
    "plugins/pcg/src/world_types.blood": 3403,
    "plugins/photoreal/src/eye_photoreal.blood": 1348,
    "plugins/photoreal/src/fft_bloom.blood": 1537,
    "plugins/photoreal/src/provider.blood": 1627,
    "plugins/photoreal/src/rvt.blood": 3220,
    "plugins/photoreal/src/sss_profiles.blood": 1178,
    "plugins/physics-debugger/src/cvd_codec.blood": 1385,
    "plugins/physics-debugger/src/cvd_session.blood": 841,
    "plugins/ray-tracing/src/area_shadow_stochastic.blood": 1019,
    "plugins/ray-tracing/src/hwrt_tlas.blood": 1703,
    "plugins/ray-tracing/src/neural_radiance_cache.blood": 1560,
    "plugins/ray-tracing/src/provider.blood": 1616,
    "plugins/ray-tracing/src/restir_di.blood": 5789,
    "plugins/ray-tracing/src/restir_gi_pt.blood": 7131,
    "plugins/ray-tracing/src/rt_translucency.blood": 3475,
    "plugins/terrain/src/author.blood": 1419,
    "plugins/terrain/src/constraints.blood": 2190,
    "plugins/terrain/src/cook.blood": 1620,
    "plugins/terrain/src/data_layers.blood": 1400,
    "plugins/terrain/src/deform.blood": 2007,
    "plugins/terrain/src/erosion.blood": 1471,
    "plugins/terrain/src/field.blood": 1650,
    "plugins/terrain/src/inspect.blood": 1755,
    "plugins/terrain/src/partition.blood": 1260,
    "plugins/terrain/src/render.blood": 2546,
    "plugins/terrain/src/schema.blood": 2454,
    "plugins/terrain/src/volume_extract.blood": 1922,
    "plugins/terrain/src/volume_sdf.blood": 1408,
    "plugins/ui/src/author.blood": 957,
    "plugins/ui/src/common_ui.blood": 1161,
    "plugins/ui/src/reactive_store.blood": 880,
    "plugins/ui/src/sim.blood": 1366,
    "plugins/ui/src/virtual_list.blood": 1001,
    "plugins/vegetation/src/author.blood": 2301,
    "plugins/vegetation/src/bend.blood": 861,
    "plugins/vegetation/src/ecology.blood": 1155,
    "plugins/vegetation/src/schema.blood": 1857,
    "plugins/vegetation/src/sim.blood": 3250,
    "plugins/vegetation/src/spatial_bend.blood": 1333,
    "plugins/vehicles/src/author.blood": 2260,
    "plugins/vehicles/src/schema.blood": 2890,
    "plugins/vehicles/src/sim.blood": 2148,
    "plugins/vehicles/src/world_bridge.blood": 1679,
    "plugins/vehicles/src/world_plugin.blood": 1079,
    "plugins/vfx/src/bake.blood": 1324,
    "plugins/vfx/src/cook_core.blood": 3886,
    "plugins/vfx/src/engine.blood": 1484,
    "plugins/vfx/src/engine_math.blood": 857,
    "plugins/vfx/src/engine_step.blood": 2754,
    "plugins/vfx/src/gpu_niagara.blood": 2665,
    "plugins/vfx/src/json_util.blood": 1035,
    "plugins/vfx/src/particles_emission.blood": 1440,
    "plugins/vfx/src/render.blood": 2413,
    "plugins/vfx/src/schema.blood": 1063,
    "plugins/vfx/src/sim.blood": 1404,
    "plugins/vfx/src/vir_compiler.blood": 1536,
    "plugins/video/src/cutscene_video.blood": 1235,
    "plugins/vsm/src/vsm.blood": 2664,
    "targets/author-worker/src/gpu_diagnose_host.blood": 1319,
    "targets/author-worker/src/gpu_fluid_host.blood": 4072,
    "targets/author-worker/src/gpu_path_tracer_host.blood": 1540,
    "targets/author-worker/src/preview_worker_buffers.blood": 1887,
    "targets/author-worker/src/preview_worker_session.blood": 930,
    "targets/pe/src/cli.blood": 2817,
    "targets/pe/src/custom_player.blood": 1929,
    "targets/pe/src/custom_player_pe.blood": 807,
    "targets/pe/src/custom_player_text.blood": 879,
    "targets/pe/src/daemon.blood": 2416,
    "targets/pe/src/errands.blood": 3662,
    "targets/pe/src/fork.blood": 815,
    "targets/pe/src/installation.blood": 1832,
    "targets/pe/src/job_worker.blood": 1551,
    "targets/pe/src/network_game.blood": 911,
    "targets/pe/src/open_projects.blood": 822,
    "targets/pe/src/plugins.blood": 4332,
    "targets/pe/src/script_run.blood": 845,
    "targets/pe/src/terrain_fast.blood": 835,
    "targets/pe/src/world_plugins.blood": 2269,
    "targets/player-desktop/src/desktop_effects.blood": 1431,
    "targets/player-desktop/src/desktop_host.blood": 1533,
    "targets/player-desktop/src/device_input.blood": 1014,
    "targets/player-desktop/src/frame_time.blood": 850,
    "targets/player-desktop/src/live_player.blood": 1627,
    "targets/player-desktop/src/live_stdin.blood": 957,
    "targets/player-desktop/src/native_backend.blood": 1381,
    "targets/player-desktop/src/preview_worker.blood": 1198,
    "targets/player-desktop/src/shown_scene.blood": 2005,
    "targets/player-desktop/src/sound_output.blood": 852,
    "targets/player-desktop/src/stock_runtime.blood": 1651,
    "targets/player-web/src/frame_clock.blood": 1125,
    "targets/player-web/src/game_session.blood": 2035,
    "targets/player-web/src/scene_render.blood": 5395,
    "targets/player-web/src/stock_runtime.blood": 1193,
    "targets/player-web/src/ui_session.blood": 1050,
    "targets/player-web/src/web_effects.blood": 1318,
    "targets/player-web/src/web_live.blood": 933,
    "targets/player-web/src/web_plugins.blood": 832,
}


def _is_test_blood_file(rel: str, name: str) -> bool:
    if name.endswith("_tests.blood") or name.endswith("_test.blood") or name == "tests.blood":
        return True
    return "tests" in rel.split("/")


def _is_generated_blood_file(name: str) -> bool:
    return name in GENERATED_BLOOD_NAMES or any(name.endswith(sfx) for sfx in GENERATED_BLOOD_SUFFIXES)


def guard_file_loc_ratchet(
    root: Path,
    strict_file_loc: bool = False,
    file_cache: _BloodFileCache | None = None,
) -> dict[str, Any]:
    """Enforce <= 800 LOC on all new non-test `.blood` files and frozen ceilings on legacy files."""
    violations: list[dict[str, Any]] = []
    notes: list[str] = []
    scanned = 0
    legacy_present = 0
    over_limit = 0
    cache = file_cache if file_cache is not None else _BloodFileCache(root)

    for top in SCAN_ROOTS:
        for path, rel in cache.blood_files(top, skip_target_dir=True):
            if _is_test_blood_file(rel, path.name) or _is_generated_blood_file(path.name):
                continue
            scanned += 1
            loc = len(cache.read_text(path).splitlines())
            if loc > MAX_FILE_LOC:
                over_limit += 1

            if strict_file_loc:
                if loc > MAX_FILE_LOC:
                    violations.append({
                        "rule": "file_exceeds_max_loc",
                        "file": rel,
                        "loc": loc,
                        "limit": MAX_FILE_LOC,
                        "message": (
                            f"`{rel}` has {loc} LOC (strict limit {MAX_FILE_LOC} LOC); "
                            f"split into cohesive <= {MAX_FILE_LOC}-LOC sibling files in the same namespace"
                        ),
                    })
                continue

            if rel in LEGACY_MAX_FILE_LOC:
                cap = LEGACY_MAX_FILE_LOC[rel]
                if loc > MAX_FILE_LOC:
                    legacy_present += 1
                if loc > cap:
                    violations.append({
                        "rule": "legacy_file_loc_regression",
                        "file": rel,
                        "loc": loc,
                        "limit": cap,
                        "message": (
                            f"legacy file `{rel}` grew past frozen LOC ceiling ({loc} > {cap} LOC); "
                            f"split new logic into a <= {MAX_FILE_LOC}-LOC sibling file in the same namespace"
                        ),
                    })
                elif loc <= MAX_FILE_LOC:
                    notes.append(
                        f"`{rel}` is now <= {MAX_FILE_LOC} LOC ({loc}/{cap}): "
                        f"remove it from LEGACY_MAX_FILE_LOC in scripts/check-perf-guards.py"
                    )
                elif loc < cap:
                    notes.append(
                        f"`{rel}` shrunk ({loc}/{cap} LOC): "
                        f"tighten its ceiling in LEGACY_MAX_FILE_LOC in scripts/check-perf-guards.py"
                    )
            elif loc > MAX_FILE_LOC:
                violations.append({
                    "rule": "new_file_exceeds_max_loc",
                    "file": rel,
                    "loc": loc,
                    "limit": MAX_FILE_LOC,
                    "message": (
                        f"`{rel}` has {loc} LOC (hard ceiling {MAX_FILE_LOC} LOC for new/split files); "
                        f"split into cohesive <= {MAX_FILE_LOC}-LOC sibling files in the same namespace"
                    ),
                })

    return {
        "guard": "13_file_loc_ratchet",
        "ok": len(violations) == 0,
        "violations": violations,
        "notes": notes,
        "stats": {
            "scanned_files": scanned,
            "max_loc": MAX_FILE_LOC,
            "over_limit": over_limit,
            "legacy_present": legacy_present,
            "legacy_cap": len(LEGACY_MAX_FILE_LOC),
            "violations": len(violations),
            "strict_file_loc": strict_file_loc,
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
    """Minimal clean synthetic workspace where all 13 guards pass 100%."""
    return {
        "blood-lint.json": json.dumps({"allow": ["silent_catch", "clone_in_loop"]}, indent=2),
        "plugins/destruction/package.blood": """
Package {
    name: "pe-destruction"
    caps: []
    deps: [Dep { name: "world", caps: [] }]
}
""",
        "plugins/destruction/src/world_plugin.blood": """
namespace pe_destruction
pub struct SimState { pub n: u64 }
priv fn fmt_msg(x: str) -> str { "label=${x.replace("a", "b")}" }
impl world.PluginServices for SimState {}
""",
        "plugins/audio/package.blood": """
Package {
    name: "pe-audio"
    caps: []
    deps: [Dep { name: "world", caps: [] }]
}
""",
        "plugins/audio/src/world_plugin.blood": """
namespace pe_audio
pub struct SimState { pub n: u64 }
pub fn SimState.duplicate(s: SimState) -> SimState { SimState { n: s.n } }
""",
        "packages/world/package.blood": """
Package {
    name: "world"
    caps: []
    deps: [Dep { name: "pe-math", caps: [] }]
}
""",
        "packages/pe-stock/package.blood": """
Package {
    name: "pe-stock"
    caps: []
    deps: [Dep { name: "pe-audio", caps: [] }]
}
""",
        "packages/pe-stock/src/plugins.blood": """
namespace pe_stock
pub struct DesktopPluginSlots {
    pub destruction: Option<std.Cow<pe_destruction.SimState>>
    pub audio: Option<std.Cow<pe_audio.SimState>>
}
""",
        "targets/player-desktop/package.blood": """
Package {
    name: "player-desktop"
    caps: []
    deps: [
        Dep { name: "world", caps: [] }
        Dep { name: "render", caps: [] }
    ]
}
""",
        "targets/player-web/package.blood": """
Package {
    name: "player-web"
    caps: []
    deps: [
        Dep { name: "world", caps: [] }
        Dep { name: "render", caps: [] }
    ]
}
""",
        "targets/player-web/src/web_plugins.blood": """
namespace pe_player_web
pub struct WebPluginSlots {
    pub destruction: Option<std.Cow<pe_destruction.SimState>>
    pub audio: Option<std.Cow<pe_audio.SimState>>
}
""",
        "targets/pe/src/world_plugins.blood": """
namespace pe
pub struct PeWorldPluginSlots {
    pub destruction: Option<std.Cow<pe_destruction.SimState>>
    pub audio: Option<std.Cow<pe_audio.SimState>>
}
""",
        "targets/pe/src/custom_player.blood": """
namespace pe
priv const PLAYER_NEEDS: [str; 2] = ["pe.ffi.sdl3", "pe.ffi.wgpu"]
priv fn strip_stage(source: str) -> str {
    if source.contains("// #if pe-cloth") { return runtime_without_effect(source, "pe-cloth") }
    source
}
""",
        "targets/pe/src/custom_player_web.blood": """
namespace pe
priv const WEB_PLAYER_NEEDS: [str; 2] = ["world", "render"]
""",
        "targets/pe/src/custom_runtime.blood": """
namespace pe
priv const OPTIONAL_RUNTIME_EFFECTS: [str; 3] = ["vfx", "cloth", "cinema"]
""",
        "targets/pe/src/custom_player_text.blood": """
namespace pe
fn linked_set_for(ns: str) -> str { "    p@I: Option<std.Cow<@N.SimState>>\\n" }
""",
        "targets/player-desktop/src/preview_worker.blood": """
namespace pe_player_desktop
priv fn render_motion(prior: Option<std.Box<PweFilmPrevious>>) {
    // #if pe-vfx
    let _v = 1u32
    // #endif pe-vfx
    if prior is .Some(boxed) {
        // Safe two-step view idiom from 96e448fee:
        let held = boxed.view_of()
        let previous: view PweFilmPrevious = held[0u64]
        use_prev(previous)
    }
}
""",
        "packages/engine/src/saving_tests.blood": """
namespace engine
test "a save" {
    let root = test_folder.fresh("save")
    assert parse_cli(["--data", "/tmp/a"]).data == .Some("/tmp/a")
}
""",
        "ffi/wgpu/card_tests.blood": """
namespace pe.ffi.wgpu
// WgpuRaw
fn helper(ctx: u64) needs { WgpuRaw } { WgpuRaw.context_destroy(ctx) }
test "a picture" {
    provide {
        WgpuRaw,
        card_turn.Shared,
    } { draw() }
}
test "a shader is only text" {
    let code = \"\"\"
fn main() { WgpuRaw }
\"\"\"
}
""",
    }


def run_self_tests(as_json: bool = False) -> int:
    """Run synthetic fail-first tests proving all 13 guards catch injected faults."""
    cases: list[dict[str, Any]] = []

    def check(name: str, condition: bool, detail: str = "") -> None:
        cases.append({"case": name, "ok": bool(condition), "detail": detail})

    with tempfile.TemporaryDirectory(prefix="pe-perf-guards-selftest-") as tmp:
        tmp_root = Path(tmp)

        # 0. Clean baseline passes Guards 1-10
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
        r4_ok = guard_shared_plugin_states(clean_dir)
        r5_ok = guard_blood_lint_config(clean_dir)
        r6_ok = guard_temp_view_index_projection(clean_dir)
        r7_ok = guard_core_plugin_dependency_hygiene(clean_dir)
        r8_ok = guard_player_manifest_purity(clean_dir)
        r9_ok = guard_custom_player_ifdef_completeness(clean_dir)
        r10_ok = guard_no_dormant_hot_scans(clean_dir)
        r11_ok = guard_test_folders(clean_dir)
        r12_ok = guard_card_turns(clean_dir)
        r13_ok = guard_file_loc_ratchet(clean_dir)
        check("baseline_clean_g1_allows_96B_in_targets", r1_ok["ok"], str(r1_ok["violations"]))
        check("baseline_clean_g2_allows_two_step_view", r2_ok["ok"], str(r2_ok["violations"]))
        check("baseline_clean_g3_allows_direct_copy", r3_ok["ok"], str(r3_ok["violations"]))
        check("baseline_clean_g4_allows_wired_pluginsets", r4_ok["ok"], str(r4_ok["violations"]))
        check("baseline_clean_g5_allows_clean_lint_cfg", r5_ok["ok"], str(r5_ok["violations"]))
        check("baseline_clean_g6_allows_bound_view", r6_ok["ok"], str(r6_ok["violations"]))
        check("baseline_clean_g7_allows_clean_core_deps", r7_ok["ok"], str(r7_ok["violations"]))
        check("baseline_clean_g8_allows_clean_player_manifests", r8_ok["ok"], str(r8_ok["violations"]))
        check("baseline_clean_g9_allows_balanced_handled_ifdefs", r9_ok["ok"], str(r9_ok["violations"]))
        check("baseline_clean_g10_allows_clean_hot_scans", r10_ok["ok"], str(r10_ok["violations"]))
        check("baseline_clean_g11_allows_own_folders_and_names", r11_ok["ok"], str(r11_ok["violations"]))
        check("baseline_clean_g12_allows_turns", r12_ok["ok"] and r12_ok["stats"]["tests_with_card"] == 1, str(r12_ok))
        check("baseline_clean_g13_allows_small_files", r13_ok["ok"], str(r13_ok["violations"]))

        # 1d. Guard 1 catches temp_view_clone findings emitted by venom-v14+
        lint_tvc = {
            "schema_version": 1, "count": 1, "errors": 0, "warnings": 0, "advice": 1,
            "findings": [{
                "rule": "temp_view_clone", "tier": "perf", "severity": "advice",
                "def_name": "ui.Fonts.shape_piece_plain",
                "span": {"file": "packages/interface/src/text.blood", "line": 310},
                "message": "indexing through a temporary view materializes a deep clone of `Font`",
            }],
        }
        g1_tvc = guard_venom_lint(clean_dir, lint_data=lint_tvc)
        check("g1_catches_temp_view_clone_finding", not g1_tvc["ok"] and any(v["rule"] == "temp_view_clone" for v in g1_tvc["violations"]))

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

        lint_clean_dir_warn = {
            "schema_version": 1, "count": 1, "errors": 0, "warnings": 1, "advice": 0,
            "findings": [{
                "rule": "unused_var", "tier": "correctness", "severity": "warning",
                "def_name": "pe_kits.demo",
                "span": {"file": "packages/pe-kits/src/demo.blood", "line": 4},
                "message": "unused variable",
            }],
        }
        g1_cdir_off = guard_venom_lint(clean_dir, lint_data=lint_clean_dir_warn)
        g1_cdir_on = guard_venom_lint(
            clean_dir,
            lint_data=lint_clean_dir_warn,
            enforce_clean_dirs=["packages/pe-kits"],
        )
        check(
            "g1_enforce_clean_dirs_catches_extra_dir_warning",
            g1_cdir_off["ok"] and not g1_cdir_on["ok"] and any(v["rule"] == "targets_warning" for v in g1_cdir_on["violations"]),
        )

        # 2a. Guard 2 catches 45fa6c9bf (`let d = b.view_of()[0u64]` in web_plugins.blood)
        g2_45 = tmp_root / "g2_45fa6c9bf"
        files = _clean_synthetic_repo()
        files["targets/player-web/src/web_plugins.blood"] += """
priv fn clone_destruction_box(o: Option<std.Box<pe_destruction.SimState>>) -> Option<std.Box<pe_destruction.SimState>> {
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

        # 3b. Guard 3 catches rebuild_session & json.parse / Value.parse in duplicate()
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

        # 3c. Guard 3 ignores PluginState.snapshot inside fn snapshot() (not duplicate/clone_state)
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

        # 4a. Guard 4 catches a plugin state that is copied whole
        g4_plain = tmp_root / "g4_plain"
        files = _clean_synthetic_repo()
        files["targets/player-web/src/web_plugins.blood"] = files["targets/player-web/src/web_plugins.blood"].replace(
            "Option<std.Cow<pe_destruction.SimState>>", "Option<std.Box<pe_destruction.SimState>>",
        )
        _write_tree(g4_plain, files)
        r4_plain = guard_shared_plugin_states(g4_plain)
        check("g4_catches_a_state_that_is_not_shared", not r4_plain["ok"] and any(v["rule"] == "plugin_state_not_shared" for v in r4_plain["violations"]), str(r4_plain["violations"]))

        # 4b. Guard 4 catches a plugin that hands its tables over again
        g4_hand = tmp_root / "g4_hand"
        files = _clean_synthetic_repo()
        files["plugins/destruction/src/world_plugin.blood"] = files["plugins/destruction/src/world_plugin.blood"].replace(
            "impl world.PluginServices for SimState {}",
            "impl world.PluginServices for SimState {\n    fn without_tables(s: SimState) -> Option<SimState> { .None }\n}",
        )
        _write_tree(g4_hand, files)
        r4_hand = guard_shared_plugin_states(g4_hand)
        check("g4_catches_a_table_handover", not r4_hand["ok"] and any(v["rule"] == "table_handover" for v in r4_hand["violations"]), str(r4_hand["violations"]))

        # 4c. Guard 4 catches a custom player that copies its states whole
        g4_cp = tmp_root / "g4_cp"
        files = _clean_synthetic_repo()
        files["targets/pe/src/custom_player_text.blood"] = files["targets/pe/src/custom_player_text.blood"].replace("std.Cow", "std.Box")
        _write_tree(g4_cp, files)
        r4_cp = guard_shared_plugin_states(g4_cp)
        check("g4_catches_a_custom_player_that_copies", not r4_cp["ok"] and any(v["rule"] == "custom_player_state_not_shared" for v in r4_cp["violations"]), str(r4_cp["violations"]))

        # 5. Guard 5 catches suppressed perf rules in blood-lint.json (including temp_view_clone)
        g5_bad = tmp_root / "g5_bad"
        files = _clean_synthetic_repo()
        files["blood-lint.json"] = json.dumps({"allow": ["silent_catch", "large_copy_struct", "remove_front_in_loop", "needless_clone", "temp_view_clone"]})
        _write_tree(g5_bad, files)
        r5_bad = guard_blood_lint_config(g5_bad)
        sup = {v["suppressed_rule"] for v in r5_bad["violations"]}
        check("g5_catches_suppressed_perf_rules", not r5_bad["ok"] and sup == {"large_copy_struct", "remove_front_in_loop", "needless_clone", "temp_view_clone"}, str(sup))

        # 6a. Guard 6 catches `.view()[i].field` in hot packages (packages/interface, world, render, plugins)
        g6_bad = tmp_root / "g6_bad"
        files = _clean_synthetic_repo()
        files["packages/interface/src/text.blood"] = """
namespace ui
priv fn shape(f: Fonts, fi: u64) {
    ot_shape_run(f.faces.view()[fi].info, f.faces.view()[fi].bytes.view_of())
}
"""
        _write_tree(g6_bad, files)
        r6_bad = guard_temp_view_index_projection(g6_bad)
        check("g6_catches_temp_view_index_proj_in_interface", not r6_bad["ok"] and len(r6_bad["violations"]) == 2, str(r6_bad["violations"]))

        # 6b. Guard 6 ignores bound views, scalar `.to_u64()`/`.clone()`, slice ranges, comments & strings
        g6_ok = tmp_root / "g6_ok"
        files = _clean_synthetic_repo()
        files["packages/interface/src/text.blood"] = """
namespace ui
// f.faces.view()[fi].info
priv fn shape(f: Fonts, fi: u64) -> u64 {
    let msg = "f.faces.view()[fi].info"
    let faces: view Vec<Font> = f.faces.view()
    let face: view Font = faces[fi]
    let id = f.ids.view()[fi].to_u64()
    let c = f.handles.view()[fi].clone()
    let sl = f.bytes.view()[0u64..4u64].len()
    use_face(face.info, id, c, sl)
}
"""
        _write_tree(g6_ok, files)
        r6_clean = guard_temp_view_index_projection(g6_ok)
        check("g6_ignores_bound_view_scalar_methods_and_comments", r6_clean["ok"], str(r6_clean["violations"]))

        # 7a. Guard 7 catches a new core->plugin dependency in packages/*
        g7_bad = tmp_root / "g7_bad"
        files = _clean_synthetic_repo()
        files["packages/render/package.blood"] = """
Package {
    name: "render"
    caps: []
    deps: [
        Dep { name: "world", caps: [] }
        Dep { name: "pe-destruction", caps: [] }
    ]
}
"""
        _write_tree(g7_bad, files)
        r7_bad = guard_core_plugin_dependency_hygiene(g7_bad)
        check(
            "g7_catches_new_core_to_plugin_dep",
            not r7_bad["ok"] and any(v["rule"] == "core_depends_on_plugin" and v["plugin"] == "pe-destruction" for v in r7_bad["violations"]),
            str(r7_bad["violations"]),
        )

        # 7b. Guard 7 allows the 3 frozen Wave B1 legacy deps and emits tighten notes when removed
        # 7b. Guard 7 rejects re-introduced sound -> pe-audio (Wave B1 tightened ratchet to 0/0)
        g7_leg = tmp_root / "g7_legacy"
        files = _clean_synthetic_repo()
        files["packages/sound/package.blood"] = """
Package {
    name: "sound"
    caps: []
    deps: [
        // Dep { name: "pe-destruction", caps: [] }
        Dep { name: "pe-audio", caps: [] }
    ]
}
"""
        _write_tree(g7_leg, files)
        r7_leg = guard_core_plugin_dependency_hygiene(g7_leg)
        check("g7_rejects_reintroduced_sound_audio_and_ignores_comments", (not r7_leg["ok"]) and len(r7_leg["violations"]) == 1, str(r7_leg))

        # 7c. Guard 7 passes clean sound -> pe-plugin with 0/0 legacy cap
        g7_tight = tmp_root / "g7_tighten"
        files = _clean_synthetic_repo()
        files["packages/sound/package.blood"] = """
Package {
    name: "sound"
    caps: []
    deps: [
        // Dep { name: "pe-destruction", caps: [] }
        Dep { name: "pe-plugin", caps: [] }
    ]
}
"""
        _write_tree(g7_tight, files)
        r7_tight = guard_core_plugin_dependency_hygiene(g7_tight)
        check(
            "g7_passes_clean_core_with_zero_legacy_cap",
            r7_tight["ok"] and r7_tight["stats"]["legacy_present"] == 0 and r7_tight["stats"]["legacy_cap"] == 0,
            str(r7_tight),
        )

        # 8a. Guard 8 catches `pe.ffi.codecs` re-entering player-desktop OR PLAYER_NEEDS
        g8_codecs = tmp_root / "g8_codecs"
        files = _clean_synthetic_repo()
        files["targets/player-desktop/package.blood"] = """
Package {
    name: "player-desktop"
    deps: [Dep { name: "pe.ffi.codecs", allow_ffi: true }]
}
"""
        files["targets/pe/src/custom_player.blood"] = """
namespace pe
priv const PLAYER_NEEDS: [str; 2] = ["pe.ffi.sdl3", "pe.ffi.codecs"]
"""
        _write_tree(g8_codecs, files)
        r8_codecs = guard_player_manifest_purity(g8_codecs)
        check(
            "g8_catches_pe_ffi_codecs_in_desktop_and_needs",
            not r8_codecs["ok"] and r8_codecs["stats"]["codecs_hits"] == 2,
            str(r8_codecs["violations"]),
        )

        # 8b. Guard 8 catches new author-only plugin leak in player-web and WEB_PLAYER_NEEDS
        g8_author = tmp_root / "g8_author"
        files = _clean_synthetic_repo()
        files["targets/player-web/package.blood"] = """
Package {
    name: "player-web"
    deps: [Dep { name: "pe-importers", caps: [] }]
}
"""
        files["targets/pe/src/custom_player_web.blood"] = """
namespace pe
priv const WEB_PLAYER_NEEDS: [str; 2] = ["world", "pe-modeler"]
"""
        _write_tree(g8_author, files)
        r8_author = guard_player_manifest_purity(g8_author)
        leaked = {v.get("dep") for v in r8_author["violations"] if v["rule"] == "player_author_plugin_leak"}
        check("g8_catches_author_plugin_leaks", not r8_author["ok"] and leaked == {"pe-importers", "pe-modeler"}, str(r8_author["violations"]))

        # 9a. Guard 9 catches unclosed, mismatched, and stray `// #if pe-*` markers
        g9_unbal = tmp_root / "g9_unbalanced"
        files = _clean_synthetic_repo()
        files["targets/player-web/src/web_effects.blood"] = """
namespace pe_player_web
fn f() {
    // #endif pe-vfx
    // #if pe-vfx
    let a = 1u32
    // #endif pe-cinema
    // #if pe-vfx
    let b = 2u32
}
"""
        _write_tree(g9_unbal, files)
        r9_unbal = guard_custom_player_ifdef_completeness(g9_unbal)
        r9_rules = {v["rule"] for v in r9_unbal["violations"]}
        check(
            "g9_catches_stray_mismatched_and_unclosed_ifdef",
            not r9_unbal["ok"] and {"unmatched_endif", "mismatched_endif", "unclosed_ifdef"}.issubset(r9_rules),
            str(r9_unbal["violations"]),
        )

        # 9b. Guard 9 catches `// #if pe-<unknown>` in player-desktop/player-web not in OPTIONAL_RUNTIME_EFFECTS
        g9_unhandled = tmp_root / "g9_unhandled"
        files = _clean_synthetic_repo()
        files["targets/player-desktop/src/desktop_effects.blood"] = """
namespace pe_player_desktop
fn f() {
    // #if pe-mystery
    let x = 1u32
    // #endif pe-mystery
}
"""
        _write_tree(g9_unhandled, files)
        r9_unh = guard_custom_player_ifdef_completeness(g9_unhandled)
        check(
            "g9_catches_unhandled_player_ifdef",
            not r9_unh["ok"] and any(v["rule"] == "unhandled_player_ifdef" and v.get("tag") == "pe-mystery" for v in r9_unh["violations"]),
            str(r9_unh["violations"]),
        )

        # Without a list the plugins themselves say which names there are
        g9_general = tmp_root / "g9_general"
        files["targets/pe/src/custom_runtime.blood"] = "namespace pe\nfn runtime_for_plugins(source: str) -> str { source }\n"
        files["plugins/vfx/package.blood"] = 'Package { name: "pe-vfx" }\n'
        _write_tree(g9_general, files)
        r9_gen = guard_custom_player_ifdef_completeness(g9_general)
        check(
            "g9_follows_the_plugins_without_a_list",
            [v.get("tag") for v in r9_gen["violations"]] == ["pe-mystery"],
            str(r9_gen["violations"]),
        )

        # 9c. Guard 9 ignores `// #if pe-*` inside raw string literals (test fixtures)
        g9_str = tmp_root / "g9_string_fixture"
        files = _clean_synthetic_repo()
        files["targets/pe/src/custom_runtime.blood"] += '\npriv const SAMPLE: str = r#"// #if pe-unclosed-in-string"#\n'
        _write_tree(g9_str, files)
        r9_str = guard_custom_player_ifdef_completeness(g9_str)
        check("g9_ignores_ifdef_inside_raw_strings", r9_str["ok"], str(r9_str["violations"]))

        # 10a. Guard 10 catches direct & indirect un-pre-indexed `std.json.Value.parse(.settings)` in entity loops
        g10_json = tmp_root / "g10_json"
        files = _clean_synthetic_repo()
        files["packages/pe-stage/src/bad_open.blood"] = """
namespace pe_stage
priv fn scan_entities(project: world.Project) {
    for ei in 0u64..project.scene.entities.len() {
        let e = project.scene.entities[ei]
        if project.assets.get_view("m") is .Some(asset) {
            if (try std.json.Value.parse(asset.settings)) is .Ok(v) {
                let _ = v
            }
            let raw = asset.settings
            let _ = try std.json.Value.parse(raw)
        }
    }
}
"""
        _write_tree(g10_json, files)
        r10_json = guard_no_dormant_hot_scans(g10_json)
        check(
            "g10_catches_unindexed_settings_json_parse_in_entity_loop",
            not r10_json["ok"] and r10_json["stats"]["json_parse_violations"] == 2,
            str(r10_json["violations"]),
        )

        # 10b. Guard 10 allows pre-indexed asset map before entity loop (like discover_authored_hair_groom)
        g10_pre = tmp_root / "g10_preindexed"
        files = _clean_synthetic_repo()
        files["packages/pe-stage/src/good_open.blood"] = """
namespace pe_stage
priv fn scan_entities(project: world.Project) {
    let hair_assets = std.Map.new<str, u64>()
    let akeys = project.assets.keys_view()
    for ai in 0u64..akeys.len() {
        if project.assets.val_at_view(ai) is .Some(asset) {
            if (try std.json.Value.parse(asset.settings)) is .Ok(_) {
                let _ = hair_assets.insert(akeys[ai].clone(), ai)
            }
        }
    }
    for ei in 0u64..project.scene.entities.len() {
        if hair_assets.lookup("m") is .Some(ai) {
            if project.assets.val_at_view(ai) is .Some(asset) {
                let _ = try std.json.Value.parse(asset.settings)
            }
        }
    }
}
"""
        _write_tree(g10_pre, files)
        r10_pre = guard_no_dormant_hot_scans(g10_pre)
        check("g10_allows_preindexed_asset_settings_parse", r10_pre["ok"], str(r10_pre["violations"]))

        # 10c. Guard 10 catches by-value `ObjectRow` copy in loops, allows `: view ObjectRow` and inline tests
        g10_row = tmp_root / "g10_row"
        files = _clean_synthetic_repo()
        files["packages/render/src/bad_rows.blood"] = """
namespace pe_render
priv fn hot_pass(t: Painter) {
    for i in 0u64..t.scene[0u64].lists.instances.len() {
        let row = t.scene[0u64].lists.instances[i]
        let ok: view ObjectRow = t.scene[0u64].lists.instances[i]
        let _ = (row, ok)
    }
}
test "inline test ignored" {
    for i in 0u64..t.scene[0u64].lists.instances.len() {
        let row = t.scene[0u64].lists.instances[i]
        let _ = row
    }
}
"""
        _write_tree(g10_row, files)
        r10_row = guard_no_dormant_hot_scans(g10_row)
        check(
            "g10_catches_object_row_copy_in_loop_and_ignores_view_and_tests",
            not r10_row["ok"]
            and len(r10_row["violations"]) == 1
            and r10_row["violations"][0]["rule"] == "object_row_loop_value_copy",
            str(r10_row["violations"]),
        )

        # 11. Guard 11 catches fixed places in a file of tests and in the tests of a product file, not in the product
        g11_bad = tmp_root / "g11_bad"
        files = _clean_synthetic_repo()
        files["packages/engine/src/saving_tests.blood"] = """
namespace engine
const SAVING_DIR: str = "/tmp/pe-saving"
test "a save" {
    let (a, b) = ("/tmp/pe-a", "/tmp/pe-b")
    std.sys.Fs.write("/tmp/pe-c", [])?
}
"""
        files["packages/engine/src/pack.blood"] = """
namespace engine
fn socket() -> str {
    let place = "/tmp/pe-res.sock"
    place
}
test "a pack" {
    let dir = "/tmp/pe-pack-${std.sys.Process.pid()}"
    let own = test_folder.fresh("pack")
}
"""
        _write_tree(g11_bad, files)
        r11_bad = guard_test_folders(g11_bad)
        found = {(Path(v["file"]).name, v["line"]) for v in r11_bad["violations"]}
        check("g11_catches_fixed_test_folders", not r11_bad["ok"] and found == {("saving_tests.blood", 3), ("saving_tests.blood", 5), ("saving_tests.blood", 6), ("pack.blood", 8), ("pack.blood", 9)}, str(found))

        # 12. Guard 12 catches a test without a turn, one that starts the player, and one in a product file
        g12_bad = tmp_root / "g12_bad"
        files = _clean_synthetic_repo()
        files["ffi/wgpu/card_tests.blood"] = """
namespace pe.ffi.wgpu
test "a picture" {
    let code = \"\"\"
}
\"\"\"
    provide { WgpuRaw } { draw(code) }
}
test "a player" {
    provide { std.sys.SystemEnv } { let bin = discover_native_player_bin(".") }
}
"""
        files["ffi/wgpu/commands.blood"] = """
namespace pe.ffi.wgpu
test "a command" {
    provide { WgpuRaw, card_turn.Shared } { draw() }
}
"""
        _write_tree(g12_bad, files)
        r12_bad = guard_card_turns(g12_bad)
        found = {(v["rule"], v["line"]) for v in r12_bad["violations"]}
        check("g12_catches_cards_without_turns", found == {("card_without_turn", 3), ("card_without_turn", 9), ("card_outside_tests", 3)}, str(found))

        # 13a. Guard 13 catches any new non-test file > 800 LOC and allows exact 800 LOC
        g13_new = tmp_root / "g13_new"
        files = _clean_synthetic_repo()
        files["packages/world/src/at_limit.blood"] = "namespace world\n" + ("// ok\n" * (MAX_FILE_LOC - 1))
        files["packages/world/src/over_limit.blood"] = "namespace world\n" + ("// bad\n" * MAX_FILE_LOC)
        _write_tree(g13_new, files)
        r13_new = guard_file_loc_ratchet(g13_new)
        check(
            "g13_catches_new_file_over_800_loc",
            not r13_new["ok"]
            and len(r13_new["violations"]) == 1
            and r13_new["violations"][0]["rule"] == "new_file_exceeds_max_loc"
            and r13_new["violations"][0]["file"] == "packages/world/src/over_limit.blood",
            str(r13_new["violations"]),
        )

        # 13b. Guard 13 catches a legacy file growing by +1 line past its frozen ceiling
        if LEGACY_MAX_FILE_LOC:
            sample_legacy, sample_cap = next(iter(LEGACY_MAX_FILE_LOC.items()))
            g13_leg = tmp_root / "g13_legacy"
            files = _clean_synthetic_repo()
            files[sample_legacy] = ("// line\n" * (sample_cap + 1))
            _write_tree(g13_leg, files)
            r13_leg = guard_file_loc_ratchet(g13_leg)
            check(
                "g13_catches_legacy_file_growth",
                not r13_leg["ok"]
                and len(r13_leg["violations"]) == 1
                and r13_leg["violations"][0]["rule"] == "legacy_file_loc_regression",
                str(r13_leg["violations"]),
            )

        # 13c. Guard 13 ignores generated (*_files.blood, *_texts.blood, shaders_text.blood) and test files
        g13_ign = tmp_root / "g13_ignored"
        files = _clean_synthetic_repo()
        big_body = "namespace world\n" + ("// big\n" * (MAX_FILE_LOC + 100))
        files["packages/render/src/shader_files.blood"] = big_body
        files["packages/world/src/from_texts.blood"] = big_body
        files["plugins/vfx/src/shaders_text.blood"] = big_body
        files["packages/world/src/big_tests.blood"] = big_body
        _write_tree(g13_ign, files)
        r13_ign = guard_file_loc_ratchet(g13_ign)
        check("g13_ignores_generated_and_test_files", r13_ign["ok"], str(r13_ign["violations"]))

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
                f"lcs>=104B={stats.get('targets_large_copy_ge_104', '?')}/0, "
                f"tvc={stats.get('targets_temp_view_clone', '?')}/0), "
                f"workspace(rfl={stats.get('workspace_remove_front_in_loop', '?')}/{stats.get('workspace_remove_front_in_loop_cap', '?')}, "
                f"lcs>=104B={stats.get('workspace_large_copy_ge_104', '?')}/{stats.get('workspace_large_copy_ge_104_cap', '?')}, "
                f"tvc={stats.get('workspace_temp_view_clone', '?')}/0, "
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
        elif guard == "4_shared_plugin_states":
            shared = ", ".join(f"{k}={len(v)}" for k, v in stats.get("shared_by_pluginset", {}).items())
            summary = f"shared plugin states: {shared} + custom player"
        elif guard == "5_blood_lint_config":
            summary = f"protected_rules={stats.get('protected_rules_checked', 0)}"
        elif guard == "6_temp_view_index_projection":
            summary = (
                f"scanned={stats.get('scanned_files', 0)} files, "
                f"sites={stats.get('total_sites', 0)}/{stats.get('cap', 0)}, "
                f"violations={stats.get('violations', 0)}"
            )
        elif guard == "7_core_plugin_dependency_hygiene":
            summary = (
                f"packages={stats.get('packages_scanned', 0)}, "
                f"plugins={stats.get('plugin_packages_known', 0)}, "
                f"legacy={stats.get('legacy_present', 0)}/{stats.get('legacy_cap', 0)}, "
                f"violations={stats.get('violations', 0)}"
            )
        elif guard == "8_player_manifest_purity":
            summary = (
                f"checked={stats.get('manifests_checked', 0)}, "
                f"codecs={stats.get('codecs_hits', 0)}/0, "
                f"legacy_author={stats.get('legacy_author_present', 0)}/{stats.get('legacy_author_cap', 0)}, "
                f"violations={stats.get('violations', 0)}"
            )
        elif guard == "9_custom_player_ifdef_completeness":
            summary = (
                f"scanned={stats.get('scanned_files', 0)} files, "
                f"blocks={stats.get('blocks_checked', 0)}, "
                f"tags={len(stats.get('tags_used', []))}/{stats.get('runtime_handled_tags', 0)}, "
                f"violations={stats.get('violations', 0)}"
            )
        elif guard == "11_test_folders":
            summary = f"scanned={stats.get('scanned_files', 0)} files, violations={stats.get('violations', 0)}"
        elif guard == "12_card_turns":
            summary = f"tests with the card={stats.get('tests_with_card', 0)}, violations={stats.get('violations', 0)}"
        elif guard == "13_file_loc_ratchet":
            summary = (
                f"scanned={stats.get('scanned_files', 0)} files, "
                f"max_loc={stats.get('max_loc', MAX_FILE_LOC)}, "
                f"legacy={stats.get('legacy_present', 0)}/{stats.get('legacy_cap', 0)}, "
                f"violations={stats.get('violations', 0)}"
            )
        elif guard == "10_no_dormant_hot_scans":
            summary = (
                f"scanned={stats.get('scanned_files', 0)} files, "
                f"json_in_loop={stats.get('json_parse_violations', 0)}/0, "
                f"object_row_copies={stats.get('object_row_loop_copies', 0)}/{stats.get('object_row_loop_copies_cap', 0)}, "
                f"violations={stats.get('violations', 0)}"
            )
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
        "--strict-file-loc",
        action="store_true",
        help="Guard 13: enforce <= 800 LOC across all non-test .blood files (ignoring legacy baseline)",
    )
    parser.add_argument(
        "--strict-temp-view",
        action="store_true",
        help="Guard 6: enforce 0 `.view()[...].` sites across all hot packages (ignoring legacy baseline)",
    )
    parser.add_argument(
        "--allow-known-plugin-dups",
        action="store_true",
        help="Guard 3 escape hatch (off by default): downgrade pre-W6-1/W6-2 known plugin dups to advisories",
    )
    parser.add_argument(
        "--enforce-clean-dirs",
        nargs="+",
        default=None,
        help="Guard 1: additional directory prefixes enforced to have 0 warnings, 0 remove_front_in_loop, and 0 large_copy_struct >= 104 B (targets/ is always enforced)",
    )
    parser.add_argument(
        "--self-test",
        action="store_true",
        help="Run fail-first synthetic fault-injection tests for all 13 guards and exit",
    )
    args = parser.parse_args(argv)

    if args.self_test:
        return run_self_tests(as_json=args.json)

    root = args.root.resolve()
    file_cache = _BloodFileCache(root)
    results: list[dict[str, Any]] = []

    if not args.skip_lint:
        results.append(
            guard_venom_lint(
                root=root,
                venom_bin=args.venom_bin,
                db_dir=args.db,
                lint_json_path=args.lint_json,
                strict_workspace=args.strict_workspace_lint,
                enforce_clean_dirs=args.enforce_clean_dirs,
            )
        )
    results.append(guard_box_value_copy(root, file_cache=file_cache))
    results.append(
        guard_plugin_copy_purity(
            root,
            strict_plugins=args.strict_plugins,
            allow_known_plugin_dups=args.allow_known_plugin_dups,
            file_cache=file_cache,
        )
    )
    results.append(guard_shared_plugin_states(root, file_cache=file_cache))
    results.append(guard_blood_lint_config(root))
    results.append(
        guard_temp_view_index_projection(
            root,
            strict_temp_view=args.strict_temp_view or args.strict_workspace_lint,
            file_cache=file_cache,
        )
    )
    results.append(guard_core_plugin_dependency_hygiene(root, file_cache=file_cache))
    results.append(guard_player_manifest_purity(root, file_cache=file_cache))
    results.append(guard_custom_player_ifdef_completeness(root, file_cache=file_cache))
    results.append(
        guard_no_dormant_hot_scans(
            root,
            strict_hot_scans=args.strict_workspace_lint,
            file_cache=file_cache,
        )
    )
    results.append(guard_test_folders(root, file_cache=file_cache))
    results.append(guard_card_turns(root, file_cache=file_cache))
    results.append(guard_file_loc_ratchet(root, strict_file_loc=args.strict_file_loc, file_cache=file_cache))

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
