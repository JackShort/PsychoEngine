#!/usr/bin/env python3
"""Writes the shaders of the particles into Venom, as `shader_texts.py` does for the renderer's.

    python3 scripts/particle_shader_texts.py [--write]    rewrite pe-render-shaders/src/particle_*.blood + render shim
    python3 scripts/particle_shader_texts.py --check      fail if generated files do not match the shaders
    python3 scripts/particle_shader_texts.py --from DIR   read the shaders in DIR and not in plugins/vfx/shaders
"""
import pathlib
import sys

sys.dont_write_bytecode = True
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import shader_texts  # noqa: E402

FOLDER = "plugins/vfx/shaders"
NAMES = ("emission", "liquid_body", "liquid_shape", "liquid_surface", "liquid_table", "particle_gather", "particle_lamps", "particle_order", "particle_sheet_table", "particle_sheets",
         "particle_sheets_detail", "particles")
OUT = shader_texts.ROOT / "packages/render/src/particle_shader_files.blood"


def outputs(folder):
    """Return `(leaf_files, shim_text)` for `packages/pe-render-shaders/src/particle_*.blood`
    and the thin forwarding shim `packages/render/src/particle_shader_files.blood`."""
    items = []
    for name in NAMES:
        const_name = f"WGSL_{name.upper()}"
        rel_path = f"{FOLDER}/{name}.wgsl"
        text = shader_texts.bare((folder / f"{name}.wgsl").read_text(encoding="utf-8"))
        items.append((name, const_name, rel_path, text))

    leaf_files = shader_texts.split_shader_files(
        shader_texts.RENDER_SHADERS_DIR,
        "particle_",
        shader_texts.RENDER_SHADERS_NS,
        items,
        "scripts/particle_shader_texts.py",
    )
    reexports = "".join(
        f"pub const WGSL_{name.upper()}: str = {shader_texts.RENDER_SHADERS_NS}.WGSL_{name.upper()}\n"
        for name in NAMES
    )
    shim_text = (
        "/// Thin forwarding shim to `packages/pe-render-shaders`. `scripts/particle_shader_texts.py`\n"
        f"/// writes this file from those in `{FOLDER}`. Change those, then run it.\n"
        "namespace pe_render\n\n"
        f"{reexports}"
    )
    return leaf_files, shim_text


def written(folder):
    _, shim_text = outputs(folder)
    return shim_text


if __name__ == "__main__":
    asked = sys.argv[1:]
    check_only = "--check" in asked
    src_dir = pathlib.Path(asked[asked.index("--from") + 1]) if "--from" in asked else shader_texts.ROOT / FOLDER
    leaf_files, shim_text = outputs(src_dir)
    shader_texts.sync_generated_dir(
        shader_texts.RENDER_SHADERS_DIR,
        "particle_*.blood",
        leaf_files,
        check_only,
        "python3 scripts/particle_shader_texts.py",
    )
    raw = shim_text.encode("utf-8")
    if check_only:
        if not OUT.exists() or OUT.read_bytes() != raw:
            sys.exit(f"{OUT.relative_to(shader_texts.ROOT)} is old: run python3 scripts/particle_shader_texts.py")
    else:
        if not OUT.exists() or OUT.read_bytes() != raw:
            OUT.write_bytes(raw)
