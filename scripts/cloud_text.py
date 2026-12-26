#!/usr/bin/env python3
"""Writes the shader of the clouds into Venom, as shader_texts.py does with those of the renderer.

    python3 scripts/cloud_text.py          rewrite packages/render/src/cloud_text.blood
    python3 scripts/cloud_text.py --check  fail if that file is not what the shader gives

Run it after a change to plugins/atmosphere/shaders/clouds.wgsl. A test of the renderer compares
both as well.
"""
import sys

from shader_texts import ROOT, bare

SOURCE = "plugins/atmosphere/shaders/clouds.wgsl"
OUT = ROOT / "packages/render/src/cloud_text.blood"


def written():
    text = bare((ROOT / SOURCE).read_text(encoding="utf-8"))
    if '"#' in text:
        sys.exit(f"{SOURCE} holds the end mark of a raw string")
    return (f"/// `{SOURCE}` without its comments. `scripts/cloud_text.py` writes this\n"
            "/// file. Change that one, then run it.\n"
            f'namespace pe_render\n\npub const WGSL_CLOUDS: str = r#"{text}"#\n')


if __name__ == "__main__":
    text = written()
    if "--check" in sys.argv[1:]:
        if not OUT.exists() or OUT.read_text(encoding="utf-8") != text:
            sys.exit(f"{OUT.relative_to(ROOT)} is old: run python3 scripts/cloud_text.py")
    else:
        OUT.write_bytes(text.encode("utf-8"))
