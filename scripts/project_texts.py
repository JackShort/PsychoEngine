#!/usr/bin/env python3
"""Writes the screens and the script of a new project into Venom, which cannot read a file while
it compiles.

    python3 scripts/project_texts.py          rewrite packages/engine/src/new_project_files.blood
    python3 scripts/project_texts.py --check  fail if that file is not what the sources give

Run it after a change to one of the files below. A test of the engine compares both as well.
"""
import pathlib
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
OUT = ROOT / "packages/engine/src/new_project_files.blood"
PROGRAMS = ROOT / "examples/programs"
FILES = (
    ("NEW_PROJECT_SCRIPT", "default.venom"),
    ("NEW_PROJECT_CONTROLS", "lib/play.jsx"),
    ("NEW_PROJECT_VIEW", "default.jsx"),
    ("NEW_PROJECT_STYLE", "lib/play.css"),
)


def written():
    parts = ["/// What a new project starts with. `scripts/project_texts.py` writes this file from\n"
             "/// `examples/programs`. Change that, then run it.\n"
             "namespace engine\n"]
    for name, file in FILES:
        text = (PROGRAMS / file).read_text(encoding="utf-8")
        if '"##' in text:
            sys.exit(f"{file} holds the end mark of a raw string")
        parts.append(f'pub const {name}: str = r##"{text}"##\n')
    return "\n".join(parts)


if __name__ == "__main__":
    text = written()
    if "--check" in sys.argv[1:]:
        if not OUT.exists() or OUT.read_text(encoding="utf-8") != text:
            sys.exit("packages/engine/src/new_project_files.blood is not what examples/programs gives. Run: python3 scripts/project_texts.py")
    else:
        with OUT.open("w", encoding="utf-8", newline="\n") as fh:
            fh.write(text)
