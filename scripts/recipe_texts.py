#!/usr/bin/env python3
"""Writes the recipe libraries into Venom as text, so that the engine can compile the recipe of a
model or a scene together with its library.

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
SCENE_LIBRARY = ROOT / "packages/scene-recipe/src"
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


def library(folder=LIBRARY):
    """Every file of the library by its name, with the prefix on what is its own."""
    texts = {p.name: p.read_text(encoding="utf-8") for p in sorted(folder.glob("*.blood")) if not p.name.startswith("stock") and not p.name.endswith("_tests.blood")}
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


def written(folder=LIBRARY, prefix="recipe", what="recipes"):
    """`recipe_files.blood` has the table, and `recipe_files_*.blood` have the texts. A custom build
    without the modeler leaves out all of them (targets/pe/src/custom_player_prune.blood). The library
    of scene recipes has files of the same kind, which begin with `scene_recipe_files`."""
    items, rows, source, name = [], [], folder.relative_to(ROOT).as_posix(), prefix.upper()
    for file, text in library(folder).items():
        stem = file.removesuffix(".blood")
        items.append((stem, f"{name}_{stem.upper()}", f"{source}/{file}", text))
        rows.append(f'    ("{file}", {name}_{stem.upper()}),\n')
    files = split_shader_files(OUT, f"{prefix}_files_", "pe", items, SCRIPT,
                               what="The text of", how="", source="file it names", vis="", marks="##")
    files[OUT / f"{prefix}_files.blood"] = (
        f"/// The library of {what} as text, which is in `{prefix}_files_*.blood`.\n"
        f"/// `{SCRIPT}` writes this file from `{source}`. Change that, then run it.\n"
        "namespace pe\n\n"
        "/// Every text with its file.\n"
        f"pub const {name}_FILES: [(str, str); {len(rows)}] = [\n{''.join(rows)}]\n"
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
    lines.extend(listing_of(LIBRARY, groups))
    return "\n".join(lines)


def listing_of(folder, groups):
    """The signature of every public function and the record of every option, by heading."""
    lines = []
    for heading, files, intro in groups:
        lines.extend(["## " + heading, "", intro, "", "```text"])
        records = []
        for stem in files:
            text = (folder / (stem + ".blood")).read_text(encoding="utf-8")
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
    return lines


# The pages about the words of game code: a page for each file of the library.
WORD_PAGES = {
    "things": "things", "shapes": "shapes", "forms": "forms", "spreads": "copies", "game": "game", "logic": "scripts", "sounds": "sounds", "effects": "effects",
    "materials": "materials", "ground": "ground", "nature": "nature", "plants": "plants", "liquids": "fluids", "people": "people",
    "behaviors": "behaviors", "ways": "ways", "machines": "vehicles", "breakables": "breakables", "animation": "animation",
    "characters": "characters", "cutscenes": "cutscenes", "joints": "joints", "falls": "falls", "looks": "looks", "picture": "picture",
    "prefabs": "prefabs", "cells": "cells", "limits": "limits",
}
WORD = re.compile(r"(?:@inline )?pub fn ([\w.]+)(?:<[^(]*>)?\(")
OPTION = re.compile(r"\s*(?:pub )?(\w+): (.+?)(?: = (.+?))?,?$")
# What a field is when nobody names it, which says nothing to a reader.
NOTHING = re.compile(r'UNSET|NO_DATA|""|false|\[\]|\[std|.*\{\}$')


def plain(comment):
    return re.sub(r"\[\[([\w.]+)\]\]", r"`\1`", comment)


def signature(line):
    """The name, the arguments and the result of a public function on one line, or nothing."""
    word = WORD.match(line)
    if not word:
        return None
    i, deep = word.end(), 1
    while deep:
        deep += (line[i] in "([") - (line[i] in ")]")
        i += 1
    return word.group(1), line[word.end():i - 1], line[i:].split("{")[0].split(" needs ")[0].split(" fails ")[0].rstrip()


def options_of(text):
    """The options of every record by its name, with the comments that stand above them."""
    found = {}
    for m in re.finditer(r"(?ms)^pub struct (\w+More) \{(.*?)\}$", text):
        lines = []
        for line in m.group(2).strip("\n").split("\n"):
            field = OPTION.match(line)
            if line.strip().startswith("///"):
                lines.append("//" + plain(line.strip()[3:]))
            elif field:
                name, kind, start = field.groups()
                lines.append(f"{name}: {kind}" + ("" if start is None or NOTHING.match(start) else f" = {start}"))
        found[m.group(1)] = lines
    return found


def word_page(stem):
    """What a file of the library says about itself, and each of its words with its options."""
    text = (SCENE_LIBRARY / (stem + ".blood")).read_text(encoding="utf-8")
    top = re.match(r"((?:///.*\n)+)", text).group(1)
    about = "\n".join(plain(x[3:].removeprefix(" ")) for x in top.strip().split("\n")).replace("```\n", "```venom\n", 1)
    lines = ["# Scene code: " + WORD_PAGES[stem], "", about, ""]
    options, told, about = options_of(text), {}, []
    for line in text[len(top):].split("\n"):
        if line.startswith("///"):
            about.append(plain(line[3:].strip()))
            continue
        if re.match(r"// [A-Z].*\.$", line):
            lines.extend(["## " + line[3:-1], ""])
        word = signature(line)
        if word:
            name, args, ending = word
            args = re.sub(r",?\s*@caller site: std\.Site", "", args)
            own = re.search(r",?\s*\w+: (\w+More)(?: = \w+More \{\})?$", args)
            args = args[:own.start()] + (", …" if own.start() else "…") if own else args
            lines.append(f"`{name}({args}){ending}`" + (f"  \n{' '.join(about)}" if about else ""))
            if own and own.group(1) in told:
                lines.append(f"The options are those of `{told[own.group(1)]}`.")
            elif own and options.get(own.group(1)):
                told[own.group(1)] = name
                lines.extend(["", "```text"] + options[own.group(1)] + ["```"])
            lines.append("")
        if not line.startswith("@"):
            about = []
    return "\n".join(lines).strip()


def words_index():
    """Every page with what it is about and the names of its words."""
    lines = []
    for stem, page in WORD_PAGES.items():
        text = (SCENE_LIBRARY / (stem + ".blood")).read_text(encoding="utf-8")
        about = re.match(r"((?:///.*\n)+)", text).group(1).replace("///", "").split("```")[0]
        first = re.split(r"(?<=\.) ", " ".join(about.split()))[0]
        names = [word[0] for word in map(signature, text.split("\n")) if word]
        lines.append(f"- `scene {page}`: {plain(first)} " + ", ".join(f"`{n if '.' not in n else '.' + n.split('.')[1]}`" for n in names))
    return lines


def scene_guide():
    """The guide to the code of a game: what somebody wrote about it, and where each word is."""
    text = (MODELER / "src/guide_scene.md").read_text(encoding="utf-8").strip()
    return "\n".join([text, "", "## words", "", "`guide(\"scene sounds\")` and the other pages have each word with its options. These are all of them:", ""] + words_index())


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
    topics["scene recipe"] = scene_guide()
    for stem, page in WORD_PAGES.items():
        topics["scene " + page] = word_page(stem)

    return guide_files(topics)


def guide_files(topics):
    """One constant for each topic, in files by kind, and the function that finds a topic."""
    about = {
        "api": "The guide to the recipe API, as `recipes/API.md` has it",
        "examples": "The complete example programs of the modeler's guide, from `recipes/*.venom`",
        "scene": "The pages about the words of game code, from the comments in `packages/scene-recipe/src`",
        "topics": "The topics of the modeler's guide, from `src/guide.md` and the recipe API",
    }
    files, kinds, rows = {}, {kind: [[]] for kind in about}, []
    for name, body in topics.items():
        if not body:
            sys.exit(f"Invalid text in {name}")
        const = "GUIDE_" + re.sub(r"\W", "_", name).upper()
        pieces, joined = split_texts(const, body, vis="priv ", marks="###")
        rows.append(f'        "{name}" => .Some({const})\n')
        groups = kinds["api" if name == "model api" else "examples" if name.startswith("model example ") else "scene" if name.startswith("scene ") else "topics"]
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
        (OUT, "scene_recipe_files*.blood", written(SCENE_LIBRARY, "scene_recipe", "scene recipes")),
        (MODELER / "src", "stock_source*.blood", stock_source()),
        (MODELER / "src", "guide_texts*.blood", model_guide()),
        (MODELER / "recipes", "API.md", {API_OUT: recipe_api()}),
        (OUT, "fluid_recipe.blood", {OUT / "fluid_recipe.blood": fluid_library()}),
        (FLUID / "src", "guide_text.blood", {FLUID / "src/guide_text.blood": fluid_texts()}),
    ):
        sync_generated_dir(folder, pattern, files, check_only, refresh)
    listed = (MODELER / "src/guide.blood").read_text()
    if hidden := [page for page in WORD_PAGES.values() if f'"scene {page}"' not in listed]:
        sys.exit(f"{MODELER / 'src/guide.blood'}: guide_topics lacks " + ", ".join(f"scene {page}" for page in hidden))
