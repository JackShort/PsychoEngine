#!/usr/bin/env python3
"""Writes the package `pe-play` into `pe-script`, which compiles it together with the scripts of a game.

    python3 scripts/play_texts.py          rewrite packages/pe-script/src/play_files.blood
    python3 scripts/play_texts.py --check  fail if that file is not what pe-play gives

Run it after a change to packages/pe-play. A test of `pe-script` compares both as well.
"""
import pathlib
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
OUT = ROOT / "packages/pe-script/src/play_files.blood"
PLAY = ROOT / "packages/pe-play"


def written():
    parts = ["/// The files of the package `pe-play`. `scripts/play_texts.py` writes this file. Change those, then run it.\n"
             "namespace pe_script\n"]
    names = []
    for path in [PLAY / "package.blood", *sorted((PLAY / "src").glob("*.blood"))]:
        if path.name.endswith("_tests.blood"):
            continue
        name = "PLAY_" + path.stem.upper()
        text = path.read_text(encoding="utf-8")
        if '"#' in text:
            sys.exit(f"{path} holds the end mark of a raw string")
        parts.append(f'priv const {name}: str = r#"{text}"#\n')
        names.append((path.relative_to(PLAY).as_posix(), name))
    rows = "".join(f'    ("{path}", {name}),\n' for path, name in names)
    parts.append(f"/// Every file above with its place in the package.\npub const PLAY_FILES: [(str, str); {len(names)}] = [\n{rows}]\n")
    return "\n".join(parts)


if __name__ == "__main__":
    text = written()
    if "--check" in sys.argv[1:]:
        if not OUT.exists() or OUT.read_text(encoding="utf-8") != text:
            sys.exit(f"{OUT.relative_to(ROOT)} is old: run python3 scripts/play_texts.py")
    else:
        OUT.write_bytes(text.encode("utf-8"))
