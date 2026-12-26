#!/usr/bin/env python3
"""Writes the recipe library into Venom as text, so that the engine can compile a model's
recipe together with it.

    python3 scripts/recipe_texts.py          rewrite targets/pe/src/recipe_files.blood
    python3 scripts/recipe_texts.py --check  fail if that file is not what the library gives

A recipe shares the library's namespace, which lets it write `box(…)` and not `recipe.box(…)`.
So that its own functions may have any name but those of the guide, every function and constant
that the library keeps to itself gets the prefix `own_` here. A test compares both as well.
"""
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
OUT = ROOT / "targets/pe/src/recipe_files.blood"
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
    texts = {p.name: p.read_text(encoding="utf-8") for p in sorted(LIBRARY.glob("*.blood")) if not p.name.endswith("_tests.blood")}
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


if __name__ == "__main__":
    text = written()
    if "--check" in sys.argv[1:]:
        if not OUT.exists() or OUT.read_text(encoding="utf-8") != text:
            sys.exit("targets/pe/src/recipe_files.blood is not what the recipe library gives. Run: python3 scripts/recipe_texts.py")
    else:
        OUT.write_text(text, encoding="utf-8")
