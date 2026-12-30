#!/usr/bin/env python3
"""Writes the shaders of the renderer into Venom, which cannot read a file while it compiles.

    python3 scripts/shader_texts.py          update the embedded shader sources
    python3 scripts/shader_texts.py --check  fail if that file is not what the shaders give

Run it after a change to a file in packages/render/shaders or packages/world/shaders. A test
of the renderer compares both as well.
"""
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
OUT = ROOT / "packages/render/src/shader_files.blood"
FOLDERS = (("", "packages/render/shaders"), ("WORLD_", "packages/world/shaders/illumination"))
KEPT = ("// oe:", "// pe-authoring-only:")
# Words that WGSL keeps for later. A shader that names something so is refused by the graphics
# card only, and with it every picture. `binding_array` is an extension of some of them.
RESERVED = frozenset("""
NULL Self abstract active alignas alignof as asm asm_fragment async attribute auto await become
cast catch class co_await co_return co_yield coherent column_major common compile
compile_fragment concept const_cast consteval constexpr constinit crate debugger decltype delete
demote demote_to_helper do dynamic_cast enum explicit export extends extern external fallthrough
filter final finally friend from fxgroup get goto groupshared highp impl implements import inline
instanceof interface layout lowp macro macro_rules match mediump meta mod module move mut mutable
namespace new nil noexcept noinline nointerpolation non_coherent noncoherent noperspective null
nullptr of operator package packoffset partial pass patch pixelfragment precise precision
premerge priv protected pub public readonly ref regardless register reinterpret_cast require
resource restrict self set shared sizeof smooth snorm static static_assert static_cast std
subroutine super target template this thread_local throw trait try type typedef typeid typename
typeof union unless unorm unsafe unsized use using varying virtual volatile wgsl where with
writeonly yield
""".split())


def bare(text):
    """The text without line comments and the spaces before them. Every line keeps its number.
    Block comments stay, because they mark where the renderer puts code."""
    out, i, deep = [], 0, 0
    while i < len(text):
        two = text[i:i + 2]
        if two == "/*" or (deep and two == "*/"):
            deep += 1 if two == "/*" else -1
            out.append(two)
            i += 2
        elif two == "//" and not deep and not text.startswith(KEPT, i):
            while out and out[-1] == " ":
                out.pop()
            end = text.find("\n", i)
            i = len(text) if end < 0 else end
        else:
            out.append(text[i])
            i += 1
    return "".join(out)


def reserved(text):
    """The first reserved word in a shader and its line, or None. Comments may say anything."""
    code = re.sub(r"/\*.*?\*/|//[^\n]*", lambda m: "\n" * m.group().count("\n"), text, flags=re.S)
    for word in re.finditer(r"[A-Za-z_]\w*", code):
        if word.group() in RESERVED:
            return word.group(), code.count("\n", 0, word.start()) + 1
    return None


def written(folders=FOLDERS, namespace="pe_render"):
    parts = ["/// The shaders of the renderer without their comments. `scripts/shader_texts.py` writes this\n"
             "/// file from the `.wgsl` files. Change those, then run it.\n"
             f"namespace {namespace}\n"]
    names = []
    for prefix, folder in folders:
        for path in sorted((ROOT / folder).glob("*.wgsl")):
            name = "WGSL_" + prefix + path.stem.replace("-", "_").upper()
            text = bare(path.read_text(encoding="utf-8"))
            if found := reserved(text):
                sys.exit(f"{path.relative_to(ROOT)}:{found[1]} uses `{found[0]}`, which WGSL reserves")
            if '"#' in text:
                sys.exit(f"{path} holds the end mark of a raw string")
            parts.append(f'pub const {name}: str = r#"{text}"#\n')
            names.append((f"{folder}/{path.name}", name))
    rows = "".join(f'    ("{path}", {name}),\n' for path, name in names)
    parts.append(f"/// Every shader above with its file.\npub const WGSL_FILES: [(str, str); {len(names)}] = [\n{rows}]\n")
    return "\n".join(parts)


def material_library():
    """Keep material comments and whitespace intact. Program cache keys include them."""
    path = ROOT / "packages/world/src/game_material_texts.blood"
    source = (ROOT / "packages/world/shaders/stdlib.wgsl").read_text(encoding="utf-8")
    mark = 'pub const MATERIAL_STDLIB: str = r#"'
    before, found, rest = path.read_text(encoding="utf-8").partition(mark)
    _, end, after = rest.partition('"#')
    if not found or not end or '"#' in source:
        sys.exit("cannot embed the material standard library in its raw string")
    return path, before + mark + source + end + after


if __name__ == "__main__":
    files = [(OUT, written()), material_library()]
    for plugin in ("destruction", "ocean", "path-tracer", "ray-tracing", "ui", "vsm"):
        folder = ROOT / "plugins" / plugin
        files.append((folder / "src/shader_files.blood",
                      written((("", f"plugins/{plugin}/shaders"),), f"pe_{plugin.replace('-', '_')}")))
    files.append((ROOT / "plugins/vegetation/src/pressure_shaders.blood",
                  written((("PRESSURE_", "plugins/vegetation/shaders/pressure"),), "pe_vegetation")))
    for out, text in files:
        if "--check" in sys.argv[1:]:
            # Universal-newline reads hide CRLF inside raw shader strings. The
            # player specializes these strings using exact multiline marks.
            if not out.exists() or out.read_bytes() != text.encode("utf-8"):
                sys.exit(f"{out.relative_to(ROOT)} is old: run python3 scripts/shader_texts.py")
        else:
            out.write_bytes(text.encode("utf-8"))
