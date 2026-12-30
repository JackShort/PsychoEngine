#!/usr/bin/env python3
"""Writes the shaders of the particles into Venom, as `shader_texts.py` does for the renderer's.

    python3 scripts/particle_shader_texts.py              rewrite packages/render/src/particle_shader_files.blood
    python3 scripts/particle_shader_texts.py --check      fail if that file is not what the shaders give
    python3 scripts/particle_shader_texts.py --from DIR   read the shaders in DIR and not in plugins/vfx/shaders
"""
import pathlib
import sys

sys.dont_write_bytecode = True
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import shader_texts  # noqa: E402

FOLDER = "plugins/vfx/shaders"
NAMES = ("emission", "particle_gather", "particle_lamps", "particle_order", "particle_sheet_table", "particle_sheets",
         "particle_sheets_detail", "particles")
OUT = shader_texts.ROOT / "packages/render/src/particle_shader_files.blood"


def written(folder):
    parts = ["/// The shaders of the particles without their comments. `scripts/particle_shader_texts.py`\n"
             f"/// writes this file from those in `{FOLDER}`. Change those, then run it.\n"
             "namespace pe_render\n"]
    for name in NAMES:
        text = shader_texts.bare((folder / f"{name}.wgsl").read_text(encoding="utf-8"))
        if '"#' in text:
            sys.exit(f"{name}.wgsl holds the end mark of a raw string")
        parts.append(f'pub const WGSL_{name.upper()}: str = r#"{text}"#\n')
    return "\n".join(parts)


if __name__ == "__main__":
    asked = sys.argv[1:]
    text = written(pathlib.Path(asked[asked.index("--from") + 1]) if "--from" in asked else shader_texts.ROOT / FOLDER)
    if "--check" in asked:
        if not OUT.exists() or OUT.read_bytes() != text.encode("utf-8"):
            sys.exit(f"{OUT.relative_to(shader_texts.ROOT)} is old: run python3 scripts/particle_shader_texts.py")
    else:
        OUT.write_bytes(text.encode("utf-8"))
