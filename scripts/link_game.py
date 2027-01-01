"""Statically bind a pure Venom game and its packages to a player in an isolated workspace.

Set PE_LINK_GAME to a JSON manifest (`link.json`), a project directory (or its
`game.json`), or a standalone pure-Venom package directory when running
native.sh or wasm.sh. Only the builder chooses packages. A runtime project
cannot select local paths.

Auto-discovery precedence (matching `pe_script.DevLink.discover`):
1. Explicit `link.json` manifest file.
2. Project-local `<project>/link.json` or `<project>/scripts/link.json`.
3. Convention `package.blood` discovery under `<project>` (depth <= 3,
   matching gameplay package and optional `ui/config.json` `"entry": "venom:<pkg>"`).
4. Single-file / multi-file `scripts/` auto-package (`*.venom` / `*.blood`,
   excluding `*_tests.*`), supporting both JSON state (`enter` + `step`) and
   recorded / private state (`enter_recorded` / `report` / `level()`).

With "level": true (or auto-detected `pub fn level()`), the package exports a
pure level() -> Level constructor. start/enter_recorded, step and report then
receive Level by read-only view as their first argument. Only State, streams
and call sites are part of tick rollback. A fork still owns its level, and an
independent player builds its own copy.
"""
import argparse
import contextlib
from contextvars import ContextVar
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import stat
import tempfile


SKIP_SCAN_DIRS = {"target", "node_modules", "dist", "build", "tests", "export_tests"}
RESERVED_SCRIPT_NAMESPACES = {"std", "pe", "pe_game_entry", "pe_menu_entry", "pe_linked", "blood", "world"}
WORLD_HOOKS = ("on_timer", "on_message", "on_sequence", "on_reload", "migrate")
WORLD_HOOK_EVENTS = {
    "on_timer": "Timer",
    "on_message": "Message",
    "on_sequence": "Note",
    "on_reload": "",
}
BEHAVIOR_HOOK_EVENTS = (
    ("on_spawn", ""), ("on_start", ""), ("on_enable", ""), ("on_disable", ""),
    ("on_destroy", ""), ("on_tick", ""), ("on_batch", "all"),
    ("on_message", "Message"), ("on_timer", "Timer"), ("on_contact", "Contact"),
    ("on_trigger", "Contact"), ("on_marker", "Note"), ("on_sequence", "Note"),
    ("on_decide", ""), ("on_decide_batch", "all"), ("on_reload", ""),
)
BEHAVIOR_HOOK_NAMES = {name for name, _ in BEHAVIOR_HOOK_EVENTS} | {"migrate"}

CONFINED_FORBIDDEN_WORDS = {
    "provide", "extern", "allow_ffi", "asm", "black_box", "dbg",
    "Unsafe", "unsafe", "Package", "Workspace", "test",
}
CONFINED_ALLOWED_ATTRS = {
    "derive", "inline", "overflow", "caller", "deterministic", "repr", "must_use", "cold",
}
CONFINED_ALLOWED_STD = {
    "json", "text", "bytes", "num", "math", "f16", "f32", "f64",
    "u8", "u16", "u32", "u64", "u128", "i8", "i16", "i32", "i64", "i128",
    "bool", "slice", "iter", "sort", "hash", "pod", "simd", "deterministic",
    "Vec", "Map", "Set", "IdSet", "SlotMap", "Option", "Result", "Json",
    "Copy", "Clone", "Eq", "Ord", "Ordering", "Hash", "Show", "Storable",
    "Discard", "Default", "Pod", "Box", "NotFound", "Malformed",
    "Range", "InclusiveRange", "Iter", "Worklist", "Site",
}
CONFINED_ALLOWED_MEM = {"replace", "take", "swap"}


def write_utf8_lf(path, text):
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("w", encoding="utf-8", newline="\n") as fh:
        fh.write(text)


def checked(value, pattern, key):
    if not isinstance(value, str) or not re.fullmatch(pattern, value):
        raise ValueError(f"Invalid {key} in linked game manifest")
    return value


def script_namespace(name):
    out = []
    if name and "0" <= name[0] <= "9":
        out.append("s_")
    for ch in name:
        if ch.isalnum() or ch == "_":
            out.append(ch if ord(ch) < 128 else "_")
        else:
            out.append("_")
    text = "".join(out)
    if text in ("std", "pe", "pe_game_entry", "blood", "world"):
        return f"{text}_script"
    return text


def plain_head(text):
    lines = text.splitlines(keepends=True)
    i = 0
    while i < len(lines) and lines[i].startswith("///"):
        lines[i] = "//" + lines[i][3:]
        i += 1
    return "".join(lines)


# In directive mode the lexer can skip ordinary tokens altogether.
_RUNTIME_TOKENS = re.compile(r"""//|/\*|(?<!\w)b?r#*"|["']""")
_WITNESS_TAG = "pe-contact-witnesses"


def _strip_comments_and_strings_tokens(src, *, directives=None):
    """Tokenize Venom/Blood source while skipping comments, strings, raw strings, and char literals."""
    toks = []
    n = len(src)
    i = 0
    line = 1
    while i < n:
        if directives is not None:
            match = _RUNTIME_TOKENS.search(src, i)
            if not match:
                break
            i = match.start()
        c = src[i]
        if c == "\n":
            line += 1
            i += 1
            continue
        if c in " \t\r":
            i += 1
            continue
        if c == "/" and i + 1 < n and src[i + 1] == "/":
            start = i
            i += 2
            while i < n and src[i] != "\n":
                i += 1
            if directives is not None and src.startswith("// #", start):
                comment = src[start:i].rstrip()
                if comment in (f"// #if {_WITNESS_TAG}", f"// #endif {_WITNESS_TAG}"):
                    begin = src.rfind("\n", 0, start) + 1
                    if not src[begin:start].strip(" \t"):
                        directives.append((begin, min(i + 1, n), comment.startswith("// #if ")))
            continue
        if c == "/" and i + 1 < n and src[i + 1] == "*":
            i += 2
            while i + 1 < n and not (src[i] == "*" and src[i + 1] == "/"):
                if src[i] == "\n":
                    line += 1
                i += 1
            i = i + 2 if i + 1 < n else n
            continue
        # Raw strings r#"..."# or r"..."
        if c in ("r", "b") and (src[i:i + 2] in ('r"', 'r#', 'br')):
            j = i + (2 if src[i:i + 2] == "br" else 1)
            hashes = 0
            while j < n and src[j] == "#":
                hashes += 1
                j += 1
            if j < n and src[j] == '"':
                j += 1
                while j < n:
                    if src[j] == "\n":
                        line += 1
                    if src[j] == '"':
                        if src[j + 1:j + 1 + hashes] == "#" * hashes:
                            j += 1 + hashes
                            break
                    j += 1
                i = j
                continue
        if c == '"':
            block = src[i:i + 3] == '"""'
            i += 3 if block else 1
            while i < n:
                if src[i] == "\n":
                    line += 1
                if src[i] == "\\" and i + 1 < n:
                    i += 2
                    continue
                if src[i] == "$" and i + 1 < n and src[i + 1] == "$":
                    i += 2
                    continue
                if src[i] == "$" and i + 1 < n and src[i + 1] == "{":
                    # Parse interpolated code hole into tokens as well (confinement checks inside ${...}).
                    i += 2
                    hole_depth = 0
                    while i < n:
                        hc = src[i]
                        if hc == "\n":
                            line += 1
                            i += 1
                        elif hc in " \t\r":
                            i += 1
                        elif hc == "}":
                            if hole_depth == 0:
                                i += 1
                                break
                            hole_depth -= 1
                            toks.append(("}", line, False))
                            i += 1
                        elif hc == "{":
                            hole_depth += 1
                            toks.append(("{", line, False))
                            i += 1
                        elif hc.isalpha() or hc == "_":
                            s = i
                            while i < n and (src[i].isalnum() or src[i] == "_"):
                                i += 1
                            toks.append((src[s:i], line, True))
                        elif hc.isdigit():
                            s = i
                            while i < n and (src[i].isalnum() or src[i] == "_"):
                                i += 1
                            toks.append((src[s:i], line, False))
                        else:
                            toks.append((hc, line, False))
                            i += 1
                    continue
                if src[i] == '"':
                    if not block:
                        i += 1
                        break
                    if src[i:i + 3] == '"""':
                        i += 3
                        break
                i += 1
            continue
        if c == "'":
            i += 3 if (i + 1 < n and src[i + 1] == "\\") else 2
            while i < n and src[i] not in ("'", "\n"):
                i += 1
            if i < n and src[i] == "'":
                i += 1
            continue
        if c.isalpha() or c == "_":
            s = i
            while i < n and (src[i].isalnum() or src[i] == "_"):
                i += 1
            toks.append((src[s:i], line, True))
            continue
        if c.isdigit():
            s = i
            while i < n and (src[i].isalnum() or src[i] == "_"):
                i += 1
            toks.append((src[s:i], line, False))
            continue
        toks.append((c, line, False))
        i += 1
    return toks


def confine_script_source(label, text):
    toks = _strip_comments_and_strings_tokens(text)
    n = len(toks)
    depth = 0
    i = 0
    while i < n:
        tok, line, is_word = toks[i]
        if tok == "{":
            depth += 1
        elif tok == "}" and depth > 0:
            depth -= 1
        dotted = i > 0 and toks[i - 1][0] == "."
        if depth == 0 and is_word and not dotted and tok == "namespace":
            if i + 1 < n and toks[i + 1][2]:
                ns = toks[i + 1][0]
                if not re.fullmatch(r"[a-zA-Z_][a-zA-Z_0-9]*", ns) or ns in RESERVED_SCRIPT_NAMESPACES:
                    raise ValueError(f"{label}:{line}: a script may not declare reserved namespace `{ns}`")
                i += 2
                continue
        if is_word and not dotted and tok in CONFINED_FORBIDDEN_WORDS:
            raise ValueError(f"{label}:{line}: a script may not use `{tok}`")
        if tok == "Unsafe":
            raise ValueError(f"{label}:{line}: a script may not use `Unsafe`")
        if is_word and not dotted and tok in ("layer", "bundle") and i + 1 < n:
            ntok, nline, nword = toks[i + 1]
            if nword and nline == line and ntok not in ("in", "is"):
                raise ValueError(f"{label}:{line}: a script may not use `{tok}`")
        if tok == "@" and i + 1 < n:
            mark = toks[i + 1][0]
            if mark not in CONFINED_ALLOWED_ATTRS:
                raise ValueError(f"{label}:{line}: a script may not use `@{mark}`")
        if tok == "std" and not dotted and i + 2 < n:
            if toks[i + 1][0] != ".":
                raise ValueError(f"{label}:{line}: a script may only use `std` with a member name")
            member = toks[i + 2][0]
            if member == "mem":
                what = toks[i + 4][0] if i + 4 < n else ""
                if what not in CONFINED_ALLOWED_MEM:
                    raise ValueError(f"{label}:{line}: a script may not use `std.mem.{what}`")
            elif member in ("rand", "uuid", "time", "perf") or member not in CONFINED_ALLOWED_STD:
                raise ValueError(f"{label}:{line}: a script may not use `std.{member}`")
        i += 1


def _inspect_fn_params(toks, open_paren):
    n = len(toks)
    if open_paren >= n or toks[open_paren][0] != "(":
        return 0, False, False
    depth = angle = bracket = 0
    count = 0
    saw_token = False
    has_frame = False
    has_lent = False
    i = open_paren + 1
    while i < n:
        tok, _, is_word = toks[i]
        if tok == "(":
            depth += 1
        elif tok == ")":
            if depth == 0:
                break
            depth -= 1
        elif tok == "<":
            angle += 1
        elif tok == ">":
            if angle > 0:
                angle -= 1
        elif tok == "[":
            bracket += 1
        elif tok == "]":
            if bracket > 0:
                bracket -= 1
        elif tok == "," and depth == 0 and angle == 0 and bracket == 0:
            if saw_token:
                count += 1
                saw_token = False
            i += 1
            continue
        else:
            saw_token = True
            if is_word:
                if tok == "Frame":
                    has_frame = True
                elif tok == "Lent":
                    has_lent = True
        i += 1
    if saw_token:
        count += 1
    return count, has_frame, has_lent


def _has_json_derive_before(toks, decl_idx):
    i = decl_idx
    while i > 0:
        prev = toks[i - 1][0]
        if prev in ("pub", "priv"):
            i -= 1
            continue
        if prev == ")":
            depth = 1
            k = i - 1
            saw_json = False
            while k > 0 and depth > 0:
                k -= 1
                tk, _, is_word = toks[k]
                if tk == ")":
                    depth += 1
                elif tk == "(":
                    depth -= 1
                elif is_word and tk == "Json":
                    saw_json = True
            if k >= 2 and toks[k - 1][0] == "derive" and toks[k - 2][0] == "@":
                if saw_json:
                    return True
                i = k - 2
                continue
            if k >= 2 and toks[k - 2][0] == "@":
                i = k - 2
                continue
            break
        if i >= 2 and toks[i - 2][0] == "@":
            i -= 2
            continue
        break
    return False


def inspect_venom_source(text):
    toks = _strip_comments_and_strings_tokens(text)
    n = len(toks)
    info = {
        "declared_ns": None,
        "pub_symbols": [],
        "has_state_struct": False,
        "state_is_json": False,
        "has_level_struct": False,
        "has_params_struct": False,
        "has_level_fn": False,
        "has_start": False,
        "start_params": 0,
        "has_enter_recorded": False,
        "enter_recorded_params": 0,
        "enter_recorded_raw": False,
        "has_step": False,
        "step_params": 0,
        "step_has_frame": False,
        "has_report": False,
        "report_params": 0,
        "has_menu_view": False,
        "has_menu_handle": False,
        "world_hooks": [],
        "behavior_funcs": [],
    }
    depth = 0
    i = 0
    while i < n:
        tok, _, is_word = toks[i]
        if tok == "{":
            depth += 1
            i += 1
            continue
        if tok == "}":
            if depth > 0:
                depth -= 1
            i += 1
            continue
        if depth != 0 or not is_word or (i > 0 and toks[i - 1][0] == "."):
            i += 1
            continue
        if tok == "namespace" and i + 1 < n and toks[i + 1][2]:
            if info["declared_ns"] is None:
                info["declared_ns"] = toks[i + 1][0]
            i += 2
            continue
        if tok == "impl":
            k = i + 1
            saw_json = False
            while k < n and toks[k][0] not in ("{", ";"):
                if toks[k][2] and toks[k][0] == "Json":
                    saw_json = True
                if saw_json and toks[k][2] and toks[k][0] == "for" and k + 1 < n and toks[k + 1][0] == "State":
                    info["state_is_json"] = True
                    break
                k += 1
            i += 1
            continue
        is_pub = i > 0 and toks[i - 1][0] == "pub"
        if tok in ("struct", "enum") and i + 1 < n and toks[i + 1][2]:
            name = toks[i + 1][0]
            if is_pub:
                if name not in info["pub_symbols"]:
                    info["pub_symbols"].append(name)
                if name == "State":
                    info["has_state_struct"] = True
                    if _has_json_derive_before(toks, i):
                        info["state_is_json"] = True
                elif name == "Level":
                    info["has_level_struct"] = True
                elif name == "Params":
                    info["has_params_struct"] = True
            i += 2
            continue
        if tok in ("const", "type") and i + 1 < n and toks[i + 1][2]:
            name = toks[i + 1][0]
            if is_pub and name not in info["pub_symbols"]:
                info["pub_symbols"].append(name)
            i += 2
            continue
        if tok == "fn" and i + 2 < n and toks[i + 1][2] and toks[i + 2][0] != ".":
            name = toks[i + 1][0]
            if is_pub:
                if name not in info["pub_symbols"]:
                    info["pub_symbols"].append(name)
                p_idx = i + 2
                if p_idx < n and toks[p_idx][0] == "<":
                    ad = 1
                    p_idx += 1
                    while p_idx < n and ad > 0:
                        if toks[p_idx][0] == "<":
                            ad += 1
                        elif toks[p_idx][0] == ">":
                            ad -= 1
                        p_idx += 1
                pcount, pframe, plent = _inspect_fn_params(toks, p_idx)
                if name == "level":
                    info["has_level_fn"] = True
                elif name == "start":
                    info["has_start"] = True
                    info["start_params"] = pcount
                elif name == "enter_recorded":
                    info["has_enter_recorded"] = True
                    info["enter_recorded_params"] = pcount
                    info["enter_recorded_raw"] = plent
                elif name == "step":
                    info["has_step"] = True
                    info["step_params"] = pcount
                    if pframe:
                        info["step_has_frame"] = True
                elif name == "report":
                    info["has_report"] = True
                    info["report_params"] = pcount
                elif name == "view" and pcount == 3:
                    info["has_menu_view"] = True
                elif name == "handle" and pcount == 4:
                    info["has_menu_handle"] = True
                if name in WORLD_HOOKS and name not in info["world_hooks"]:
                    info["world_hooks"].append(name)
                if name in BEHAVIOR_HOOK_NAMES and name not in info["behavior_funcs"]:
                    info["behavior_funcs"].append(name)
            i += 2
            continue
        i += 1
    return info


def merge_summary(dst, src):
    if dst["declared_ns"] is None and src["declared_ns"] is not None:
        dst["declared_ns"] = src["declared_ns"]
    for sym in src["pub_symbols"]:
        if sym not in dst["pub_symbols"]:
            dst["pub_symbols"].append(sym)
    for flag in ("has_state_struct", "state_is_json", "has_level_struct", "has_params_struct",
                 "has_level_fn", "has_menu_view", "has_menu_handle", "step_has_frame"):
        if src[flag]:
            dst[flag] = True
    if src["has_start"]:
        dst["has_start"] = True
        dst["start_params"] = src["start_params"]
    if src["has_enter_recorded"]:
        dst["has_enter_recorded"] = True
        dst["enter_recorded_params"] = src["enter_recorded_params"]
        dst["enter_recorded_raw"] = src["enter_recorded_raw"]
    if src["has_step"]:
        dst["has_step"] = True
        dst["step_params"] = src["step_params"]
    if src["has_report"]:
        dst["has_report"] = True
        dst["report_params"] = src["report_params"]
    for h in src["world_hooks"]:
        if h not in dst["world_hooks"]:
            dst["world_hooks"].append(h)
    for b in src["behavior_funcs"]:
        if b not in dst["behavior_funcs"]:
            dst["behavior_funcs"].append(b)
    return dst


def empty_summary():
    return inspect_venom_source("")


def text_references_qualified(other_text, ns, pub_symbols):
    if not pub_symbols or ns not in other_text:
        return False
    toks = _strip_comments_and_strings_tokens(other_text)
    n = len(toks)
    syms = set(pub_symbols)
    for i in range(n - 2):
        if toks[i][2] and toks[i][0] == ns and toks[i + 1][0] == "." and toks[i + 2][2]:
            if i > 0 and toks[i - 1][0] == ".":
                continue
            if toks[i + 2][0] in syms:
                return True
    return False


def _strip_manifest_comments(text):
    out = re.sub(r"//[^\n]*", "", text)
    out = re.sub(r"/\*.*?\*/", "", out, flags=re.S)
    return out


def parse_pure_package_manifest(manifest, expected_name=None):
    declaration = manifest.read_text(encoding="utf-8")
    clean = _strip_manifest_comments(declaration)
    name_m = re.search(r'Package\s*\{[\s\S]*?\bname\s*:\s*"([^"]+)"', clean)
    if not name_m:
        label = expected_name or str(manifest)
        raise ValueError(f"{manifest} must declare package {label}")
    name = checked(name_m.group(1), r"[a-zA-Z0-9_-]+", "package name")
    if expected_name is not None and name != expected_name:
        raise ValueError(f"{manifest} must declare package {expected_name}")
    if (not re.search(r"\bcaps\s*:\s*\[\s*\]", clean)
            or re.search(r"\b(?:ffi|allow_ffi)\s*:", clean)):
        raise ValueError(f"Linked package {name} must be pure Venom (caps: [], no ffi)")
    # Verify any declared `Dep { ..., caps: [...] }` also uses empty caps.
    for dep_m in re.finditer(r"Dep\s*\{([^}]*)\}", clean):
        body = dep_m.group(1)
        caps_m = re.search(r"\bcaps\s*:\s*\[([^\]]*)\]", body)
        if caps_m and caps_m.group(1).strip():
            raise ValueError(f"Linked package {name} must be pure Venom (caps: [], no ffi)")
    deps = []
    for dep_m in re.finditer(r'Dep\s*\{[^}]*\bname\s*:\s*"([^"]+)"', clean):
        d = dep_m.group(1)
        if d not in deps:
            deps.append(d)
    return name, deps, declaration


def _collect_pkg_sources(root, name):
    src_dir = root / "src"
    if not src_dir.is_dir():
        raise ValueError(f"No sources for {name}")
    sources = sorted(
        p for p in src_dir.rglob("*.blood")
        if not p.name.endswith("_tests.blood")
        and not any(part.startswith(".") or part in SKIP_SCAN_DIRS for part in p.relative_to(root).parts)
    )
    if not sources:
        raise ValueError(f"No sources for {name}")
    return sources


def _scan_convention_packages(project_root):
    found = []

    def walk(cur, depth):
        if depth > 3:
            return
        manifest = cur / "package.blood"
        if depth >= 1 and manifest.is_file() and (cur / "src").is_dir():
            name, deps, decl = parse_pure_package_manifest(manifest)
            sources = _collect_pkg_sources(cur, name)
            summary = empty_summary()
            primary_ns = menu_ns = first_ns = None
            file_map = {f"{name}/package.blood": decl.encode("utf-8")}
            for src in sources:
                text = src.read_text(encoding="utf-8")
                rel = src.relative_to(cur).as_posix()
                file_map[f"{name}/{rel}"] = text.encode("utf-8")
                s = inspect_venom_source(text)
                dns = s["declared_ns"]
                if dns:
                    if first_ns is None:
                        first_ns = dns
                    if (s["has_step"] or s["has_enter_recorded"]) and primary_ns is None:
                        primary_ns = dns
                    if (s["has_menu_view"] or s["has_menu_handle"]) and menu_ns is None:
                        menu_ns = dns
                merge_summary(summary, s)
            primary_ns = primary_ns or first_ns
            menu_ns = menu_ns or first_ns
            rel_dir = cur.relative_to(project_root).as_posix()
            found.append({
                "name": name,
                "root": cur,
                "rel_dir": rel_dir,
                "deps": deps,
                "files": file_map,
                "summary": summary,
                "primary_ns": primary_ns,
                "menu_ns": menu_ns,
                "is_gameplay": bool((summary["has_step"] or summary["has_enter_recorded"]) and primary_ns),
                "is_menu": bool(summary["has_menu_view"] and summary["has_menu_handle"] and menu_ns),
            })
            return
        if depth == 3:
            return
        try:
            children = sorted(cur.iterdir(), key=lambda p: p.name)
        except OSError:
            return
        for child in children:
            if child.name.startswith(".") or child.name in SKIP_SCAN_DIRS:
                continue
            if child.is_dir():
                walk(child, depth + 1)

    walk(project_root, 0)
    return found


def _package_closure(pkg_by_name, root_name):
    seen = set()
    queue = [root_name]
    while queue:
        cur = queue.pop(0)
        if cur in seen or cur not in pkg_by_name:
            continue
        seen.add(cur)
        for dep in pkg_by_name[cur]["deps"]:
            if dep in pkg_by_name and dep not in seen:
                queue.append(dep)
    return sorted(seen)


def _strip_script_ext(rel_posix):
    if rel_posix.endswith(".venom"):
        base = rel_posix[:-6]
    elif rel_posix.endswith(".blood"):
        base = rel_posix[:-6]
    else:
        base = rel_posix
    return base.replace("/", "_")


def _collect_scripts_auto(scripts_root):
    raw = []

    def walk(cur, depth):
        if depth > 4:
            return
        if depth >= 1 and (cur / "package.blood").is_file():
            return
        try:
            children = sorted(cur.iterdir(), key=lambda p: p.name)
        except OSError:
            return
        for child in children:
            if child.name.startswith(".") or child.name in SKIP_SCAN_DIRS:
                continue
            if child.is_dir():
                walk(child, depth + 1)
            elif child.is_file():
                is_venom = child.name.endswith(".venom") and not child.name.endswith("_tests.venom")
                is_blood = (child.name.endswith(".blood")
                            and not child.name.endswith("_tests.blood")
                            and child.name != "package.blood")
                if not (is_venom or is_blood):
                    continue
                rel = child.relative_to(scripts_root).as_posix()
                text = child.read_text(encoding="utf-8")
                raw.append({
                    "place": child,
                    "rel_path": rel,
                    "stem": _strip_script_ext(rel),
                    "content": text,
                    "summary": inspect_venom_source(text),
                })

    if scripts_root.is_dir():
        walk(scripts_root, 0)
    return raw


# Share a single link and compact project metadata across the native digest,
# player and authoring worker. Re-read all inputs at the final source check.
_BUILD = ContextVar("pe_link_build", default=None)


@contextlib.contextmanager
def build_snapshot():
    if not os.environ.get("PE_LINK_GAME"):
        yield
        return
    token = _BUILD.set({})
    try:
        yield
    finally:
        _BUILD.reset(token)


def recheck_sources():
    cache = _BUILD.get()
    if cache is not None:
        cache.pop("link", None)


def _read_meta(path, decode=json.loads):
    data = path.read_bytes()
    cache = _BUILD.get()
    if cache is None:
        return decode(data)
    key = (decode, hashlib.sha256(data).digest())
    if key not in cache:
        cache[key] = decode(data)
    return cache[key]


def _game_meta(data):
    meta = {
        "game_id": "game",
        "rules": "game",
        "play_script": None,
        "play_package": None,
        "sdk": {},
        "menu_entry_pkg": None,
        "features": "",
    }
    if data is not None:
        gv = json.loads(data)
        if isinstance(gv, dict):
            if isinstance(gv.get("id"), str) and gv["id"]:
                meta["game_id"] = gv["id"]
            if isinstance(gv.get("rules"), str) and gv["rules"]:
                meta["rules"] = gv["rules"]
            play = gv.get("play")
            if isinstance(play, dict):
                if isinstance(play.get("script"), str) and play["script"].strip():
                    meta["play_script"] = play["script"].strip()
                if isinstance(play.get("package"), str) and play["package"].strip():
                    meta["play_package"] = play["package"].strip()
                if isinstance(play.get("sdk"), dict):
                    meta["sdk"] = play["sdk"]
                physics = play.get("physics")
                if isinstance(physics, dict):
                    mask = physics.get("contactWitnessLayers", 0)
                    if type(mask) is not int or not 0 <= mask <= 0xffffffff:
                        raise ValueError("contactWitnessLayers needs a u32 layer mask")
                    meta["features"] = _WITNESS_TAG if mask else ""
    return meta


def _read_game_meta(project_root):
    path = project_root / "game.json"
    return _read_meta(path, _game_meta).copy() if path.is_file() else _game_meta(None)


def _read_project_meta(project_root):
    meta = _read_game_meta(project_root)
    ui_path = project_root / "ui" / "config.json"
    if ui_path.is_file():
        try:
            uv = _read_meta(ui_path)
            if isinstance(uv, dict) and isinstance(uv.get("entry"), str) and uv["entry"].startswith("venom:"):
                mpkg = uv["entry"][6:]
                if re.fullmatch(r"[a-zA-Z0-9_-]+", mpkg):
                    meta["menu_entry_pkg"] = mpkg
        except ValueError:
            pass
    return meta


def _extract_linked_hint(text):
    for line in text.splitlines():
        s = line.strip()
        if s.startswith("// @linked "):
            parts = s[11:].strip().split()
            if parts and re.fullmatch(r"[a-zA-Z0-9_-]+", parts[0]):
                return parts[0]
    return None


class Link:
    def __init__(self, path):
        path = Path(path).resolve(strict=True)
        self.origin = "explicit"
        self.state_mode = "recorded"
        self.use_enter_recorded = False
        self.enter_recorded_raw = False
        self.init_takes_level = False
        self.step_takes_level = False
        self.report_takes_level = False
        self.has_start = True
        self.has_report = True
        self.has_state_struct = True
        self.world_hooks = []
        self.behaviors = []
        self.menu = None
        self.menu_namespace = None
        self.level = False
        self.files = {}
        # Where each of them is in the project
        self.places = {}
        self.features = os.environ.get("_PE_LINK_FEATURES", "")
        if self.features not in ("", _WITNESS_TAG):
            raise ValueError(f"Unsupported linked player features: {self.features}")
        self.runtime_sources = {}

        if path.is_file() and path.name != "game.json":
            self._init_from_manifest(path, origin="explicit")
        elif path.is_file() and path.name == "game.json":
            self._init_from_project_dir(path.parent)
        elif path.is_dir():
            self._init_from_dir(path)
        else:
            raise ValueError(f"Unsupported PE_LINK_GAME path: {path}")

        self._finalize_digest()
        # Never change a script, DevLink package hash, or recording identity to
        # select a player. Verify the same compiled product key as world.
        self.product = self.script().strip()
        self.player_key = self.digest
        if self.features:
            product = f"pe-linked-player-v1\n{self.features}\n{self.product}"
            self.player_key = hashlib.sha256(product.encode("utf-8")).hexdigest()
            self.product = f"// @product {self.features} {self.player_key}"

    def _apply_summary(self, summary, explicit_state=None, explicit_level=None):
        detected_level = explicit_level if explicit_level is not None else bool(summary["has_level_fn"])
        if explicit_state is not None:
            detected_state = explicit_state
        elif (detected_level or summary["has_enter_recorded"] or summary["has_report"]
              or (summary["has_state_struct"] and not summary["state_is_json"])):
            detected_state = "recorded"
        else:
            detected_state = "json"
        if detected_level and detected_state == "json":
            raise ValueError('Linked manifest cannot combine "level": true with "state": "json"')

        self.level = detected_level
        self.state_mode = detected_state
        self.use_enter_recorded = bool(summary["has_enter_recorded"])
        self.enter_recorded_raw = bool(summary["enter_recorded_raw"])
        self.has_start = bool(summary["has_start"])
        self.has_report = bool(summary["has_report"])
        self.has_state_struct = bool(summary["has_state_struct"])
        if detected_level:
            if summary["has_enter_recorded"]:
                self.init_takes_level = summary["enter_recorded_params"] >= 1
            elif summary["has_start"]:
                self.init_takes_level = summary["start_params"] >= 1
            else:
                self.init_takes_level = False
            self.step_takes_level = (summary["step_params"] >= 3) or (not summary["has_step"])
            self.report_takes_level = (summary["report_params"] >= 2) or (not summary["has_report"])
        else:
            self.init_takes_level = False
            self.step_takes_level = False
            self.report_takes_level = False
        self.world_hooks = list(summary["world_hooks"])

    def _init_from_manifest(self, path, origin="explicit"):
        self.origin = origin
        config = _read_meta(path)
        # Exports already selected features from the stored revision. An
        # ordinary command-line build reads only project metadata here.
        if "_PE_LINK_FEATURES" not in os.environ and path.name == "link.json":
            project = path.parent
            if project.name == "scripts" and not (project / "game.json").is_file():
                project = project.parent
            self.features = _read_game_meta(project)["features"]
        self.game = checked(config["game"], r"[a-zA-Z0-9_.-]+", "game")
        self.rules = checked(config["rules"], r"[a-zA-Z0-9_.-]+", "rules")
        self.package = checked(config["package"], r"[a-zA-Z0-9_-]+", "package")
        self.namespace = checked(config["namespace"], r"[a-zA-Z_][a-zA-Z_0-9]*", "namespace")
        if "menu" in config:
            m = config["menu"]
            if not isinstance(m, dict):
                raise ValueError("Linked menu needs a package and namespace")
            self.menu = checked(m.get("package"), r"[a-zA-Z0-9_-]+", "menu package")
            self.menu_namespace = checked(m.get("namespace"), r"[a-zA-Z_][a-zA-Z_0-9]*", "menu namespace")
        level = config.get("level", False)
        if not isinstance(level, bool):
            raise ValueError("Linked level must be a boolean")
        explicit_state = None
        if "state" in config:
            st = config["state"]
            if st not in ("json", "recorded"):
                raise ValueError('Linked state must be "json" or "recorded"')
            explicit_state = st
        entries = config["packages"]
        if not isinstance(entries, dict) or self.package not in entries:
            raise ValueError("Linked game package missing from packages")
        if self.menu and self.menu not in entries:
            raise ValueError("Linked menu package missing from packages")
        game_summary = empty_summary()
        for key, rel in entries.items():
            name = checked(key, r"[a-zA-Z0-9_-]+", "package name")
            root = (path.parent / rel).resolve(strict=True)
            manifest = root / "package.blood"
            _, _, declaration = parse_pure_package_manifest(manifest, expected_name=name)
            sources = _collect_pkg_sources(root, name)
            for source in [manifest, *sources]:
                data = source.read_bytes()
                self.files[f"{name}/{source.relative_to(root).as_posix()}"] = data
                self.places[f"{name}/{source.relative_to(root).as_posix()}"] = source
                if name == self.package and source != manifest:
                    s = inspect_venom_source(data.decode("utf-8"))
                    if s["declared_ns"] is None or s["declared_ns"] == self.namespace:
                        merge_summary(game_summary, s)
        self._apply_summary(game_summary, explicit_state=explicit_state, explicit_level=level)

    def _init_from_dir(self, root):
        # Tier 2: `<dir>/link.json` or `<dir>/scripts/link.json`
        for cand in (root / "link.json", root / "scripts" / "link.json"):
            if cand.is_file():
                self._init_from_manifest(cand, origin="project-manifest")
                return
        # Standalone package directory
        if (root / "package.blood").is_file() and (root / "src").is_dir() and not (root / "game.json").is_file():
            self._init_from_standalone_package(root)
            return
        self._init_from_project_dir(root)

    def _init_from_standalone_package(self, root):
        self.origin = "convention-packages"
        manifest = root / "package.blood"
        name, _, decl = parse_pure_package_manifest(manifest)
        sources = _collect_pkg_sources(root, name)
        summary = empty_summary()
        primary_ns = first_ns = None
        self.files[f"{name}/package.blood"] = decl.encode("utf-8")
        for src in sources:
            text = src.read_text(encoding="utf-8")
            self.files[f"{name}/{src.relative_to(root).as_posix()}"] = text.encode("utf-8")
            self.places[f"{name}/{src.relative_to(root).as_posix()}"] = src
            s = inspect_venom_source(text)
            if s["declared_ns"]:
                if first_ns is None:
                    first_ns = s["declared_ns"]
                if (s["has_step"] or s["has_enter_recorded"]) and primary_ns is None:
                    primary_ns = s["declared_ns"]
            merge_summary(summary, s)
        ns = primary_ns or first_ns
        if not ns:
            raise ValueError(f"Package {name} at {root} declares no namespace")
        self.game = checked(name, r"[a-zA-Z0-9_.-]+", "game")
        self.rules = "game"
        self.package = name
        self.namespace = checked(ns, r"[a-zA-Z_][a-zA-Z_0-9]*", "namespace")
        self._apply_summary(summary)

    def _init_from_project_dir(self, project_root):
        # Tier 2: project-local `link.json` / `scripts/link.json`
        for cand in (project_root / "link.json", project_root / "scripts" / "link.json"):
            if cand.is_file():
                self._init_from_manifest(cand, origin="project-manifest")
                return

        meta = _read_project_meta(project_root)
        if "_PE_LINK_FEATURES" not in os.environ:
            self.features = meta["features"]
        self.game = checked(meta["game_id"], r"[a-zA-Z0-9_.-]+", "game")
        self.rules = checked(meta["rules"], r"[a-zA-Z0-9_.-]+", "rules")

        # Tier 3: convention `package.blood` discovery under project_root (depth <= 3)
        local_pkgs = _scan_convention_packages(project_root)
        pkg_by_name = {p["name"]: p for p in local_pkgs}

        menu_pkg = None
        if meta["menu_entry_pkg"] and meta["menu_entry_pkg"] in pkg_by_name:
            menu_pkg = pkg_by_name[meta["menu_entry_pkg"]]
            if not menu_pkg["menu_ns"]:
                raise ValueError(f"Menu package {menu_pkg['name']} declares no namespace")
            self.menu = menu_pkg["name"]
            self.menu_namespace = checked(menu_pkg["menu_ns"], r"[a-zA-Z_][a-zA-Z_0-9]*", "menu namespace")

        rules_text = ""
        for ext in (".venom", ".blood"):
            rp = project_root / "scripts" / f"{self.rules}{ext}"
            if rp.is_file():
                rules_text = rp.read_text(encoding="utf-8")
                break
        linked_hint = _extract_linked_hint(rules_text)

        game_pkg = None
        if local_pkgs:
            if linked_hint and linked_hint in pkg_by_name:
                game_pkg = pkg_by_name[linked_hint]
            if game_pkg is None:
                for hint in (meta["play_package"], meta["play_script"]):
                    if hint and hint in pkg_by_name and (menu_pkg is None or hint != menu_pkg["name"]):
                        game_pkg = pkg_by_name[hint]
                        break
            if game_pkg is None:
                candidates = [
                    p for p in local_pkgs
                    if p["is_gameplay"] and (menu_pkg is None or p["name"] != menu_pkg["name"])
                ]
                if len(candidates) == 1:
                    game_pkg = candidates[0]
                elif len(candidates) > 1:
                    preferred = [
                        p for p in candidates
                        if p["name"] in ("game", self.game, f"{self.game}-game")
                        or p["rel_dir"] in ("game", "packages/game")
                    ]
                    if len(preferred) == 1:
                        game_pkg = preferred[0]
                    else:
                        names = ", ".join(p["name"] for p in candidates)
                        raise ValueError(
                            f"Ambiguous gameplay packages in {project_root}: {names} "
                            "(add link.json or `// @linked <pkg>` to disambiguate)"
                        )

        if game_pkg is not None:
            self.origin = "convention-packages"
            self.package = game_pkg["name"]
            self.namespace = checked(game_pkg["primary_ns"], r"[a-zA-Z_][a-zA-Z_0-9]*", "namespace")
            keep = set(_package_closure(pkg_by_name, game_pkg["name"]))
            if menu_pkg is not None:
                keep.update(_package_closure(pkg_by_name, menu_pkg["name"]))
            for pname in sorted(keep):
                self._take(pkg_by_name[pname])
            game_summary = empty_summary()
            for fname, raw_bytes in sorted(game_pkg["files"].items()):
                if fname.endswith(".blood") and "/src/" in fname:
                    s = inspect_venom_source(raw_bytes.decode("utf-8"))
                    if s["declared_ns"] is None or s["declared_ns"] == self.namespace:
                        merge_summary(game_summary, s)
            self._apply_summary(game_summary)
            return

        # Tier 4: single-file / multi-file `scripts/` auto-package
        self._init_from_scripts_auto(project_root, meta, pkg_by_name, menu_pkg)

    def _take(self, package):
        """Adds a package that was found in the folders of the project."""
        self.files.update(package["files"])
        for name in package["files"]:
            self.places[name] = package["root"] / name.split("/", 1)[1]

    def _init_from_scripts_auto(self, project_root, meta, pkg_by_name, menu_pkg):
        self.origin = "scripts-auto"
        raw_files = _collect_scripts_auto(project_root / "scripts")
        play_script = meta["play_script"]

        def resolve_main_idx():
            if play_script:
                clean = play_script.replace("\\", "/")
                trimmed = clean[8:] if clean.startswith("scripts/") else clean
                for idx, rf in enumerate(raw_files):
                    if rf["rel_path"] == trimmed or rf["stem"] == trimmed:
                        return idx
            for want in (f"{self.rules}.venom", f"{self.rules}.blood"):
                for idx, rf in enumerate(raw_files):
                    if rf["rel_path"] == want:
                        return idx
            for idx, rf in enumerate(raw_files):
                if rf["stem"] == self.rules:
                    return idx
            return None

        main_idx = resolve_main_idx()
        if main_idx is None and play_script:
            cand = (project_root / play_script).resolve()
            if cand.is_file():
                text = cand.read_text(encoding="utf-8")
                clean = play_script.replace("\\", "/")
                raw_files.append({
                    "place": cand,
                    "rel_path": clean,
                    "stem": _strip_script_ext(clean),
                    "content": text,
                    "summary": inspect_venom_source(text),
                })
                main_idx = len(raw_files) - 1
        if main_idx is None:
            raise ValueError(f"No discoverable Venom scripts or packages found in {project_root}")

        for rf in raw_files:
            confine_script_source(f"scripts/{rf['rel_path']}", rf["content"])

        sdk_behaviors = []
        raw_beh = meta["sdk"].get("behaviors") if isinstance(meta["sdk"], dict) else None
        if isinstance(raw_beh, dict):
            for bname in sorted(raw_beh.keys()):
                bcfg = raw_beh[bname]
                if isinstance(bcfg, dict) and isinstance(bcfg.get("script"), str):
                    sdk_behaviors.append((bname, bcfg["script"]))
        behavior_stems = {script for _, script in sdk_behaviors}

        main_ns = raw_files[main_idx]["summary"]["declared_ns"] or script_namespace(self.rules)
        file_ns = []
        for idx, rf in enumerate(raw_files):
            if rf["summary"]["declared_ns"]:
                file_ns.append(rf["summary"]["declared_ns"])
            elif idx == main_idx:
                file_ns.append(main_ns)
            elif rf["stem"] in behavior_stems:
                file_ns.append(script_namespace(rf["stem"]))
            else:
                own_ns = script_namespace(rf["stem"])
                qualified = any(
                    j != idx and text_references_qualified(
                        raw_files[j]["content"], own_ns, rf["summary"]["pub_symbols"]
                    )
                    for j in range(len(raw_files))
                )
                collides = (
                    (rf["summary"]["has_state_struct"] and raw_files[main_idx]["summary"]["has_state_struct"])
                    or rf["summary"]["has_params_struct"]
                )
                file_ns.append(own_ns if (qualified or collides) else main_ns)

        combined_main = empty_summary()
        for idx, rf in enumerate(raw_files):
            if file_ns[idx] == main_ns:
                merge_summary(combined_main, rf["summary"])
        if not combined_main["has_step"] and not combined_main["has_enter_recorded"]:
            raise ValueError(
                f"scripts/{raw_files[main_idx]['rel_path']}: world script needs `pub fn step(...)` or `pub fn enter_recorded(...)`"
            )

        self.behaviors = []
        for bname, bscript in sdk_behaviors:
            bi = next((i for i, rf in enumerate(raw_files) if rf["stem"] == bscript), None)
            if bi is None:
                raise ValueError(f"behavior {bname}: missing script {bscript}")
            if bi == main_idx:
                raise ValueError(f"behavior {bname}: {bscript} is the world script")
            bsum = raw_files[bi]["summary"]
            self.behaviors.append({
                "name": bname,
                "script": bscript,
                "ns": file_ns[bi],
                "has_state": bsum["has_state_struct"],
                "has_params": bsum["has_params_struct"],
                "funcs": list(bsum["behavior_funcs"]),
            })

        self.package = "scripts"
        self.namespace = checked(main_ns, r"[a-zA-Z_][a-zA-Z_0-9]*", "namespace")
        self.files["scripts/package.blood"] = (
            'Package { name: "scripts", caps: [], deps: [Dep { name: "pe-play", caps: [] }] }\n'
        ).encode("utf-8")
        for idx, rf in enumerate(raw_files):
            staged_text = (
                rf["content"]
                if rf["summary"]["declared_ns"]
                else f"namespace {file_ns[idx]}; {plain_head(rf['content'])}\n"
            )
            rel = rf["rel_path"]
            staged_name = f"scripts/src/{rel}" if rel.endswith(".blood") else f"scripts/src/{rel}.blood"
            self.files[staged_name] = staged_text.encode("utf-8")
            self.places[staged_name] = rf["place"]

        if menu_pkg is not None:
            for pname in _package_closure(pkg_by_name, menu_pkg["name"]):
                self._take(pkg_by_name[pname])

        self._apply_summary(combined_main)

    def _finalize_digest(self):
        digest = hashlib.sha256()
        digest.update(json.dumps([self.game, self.rules, self.package, self.namespace]).encode())
        if self.menu:
            digest.update(json.dumps([self.menu, self.menu_namespace]).encode())
        if self.level:
            digest.update(b"level-v1")
        if self.state_mode == "json":
            digest.update(b"state-json-v1")
        for filename, data in sorted(self.files.items()):
            digest.update(filename.encode() + b"\0" + hashlib.sha256(data).digest())
        self.digest = digest.hexdigest()
        self.directive = f"// @linked {self.package} {self.digest}"
        if self.menu:
            self.directive += f"\n// @menu venom:{self.menu}"

    def _state_type(self):
        return f"{self.namespace}.State" if self.has_state_struct else "pe.Plain"

    def _recorded_calls(self):
        ns = self.namespace
        st = self._state_type()
        if self.level:
            if self.use_enter_recorded:
                init_call = f"{ns}.enter_recorded(level)" if self.init_takes_level else f"{ns}.enter_recorded()"
            elif self.has_start:
                init_call = f"{ns}.start(level)" if self.init_takes_level else f"{ns}.start()"
            else:
                init_call = f"{st} {{}}"
            step_call = (f"{ns}.step(s.level[0], mut s.state, mut frame)"
                         if self.step_takes_level else f"{ns}.step(mut s.state, mut frame)")
            if self.has_report:
                report_call = (f"{ns}.report(s.level[0], s.state)"
                               if self.report_takes_level else f"{ns}.report(s.state)")
            else:
                report_call = '"{}"'
            return init_call, step_call, report_call
        if self.use_enter_recorded:
            init_call = f"{ns}.enter_recorded()"
        elif self.has_start:
            init_call = f"{ns}.start()"
        else:
            init_call = f"{st} {{}}"
        step_call = f"{ns}.step(mut s, mut frame)"
        report_call = f"{ns}.report(s)" if self.has_report else '"{}"'
        return init_call, step_call, report_call

    def script(self):
        ns = self.namespace
        st = self._state_type()
        if self.state_mode == "json":
            start_expr = f"{ns}.start()" if self.has_start else f"{st} {{}}"
            return (
                f"{self.directive}\n"
                f"pub fn start() -> {st} {{ {start_expr} }}\n"
                f"pub fn step(mut s: {st}, mut frame: pe.Frame) {{ {ns}.step(mut s, mut frame) }}\n"
            )
        init_call, step_call, report_call = self._recorded_calls()
        if self.level:
            return f"""{self.directive}
pub struct Session {{ priv level: Vec<{ns}.Level>, priv state: {st} }}
pub fn start() -> Session {{
    let level = {ns}.level()
    let state = {init_call}
    Session {{ level: [move level], state: move state }}
}}
pub fn step(mut s: Session, mut frame: pe.Frame) {{ {step_call} }}
pub fn report(s: Session) -> str {{ {report_call} }}
"""
        return f"""{self.directive}
pub fn start() -> {st} {{ {init_call} }}
pub fn step(mut s: {st}, mut frame: pe.Frame) {{ {step_call} }}
pub fn report(s: {st}) -> str {{ {report_call} }}
"""

    def verify_player(self, path):
        # Verify the complete rules binding, including the optional compiled
        # menu and entry points. export.native and export.web require it too.
        if self.product.encode("utf-8") not in path.read_bytes():
            raise ValueError(f"The player does not contain the requested linked game {self.digest}")

    def _json_source_body(self):
        ns = self.namespace
        st = self._state_type()
        start_expr = f"{ns}.start()" if self.has_start else f"{st} {{}}"
        lines = [
            f"fn root_hooks() -> pe.WorldHooks<{st}> {{",
            f"    let h = pe.WorldHooks.of<{st}>(",
            f"        {{ => {start_expr} }},",
            f"        {{ mut s: {st}, mut f: pe.Frame => {ns}.step(mut s, mut f) }})",
        ]
        for hname, hevent in WORLD_HOOK_EVENTS.items():
            if hname not in self.world_hooks:
                continue
            params = f", move e: pe.{hevent}" if hevent else ""
            args = ", e" if hevent else ""
            lines.append(
                f"    h.{hname} = .Some({{ mut s: {st}, mut f: pe.Frame{params} => {ns}.{hname}(mut s, mut f{args}) }})"
            )
        if "migrate" in self.world_hooks:
            lines.append(
                f"    h.migrate = .Some({{ move old: std.json.Value, from: u32 => {ns}.migrate(old, from) }})"
            )
        lines.append("    h")
        lines.append("}")
        for idx, b in enumerate(self.behaviors):
            bs = f"{b['ns']}.State" if b["has_state"] else "pe.Plain"
            bp = f"{b['ns']}.Params" if b["has_params"] else "pe.Plain"
            lines.append(f"fn hooks_{idx}() -> pe.Hooks<{bs}, {bp}> {{")
            lines.append(f"    let h = pe.Hooks.none<{bs}, {bp}>()")
            for hname, hevent in BEHAVIOR_HOOK_EVENTS:
                if hname not in b["funcs"]:
                    continue
                if hevent == "all":
                    first, params, args = f"Vec<pe.Own<{bs}, {bp}>>", "", ""
                elif hevent:
                    first, params, args = f"pe.Own<{bs}, {bp}>", f", move e: pe.{hevent}", ", e"
                else:
                    first, params, args = f"pe.Own<{bs}, {bp}>", "", ""
                lines.append(
                    f"    h.{hname} = .Some({{ mut o: {first}, mut f: pe.Frame{params} => {b['ns']}.{hname}(mut o, mut f{args}) }})"
                )
            if "migrate" in b["funcs"]:
                lines.append(
                    f"    h.migrate = .Some({{ move old: std.json.Value, from: u32 => {b['ns']}.migrate(old, from) }})"
                )
            lines.append("    h")
            lines.append("}")
        lines.append("priv struct Source {")
        lines.append(f"    root: pe.World<{st}>")
        for idx, b in enumerate(self.behaviors):
            bs = f"{b['ns']}.State" if b["has_state"] else "pe.Plain"
            bp = f"{b['ns']}.Params" if b["has_params"] else "pe.Plain"
            lines.append(f"    cast_{idx}: pe.Cast<{bs}, {bp}>")
        lines.append("}")
        lines.append("fn Source.new() -> Source {")
        lines.append("    Source {")
        lines.append(f"        root: pe.World.new<{st}>()")
        for idx, b in enumerate(self.behaviors):
            bs = f"{b['ns']}.State" if b["has_state"] else "pe.Plain"
            bp = f"{b['ns']}.Params" if b["has_params"] else "pe.Plain"
            lines.append(f"        cast_{idx}: pe.Cast.new<{bs}, {bp}>()")
        lines.append("    }")
        lines.append("}")
        lines.append("impl pe.Game for Source {")
        lines.append("    fn enter(mut s: Source, move l: pe.Lent) -> i64 {")
        lines.append("        let m = l.call.module")
        lines.append("        if l.call.mode == pe.MODE_ABOUT {")
        lines.append("            let list: Vec<str> = []")
        for idx, b in enumerate(self.behaviors):
            lines.append(f"            list.push(hooks_{idx}().about({json.dumps(b['name'])}))")
        lines.append("            return pe.tell_about(l, list)")
        lines.append("        }")
        lines.append("        if m == 0u32 { return s.root.enter(move l, root_hooks()) }")
        for idx in range(len(self.behaviors)):
            lines.append(f"        if m == {idx + 1}u32 {{ return s.cast_{idx}.enter(move l, hooks_{idx}()) }}")
        lines.append("        -1i64")
        lines.append("    }")
        lines.append("}")
        return "\n".join(lines) + "\n"

    def _pe_linked_manifest(self, old):
        needle = "deps: ["
        if old.count(needle) != 1:
            raise ValueError("Unexpected pe-linked dependencies")
        return old.replace(needle, needle + '\n        Dep { name: "' + self.package + '", caps: [] }')

    def _pe_linked_source(self):
        ns = self.namespace
        state = "Session" if self.level else self._state_type()
        if self.state_mode == "json":
            source_body = self._json_source_body()
        elif self.enter_recorded_raw:
            source_body = (
                f"priv struct Source {{ root: pe.World<{state}> }}\n"
                f"fn Source.new() -> Source {{ Source {{ root: pe.World.new<{state}>() }} }}\n"
                f"impl pe.Game for Source {{\n"
                f"    fn enter(mut s: Source, move l: pe.Lent) -> i64 {{\n"
                f"        {ns}.enter_recorded(mut s.root, move l)\n"
                f"    }}\n"
                f"}}\n"
            )
        else:
            source_body = (
                f"priv struct Source {{ root: pe.World<{state}> }}\n"
                f"fn Source.new() -> Source {{ Source {{ root: pe.World.new<{state}>() }} }}\n"
                f"impl pe.Game for Source {{\n"
                f"    fn enter(mut s: Source, move l: pe.Lent) -> i64 {{\n"
                f"        s.root.enter_recorded(move l, start, step, report)\n"
                f"    }}\n"
                f"}}\n"
            )
        return f'''/// Generated from the build-time project manifest.
namespace pe_linked

priv const GAME: str = "{self.game}"
priv const RULES: str = "{self.rules}"
priv const DIRECTIVE: str = r#"{self.product}"#

{self.script()}
{source_body}'''

    def _pe_linked_checkpoint(self):
        ns = self.namespace
        return f"""/// Generated from the build-time project manifest. Game hooks only
/// receive a read-only view of the level. Keep the live level across
/// checkpoints, including a failed restore. Explicit drops release it.
namespace pe_linked

priv fn take_level(mut source: Source) -> Vec<{ns}.Level> {{
    let .Some(s) = source.root.state.take() else {{ return [] }}
    let level = std.mem.take(mut s.level)
    source.root.state = .Some(move s)
    level
}}
priv fn put_level(mut source: Source, move level: Vec<{ns}.Level>) {{
    let .Some(s) = source.root.state.take() else {{ return }}
    // A checkpoint can outlive the run it was taken from.
    if level.is_empty() {{ level.push({ns}.level()) }}
    s.level = move level
    source.root.state = .Some(move s)
}}
fn copy_source(mut program: pe.BuiltIn<Source>) -> Source {{
    let level = take_level(mut program.game)
    let copy = program.game.clone()
    put_level(mut program.game, move level)
    move copy
}}
fn receive_source(mut program: pe.BuiltIn<Source>, move source: Source) {{
    let level = take_level(mut program.game)
    program.game = move source
    put_level(mut program.game, move level)
}}
fn keep_source(mut program: pe.BuiltIn<Source>) -> u64 {{
    let level = take_level(mut program.game)
    let kept = program.keep()
    put_level(mut program.game, move level)
    kept
}}
fn restore_source(mut program: pe.BuiltIn<Source>, kept: u64) -> bool {{
    let level = take_level(mut program.game)
    let ok = program.back(kept)
    put_level(mut program.game, move level)
    ok
}}
"""

    def _pe_menu_manifest(self, old):
        needle = "deps: ["
        if old.count(needle) != 1:
            raise ValueError("Unexpected pe-menu dependencies")
        return old.replace(needle, needle + '\n        Dep { name: "' + self.menu + '", caps: [] }')

    def _pe_menu_linked(self):
        ns = self.menu_namespace
        return f'''/// Generated from the build-time project manifest.
namespace pe_menu

priv const ENTRY: str = "venom:{self.menu}"

priv fn linked_view(game: std.json.Value, frame: std.json.Value, state: std.json.Value) -> Vec<interface.Piece> {{
    {ns}.view(game, frame, state)
}}

priv fn linked_handle(
    event: std.json.Value, game: std.json.Value, frame: std.json.Value, mut state: std.json.Value,
) -> Vec<std.json.Value> {{
    {ns}.handle(event, game, frame, mut state)
}}
'''

    def player_sources(self, root, package):
        """Filter linked engine sources during the ordinary checkout digest pass."""
        import player_sources
        self.runtime_sources.clear()
        if _WITNESS_TAG in self.features.split(","):
            return player_sources.digests(root, [package])
        return {package: player_sources.digest(root, package, observe=self._runtime_source)}

    def _runtime_source(self, name, raw):
        if not name.startswith("packages/world/src/") or not name.endswith(".blood"):
            return
        if b"pe-contact-witnesses" not in raw:
            return
        text = raw.decode("utf-8")
        marks = []
        _strip_comments_and_strings_tokens(text, directives=marks)
        if not marks:
            return
        out, depth, keep = [], 0, 0
        for start, end, opening in marks:
            if opening:
                if depth == 0:
                    out.append(text[keep:start])
                depth += 1
            else:
                if depth == 0:
                    raise ValueError(f"{name}: unmatched #endif {_WITNESS_TAG}")
                depth -= 1
                keep = end
        if depth:
            raise ValueError(f"{name}: missing #endif {_WITNESS_TAG}")
        out.append(text[keep:])
        self.runtime_sources[name] = "".join(out).encode("utf-8")

    def overlay_files(self, source_root):
        """Return `{rel_posix: bytes}` for linked packages and generated glue files.

        Reads the stock `pe-linked` / `pe-menu` manifests from `source_root` without mutating it,
        enabling direct incremental stage syncs with zero throwaway temp copies.
        """
        source_root = Path(source_root)
        packages = source_root / "packages"
        for name in {key.split("/")[0] for key in self.files}:
            if (packages / name).exists():
                raise FileExistsError(f"Linked package {name} collides with existing engine package")
        files = {f"packages/{filename}": data for filename, data in self.files.items()}
        files.update(self.runtime_sources)
        if self.menu:
            menu_manifest = (packages / "pe-menu/package.blood").read_text(encoding="utf-8")
            files["packages/pe-menu/package.blood"] = (
                self._pe_menu_manifest(menu_manifest).replace("\r\n", "\n").encode("utf-8")
            )
            files["packages/pe-menu/src/linked.blood"] = (
                self._pe_menu_linked().replace("\r\n", "\n").encode("utf-8")
            )
        linked_manifest = (packages / "pe-linked/package.blood").read_text(encoding="utf-8")
        files["packages/pe-linked/package.blood"] = (
            self._pe_linked_manifest(linked_manifest).replace("\r\n", "\n").encode("utf-8")
        )
        if self.level and self.state_mode == "recorded" and not self.enter_recorded_raw:
            files["packages/pe-linked/src/checkpoint.blood"] = (
                self._pe_linked_checkpoint().replace("\r\n", "\n").encode("utf-8")
            )
        files["packages/pe-linked/src/source.blood"] = (
            self._pe_linked_source().replace("\r\n", "\n").encode("utf-8")
        )
        return files

    def install(self, stage):
        packages = stage / "packages"
        for name in {key.split("/")[0] for key in self.files}:
            (packages / name).mkdir(exist_ok=False)
        for filename, data in self.files.items():
            out = packages / filename
            out.parent.mkdir(parents=True, exist_ok=True)
            out.write_bytes(data)
        if self.menu:
            self.install_menu(packages / "pe-menu")
        link = packages / "pe-linked"
        manifest = link / "package.blood"
        write_utf8_lf(manifest, self._pe_linked_manifest(manifest.read_text(encoding="utf-8")))
        if self.level and self.state_mode == "recorded" and not self.enter_recorded_raw:
            self.install_level(link)
        write_utf8_lf(link / "src/source.blood", self._pe_linked_source())

    def install_level(self, root):
        write_utf8_lf(root / "src/checkpoint.blood", self._pe_linked_checkpoint())

    def install_menu(self, root):
        manifest = root / "package.blood"
        write_utf8_lf(manifest, self._pe_menu_manifest(manifest.read_text(encoding="utf-8")))
        write_utf8_lf(root / "src/linked.blood", self._pe_menu_linked())


def configured():
    path = os.environ.get("PE_LINK_GAME")
    if not path:
        return None
    cache = _BUILD.get()
    if cache is None:
        return Link(path)
    if "link" not in cache or cache["link"][0] != path:
        cache["link"] = (path, Link(path))
    return cache["link"][1]


def _same(one, two):
    if one.is_symlink() or two.is_symlink():
        return one.is_symlink() and two.is_symlink() and os.readlink(one) == os.readlink(two)
    return two.is_file() and one.stat().st_size == two.stat().st_size and one.read_bytes() == two.read_bytes()


def renew(new, stage):
    """Make `stage` hold the files of `new`. One that is the same stays untouched, and so does `target`."""
    wanted = set()
    for folder, dirs, files in os.walk(new):
        here = Path(folder)
        links = [name for name in dirs if (here / name).is_symlink()]
        for name in [*files, *links]:
            path = here / name
            rel = path.relative_to(new)
            wanted.add(rel)
            wanted.update(rel.parents)
            old = stage / rel
            if _same(path, old):
                continue
            if old.is_dir() and not old.is_symlink():
                shutil.rmtree(old)
            for parent in reversed(list(rel.parents)[:-1]):
                if (stage / parent).is_symlink() or (stage / parent).is_file():
                    (stage / parent).unlink()
            old.parent.mkdir(parents=True, exist_ok=True)
            os.replace(path, old)
    for folder, dirs, files in os.walk(stage):
        here = Path(folder)
        if here == stage:
            dirs[:] = [name for name in dirs if name != "target"]
        for name in [*files, *dirs]:
            path = here / name
            if path.relative_to(stage) in wanted:
                continue
            if path.is_dir() and not path.is_symlink():
                shutil.rmtree(path)
                dirs.remove(name)
            else:
                path.unlink()


def _remove_dest(dst):
    try:
        st = dst.lstat()
    except FileNotFoundError:
        return
    if stat.S_ISDIR(st.st_mode):
        shutil.rmtree(dst)
    else:
        try:
            dst.unlink()
        except PermissionError:
            dst.chmod(0o600)
            dst.unlink()


def _prepare_parents(stage, rel):
    for parent in reversed(list(rel.parents)[:-1]):
        p = stage / parent
        try:
            st = p.lstat()
        except FileNotFoundError:
            continue
        if not stat.S_ISDIR(st.st_mode):
            p.unlink()
    (stage / rel).parent.mkdir(parents=True, exist_ok=True)


def sync_stage(root, stage, entries, *, generated=None, ignore_dirs=()):
    """Incrementally sync `entries` from `root` plus `generated` overlays directly into `stage`.

    - Regular engine files use an O(stat) `(st_size, st_mtime_ns)` fast path with `shutil.copy2`
      so unchanged engine files incur 0 bytes read/copied on repeat builds.
    - Symlinks compare `os.readlink`.
    - `generated` overlays (`{rel_posix: bytes}`) override any engine path and compare bytes so
      untouched generated/linked files never bump mtime.
    - Stale files/dirs in `stage` (excluding top-level `target/`) are pruned.
    """
    root = Path(root)
    stage = Path(stage)
    stage.mkdir(parents=True, exist_ok=True)
    ignore_set = set(ignore_dirs)
    generated_map = {Path(rel): data for rel, data in (generated or {}).items()}
    wanted = set()
    synced = set()
    stats = {"copied": 0, "skipped": 0, "written": 0, "pruned": 0}

    def sync_entry_path(src, rel):
        wanted.add(rel)
        wanted.update(rel.parents)
        if rel in generated_map or rel in synced:
            return
        synced.add(rel)
        dst = stage / rel
        src_st = src.lstat()
        try:
            dst_st = dst.lstat()
        except FileNotFoundError:
            dst_st = None
        if stat.S_ISLNK(src_st.st_mode):
            target = os.readlink(src)
            if dst_st is not None and stat.S_ISLNK(dst_st.st_mode) and os.readlink(dst) == target:
                stats["skipped"] += 1
                return
            if dst_st is not None:
                _remove_dest(dst)
            _prepare_parents(stage, rel)
            os.symlink(target, dst)
            stats["copied"] += 1
            return
        if (
            dst_st is not None
            and stat.S_ISREG(dst_st.st_mode)
            and dst_st.st_size == src_st.st_size
            and dst_st.st_mtime_ns == src_st.st_mtime_ns
        ):
            stats["skipped"] += 1
            return
        if dst_st is not None:
            _remove_dest(dst)
        _prepare_parents(stage, rel)
        shutil.copy2(src, dst)
        stats["copied"] += 1

    for entry in entries:
        rel_entry = Path(entry)
        src_entry = root / rel_entry
        try:
            entry_st = src_entry.lstat()
        except FileNotFoundError:
            continue
        if stat.S_ISDIR(entry_st.st_mode):
            for folder, dirs, files in os.walk(src_entry):
                here = Path(folder)
                rel_dir = here.relative_to(root)
                wanted.add(rel_dir)
                wanted.update(rel_dir.parents)
                dst_dir = stage / rel_dir
                try:
                    dst_dir_st = dst_dir.lstat()
                except FileNotFoundError:
                    dst_dir_st = None
                if dst_dir_st is None or not stat.S_ISDIR(dst_dir_st.st_mode):
                    if dst_dir_st is not None:
                        _remove_dest(dst_dir)
                    _prepare_parents(stage, rel_dir)
                    dst_dir.mkdir(parents=True, exist_ok=True)
                sym_dirs = []
                next_dirs = []
                for name in dirs:
                    if name in ignore_set:
                        continue
                    if (here / name).is_symlink():
                        sym_dirs.append(name)
                    else:
                        next_dirs.append(name)
                dirs[:] = next_dirs
                for name in (*files, *sym_dirs):
                    path = here / name
                    sync_entry_path(path, path.relative_to(root))
        else:
            sync_entry_path(src_entry, rel_entry)

    for rel, data in sorted(generated_map.items()):
        wanted.add(rel)
        wanted.update(rel.parents)
        dst = stage / rel
        try:
            dst_st = dst.lstat()
        except FileNotFoundError:
            dst_st = None
        if (
            dst_st is not None
            and stat.S_ISREG(dst_st.st_mode)
            and dst_st.st_size == len(data)
            and dst.read_bytes() == data
        ):
            stats["skipped"] += 1
            continue
        if dst_st is not None:
            _remove_dest(dst)
        _prepare_parents(stage, rel)
        dst.write_bytes(data)
        stats["written"] += 1

    for folder, dirs, files in os.walk(stage):
        here = Path(folder)
        if here == stage:
            dirs[:] = [name for name in dirs if name != "target"]
        for name in [*files, *dirs]:
            path = here / name
            if path.relative_to(stage) in wanted:
                continue
            if path.is_dir() and not path.is_symlink():
                shutil.rmtree(path)
                dirs.remove(name)
            else:
                path.unlink()
            stats["pruned"] += 1

    return stats


@contextlib.contextmanager
def _stage_lock(root, link, kind):
    stage = Path(root) / "target/games" / link.game / "build" / kind
    stage.mkdir(parents=True, exist_ok=True)
    with (stage.parent / f".{kind}.lock").open("a+b") as lock:
        if os.name == "nt":
            import windows_build
            windows_build.lock(lock)
        else:
            import fcntl
            fcntl.flock(lock, fcntl.LOCK_EX)
        yield stage


@contextlib.contextmanager
def lasting_sync(root, link, kind, entries, *, generated=None, ignore_dirs=(), after_sync=None):
    """Persistent linked-game build directory synced directly from `root` without a temp copy."""
    with _stage_lock(root, link, kind) as stage:
        sync_stage(root, stage, entries, generated=generated, ignore_dirs=ignore_dirs)
        if after_sync is not None:
            after_sync(stage)
        yield stage


@contextlib.contextmanager
def lasting_stage(root, link, kind, fill):
    """The folder in which the player of a game is compiled, the same one for every build.

    Venom keeps what it compiled beside the sources it belongs to, and a stock checkout is no place for a
    game's. A new folder each time would mean to compile everything again. `fill` writes the sources into an
    empty folder, and what differs from the last build goes into this one. A second build waits for the first.
    """
    with _stage_lock(root, link, kind) as stage:
        with tempfile.TemporaryDirectory(dir=stage.parent, prefix=f".{kind}.") as new:
            fill(Path(new))
            renew(Path(new), stage)
        yield stage


@contextlib.contextmanager
def native_workspace(root, sources, kind="native", *, link=None):
    if link is None:
        link = configured()
    if not link:
        yield root
        return
    generated = link.overlay_files(root) if isinstance(link, Link) else None
    after_sync = None if isinstance(link, Link) else link.install
    with lasting_sync(
        root,
        link,
        kind,
        sources,
        generated=generated,
        ignore_dirs=("target", ".git", ".cache"),
        after_sync=after_sync,
    ) as stage:
        yield stage


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--script", metavar="PATH", required=True,
                        help="Print the source binding for scripts/<rules>.venom from a link.json, project dir, or game.json")
    args = parser.parse_args()
    print(Link(args.script).script(), end="")
