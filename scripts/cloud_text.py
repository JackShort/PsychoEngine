#!/usr/bin/env python3
"""Writes the shaders of clouds and storms into Venom, as shader_texts.py does with those of the
renderer.

    python3 scripts/cloud_text.py          refresh the renderer and atmosphere plugin shader sources
    python3 scripts/cloud_text.py --check  fail if those files are not what the shaders give

Run it after a change to a file in plugins/atmosphere/shaders. A test of the renderer compares
both as well.
"""
import re
import sys

from shader_texts import ROOT, bare, limited, split_shader_files, sync_generated_dir

SHADERS = "plugins/atmosphere/shaders"
CLOUDS = ROOT / "packages/render/src"
PLUGIN = ROOT / "plugins/atmosphere/src"
SCRIPT = "scripts/cloud_text.py"


def listing(about, name, rows):
    """A file of the plugin with a table of texts and their files."""
    body = "".join(f'    ("{path}", {const}),\n' for path, const in rows)
    return (f"/// {about}\n"
            f"/// `{SCRIPT}` writes this file. Change the `.wgsl` files, then run it.\n"
            "namespace pe_atmosphere\n\n"
            "/// Every shader with its file.\n"
            f"pub const {name}: [(str, str); {len(rows)}] = [\n{body}]\n")


def written():
    """The files of the renderer and those of the plugin, each by its path."""
    storm, raw, clouds = [], [], []
    for path in sorted((ROOT / SHADERS).glob("*.wgsl"), key=lambda p: p.name):
        name = re.sub(r"(?<=[a-z])(?=[A-Z])", "_", path.stem).upper()
        place = f"{SHADERS}/{path.name}"
        # The plugin exposes the original sources by name. Its public
        # strings retain the comments even though the renderer strips them.
        source = path.read_text(encoding="utf-8")
        raw.append(("raw_" + name.lower(), "RAW_WGSL_" + name, place, source))
        if path.name == "clouds.wgsl":
            clouds.append(("cloud_text", "WGSL_CLOUDS", place, bare(source)))
            continue
        name = name if name.startswith("STORM") else "STORM_" + name
        storm.append((name.lower(), "WGSL_" + name, place, bare(source)))
    plugin = split_shader_files(PLUGIN, "wgsl_", "pe_atmosphere", raw, SCRIPT, how="")
    plugin.update(split_shader_files(PLUGIN, "wgsl_", "pe_atmosphere", storm, SCRIPT))
    plugin[PLUGIN / "storm_text.blood"] = listing(
        f"The shaders of a storm in `{SHADERS}` without their comments (`wgsl_storm_*.blood`).",
        "WGSL_STORM_FILES", [(place, const) for _, const, place, _ in storm])
    plugin[PLUGIN / "shader_files.blood"] = listing(
        f"The shaders in `{SHADERS}` as they are (`wgsl_raw_*.blood`).",
        "ALL_RAW_SHADER_FILES", [(place, const) for _, const, place, _ in raw])
    return split_shader_files(CLOUDS, "", "pe_render", clouds, SCRIPT), limited(plugin)


if __name__ == "__main__":
    check_only = "--check" in sys.argv[1:]
    for folder, pattern, files in zip((CLOUDS, PLUGIN), ("cloud_text*.blood", "wgsl_*.blood"), written()):
        sync_generated_dir(folder, pattern, files, check_only, "python3 " + SCRIPT)
