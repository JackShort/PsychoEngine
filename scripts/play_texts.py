#!/usr/bin/env python3
"""Writes the package `pe-play` into `pe-script`, which compiles it together with the scripts of a game.

    python3 scripts/play_texts.py          rewrite packages/pe-script/src/play_files*.blood
    python3 scripts/play_texts.py --check  fail if those files are not what pe-play gives

Run it after a change to packages/pe-play. A test of `pe-script` compares both as well.
`play_files.blood` has the table, and `play_files_*.blood` have the texts. A custom build writes the
table with the texts in it and leaves the other files out (targets/pe/src/custom_player.blood).
"""
import sys

from shader_texts import ROOT, split_shader_files, sync_generated_dir

OUT = ROOT / "packages/pe-script/src"
PLAY = ROOT / "packages/pe-play"
SCRIPT = "scripts/play_texts.py"


def written():
    items, rows = [], []
    for path in [PLAY / "package.blood", *sorted((PLAY / "src").glob("*.blood"))]:
        if path.name.endswith("_tests.blood"):
            continue
        name = "PLAY_" + path.stem.upper()
        items.append((path.stem, name, path.relative_to(ROOT).as_posix(), path.read_text(encoding="utf-8")))
        rows.append(f'    ("{path.relative_to(PLAY).as_posix()}", {name}),\n')
    files = split_shader_files(OUT, "play_files_", "pe_script", items, SCRIPT,
                               what="The text of", how="", source="file it names", vis="priv ")
    files[OUT / "play_files.blood"] = (
        "/// The files of the package `pe-play`, whose texts are in `play_files_*.blood`.\n"
        f"/// `{SCRIPT}` writes this file. Change those of `pe-play`, then run it.\n"
        "namespace pe_script\n\n"
        "/// Every file of the package with its place in it.\n"
        f"pub const PLAY_FILES: [(str, str); {len(rows)}] = [\n{''.join(rows)}]\n"
    )
    return files


if __name__ == "__main__":
    sync_generated_dir(OUT, "play_files*.blood", written(), "--check" in sys.argv[1:], "python3 " + SCRIPT)
