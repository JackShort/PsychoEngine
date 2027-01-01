#!/usr/bin/env python3
"""Writes the recipe library into Venom as text, so that the engine can compile a model's
recipe together with it.

    python3 scripts/recipe_texts.py          publish the sandbox and stock sources
    python3 scripts/recipe_texts.py --check  verify generated libraries, guides and examples

A recipe shares the library's namespace, which lets it write `box(…)` and not `recipe.box(…)`.
So that its own functions may have any name but those of the guide, every function and constant
that the library keeps to itself gets the prefix `own_` here. A test compares both as well.
"""
import json
import re
import sys

from shader_texts import MAX_CHUNK_LINES, ROOT, limited, split_shader_files, split_texts, sync_generated_dir

SCRIPT = "scripts/recipe_texts.py"
OUT = ROOT / "targets/pe/src"
FLUID = ROOT / "plugins/fluid-studio"
MODELER = ROOT / "plugins/modeler"
LIBRARY = ROOT / "packages/recipe/src"
# The files of the stock parts, in the order of their one text.
STOCK = ("stock.blood", "stock_pipes.blood", "stock_furniture.blood")
CHAR = re.compile(r"'(\\.|[^\\'])'")
KEPT = re.compile(r"^(?:priv )?(fn|const) ([A-Za-z_0-9]+)(?=[(<:])", re.M)


def pieces(text):
    """The text cut into code and what is not code: comments, strings and characters."""
    out, start, i = [], 0, 0

    def string(i):
        """The end of a string whose first quote is at `i`. What stands in `${…}` is code."""
        nonlocal start
        i += 1
        while text[i] != '"':
            if text[i] == "\\":
                i += 2
            elif text.startswith("${", i):
                out.append((False, text[start:i + 2]))
                start = i + 2
                i = code(start, "}")
                out.append((True, text[start:i]))
                start = i
            else:
                i += 1
        return i + 1

    def code(i, end):
        nonlocal start
        deep = 0
        while i < len(text):
            if text.startswith("//", i) or text[i] == '"' or CHAR.match(text, i):
                out.append((True, text[start:i]))
                start = i
                i = string(i) if text[i] == '"' else text.index("\n", i) if text[i] == "/" else CHAR.match(text, i).end()
                out.append((False, text[start:i]))
                start = i
                continue
            if text[i] == end and deep == 0:
                return i
            deep += (text[i] == "{") - (text[i] == "}")
            i += 1
        return i

    code(0, "")
    out.append((True, text[start:]))
    return out


def library():
    """Every file of the library by its name, with the prefix on what is its own."""
    texts = {p.name: p.read_text(encoding="utf-8") for p in sorted(LIBRARY.glob("*.blood")) if not p.name.startswith("stock") and not p.name.endswith("_tests.blood")}
    calls, values = set(), set()
    for text in texts.values():
        for kind, name in KEPT.findall(text):
            (calls if kind == "fn" else values).add(name)
    call = re.compile(r"(?<![\w.])(" + "|".join(sorted(calls)) + r")(?=[(<])")
    value = re.compile(r"(?<![\w.])(" + "|".join(sorted(values)) + r")(?!\w)")
    shown = re.compile(r"(?<!\$)\$(" + "|".join(sorted(values)) + r")(?!\w)")
    return {
        name: "".join(value.sub(r"own_\1", call.sub(r"own_\1", part)) if is_code else shown.sub(r"$own_\1", part) for is_code, part in pieces(text))
        for name, text in texts.items()
    }


def written():
    """`recipe_files.blood` has the table, and `recipe_files_*.blood` have the texts. A custom build
    without the modeler leaves out all of them (targets/pe/src/custom_player.blood)."""
    items, rows = [], []
    for file, text in library().items():
        stem = file.removesuffix(".blood")
        items.append((stem, "RECIPE_" + stem.upper(), f"packages/recipe/src/{file}", text))
        rows.append(f'    ("{file}", RECIPE_{stem.upper()}),\n')
    files = split_shader_files(OUT, "recipe_files_", "pe", items, SCRIPT,
                               what="The text of", how="", source="file it names", vis="", marks="##")
    files[OUT / "recipe_files.blood"] = (
        "/// The library of recipes as text, which is in `recipe_files_*.blood`.\n"
        f"/// `{SCRIPT}` writes this file from `packages/recipe/src`. Change that, then run it.\n"
        "namespace pe\n\n"
        "/// Every text with its file.\n"
        f"pub const RECIPE_FILES: [(str, str); {len(rows)}] = [\n{''.join(rows)}]\n"
    )
    return files


def stock_source():
    """Build the native sampler and the source pinned into authored models.

    The files of the stock live outside the ordinary sandbox library. A model carries
    only the methods it uses and can still compile against its own earlier edition.
    """
    texts = [(LIBRARY / name).read_text(encoding="utf-8") for name in STOCK]
    source = "\n".join(text.split("namespace recipe\n", 1)[1].strip() for text in texts) + "\n"
    files = split_shader_files(MODELER / "src", "stock_", "pe_modeler",
                               [("source", "STOCK_SOURCE", "packages/recipe/src/stock*.blood", source)], SCRIPT,
                               what="The text of", how="", source="file it names", vis="", marks="##")

    def arg(k, param):
        default = param["value"]
        if param["type"] == "material":
            return f'{k}: stock_material(params, "{k}")'
        if param["type"] == "number":
            getter, default = "stock_num", float(default)
        else:
            getter = {"boolean": "stock_bool", "text": "stock_str"}[param["type"]]
        suffix = ".to_u32()" if param.get("whole") else ""
        return f'{k}: {getter}(params, "{k}", {json.dumps(default)}){suffix}'

    lines = [
        "/// Makes one part of the library by its name, for a sample of it.",
        f"/// `{SCRIPT}` writes this file from `packages/recipe/src/stock*.blood`. Change that, then run it.",
        "namespace pe_modeler",
        "",
        "fn stock_sample(name: str, params: Map<str, std.json.Value>) -> recipe.Report {",
        "    let result = recipe.Report {}",
        "    provide { recipe.Recipe.Live(Map.new<str, std.json.Value>()) } {",
        "        let stock = recipe.Stock {}",
    ]
    for raw in re.findall(r"^// entry (.+)$", source, re.M):
        entry = json.loads(raw)
        name = entry["name"]
        values = [arg(k, param) for k, param in entry["params"].items()]
        args = ",\n                ".join(values)
        lines.extend([
            f'        if name == "{name}" {{',
            f"            recipe.part(name, stock.{name}(",
            f"                {args}",
            "            ))",
            "        }",
        ])
    lines.extend(["        result = recipe.report()", "    }", "    result", "}", ""])
    files[MODELER / "src/stock_sample.blood"] = "\n".join(lines)
    return limited(files)


API_OUT = MODELER / "recipes/API.md"


def recipe_api():
    """Derive every public signature and option record from the code used for a build."""
    groups = (
        ("model", ("settings", "part", "pose"), "Declare parameters once. A moving part names a parent and a joint. Give each socket, part, bone and clip a stable name so revisions can refer to it."),
        ("materials", ("material",), "Paint a solid with a Material or set material on a part. A shared material resolves inside the current project. A layer changes the finish in regions selected by its masks."),
        ("shape", ("shape", "trace"), "Start with solids. Shape methods return new solids. Use .shift, .turn and .center_at for placement. Select edges with names or a typed EdgesMore record."),
        ("soft forms", ("soft",), "Blend a set of overlapping forms to make a continuous surface."),
        ("outlines", ("outline",), "Sweep a profile, loft between sections or extrude a closed outline. A profile transform acts in the two coordinates of that outline."),
        ("placing", ("place", "scatter", "vine"), "A placement is relative to a point or another surface. Use .at to look up a spot, .center_at to move a shape and .on to place its base."),
        ("helpers", ("number", "library"), "Use mm and cm for dimensions, and seeded random for repeatable variation. The same seed yields the same model on a later build."),
    )
    lines = [
        "# Recipe API", "",
        "Write a Venom file with `pub fn model() needs { Recipe }`. Every dimension is in metres and every model angle is in degrees. Y points up and the front faces −Z.", "",
        "Pass options by name after the required arguments. For example, `cylinder(0.2, 1.0, axis: .X)` takes the remaining defaults from `CylinderMore`. The listings below show the underlying option records. Omit `@caller` when calling a function. `UNSET` leaves a field unspecified.", "",
        "A point is `[x, y, z]` with floating-point coordinates. A direction such as `UP` or `RIGHT` is a vector. The corresponding axis is `.Y` or `.X`. Use `.paint` to apply a material to a shape, and `part` to add a finished shape to the model.", "",
        "## example", "",
        "```venom",
        "pub fn model() needs { Recipe } {",
        '    let w = param("width", 0.45, min: 0.3, max: 0.8)',
        '    let walnut = material("walnut", .Wood, color: "#76563c")',
        '    part("seat", box(w, 0.04, 0.45).bevel("all", 0.003).shift([0.0, 0.45, 0.0]).paint(walnut))',
        "}",
        "```", "",
    ]
    for heading, files, intro in groups:
        lines.extend(["## " + heading, "", intro, "", "```text"])
        records = []
        for stem in files:
            text = (LIBRARY / (stem + ".blood")).read_text(encoding="utf-8")
            for m in re.finditer(r"(?m)^(?:@inline )?pub fn ([\w.]+)([^(]*)(\([^)]*\))([^\n{]*)", text):
                name, generics, args, ending = m.groups()
                args = re.sub(r",?\s*@caller site: std\.Site", "", re.sub(r"\s+", " ", args)).replace(", )", ")")
                ending = ending.split(" needs ")[0].split(" fails ")[0].rstrip()
                lines.append(f"{name}{generics}{args}{ending}")
            for m in re.finditer(r"(?m)^pub (struct|enum) (\w+) \{", text):
                kind, name = m.groups()
                if kind == "struct" and not name.endswith("More") and name not in ("ClearCoat", "Sheen", "Blend"):
                    continue
                i, depth = m.end(), 1
                while depth:
                    depth += (text[i] == "{") - (text[i] == "}")
                    i += 1
                records.append(text[m.start()+4:i])
        for record in records:
            lines.extend(["", record])
        lines.extend(["```", ""])
    return "\n".join(lines)


def model_guide():
    text = (MODELER / "src/guide.md").read_text(encoding="utf-8")

    def sections(document):
        blocks = re.split(r"(?m)^## (.+)\n", document)
        return {name: body.strip() for name, body in zip(blocks[1::2], blocks[2::2])}

    api = recipe_api()
    reference = sections(api)
    own = sections(text)
    topics = {"model": text.split("\n## ", 1)[0].strip(), "model api": api.strip()}
    topics.update({"model " + key: body for key, body in own.items()})
    for key, sections_in_topic in {
        "shapes": ("shape", "soft forms", "outlines"),
        "placing": ("placing",),
        "materials": ("materials",),
        "joints": ("model",),
    }.items():
        pieces = [topics.get("model " + key, "")]
        pieces.extend(f"## {name}\n\n{reference[name]}" for name in sections_in_topic)
        if key == "materials":
            pieces.extend(f"## {name}\n\n{own[name]}" for name in ("sizes", "layers", "shared"))
        topics["model " + key] = "\n\n".join(pieces).strip()

    listing = ['Read `guide "model example crate"` for a complete recipe, or use any of these names.', ""]
    for path in sorted((MODELER / "recipes").glob("*.venom")):
        source = path.read_text(encoding="utf-8")
        name = path.stem.replace("_", " ")
        listing.append(f"- `{name}` {source.splitlines()[0].lstrip('/ ')}")
        topics["model example " + name] = source
    topics["model examples"] = "\n".join(listing)

    return guide_files(topics)


def guide_files(topics):
    """One constant for each topic, in files by kind, and the function that finds a topic."""
    about = {
        "api": "The guide to the recipe API, as `recipes/API.md` has it",
        "examples": "The complete example programs of the modeler's guide, from `recipes/*.venom`",
        "topics": "The topics of the modeler's guide, from `src/guide.md` and the recipe API",
    }
    files, kinds, rows = {}, {kind: [[]] for kind in about}, []
    for name, body in topics.items():
        if not body:
            sys.exit(f"Invalid text in {name}")
        const = "GUIDE_" + re.sub(r"\W", "_", name).upper()
        pieces, joined = split_texts(const, body, vis="priv ", marks="###")
        rows.append(f'        "{name}" => .Some({const})\n')
        groups = kinds["api" if name == "model api" else "examples" if name.startswith("model example ") else "topics"]
        for item in [text for _, text in pieces] + ([joined] if joined else []):
            if sum(text.count("\n") + 1 for text in groups[-1]) + item.count("\n") > MAX_CHUNK_LINES + 10:
                groups.append([])
            groups[-1].append(item)
    for kind, groups in kinds.items():
        for idx, items in enumerate(groups):
            part = f"_part_{idx}" if len(groups) > 1 else ""
            files[MODELER / f"src/guide_texts_{kind}{part}.blood"] = (
                f"/// {about[kind]}.\n/// `{SCRIPT}` writes this file. Change those, then run it.\n"
                "namespace pe_modeler\n\n" + "\n".join(items))
    files[MODELER / "src/guide_texts.blood"] = (
        "/// Finds a topic of the modeler's guide. The texts are in `guide_texts_*.blood`.\n"
        f"/// `{SCRIPT}` writes this file from the guide, the recipe API and the example programs.\n"
        "namespace pe_modeler\n\n"
        "fn model_guide_text(name: str) -> Option<str> {\n    match name {\n"
        + "".join(rows) + "        _ => .None\n    }\n}\n")
    return limited(files)


def fluid_library():
    """The Fluid Studio host shares the script compiler with the modeler."""
    source = (FLUID / "src/prelude.venom").read_text(encoding="utf-8")
    if '"###' in source:
        sys.exit("Fluid Studio prelude contains a raw-string end mark")
    return f'/// Generated from `plugins/fluid-studio/src/prelude.venom`.\nnamespace pe\n\npub const FLUID_RECIPE_PRELUDE: str = r###"{source}"###\n'


def fluid_texts():
    """Keep both the visible guide and the light installed by fluid.bake current."""
    lines = ["/// Generated by `scripts/recipe_texts.py` from `src/author`.", "namespace pe_fluid_studio", ""]
    for name, path in (("GUIDE_MD_TEXT", "guide.md"), ("FILM_LIGHT_VENOM_SCRIPT", "film-light.venom")):
        source = (FLUID / "src/author" / path).read_text(encoding="utf-8")
        if '"###' in source:
            sys.exit(f"{path} contains a raw-string end mark")
        lines.extend([f'pub const {name}: str = r###"{source}"###', ""])
    return "\n".join(lines)


if __name__ == "__main__":
    check_only, refresh = "--check" in sys.argv[1:], "python3 " + SCRIPT
    for folder, pattern, files in (
        (OUT, "recipe_files*.blood", written()),
        (MODELER / "src", "stock_source*.blood", stock_source()),
        (MODELER / "src", "guide_texts*.blood", model_guide()),
        (MODELER / "recipes", "API.md", {API_OUT: recipe_api()}),
        (OUT, "fluid_recipe.blood", {OUT / "fluid_recipe.blood": fluid_library()}),
        (FLUID / "src", "guide_text.blood", {FLUID / "src/guide_text.blood": fluid_texts()}),
    ):
        sync_generated_dir(folder, pattern, files, check_only, refresh)
