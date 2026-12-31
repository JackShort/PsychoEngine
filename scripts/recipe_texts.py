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
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
OUT = ROOT / "targets/pe/src/recipe_files.blood"
FLUID = ROOT / "plugins/fluid-studio"
STOCK_OUT = ROOT / "plugins/modeler/src/stock_source.blood"
LIBRARY = ROOT / "packages/recipe/src"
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
    texts = {p.name: p.read_text(encoding="utf-8") for p in sorted(LIBRARY.glob("*.blood")) if p.name != "stock.blood" and not p.name.endswith("_tests.blood")}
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
    parts = ["/// The library of recipes as text. `scripts/recipe_texts.py` writes this file from\n"
             "/// `packages/recipe/src`. Change that, then run it.\n"
             "namespace pe\n"]
    names = []
    for file, text in library().items():
        name = "RECIPE_" + file.removesuffix(".blood").upper()
        if '"##' in text:
            sys.exit(f"{file} holds the end mark of a raw string")
        parts.append(f'const {name}: str = r##"{text}"##\n')
        names.append((file, name))
    rows = "".join(f'    ("{file}", {name}),\n' for file, name in names)
    parts.append(f"/// Every text above with its file.\npub const RECIPE_FILES: [(str, str); {len(names)}] = [\n{rows}]\n")
    return "\n".join(parts)


def stock_source():
    """Build the native sampler and the source pinned into authored models.

    stock.blood lives outside the ordinary sandbox library. A model carries only
    the methods it uses and can still compile against its own earlier edition.
    """
    source = (LIBRARY / "stock.blood").read_text(encoding="utf-8").split("namespace recipe\n", 1)[1].strip() + "\n"
    if '"##' in source:
        sys.exit("stock.blood holds the end mark of a raw string")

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
        "/// Generated from packages/recipe/src/stock.blood by scripts/recipe_texts.py.",
        "namespace pe_modeler",
        "",
        f'const STOCK_SOURCE: str = r##"{source}"##',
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
    return "\n".join(lines)


MODELER = ROOT / "plugins/modeler"
GUIDE_OUT = MODELER / "src/guide_texts.blood"
API_OUT = MODELER / "recipes/API.md"


def recipe_api():
    """Derive every public signature and option record from the code used for a build."""
    groups = (
        ("model", ("settings", "part", "pose"), "Declare parameters once. A moving part names a parent and a joint. Give each socket, part, bone and clip a stable name so revisions can refer to it."),
        ("materials", ("material",), "Paint a solid with a Material or set material on a part. A shared material resolves inside the current project. A layer changes the finish in regions selected by its masks."),
        ("shape", ("shape",), "Start with solids. Shape methods return new solids. Use .shift, .turn and .center_at for placement. Select edges with names or a typed EdgesMore record."),
        ("soft forms", ("soft",), "Blend a set of overlapping forms to make a continuous surface."),
        ("outlines", ("outline",), "Sweep a profile, loft between sections or extrude a closed outline. A profile transform acts in the two coordinates of that outline."),
        ("placing", ("place",), "A placement is relative to a point or another surface. Use .at to look up a spot, .center_at to move a shape and .on to place its base."),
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

    lines = ["/// Generated from the modeler guide, recipe API and complete example programs.",
             "/// Refresh with `python3 scripts/recipe_texts.py`.",
             "namespace pe_modeler", "", "fn model_guide_text(name: str) -> Option<str> {", "    match name {"]
    for name, body in topics.items():
        if not body or '"###' in body:
            sys.exit(f"Invalid text in {name}")
        lines.append(f'        "{name}" => .Some(r###"{body}"###)')
    lines.extend(["        _ => .None", "    }", "}", ""])
    return "\n".join(lines)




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
    for target, text in [(OUT, written()), (STOCK_OUT, stock_source()),
                         (API_OUT, recipe_api()), (GUIDE_OUT, model_guide()),
                         (ROOT / "targets/pe/src/fluid_recipe.blood", fluid_library()),
                         (FLUID / "src/guide_text.blood", fluid_texts())]:
        if "--check" in sys.argv[1:]:
            if not target.exists() or target.read_text(encoding="utf-8") != text:
                sys.exit(f"{target.relative_to(ROOT)} needs updating. Run python3 scripts/recipe_texts.py")
        else:
            target.write_text(text, encoding="utf-8", newline="\n")
