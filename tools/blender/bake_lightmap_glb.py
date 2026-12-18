#!/usr/bin/env python3
"""Bake Cycles lightmaps onto TEXCOORD_1 and export a PsychoEngine-ready GLB.

Standalone, tool-agnostic helper for Blender 4.x / 5.x. Operates in memory and
never saves over the source .blend file.

Example:
  blender --background scene.blend --python tools/blender/bake_lightmap_glb.py -- \\
    --out room_lightmapped.glb --mode indirect --edge 1024 --samples 64
"""

import argparse
import json
import math
import os
import struct
import sys
import tempfile

import bpy
import numpy as np


def parse_args():
    argv = sys.argv[sys.argv.index("--") + 1 :] if "--" in sys.argv else []
    p = argparse.ArgumentParser(
        description="Bake Cycles lightmaps onto a second UV layer and export GLB for PsychoEngine."
    )
    p.add_argument("--out", required=True, help="Output .glb path.")
    p.add_argument(
        "--objects",
        default="",
        help="Comma-separated mesh object names (defaults to all renderable meshes).",
    )
    p.add_argument(
        "--collection",
        default="",
        help="Optional Blender collection name to select meshes from.",
    )
    p.add_argument(
        "--mode",
        choices=("indirect", "combined"),
        default="indirect",
        help="'indirect' bakes multi-bounce diffuse GI for hybrid runtime lighting; "
        "'combined' bakes direct + indirect diffuse for static lightmap-only scenes.",
    )
    p.add_argument(
        "--edge",
        type=int,
        default=1024,
        help="Baked lightmap resolution in pixels (power of two, default: 1024).",
    )
    p.add_argument("--samples", type=int, default=64, help="Cycles bake samples (default: 64).")
    p.add_argument("--margin", type=int, default=16, help="Bake dilation margin in pixels (default: 16).")
    p.add_argument(
        "--smooth",
        type=int,
        default=None,
        help="Separable 3x3 smoothing passes on baked radiance to suppress Cycles bake grain "
        "(default: 2 for indirect, 0 for combined).",
    )
    p.add_argument(
        "--ao-distance",
        type=float,
        default=0.0,
        help="Optional bounded ambient occlusion distance in metres (> 0 bakes UV1 occlusion "
        "via an Ambient Occlusion shader node so enclosed interiors do not bake solid black).",
    )
    p.add_argument(
        "--uv-lightmap",
        default="UVLightmap",
        help="Second UV layer name for TEXCOORD_1 (default: UVLightmap).",
    )
    p.add_argument(
        "--unwrap",
        action="store_true",
        help="Force a fresh Smart UV Project unwrap on the lightmap UV layer even if it exists.",
    )
    p.add_argument(
        "--island-margin",
        type=float,
        default=0.04,
        help="Smart UV Project island margin when creating UV1 (default: 0.04).",
    )
    p.add_argument(
        "--device",
        choices=("CPU", "GPU"),
        default="CPU",
        help="Cycles bake device (default: CPU).",
    )
    p.add_argument(
        "--report",
        default="",
        help="Optional JSON path to write bake stats, GLB verification, and import settings.",
    )
    args = p.parse_args(argv)
    if args.edge < 64 or (args.edge & (args.edge - 1)) != 0:
        p.error("--edge must be a power of two >= 64")
    if args.smooth is None:
        args.smooth = 2 if args.mode == "indirect" else 0
    return args


def linear_to_srgb_np(arr):
    a = np.clip(arr, 0.0, 1.0)
    return np.where(a <= 0.0031308, a * 12.92, 1.055 * np.power(np.maximum(a, 1e-12), 1.0 / 2.4) - 0.055)


def smooth_rgb_np(rgba, passes):
    if passes <= 0:
        return rgba
    rgb = rgba[:, :, :3].copy()
    for _ in range(passes):
        # Separable 1D [1, 2, 1]/4 kernel along X then Y, clamped at image borders.
        p = np.pad(rgb, ((0, 0), (1, 1), (0, 0)), mode="edge")
        rgb = 0.25 * p[:, :-2, :] + 0.5 * p[:, 1:-1, :] + 0.25 * p[:, 2:, :]
        p = np.pad(rgb, ((1, 1), (0, 0), (0, 0)), mode="edge")
        rgb = 0.25 * p[:-2, :, :] + 0.5 * p[1:-1, :, :] + 0.25 * p[2:, :, :]
    out = rgba.copy()
    out[:, :, :3] = rgb
    return out


def select_targets(args):
    if args.objects:
        names = [n.strip() for n in args.objects.split(",") if n.strip()]
        targets = []
        for name in names:
            obj = bpy.data.objects.get(name)
            if obj is None or obj.type != "MESH":
                raise RuntimeError(f"Mesh object not found: {name}")
            targets.append(obj)
        return targets
    if args.collection:
        col = bpy.data.collections.get(args.collection)
        if col is None:
            raise RuntimeError(f"Collection not found: {args.collection}")
        pool = list(col.all_objects)
    else:
        pool = list(bpy.context.scene.objects)
    targets = [o for o in pool if o.type == "MESH" and not o.hide_render]
    if not targets:
        raise RuntimeError("No renderable mesh objects found to bake.")
    return targets


def ensure_uv_layers(obj, uv_lightmap_name, force_unwrap, island_margin):
    mesh = obj.data
    if len(mesh.uv_layers) == 0:
        raise RuntimeError(f"Mesh '{obj.name}' has no primary UV layer (TEXCOORD_0).")

    uv0 = mesh.uv_layers[0]
    uv1 = mesh.uv_layers.get(uv_lightmap_name)
    created = False
    if uv1 is None:
        if len(mesh.uv_layers) >= 2:
            uv1 = mesh.uv_layers[1]
            uv1.name = uv_lightmap_name
        else:
            uv1 = mesh.uv_layers.new(name=uv_lightmap_name)
            created = True

    # Ensure UV0 is index 0 and UV1 is index 1 by verifying layer order.
    if mesh.uv_layers[0] != uv0 or mesh.uv_layers[1] != uv1:
        raise RuntimeError(
            f"Mesh '{obj.name}' lightmap UV '{uv_lightmap_name}' must be the second UV layer (TEXCOORD_1)."
        )

    if created or force_unwrap:
        bpy.ops.object.select_all(action="DESELECT")
        obj.select_set(True)
        bpy.context.view_layer.objects.active = obj
        mesh.uv_layers.active = uv1
        bpy.ops.object.mode_set(mode="EDIT")
        bpy.ops.mesh.select_all(action="SELECT")
        bpy.ops.uv.smart_project(
            angle_limit=math.radians(66.0),
            island_margin=island_margin,
            area_weight=0.0,
            correct_aspect=True,
            scale_to_bounds=True,
        )
        bpy.ops.object.mode_set(mode="OBJECT")

        # Re-fetch UV layer references after Edit Mode rebuilds mesh data buffers.
        uv0 = mesh.uv_layers[0]
        uv1 = mesh.uv_layers[uv_lightmap_name]

        # Keep every UV1 coordinate strictly inside [0.005, 0.995] for PsychoEngine's [0,1] check.
        n = len(uv1.data)
        if n > 0:
            coords = np.empty(n * 2, dtype=np.float32)
            uv1.data.foreach_get("uv", coords)
            coords = 0.005 + 0.99 * np.clip(coords, 0.0, 1.0)
            uv1.data.foreach_set("uv", coords)

    # Pin UV0 as active_render so Cycles samples UV0 PBR maps while baking onto UV1.
    uv0 = mesh.uv_layers[0]
    uv1 = mesh.uv_layers[uv_lightmap_name]
    uv0.active_render = True
    mesh.uv_layers.active = uv0
    return uv0.name, uv1.name


def pin_existing_uv0_nodes(mat, uv0_name):
    nt = mat.node_tree
    if nt is None:
        return
    # Explicitly bind unlinked Image Texture nodes to UV0 so adding UV1 never shifts PBR sampling.
    uv0_node = None
    for node in nt.nodes:
        if node.type == "TEX_IMAGE" and not node.inputs["Vector"].is_linked:
            if uv0_node is None:
                uv0_node = nt.nodes.new("ShaderNodeUVMap")
                uv0_node.uv_map = uv0_name
            nt.links.new(uv0_node.outputs["UV"], node.inputs["Vector"])
        elif node.type == "NORMAL_MAP" and not node.uv_map:
            node.uv_map = uv0_name


def get_or_create_gltf_output_group():
    name = "glTF Material Output"
    grp = bpy.data.node_groups.get(name)
    if grp is None:
        grp = bpy.data.node_groups.new(name, "ShaderNodeTree")
        grp.interface.new_socket(name="Occlusion", in_out="INPUT", socket_type="NodeSocketFloat")
    return grp


def make_materials_unique_per_mesh(targets):
    """Clone materials shared across distinct meshes so each mesh keeps its own UV1 lightmap."""
    seen_mesh_for_mat = {}
    for obj in targets:
        for slot in obj.material_slots:
            mat = slot.material
            if mat is None:
                continue
            prev = seen_mesh_for_mat.get(mat)
            if prev is None:
                seen_mesh_for_mat[mat] = obj.data
            elif prev != obj.data:
                dup = mat.copy()
                dup.name = f"{mat.name}_{obj.name}"
                slot.material = dup
                seen_mesh_for_mat[dup] = obj.data


def find_principled(mat):
    if mat.node_tree is None:
        raise RuntimeError(f"Material '{mat.name}' does not use shader nodes.")
    for node in mat.node_tree.nodes:
        if node.type == "BSDF_PRINCIPLED":
            return node
    raise RuntimeError(f"Material '{mat.name}' has no Principled BSDF node.")


def bake_bounded_ao(obj, mat, uv_lightmap_name, edge, ao_distance, tmp_dir):
    """Bake bounded-distance ambient occlusion via EMIT so closed interiors never bake black."""
    nt = mat.node_tree
    out_node = next((n for n in nt.nodes if n.type == "OUTPUT_MATERIAL" and n.is_active_output), None)
    if out_node is None:
        out_node = next((n for n in nt.nodes if n.type == "OUTPUT_MATERIAL"), None)
    if out_node is None:
        raise RuntimeError(f"Material '{mat.name}' has no Material Output node.")

    orig_links = [(l.from_socket, l.to_socket) for l in out_node.inputs["Surface"].links]
    ao_shader = nt.nodes.new("ShaderNodeAmbientOcclusion")
    ao_shader.samples = 16
    ao_shader.inputs["Distance"].default_value = ao_distance
    emit = nt.nodes.new("ShaderNodeEmission")
    nt.links.new(ao_shader.outputs["AO"], emit.inputs["Color"])
    nt.links.new(emit.outputs["Emission"], out_node.inputs["Surface"])

    ao_img = bpy.data.images.new(f"{mat.name}_ao", width=edge, height=edge, alpha=False)
    ao_img.colorspace_settings.name = "Non-Color"
    bake_node = nt.nodes.new("ShaderNodeTexImage")
    bake_node.image = ao_img
    bake_node.select = True
    nt.nodes.active = bake_node

    try:
        bpy.ops.object.bake(type="EMIT", uv_layer=uv_lightmap_name)
    finally:
        for l in list(out_node.inputs["Surface"].links):
            nt.links.remove(l)
        for src, dst in orig_links:
            nt.links.new(src, dst)
        nt.nodes.remove(bake_node)
        nt.nodes.remove(emit)
        nt.nodes.remove(ao_shader)

    ao_path = os.path.join(tmp_dir, f"{mat.name}_ao.png")
    ao_img.filepath_raw = ao_path
    ao_img.file_format = "PNG"
    ao_img.save()
    ao_img.pack()
    return ao_img


def verify_glb(glb_path, baked_materials, expect_ao):
    with open(glb_path, "rb") as f:
        magic, _version, _length = struct.unpack("<4sII", f.read(12))
        if magic != b"glTF":
            raise RuntimeError(f"Invalid GLB header in {glb_path}")
        chunk_len, _chunk_type = struct.unpack("<II", f.read(8))
        doc = json.loads(f.read(chunk_len).decode("utf-8"))

    # Confirm every mesh primitive referencing a baked material exports TEXCOORD_1.
    mat_names = [m.get("name", f"mat_{i}") for i, m in enumerate(doc.get("materials", []))]
    baked_set = set(baked_materials)
    for mesh in doc.get("meshes", []):
        for prim in mesh.get("primitives", []):
            mi = prim.get("material")
            if mi is not None and mat_names[mi] in baked_set:
                attrs = prim.get("attributes", {})
                if "TEXCOORD_1" not in attrs:
                    raise RuntimeError(
                        f"Exported primitive in mesh '{mesh.get('name')}' is missing TEXCOORD_1."
                    )

    summary = []
    for m in doc.get("materials", []):
        name = m.get("name", "")
        if name not in baked_set:
            continue
        em_tc = m.get("emissiveTexture", {}).get("texCoord", 0) if "emissiveTexture" in m else None
        ao_tc = m.get("occlusionTexture", {}).get("texCoord", 0) if "occlusionTexture" in m else None
        if em_tc != 1:
            raise RuntimeError(f"Material '{name}' exported emissiveTexture on texCoord={em_tc}, expected 1.")
        if expect_ao and ao_tc != 1:
            raise RuntimeError(f"Material '{name}' exported occlusionTexture on texCoord={ao_tc}, expected 1.")
        summary.append(
            {
                "name": name,
                "emissiveTexCoord": em_tc,
                "occlusionTexCoord": ao_tc,
                "emissiveStrength": m.get("extensions", {})
                .get("KHR_materials_emissive_strength", {})
                .get("emissiveStrength", 1.0),
                "baseColorTexCoord": m.get("pbrMetallicRoughness", {})
                .get("baseColorTexture", {})
                .get("texCoord", 0),
                "normalTexCoord": m.get("normalTexture", {}).get("texCoord", 0)
                if "normalTexture" in m
                else None,
            }
        )
    return summary


def main():
    args = parse_args()
    scene = bpy.context.scene
    scene.render.engine = "CYCLES"
    scene.cycles.device = args.device
    scene.cycles.samples = args.samples
    scene.render.bake.margin = args.margin
    scene.render.bake.margin_type = "EXTEND"
    scene.render.bake.use_clear = True

    targets = select_targets(args)
    make_materials_unique_per_mesh(targets)

    # Prepare UV0/UV1 on every target mesh BEFORE baking so all objects share final geometry.
    uv_names = {}
    for obj in targets:
        uv0_name, uv1_name = ensure_uv_layers(obj, args.uv_lightmap, args.unwrap, args.island_margin)
        uv_names[obj] = (uv0_name, uv1_name)
        for slot in obj.material_slots:
            if slot.material is not None:
                pin_existing_uv0_nodes(slot.material, uv0_name)

    pass_filter = {"INDIRECT", "COLOR"} if args.mode == "indirect" else {"DIRECT", "INDIRECT", "COLOR"}
    gltf_group = get_or_create_gltf_output_group() if args.ao_distance > 0.0 else None

    # First bake ALL meshes before wiring new emission outputs so baked emission never bleeds
    # into neighboring objects baked later in the loop!
    baked_entries = []
    with tempfile.TemporaryDirectory(prefix="pe_lightmap_") as tmp_dir:
        for obj in targets:
            uv0_name, uv1_name = uv_names[obj]
            mats = [s.material for s in obj.material_slots if s.material is not None]
            if not mats:
                continue

            bpy.ops.object.select_all(action="DESELECT")
            obj.select_set(True)
            bpy.context.view_layer.objects.active = obj
            obj.data.uv_layers.active = obj.data.uv_layers[uv1_name]
            obj.data.uv_layers[uv0_name].active_render = True

            # Attach temporary float bake targets to every material on this object at once.
            raw_targets = []
            for mat in mats:
                nt = mat.node_tree
                raw = bpy.data.images.new(
                    f"{mat.name}_lm_raw", width=args.edge, height=args.edge, alpha=False, float_buffer=True
                )
                raw.colorspace_settings.name = "Linear Rec.709"
                bake_node = nt.nodes.new("ShaderNodeTexImage")
                bake_node.image = raw
                bake_node.select = True
                nt.nodes.active = bake_node
                raw_targets.append((mat, raw, bake_node))

            bpy.ops.object.bake(type="DIFFUSE", pass_filter=pass_filter, uv_layer=uv1_name)

            for mat, raw, bake_node in raw_targets:
                nt = mat.node_tree
                px = np.empty(args.edge * args.edge * 4, dtype=np.float32)
                raw.pixels.foreach_get(px)
                rgba = np.maximum(px.reshape((args.edge, args.edge, 4)), 0.0)
                if args.smooth > 0:
                    rgba = smooth_rgb_np(rgba, args.smooth)

                peak = float(max(1.0, float(rgba[:, :, :3].max())))
                mean_lin = float(rgba[:, :, :3].mean())

                srgb_rgba = np.ones_like(rgba)
                srgb_rgba[:, :, :3] = linear_to_srgb_np(rgba[:, :, :3] / peak)

                srgb_img = bpy.data.images.new(
                    f"{mat.name}_lightmap", width=args.edge, height=args.edge, alpha=False
                )
                srgb_img.colorspace_settings.name = "sRGB"
                srgb_img.pixels.foreach_set(srgb_rgba.ravel())
                srgb_img.update()
                lm_path = os.path.join(tmp_dir, f"{mat.name}_lightmap.png")
                srgb_img.filepath_raw = lm_path
                srgb_img.file_format = "PNG"
                srgb_img.save()
                srgb_img.pack()

                nt.nodes.remove(bake_node)
                bpy.data.images.remove(raw)

                ao_img = None
                if args.ao_distance > 0.0:
                    ao_img = bake_bounded_ao(obj, mat, uv1_name, args.edge, args.ao_distance, tmp_dir)

                baked_entries.append((obj, mat, uv1_name, srgb_img, ao_img, peak, mean_lin))
                print(
                    f"[pe-lightmap] Baked {mat.name} ({args.edge}px, {args.mode}): "
                    f"peakLinear={peak:.4f}, meanLinear={mean_lin:.4f}"
                )

        # Now wire UV1 emission (and optional UV1 occlusion) on all baked materials.
        for _obj, mat, uv1_name, srgb_img, ao_img, peak, _mean_lin in baked_entries:
            nt = mat.node_tree
            bsdf = find_principled(mat)
            uv1_node = nt.nodes.new("ShaderNodeUVMap")
            uv1_node.uv_map = uv1_name

            tex_lm = nt.nodes.new("ShaderNodeTexImage")
            tex_lm.image = srgb_img
            nt.links.new(uv1_node.outputs["UV"], tex_lm.inputs["Vector"])
            nt.links.new(tex_lm.outputs["Color"], bsdf.inputs["Emission Color"])
            bsdf.inputs["Emission Strength"].default_value = peak

            if ao_img is not None and gltf_group is not None:
                tex_ao = nt.nodes.new("ShaderNodeTexImage")
                tex_ao.image = ao_img
                nt.links.new(uv1_node.outputs["UV"], tex_ao.inputs["Vector"])
                gltf_out = nt.nodes.new("ShaderNodeGroup")
                gltf_out.node_tree = gltf_group
                nt.links.new(tex_ao.outputs["Color"], gltf_out.inputs["Occlusion"])

        out_path = os.path.abspath(args.out)
        os.makedirs(os.path.dirname(out_path) or ".", exist_ok=True)
        bpy.ops.object.select_all(action="DESELECT")
        for obj in targets:
            obj.select_set(True)

        bpy.ops.export_scene.gltf(
            filepath=out_path,
            export_format="GLB",
            use_selection=True,
            export_yup=True,
            export_texcoords=True,
            export_normals=True,
            export_tangents=True,
            export_materials="EXPORT",
            export_image_format="AUTO",
        )

    baked_names = [e[1].name for e in baked_entries]
    gltf_summary = verify_glb(out_path, baked_names, args.ao_distance > 0.0)

    # Estimate PsychoEngine per-model streaming detail footprint (~2 packed RGBA+mip surfaces per lightmapped material).
    est_mib = len(baked_entries) * (args.edge * args.edge * 4 * 1.34 * 2.5) / (1024 * 1024)
    import_settings = {
        "visual": True,
        "lightmap": True,
        "pivot": "source",
        "textureEdge": args.edge if est_mib <= 56.0 else min(args.edge, 512),
    }
    if est_mib > 56.0:
        print(
            f"[pe-lightmap] Note: {len(baked_entries)} lightmapped materials at {args.edge}px may exceed "
            f"PsychoEngine's 64 MiB per-model detail cap (~{est_mib:.1f} MiB). "
            f"Set per-material textureEdge in asset.import or split into multiple GLBs."
        )

    report = {
        "output": out_path,
        "mode": args.mode,
        "edge": args.edge,
        "samples": args.samples,
        "smooth": args.smooth,
        "aoDistance": args.ao_distance,
        "estimatedDetailMiB": round(est_mib, 2),
        "recommendedImportSettings": import_settings,
        "materials": [
            {
                "name": mat.name,
                "object": obj.name,
                "peakLinear": round(peak, 4),
                "meanLinear": round(mean_lin, 4),
                "emissiveStrength": round(peak, 4),
                "occlusion": ao_img is not None,
            }
            for obj, mat, _uv1, _lm, ao_img, peak, mean_lin in baked_entries
        ],
        "gltfVerified": gltf_summary,
    }
    if args.report:
        with open(args.report, "w", encoding="utf-8") as f:
            json.dump(report, f, indent=2)
    print(f"[pe-lightmap] Verified GLB exported to {out_path} ({len(gltf_summary)} lightmapped materials)")


if __name__ == "__main__":
    main()
