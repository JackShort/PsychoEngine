#!/usr/bin/env python3
"""Writes the shaders of clouds and storms into Venom, as shader_texts.py does with those of the
renderer.

    python3 scripts/cloud_text.py          rewrite cloud_text.blood and storm_text.blood
    python3 scripts/cloud_text.py --check  fail if those files are not what the shaders give

Run it after a change to a file in plugins/atmosphere/shaders. A test of the renderer compares
both as well.
"""
import re
import sys

from shader_texts import ROOT, bare

SHADERS = "plugins/atmosphere/shaders"
OUT = ROOT / "packages/render/src"


def constant(name, file):
    text = bare((ROOT / SHADERS / file).read_text(encoding="utf-8"))
    if '"#' in text:
        sys.exit(f"{file} holds the end mark of a raw string")
    return f'pub const WGSL_{name}: str = r#"{text}"#\n'


def written():
    """The text of each file."""
    clouds = (f"/// `{SHADERS}/clouds.wgsl` without its comments. `scripts/cloud_text.py` writes this\n"
              "/// file. Change that one, then run it.\n"
              "namespace pe_render\n\n" + constant("CLOUDS", "clouds.wgsl"))
    parts, names = [], []
    for path in sorted((ROOT / SHADERS).glob("*.wgsl")):
        if path.name == "clouds.wgsl":
            continue
        name = re.sub(r"(?<=[a-z])(?=[A-Z])", "_", path.stem).upper()
        name = name if name.startswith("STORM") else "STORM_" + name
        parts.append(constant(name, path.name))
        names.append((f"{SHADERS}/{path.name}", f"WGSL_{name}"))
    rows = "".join(f'    ("{path}", {name}),\n' for path, name in names)
    storm = (f"/// The shaders of a storm in `{SHADERS}` without their comments.\n"
             "/// `scripts/cloud_text.py` writes this file. Change those, then run it.\n"
             "namespace pe_render\n\n" + "\n".join(parts)
             + f"\n/// Every shader above with its file.\npub const WGSL_STORM_FILES: [(str, str); {len(names)}] = [\n{rows}]\n")
    return {OUT / "cloud_text.blood": clouds, OUT / "storm_text.blood": storm}


if __name__ == "__main__":
    for path, text in written().items():
        if "--check" in sys.argv[1:]:
            if not path.exists() or path.read_text(encoding="utf-8") != text:
                sys.exit(f"{path.relative_to(ROOT)} is old: run python3 scripts/cloud_text.py")
        else:
            path.write_bytes(text.encode("utf-8"))
