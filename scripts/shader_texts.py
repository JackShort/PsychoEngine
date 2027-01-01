#!/usr/bin/env python3
"""Writes the shaders of the renderer into Venom, which cannot read a file while it compiles.

    python3 scripts/shader_texts.py [--write]  update the embedded shader sources
    python3 scripts/shader_texts.py --check    fail if generated files do not match the shaders

Run it after a change to a file in packages/render/shaders, packages/world/shaders or the shaders
of a plugin that is named below. A test of the renderer compares both as well.
"""
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
OUT = ROOT / "packages/render/src/shader_files.blood"
RENDER_SHADERS_DIR = ROOT / "packages/pe-render-shaders/src"
RENDER_SHADERS_NS = "pe_render_shaders"
MAX_CHUNK_LINES = 720
MAX_FILE_LINES = 800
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


def _check_shader_text(rel_path, text):
    if found := reserved(text):
        sys.exit(f"{rel_path}:{found[1]} uses `{found[0]}`, which WGSL reserves")
    if '"#' in text:
        sys.exit(f"{rel_path} holds the end mark of a raw string")


def split_texts(const_name, text, vis="pub ", marks="#"):
    """`(pieces, joined)` of a text: `[(name, item)]` of at most MAX_CHUNK_LINES lines each, and the
    item that joins them at compile time. A short text is one piece, and `joined` is None."""
    if f'"{marks}' in text:
        sys.exit(f"{const_name} holds the end mark of a raw string")
    lines = text.splitlines(keepends=True)
    if len(lines) <= MAX_CHUNK_LINES:
        return [(const_name, f'{vis}const {const_name}: str = r{marks}"{text}"{marks}\n')], None
    pieces = []
    for idx, i in enumerate(range(0, len(lines), MAX_CHUNK_LINES)):
        chunk = "".join(lines[i:i + MAX_CHUNK_LINES])
        name = f"{const_name}_PART_{idx}"
        pieces.append((name, f'priv const {name}: str = r{marks}"{chunk}"{marks}\n'))
    interp = "".join(f"${{{name}}}" for name, _ in pieces)
    return pieces, f'{vis}const {const_name}: str = "{interp}"\n'


def limited(generated):
    """The files `{Path: str}`, if none is longer than a source file may be."""
    for path, body in generated.items():
        line_count = body.count("\n")
        if line_count > MAX_FILE_LINES:
            sys.exit(f"generated {path.relative_to(ROOT)} has {line_count} lines (limit {MAX_FILE_LINES})")
    return generated


def split_shader_files(out_dir, file_prefix, namespace, items, generator_script,
                       what="Embedded WGSL source for", how=" without line comments", source="`.wgsl` file",
                       vis="pub ", marks="#"):
    """Emit `<= MAX_FILE_LINES`-LOC `.blood` files for `(slug, const_name, rel_path, text)` items.

    Shaders with `<= MAX_CHUNK_LINES` lines become a single raw string literal; larger shaders are
    split on line boundaries into `priv const <NAME>_PART_<k>` chunk files folded at compile time
    via `"${...}"` const interpolation so every generated `.blood` file stays strictly `<= 800` LOC.
    """
    generated = {}

    def add(name, about, body):
        path = out_dir / f"{file_prefix}{name}.blood"
        if path in generated:
            sys.exit(f"two texts want the file {path.relative_to(ROOT)}")
        generated[path] = (
            f"/// {about}.\n"
            f"/// `{generator_script}` writes this file. Change the {source}, then run it.\n"
            f"namespace {namespace}\n\n{body}"
        )

    for slug, const_name, rel_path, text in items:
        if rel_path.endswith(".wgsl"):
            _check_shader_text(rel_path, text)
        pieces, joined = split_texts(const_name, text, vis, marks)
        total = len(pieces)
        if joined is None:
            add(slug, f"{what} `{rel_path}`{how}", pieces[0][1])
            continue
        for idx, (_, body) in enumerate(pieces):
            add(f"{slug}_part_{idx}", f"Chunk {idx + 1}/{total} of `{rel_path}`{how}", body)
        add(slug, f"{what} `{rel_path}`{how} ({total} chunks)", joined)
    return limited(generated)


def sync_generated_dir(out_dir, glob_pattern, expected, check_only, refresh_cmd):
    """Verify or write `expected` (`{Path: str}`) and reject/remove stale files matching `glob_pattern`."""
    expected_set = set(expected.keys())
    existing = sorted(out_dir.glob(glob_pattern)) if out_dir.exists() else []
    stale = [p for p in existing if p not in expected_set]
    if check_only:
        if stale:
            names = ", ".join(str(p.relative_to(ROOT)) for p in stale)
            sys.exit(f"stale generated file(s) ({names}): run {refresh_cmd}")
        for out, text in sorted(expected.items()):
            # Universal-newline reads hide CRLF inside raw shader strings. The
            # player specializes these strings using exact multiline marks.
            if not out.exists() or out.read_bytes() != text.encode("utf-8"):
                sys.exit(f"{out.relative_to(ROOT)} is old: run {refresh_cmd}")
    else:
        out_dir.mkdir(parents=True, exist_ok=True)
        for p in stale:
            p.unlink()
        for out, text in sorted(expected.items()):
            raw = text.encode("utf-8")
            # Preserve mtime on unchanged files so incremental compiler caching skips them.
            if not out.exists() or out.read_bytes() != raw:
                out.write_bytes(raw)


def render_shader_outputs(folders=FOLDERS):
    """Return `(leaf_files, shim_text)` for `packages/pe-render-shaders/src/wgsl_*.blood`
    and the thin forwarding shim `packages/render/src/shader_files.blood`."""
    items = []
    names = []
    for prefix, folder in folders:
        for path in sorted((ROOT / folder).glob("*.wgsl")):
            stem = path.stem.replace("-", "_")
            slug = (prefix.lower() + stem)
            const_name = "WGSL_" + prefix + stem.upper()
            rel_path = f"{folder}/{path.name}"
            text = bare(path.read_text(encoding="utf-8"))
            items.append((slug, const_name, rel_path, text))
            names.append((rel_path, const_name))

    leaf_files = split_shader_files(
        RENDER_SHADERS_DIR, "wgsl_", RENDER_SHADERS_NS, items, "scripts/shader_texts.py"
    )
    rows = "".join(f'    ("{rel_path}", {const_name}),\n' for rel_path, const_name in names)
    leaf_files[RENDER_SHADERS_DIR / "wgsl_files.blood"] = (
        "/// Manifest of all embedded renderer WGSL sources. `scripts/shader_texts.py` writes\n"
        "/// this file from the `.wgsl` files. Change those, then run it.\n"
        f"namespace {RENDER_SHADERS_NS}\n\n"
        f"/// Every shader above with its file.\n"
        f"pub const WGSL_FILES: [(str, str); {len(names)}] = [\n{rows}]\n"
    )

    reexports = "".join(
        f"pub const {const_name}: str = {RENDER_SHADERS_NS}.{const_name}\n"
        for _, const_name in names
    )
    shim_text = (
        "/// Thin forwarding shim to `packages/pe-render-shaders`. `scripts/shader_texts.py`\n"
        "/// writes this file from the `.wgsl` files. Change those, then run it.\n"
        "namespace pe_render\n\n"
        f"{reexports}\n"
        f"/// Every shader above with its file.\n"
        f"pub const WGSL_FILES: [(str, str); {len(names)}] = {RENDER_SHADERS_NS}.WGSL_FILES\n"
    )
    return leaf_files, shim_text


def written(folders=FOLDERS, namespace="pe_render"):
    parts = ["/// The shaders of the renderer without their comments. `scripts/shader_texts.py` writes this\n"
             "/// file from the `.wgsl` files. Change those, then run it.\n"
             f"namespace {namespace}\n"]
    names = []
    for prefix, folder in folders:
        for path in sorted((ROOT / folder).glob("*.wgsl")):
            name = "WGSL_" + prefix + path.stem.replace("-", "_").upper()
            text = bare(path.read_text(encoding="utf-8"))
            _check_shader_text(path.relative_to(ROOT), text)
            parts.append(f'pub const {name}: str = r#"{text}"#\n')
            names.append((f"{folder}/{path.name}", name))
    rows = "".join(f'    ("{path}", {name}),\n' for path, name in names)
    parts.append(f"/// Every shader above with its file.\npub const WGSL_FILES: [(str, str); {len(names)}] = [\n{rows}]\n")
    return "\n".join(parts)


def material_library():
    """Keep material comments and whitespace intact. Program cache keys include them."""
    source = "packages/world/shaders/stdlib.wgsl"
    text = (ROOT / source).read_text(encoding="utf-8")
    return split_shader_files(ROOT / "packages/world/src", "game_material_", "world",
                              [("stdlib", "MATERIAL_STDLIB", source, text)], "scripts/shader_texts.py",
                              what="What every material of a game may call, all of it named `oe_…`, from", how="")


SPLIT_PLUGINS = ("destruction", "displacement", "ocean", "path-tracer", "ray-tracing")
INLINE_PLUGINS = ("ui", "vsm")
# Plugins that embed their shaders with the comments: the folder, the pattern of the files, what the
# name of a folder in it becomes, and the list of all files if the generator writes one.
VERBATIM_PLUGINS = {
    "fluid-studio": ("src/shaders", "*.wgsl", {}, None),
    "fluids": ("shaders", "**/*.wgsl", {"detail": "d", "trace": "trace"}, "FLUIDS_WGSL_FILES"),
    "vfx": ("shaders", "*.wgsl", {}, None),
}

# Plugins with other names for their texts, which keep the comments as well: what the name of a file becomes.
NAMED_PLUGINS = {
    "cloth": lambda stem: "WGSL_CLOTH_" + stem.removeprefix("CLOTH_"),
    "crowds": lambda stem: stem + "_WGSL",
    "vegetation": lambda stem: "RAW_WGSL_" + stem,
    "pcg": lambda stem: "WGSL_" + stem,
}


def named_outputs(plugin):
    """Return `(src_dir, wgsl_files)` for a plugin of NAMED_PLUGINS."""
    src_dir = ROOT / "plugins" / plugin / "src"
    items = []
    for path in sorted((ROOT / "plugins" / plugin / "shaders").glob("*.wgsl")):
        stem = path.stem.replace("-", "_")
        items.append((stem.lower(), NAMED_PLUGINS[plugin](stem.upper()), path.relative_to(ROOT).as_posix(),
                      path.read_text(encoding="utf-8")))
    return src_dir, split_shader_files(src_dir, "wgsl_", f"pe_{plugin}", items, "scripts/shader_texts.py", how="")


def verbatim_outputs(plugin):
    """Return `(src_dir, wgsl_files)` for a plugin of VERBATIM_PLUGINS."""
    place, pattern, folders, listing = VERBATIM_PLUGINS[plugin]
    folder = ROOT / "plugins" / plugin / place
    namespace = f"pe_{plugin.replace('-', '_')}"
    src_dir = ROOT / "plugins" / plugin / "src"
    items, rows = [], []
    for name in sorted(p.relative_to(folder).as_posix() for p in folder.glob(pattern)):
        *parents, stem = name.removesuffix(".wgsl").split("/")
        words = [folders[parent] for parent in parents] + [re.sub(r"(?<=[a-z0-9])(?=[A-Z])", "_", stem)]
        slug = "_".join(words).replace("-", "_").lower()
        text = (folder / name).read_text(encoding="utf-8")
        items.append((slug, "WGSL_" + slug.upper(), f"plugins/{plugin}/{place}/{name}", text))
        rows.append(f'    ("{name}", WGSL_{slug.upper()}),\n')
    files = split_shader_files(src_dir, "wgsl_", namespace, items, "scripts/shader_texts.py", how="")
    if listing:
        files[src_dir / "wgsl_files.blood"] = (
            f"/// Manifest of embedded WGSL sources for `plugins/{plugin}/{place}` (`wgsl_*.blood`).\n"
            "/// `scripts/shader_texts.py` writes this file. Change the `.wgsl` files, then run it.\n"
            f"namespace {namespace}\n\n"
            f"/// Every shader above with its file.\n"
            f"pub const {listing}: [(str, str); {len(rows)}] = [\n{''.join(rows)}]\n"
        )
    return src_dir, files


def plugin_split_outputs(plugin):
    """Return `(src_dir, wgsl_files, manifest_path, manifest_text)` for a split plugin."""
    folder = f"plugins/{plugin}/shaders"
    namespace = f"pe_{plugin.replace('-', '_')}"
    src_dir = ROOT / "plugins" / plugin / "src"
    items = []
    names = []
    for path in sorted((ROOT / folder).glob("*.wgsl")):
        stem = path.stem.replace("-", "_")
        slug = stem.lower()
        const_name = "WGSL_" + stem.upper()
        rel_path = f"{folder}/{path.name}"
        text = bare(path.read_text(encoding="utf-8"))
        items.append((slug, const_name, rel_path, text))
        names.append((rel_path, const_name))
    leaf_files = split_shader_files(src_dir, "wgsl_", namespace, items, "scripts/shader_texts.py")
    rows = "".join(f'    ("{rel_path}", {const_name}),\n' for rel_path, const_name in names)
    manifest_text = (
        f"/// Manifest of embedded WGSL sources for `{folder}` (`wgsl_*.blood`).\n"
        "/// `scripts/shader_texts.py` writes this file. Change the `.wgsl` files, then run it.\n"
        f"namespace {namespace}\n\n"
        f"/// Every shader above with its file.\n"
        f"pub const WGSL_FILES: [(str, str); {len(names)}] = [\n{rows}]\n"
    )
    return src_dir, leaf_files, src_dir / "shader_files.blood", manifest_text


if __name__ == "__main__":
    check_only = "--check" in sys.argv[1:]
    render_leaf_files, render_shim = render_shader_outputs()
    sync_generated_dir(
        RENDER_SHADERS_DIR, "wgsl_*.blood", render_leaf_files, check_only, "python3 scripts/shader_texts.py"
    )

    sync_generated_dir(ROOT / "packages/world/src", "game_material_stdlib*.blood", material_library(),
                       check_only, "python3 scripts/shader_texts.py")
    for plugin in (*VERBATIM_PLUGINS, *NAMED_PLUGINS):
        src_dir, wgsl_files = (named_outputs if plugin in NAMED_PLUGINS else verbatim_outputs)(plugin)
        sync_generated_dir(src_dir, "wgsl_*.blood", wgsl_files, check_only, "python3 scripts/shader_texts.py")

    files = [(OUT, render_shim)]
    for plugin in SPLIT_PLUGINS:
        src_dir, wgsl_files, manifest_path, manifest_text = plugin_split_outputs(plugin)
        sync_generated_dir(src_dir, "wgsl_*.blood", wgsl_files, check_only, "python3 scripts/shader_texts.py")
        files.append((manifest_path, manifest_text))
    for plugin in INLINE_PLUGINS:
        folder = ROOT / "plugins" / plugin
        files.append((folder / "src/shader_files.blood",
                      written((("", f"plugins/{plugin}/shaders"),), f"pe_{plugin.replace('-', '_')}")))
    files.append((ROOT / "plugins/vegetation/src/pressure_shaders.blood",
                  written((("PRESSURE_", "plugins/vegetation/shaders/pressure"),), "pe_vegetation")))
    for out, text in files:
        raw = text.encode("utf-8")
        if check_only:
            # Universal-newline reads hide CRLF inside raw shader strings. The
            # player specializes these strings using exact multiline marks.
            if not out.exists() or out.read_bytes() != raw:
                sys.exit(f"{out.relative_to(ROOT)} is old: run python3 scripts/shader_texts.py")
        else:
            if not out.exists() or out.read_bytes() != raw:
                out.write_bytes(raw)
