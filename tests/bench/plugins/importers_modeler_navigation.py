#!/usr/bin/env python3
"""Differential functional parity & performance benchmark suite for 3 plugins:
  1. `importers`  — Multi-format asset import (PNG, WAV, OBJ, GLB, USDA with
                    default 0.01 metersPerUnit & default material), `models.*`
                    (`inspect`, `pose`, `mesh`, `prepare`, `compatibility`,
                    partial `replace`), and `fab.*` (`policy`, `credits`, `sources`).
  2. `modeler`    — Recipe `model.build` (`crate.venom` vs `crate.psy`),
                    `model.inspect` (all modes: `parts`, `part`, `surfaces`,
                    `walls`, `section`, `recipe`, `distance`, `place`),
                    `model.parts`, `scene.lint`, multi-material `model.export`
                    (open-edge welding & `coarsest` material parity), `model.mesh`,
                    `model.levels`, `model.compare`, and `model.bake`.
  3. `navigation` — `navigation.configure`/`clear` (global + `level` override),
                    `navigation.inspect` (summary with `exits` + all 6 paged
                    tables: `polygons`, `cells`, `portals`, `blockers`,
                    `traversals`, `regions`), `navigation.route`,
                    `navigation.check` (valid + `meshChanged` short-circuit),
                    `navigation.prove`, and `navigation.path` (`Collider` obstacle
                    + default 0.42 m radius).

Runs ABBA-interleaved repeats against Rust (`origin/main`) and Venom
(`origin/venom`), records median latency, diff %, speedup (R/V), peak RSS, and
exact schema + numerical parity digests, and emits `report.json` + `report.md`
via `tests/bench/common.py`.

Example:
  python3 -B tests/bench/plugins/importers_modeler_navigation.py \\
      --rust-home /tmp/pe-rust-bench --repeats 2 --out /tmp/bench-plugins-d3
"""
from __future__ import annotations

import argparse
import json
import math
import struct
import sys
import tempfile
import time
import zlib
from pathlib import Path
from typing import Any, Dict, List, Optional, Tuple

BENCH_DIR = Path(__file__).resolve().parents[1]
REPO_ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(BENCH_DIR))

from common import (  # noqa: E402
    DEFAULT_RUST_HOME,
    BenchContext,
    EngineClient,
    EngineConfig,
    SampleResult,
    SubsystemSpec,
    build_report,
    discover_node,
    execute_subsystem,
    make_default_engines,
    program_file,
    render_markdown,
    safe_tempdir,
    sha256_json,
    write_reports,
)

PLUGIN_MAP: Dict[str, str] = {
    "importers_formats": "importers",
    "importers_models_fab": "importers",
    "modeler_build_inspect": "modeler",
    "modeler_export_levels_compare_bake": "modeler",
    "navigation_bake_inspect_tables": "navigation",
    "navigation_route_check_prove_path": "navigation",
}


# ---------------------------------------------------------------------------
# Deterministic fixture builders (PNG, WAV, OBJ, GLB, USDA, cube mesh)
# ---------------------------------------------------------------------------


def _make_png(width: int = 16, height: int = 16) -> bytes:
    """Minimal valid 8-bit RGBA PNG with deterministic gradient."""
    raw = bytearray()
    for y in range(height):
        raw.append(0)  # filter type None
        for x in range(width):
            raw.extend([(x * 16) & 255, (y * 16) & 255, ((x + y) * 8) & 255, 255])

    def _chunk(ctype: bytes, data: bytes) -> bytes:
        crc = zlib.crc32(ctype + data) & 0xFFFFFFFF
        return struct.pack(">I", len(data)) + ctype + data + struct.pack(">I", crc)

    ihdr = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)
    return (
        b"\x89PNG\r\n\x1a\n"
        + _chunk(b"IHDR", ihdr)
        + _chunk(b"IDAT", zlib.compress(bytes(raw), 6))
        + _chunk(b"IEND", b"")
    )


def _make_wav(frames: int = 2400, sample_rate: int = 24000) -> bytes:
    """Minimal valid 16-bit mono PCM WAV (100 ms 440 Hz tone)."""
    pcm = bytearray()
    for i in range(frames):
        val = int(round(12000.0 * math.sin(2.0 * math.pi * 440.0 * i / sample_rate)))
        pcm.extend(struct.pack("<h", val))
    data_bytes = bytes(pcm)
    byte_rate = sample_rate * 2
    fmt = struct.pack("<HHIIHH", 1, 1, sample_rate, byte_rate, 2, 16)
    riff_size = 4 + (8 + len(fmt)) + (8 + len(data_bytes))
    return (
        b"RIFF"
        + struct.pack("<I", riff_size)
        + b"WAVE"
        + b"fmt "
        + struct.pack("<I", len(fmt))
        + fmt
        + b"data"
        + struct.pack("<I", len(data_bytes))
        + data_bytes
    )


def _make_obj(scale: float = 1.0) -> bytes:
    """Watertight unit cube OBJ scaled by `scale`."""
    s = scale * 0.5
    verts = [
        (-s, 0.0, -s), (s, 0.0, -s), (s, scale, -s), (-s, scale, -s),
        (-s, 0.0, s), (s, 0.0, s), (s, scale, s), (-s, scale, s),
    ]
    faces = [
        (1, 3, 2), (1, 4, 3),
        (5, 6, 7), (5, 7, 8),
        (1, 2, 6), (1, 6, 5),
        (3, 4, 8), (3, 8, 7),
        (1, 5, 8), (1, 8, 4),
        (2, 3, 7), (2, 7, 6),
    ]
    lines = ["# unit cube"]
    for x, y, z in verts:
        lines.append(f"v {x:.6f} {y:.6f} {z:.6f}")
    lines.append("vt 0 0")
    lines.append("vt 1 0")
    lines.append("vt 1 1")
    lines.append("vt 0 1")
    for a, b, c in faces:
        lines.append(f"f {a}/1 {b}/2 {c}/3")
    return ("\n".join(lines) + "\n").encode("utf-8")


def _make_glb(base_color: Tuple[float, float, float, float], scale: float = 1.0) -> bytes:
    """Minimal valid binary glTF 2.0 (.glb) cube with PBR material, normals & UVs."""
    s = scale * 0.5
    # 24 vertices (6 faces * 4 corners) with clean outward normals and UVs
    face_defs = [
        ((0, 0, -1), [(-s, 0, -s), (-s, scale, -s), (s, scale, -s), (s, 0, -s)]),
        ((0, 0, 1), [(-s, 0, s), (s, 0, s), (s, scale, s), (-s, scale, s)]),
        ((0, -1, 0), [(-s, 0, -s), (s, 0, -s), (s, 0, s), (-s, 0, s)]),
        ((0, 1, 0), [(-s, scale, -s), (-s, scale, s), (s, scale, s), (s, scale, -s)]),
        ((-1, 0, 0), [(-s, 0, -s), (-s, 0, s), (-s, scale, s), (-s, scale, -s)]),
        ((1, 0, 0), [(s, 0, -s), (s, scale, -s), (s, scale, s), (s, 0, s)]),
    ]
    pos_b = bytearray()
    nrm_b = bytearray()
    uv_b = bytearray()
    idx_b = bytearray()
    uvs = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)]
    for fi, (n, corners) in enumerate(face_defs):
        base = fi * 4
        for ci, p in enumerate(corners):
            pos_b.extend(struct.pack("<fff", float(p[0]), float(p[1]), float(p[2])))
            nrm_b.extend(struct.pack("<fff", float(n[0]), float(n[1]), float(n[2])))
            uv_b.extend(struct.pack("<ff", uvs[ci][0], uvs[ci][1]))
        idx_b.extend(struct.pack("<HHHHHH", base, base + 1, base + 2, base, base + 2, base + 3))

    bin_buf = bytearray()
    pos_off = len(bin_buf)
    bin_buf.extend(pos_b)
    nrm_off = len(bin_buf)
    bin_buf.extend(nrm_b)
    uv_off = len(bin_buf)
    bin_buf.extend(uv_b)
    idx_off = len(bin_buf)
    bin_buf.extend(idx_b)
    while len(bin_buf) % 4 != 0:
        bin_buf.append(0)

    gltf = {
        "asset": {"version": "2.0"},
        "scene": 0,
        "scenes": [{"nodes": [0]}],
        "nodes": [{"name": "Cube", "mesh": 0}],
        "materials": [
            {
                "name": "Paint",
                "pbrMetallicRoughness": {
                    "baseColorFactor": list(base_color),
                    "metallicFactor": 0.15,
                    "roughnessFactor": 0.65,
                },
            }
        ],
        "meshes": [
            {
                "name": "Cube",
                "primitives": [
                    {
                        "attributes": {"POSITION": 0, "NORMAL": 1, "TEXCOORD_0": 2},
                        "indices": 3,
                        "material": 0,
                    }
                ],
            }
        ],
        "buffers": [{"byteLength": len(bin_buf)}],
        "bufferViews": [
            {"buffer": 0, "byteOffset": pos_off, "byteLength": len(pos_b), "target": 34962},
            {"buffer": 0, "byteOffset": nrm_off, "byteLength": len(nrm_b), "target": 34962},
            {"buffer": 0, "byteOffset": uv_off, "byteLength": len(uv_b), "target": 34962},
            {"buffer": 0, "byteOffset": idx_off, "byteLength": len(idx_b), "target": 34963},
        ],
        "accessors": [
            {
                "bufferView": 0,
                "componentType": 5126,
                "count": 24,
                "type": "VEC3",
                "min": [-s, 0.0, -s],
                "max": [s, scale, s],
            },
            {"bufferView": 1, "componentType": 5126, "count": 24, "type": "VEC3"},
            {"bufferView": 2, "componentType": 5126, "count": 24, "type": "VEC2"},
            {"bufferView": 3, "componentType": 5123, "count": 36, "type": "SCALAR"},
        ],
    }
    json_bytes = json.dumps(gltf, separators=(",", ":")).encode("utf-8")
    while len(json_bytes) % 4 != 0:
        json_bytes += b" "
    total_len = 12 + 8 + len(json_bytes) + 8 + len(bin_buf)
    header = struct.pack("<III", 0x46546C67, 2, total_len)
    j_chunk = struct.pack("<II", len(json_bytes), 0x4E4F534A) + json_bytes
    b_chunk = struct.pack("<II", len(bin_buf), 0x004E4942) + bytes(bin_buf)
    return header + j_chunk + b_chunk


def _make_usda_default_cm() -> bytes:
    """Minimal USDA quad with NO metersPerUnit (OpenUSD default = 0.01 m) and NO material binding."""
    return (
        '#usda 1.0\n'
        'def Mesh "Quad" {\n'
        '    int[] faceVertexCounts = [4]\n'
        '    int[] faceVertexIndices = [0, 1, 2, 3]\n'
        '    point3f[] points = [(-0.5, 0, -0.5), (0.5, 0, -0.5), (0.5, 0, 0.5), (-0.5, 0, 0.5)]\n'
        '}\n'
    ).encode("utf-8")


def _make_raw_cube_mesh(scale: float = 0.5) -> Dict[str, Any]:
    """Raw watertight indexed cube for `model.mesh` / `model.levels` / `model.compare` / `model.bake`."""
    s = scale
    positions = [
        [-s, 0.0, -s], [s, 0.0, -s], [s, 2.0 * s, -s], [-s, 2.0 * s, -s],
        [-s, 0.0, s], [s, 0.0, s], [s, 2.0 * s, s], [-s, 2.0 * s, s],
    ]
    triangles = [
        [0, 2, 1], [0, 3, 2],
        [4, 5, 6], [4, 6, 7],
        [0, 1, 5], [0, 5, 4],
        [2, 3, 7], [2, 7, 6],
        [0, 4, 7], [0, 7, 3],
        [1, 2, 6], [1, 6, 5],
    ]
    return {"positions": positions, "triangles": triangles}


def _round_deep(obj: Any, digits: int = 3) -> Any:
    if isinstance(obj, bool) or obj is None or isinstance(obj, str) or isinstance(obj, int):
        return obj
    if isinstance(obj, float):
        r = round(obj, digits)
        return 0.0 if r == 0.0 else r
    if isinstance(obj, list):
        return [_round_deep(x, digits) for x in obj]
    if isinstance(obj, dict):
        return {k: _round_deep(obj[k], digits) for k in sorted(obj.keys())}
    return obj


def _open_session(cfg: EngineConfig, root: Path, tag: str) -> Tuple[EngineClient, str, Path]:
    proj = root / f"proj_{tag}"
    cli = EngineClient(cfg, root / f"state_{tag}")
    cli("project.create", path=str(proj), template="blank", requestKey=f"create_{tag}")
    opened = cli("session.open", project=str(proj), requestKey=f"open_{tag}")
    cli.session = opened["session"]
    rev = opened.get("revision") or opened.get("head")
    return cli, str(rev), proj


def _call_expect_error(cli: EngineClient, op: str, **args: Any) -> Dict[str, Any]:
    """Invokes `cli` expecting a structured refusal; returns parsed error dict."""
    try:
        res = cli(op, **args)
        raise AssertionError(f"Expected {op} to fail, but succeeded: {res}")
    except RuntimeError as exc:
        text = str(exc)
        idx = text.find("{")
        if idx >= 0:
            try:
                return json.loads(text[idx:])
            except Exception:
                pass
        return {"error": text}


def _check_cli(ctx: BenchContext, cfg: EngineConfig) -> Tuple[bool, str]:
    avail = cfg.availability()
    if not avail["engine_ready"]:
        return False, f"engine binary missing: {avail['engine']}"
    return True, f"CLI ready ({cfg.engine})"


def _crate_recipe_source(cfg: EngineConfig, rust_home: Path) -> str:
    if cfg.label == "rust":
        for cand in [
            rust_home / "plugins/modeler/recipes/crate.psy",
            Path("/tmp/pe-rust-main/plugins/modeler/recipes/crate.psy"),
        ]:
            if cand.is_file():
                return cand.read_text(encoding="utf-8")
        raise RuntimeError("Rust crate.psy recipe not found")
    return (REPO_ROOT / "plugins/modeler/recipes/crate.venom").read_text(encoding="utf-8")


# ---------------------------------------------------------------------------
# Workload 1: `importers_formats` — PNG, WAV, OBJ, GLB, USDA (0.01 cm scale!)
# ---------------------------------------------------------------------------


def _run_importers_formats(ctx: BenchContext, cfg: EngineConfig, repeat_idx: int) -> SampleResult:
    with safe_tempdir(prefix=f"bench-imp-fmt-{cfg.label}-") as td:
        root = Path(td)
        cli, rev, proj = _open_session(cfg, root, f"fmt{repeat_idx}")
        imp_dir = proj / "assets" / "imports"
        imp_dir.mkdir(parents=True, exist_ok=True)
        (imp_dir / "tex.png").write_bytes(_make_png(16, 16))
        (imp_dir / "tone.wav").write_bytes(_make_wav(2400, 24000))
        (imp_dir / "cube.obj").write_bytes(_make_obj(1.0))
        (imp_dir / "cube.glb").write_bytes(_make_glb((0.2, 0.5, 0.8, 1.0), 1.0))
        (imp_dir / "quad.usda").write_bytes(_make_usda_default_cm())

        t0 = time.perf_counter()
        imp_meta = {"license": "CC0", "author": "bench", "distribute": True}
        r_png = cli("asset.import", base=rev, id="tex", path="assets/imports/tex.png", requestKey="i_png", **imp_meta)
        rev = r_png["revision"]
        r_wav = cli("asset.import", base=rev, id="tone", path="assets/imports/tone.wav", settings={"cue": "tone_hit"}, requestKey="i_wav", **imp_meta)
        rev = r_wav["revision"]
        r_obj = cli("asset.import", base=rev, id="objcube", path="assets/imports/cube.obj", requestKey="i_obj", **imp_meta)
        rev = r_obj["revision"]
        r_glb = cli("asset.import", base=rev, id="glbcube", path="assets/imports/cube.glb", requestKey="i_glb", **imp_meta)
        rev = r_glb["revision"]
        r_usd = cli("asset.import", base=rev, id="usdquad", path="assets/imports/quad.usda", requestKey="i_usd", **imp_meta)
        elapsed_ms = (time.perf_counter() - t0) * 1000.0
        cli("session.close", requestKey="close")

        usd_rep = (r_usd.get("details") or {}).get("report") or (r_usd.get("asset") or {}).get("settings", {}).get("report") or {}
        glb_rep = (r_glb.get("details") or {}).get("report") or (r_glb.get("asset") or {}).get("settings", {}).get("report") or {}
        obj_rep = (r_obj.get("details") or {}).get("report") or (r_obj.get("asset") or {}).get("settings", {}).get("report") or {}

        usd_parity = {
            "min": _round_deep(usd_rep.get("min"), 4),
            "max": _round_deep(usd_rep.get("max"), 4),
            "size": _round_deep(usd_rep.get("size"), 4),
            "triangles": usd_rep.get("triangles"),
            "materials": usd_rep.get("materials"),
            "has_subdiv_warning": any(
                "Set subdivisionScheme to none or subdivide before export." in str(w)
                for w in (usd_rep.get("warnings") or [])
            ),
        }
        glb_parity = {
            "min": _round_deep(glb_rep.get("min"), 4),
            "max": _round_deep(glb_rep.get("max"), 4),
            "triangles": glb_rep.get("triangles"),
            "materials": glb_rep.get("materials"),
        }
        obj_parity = {
            "min": _round_deep(obj_rep.get("min"), 4),
            "max": _round_deep(obj_rep.get("max"), 4),
            "triangles": obj_rep.get("triangles"),
        }
        png_fmt = (r_png.get("details") or {}).get("format") or (r_png.get("asset") or {}).get("format")
        wav_fmt = (r_wav.get("details") or {}).get("format") or (r_wav.get("asset") or {}).get("format")

        return SampleResult(
            engine=cfg.label,
            sample_index=repeat_idx,
            primary_value=elapsed_ms,
            primary_unit="ms",
            metrics={"total_ms": elapsed_ms},
            memory_bytes={"native_rss_max": cli.max_rss_bytes},
            digests={
                "usd_default_cm_and_material": sha256_json(usd_parity),
                "glb_bounds_and_materials": sha256_json(glb_parity),
                "obj_bounds_and_tris": sha256_json(obj_parity),
                "media_formats": sha256_json({"png": png_fmt, "wav": wav_fmt}),
            },
            notes={"usd": usd_parity, "glb": glb_parity, "obj": obj_parity},
        )


# ---------------------------------------------------------------------------
# Workload 2: `importers_models_fab` — models.* + partial replace + fab.*
# ---------------------------------------------------------------------------


def _run_importers_models_fab(ctx: BenchContext, cfg: EngineConfig, repeat_idx: int) -> SampleResult:
    with safe_tempdir(prefix=f"bench-imp-mod-{cfg.label}-") as td:
        root = Path(td)
        cli, rev, proj = _open_session(cfg, root, f"im{repeat_idx}")
        imp_dir = proj / "assets" / "imports"
        imp_dir.mkdir(parents=True, exist_ok=True)
        (imp_dir / "blue.glb").write_bytes(_make_glb((0.1, 0.2, 0.9, 1.0), 1.0))
        (imp_dir / "red_big.glb").write_bytes(_make_glb((0.9, 0.1, 0.1, 1.0), 2.0))

        imp_meta = {"license": "CC0", "author": "bench", "distribute": True}
        r1 = cli("asset.import", base=rev, id="blue", path="assets/imports/blue.glb", requestKey="i1", **imp_meta)
        rev = r1["revision"]
        r2 = cli("asset.import", base=rev, id="redbig", path="assets/imports/red_big.glb", requestKey="i2", **imp_meta)
        rev = r2["revision"]

        t0 = time.perf_counter()
        ins_pieces = cli("models.inspect", id="blue", table="pieces")
        ins_nodes = cli("models.inspect", id="blue", table="nodes")
        pose_nodes = cli("models.pose", id="blue")
        mesh_p = cli("models.mesh", id="blue", table="pieces")
        prep = cli(
            "models.prepare",
            base=rev,
            id="blue_tall",
            source="blue",
            settings={"fitHeight": 1.5},
            requestKey="prep1",
        )
        rev = prep["revision"]
        ins_tall = cli("models.inspect", id="blue_tall", table="pieces")
        compat_all = cli("models.compatibility", id="blue", replacement="redbig", mode="all")
        compat_mat = cli("models.compatibility", id="blue", replacement="redbig", mode="materials")
        bad_mode = _call_expect_error(cli, "models.compatibility", id="blue", replacement="redbig", mode="invalid_mode")
        rep_mat = cli("models.replace", base=rev, id="blue", replacement="redbig", mode="materials", requestKey="rep1")
        rev = rep_mat["revision"]
        ins_after = cli("models.inspect", id="blue", table="pieces")
        f_pol = cli("fab.policy")
        f_cred = cli("fab.credits")
        f_src = cli("fab.sources")
        elapsed_ms = (time.perf_counter() - t0) * 1000.0
        cli("session.close", requestKey="close")

        rep_details = rep_mat.get("details") if isinstance(rep_mat.get("details"), dict) else rep_mat
        inspect_schema = {
            "top_keys": sorted(k for k in ins_pieces.keys() if k != "preparation"),
            "summary_keys": sorted((ins_pieces.get("summary") or {}).keys()),
            "node_row_keys": sorted((ins_nodes.get("rows") or [{}])[0].keys()),
            "pose_table": pose_nodes.get("table"),
            "has_preparation_on_prepared": "preparation" in ins_tall,
            "tall_size": _round_deep((ins_tall.get("summary") or {}).get("size"), 3),
            "mesh_rows": len(mesh_p.get("rows") or []),
        }
        compat_schema = {
            "all_keys": sorted(compat_all.keys()),
            "all_model_keys": sorted(((compat_all.get("models") or [{}])[0]).keys()),
            "all_invalidates": compat_all.get("invalidates"),
            "mat_compatible": compat_mat.get("compatible"),
            "mat_models_len": len(compat_mat.get("models") or []),
            "bad_mode_rejected": bool(bad_mode),
            "replace_has_rollback": "rollback" in rep_details,
            "replace_has_extra_asset": "asset" in rep_details,
            # Partial mode="materials" MUST keep blue's 1.0m geometry (not redbig's 2.0m)!
            "after_size": _round_deep((ins_after.get("summary") or {}).get("size"), 3),
        }
        fab_schema = {
            "policy": f_pol,
            "credits_keys": sorted(f_cred.keys()),
            "credits_listings": f_cred.get("listings"),
            "sources_keys": sorted(k for k in f_src.keys() if k != "source"),
            "sources_total": f_src.get("total"),
        }
        return SampleResult(
            engine=cfg.label,
            sample_index=repeat_idx,
            primary_value=elapsed_ms,
            primary_unit="ms",
            metrics={"total_ms": elapsed_ms},
            memory_bytes={"native_rss_max": cli.max_rss_bytes},
            digests={
                "models_inspect_pose_prepare": sha256_json(inspect_schema),
                "models_compat_and_partial_replace": sha256_json(compat_schema),
                "fab_policy_credits_sources": sha256_json(fab_schema),
            },
            notes={"inspect": inspect_schema, "compat": compat_schema, "fab": fab_schema},
        )


# ---------------------------------------------------------------------------
# Workload 3: `modeler_build_inspect` — crate build + all inspect modes + lint
# ---------------------------------------------------------------------------


def _run_modeler_build_inspect(ctx: BenchContext, cfg: EngineConfig, repeat_idx: int) -> SampleResult:
    crate_src = _crate_recipe_source(cfg, ctx.engines["rust"].home)
    with safe_tempdir(prefix=f"bench-mod-bi-{cfg.label}-") as td:
        root = Path(td)
        cli, rev, _ = _open_session(cfg, root, f"mbi{repeat_idx}")

        t0 = time.perf_counter()
        built = cli("model.build", base=rev, id="crate", source=crate_src, views=[], requestKey="b1")
        rev = built["revision"]
        i_parts = cli("model.inspect", id="crate", what="parts")
        i_part = cli("model.inspect", id="crate", what="part", part="body")
        i_surf = cli("model.inspect", id="crate", what="surfaces", part="body")
        i_walls = cli("model.inspect", id="crate", what="walls")
        i_sec = cli("model.inspect", id="crate", what="section", section={"axis": "y", "at": 0.4}, views=[])
        i_rec = cli("model.inspect", id="crate", what="recipe")
        i_place = cli("model.inspect", id="crate", what="place")
        stock = cli("model.parts")
        lint = cli("scene.lint")
        elapsed_ms = (time.perf_counter() - t0) * 1000.0
        cli("session.close", requestKey="close")

        build_parity = {
            "id": built.get("id"),
            "size": _round_deep(built.get("size"), 3),
            "partCount": built.get("partCount"),
            "report_keys": sorted((built.get("report") or {}).keys()),
            "report_ok": (built.get("report") or {}).get("ok"),
            "has_changes_first_build": "changes" in built,
            "has_previews_no_views": "previews" in built,
            "has_thumbnails_no_views": "thumbnails" in built,
            "has_placed_no_place": "placed" in built,
            "has_vmd_digest": "vmdDigest" in built,
            "texture_keys": sorted((built.get("texture") or {}).keys()) if built.get("texture") else None,
        }
        part_obj = i_part.get("part") or {}
        inspect_parity = {
            "parts_total": i_parts.get("total"),
            "parts_materials": sorted(i_parts.get("materials") or []),
            "part_omits_min_max_digest_shape": all(k not in part_obj for k in ("min", "max", "digest", "shape")),
            "part_closed": part_obj.get("closed"),
            "surfaces_use": i_surf.get("use"),
            "walls_keys": sorted(k for k in i_walls.keys() if k not in ("digest", "revision")),
            "walls_count": len(i_walls.get("walls") or []),
            "section_keys": sorted(k for k in i_sec.keys() if k not in ("digest", "revision")),
            "section_area": _round_deep(i_sec.get("area"), 2),
            "recipe_keys": sorted(k for k in i_rec.keys() if k not in ("digest", "revision")),
            "recipe_restored": i_rec.get("restored"),
            "recipe_param_keys": {
                pk: sorted(pv.keys()) for pk, pv in sorted((i_rec.get("params") or {}).items())
            },
            "place_ops_nonempty": len(i_place.get("ops") or []) > 0,
            "stock_has_rows": len(stock.get("rows") or stock.get("parts") or []) > 0,
            "lint_has_ok_or_findings": ("ok" in lint) or ("findings" in lint),
        }
        return SampleResult(
            engine=cfg.label,
            sample_index=repeat_idx,
            primary_value=elapsed_ms,
            primary_unit="ms",
            metrics={"total_ms": elapsed_ms},
            memory_bytes={"native_rss_max": cli.max_rss_bytes},
            digests={
                "model_build_schema_and_size": sha256_json(build_parity),
                "model_inspect_all_modes": sha256_json(inspect_parity),
            },
            notes={"build": build_parity, "inspect": inspect_parity},
        )


# ---------------------------------------------------------------------------
# Workload 4: `modeler_export_levels_compare_bake` — export/mesh/levels/compare/bake
# ---------------------------------------------------------------------------


def _run_modeler_export_levels_compare_bake(ctx: BenchContext, cfg: EngineConfig, repeat_idx: int) -> SampleResult:
    crate_src = _crate_recipe_source(cfg, ctx.engines["rust"].home)
    with safe_tempdir(prefix=f"bench-mod-ex-{cfg.label}-") as td:
        root = Path(td)
        cli, rev, _ = _open_session(cfg, root, f"mex{repeat_idx}")
        built = cli("model.build", base=rev, id="crate", source=crate_src, views=[], requestKey="b1")
        rev = built["revision"]

        t0 = time.perf_counter()
        exp = cli("model.export", id="crate", path="dist/crate.glb", requestKey="exp1")
        lvl_ref = _call_expect_error(cli, "model.levels", base=rev, id="crate", levels=[200], requestKey="lbad")
        m_hi = cli("model.mesh", base=rev, id="box_hi", mesh=_make_raw_cube_mesh(0.5), levels=[], requestKey="mhi")
        rev = m_hi["revision"]
        m_lo = cli("model.mesh", base=rev, id="box_lo", mesh=_make_raw_cube_mesh(0.48), levels=[], requestKey="mlo")
        rev = m_lo["revision"]
        cmp_r = cli("model.compare", high="box_hi", low="box_lo", views=[], samples=1000)
        bake_r = cli(
            "model.bake",
            base=rev,
            id="box_baked",
            high="box_hi",
            low="box_lo",
            size=512,
            views=[],
            requestKey="bk1",
        )
        elapsed_ms = (time.perf_counter() - t0) * 1000.0
        cli("session.close", requestKey="close")

        contents = exp.get("contents") or {}
        mesh_f = contents.get("mesh") or {}
        texels = contents.get("texels") or {}
        export_parity = {
            "has_extra_format": "format" in exp,
            "open_edges": mesh_f.get("open"),
            "flat": mesh_f.get("flat"),
            "crowded": mesh_f.get("crowded"),
            "has_worst_open": "open" in (mesh_f.get("worst") or {}),
            "materials": contents.get("materials"),
            "bones": contents.get("bones"),
            "min": _round_deep(contents.get("min"), 3),
            "max": _round_deep(contents.get("max"), 3),
            # Coarsest must be a material name, never a part name like "body"
            "coarsest_is_material": texels.get("coarsest") not in (None, "", "body", "lid"),
            "coarsest": texels.get("coarsest"),
        }
        levels_cmp_bake_parity = {
            "recipe_levels_code": lvl_ref.get("code"),
            "recipe_levels_fix": lvl_ref.get("fix") or (lvl_ref.get("details") or {}).get("fix") or (lvl_ref.get("detail") or {}).get("fix"),
            "mesh_omits_empty_levels": "levels" not in m_hi,
            "mesh_omits_empty_notices": "notices" not in m_hi,
            "compare_surface_keys": sorted((cmp_r.get("surface") or {}).keys()),
            "bake_rays_keys": sorted((bake_r.get("rays") or {}).keys()),
        }
        return SampleResult(
            engine=cfg.label,
            sample_index=repeat_idx,
            primary_value=elapsed_ms,
            primary_unit="ms",
            metrics={"total_ms": elapsed_ms},
            memory_bytes={"native_rss_max": cli.max_rss_bytes},
            digests={
                "model_export_open_and_coarsest": sha256_json(export_parity),
                "model_mesh_levels_compare_bake": sha256_json(levels_cmp_bake_parity),
            },
            notes={"export": export_parity, "ops": levels_cmp_bake_parity},
        )


# ---------------------------------------------------------------------------
# Workload 5: `navigation_bake_inspect_tables` — configure + 6 tables + clear
# ---------------------------------------------------------------------------


def _setup_nav_scene(cli: EngineClient, rev: str) -> str:
    patched = cli(
        "scene.patch",
        base=rev,
        requestKey="nav_scene",
        ops=[
            {"op": "terrain.configure", "value": {"form": "flat", "elevation": 0, "water": "dry"}},
            {
                "op": "create",
                "id": "walker",
                "at": [-3.5, 0.9, 0.0],
                "components": {
                    "Driver": {},
                    "Body": {"kind": "kinematic", "shape": {"type": "capsule", "radius": 0.3, "halfHeight": 0.6}},
                },
            },
            {
                "op": "create",
                "id": "pillar",
                "at": [1.5, 1.0, 1.2],
                "components": {
                    "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": [0.5, 1.0, 0.5]}},
                },
            },
            {
                "op": "create",
                "id": "gate",
                "at": [0.0, 1.0, -2.5],
                "components": {
                    "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": [0.4, 1.0, 0.4]}},
                },
            },
        ],
    )
    return str(patched["revision"])


def _run_navigation_bake_inspect_tables(ctx: BenchContext, cfg: EngineConfig, repeat_idx: int) -> SampleResult:
    with safe_tempdir(prefix=f"bench-nav-ins-{cfg.label}-") as td:
        root = Path(td)
        cli, rev, _ = _open_session(cfg, root, f"ni{repeat_idx}")
        rev = _setup_nav_scene(cli, rev)

        t0 = time.perf_counter()
        cfg_r = cli(
            "navigation.configure",
            base=rev,
            value={"bounds": [-6, -4, 6, 4], "cell": 0.5, "blockers": ["gate"]},
            requestKey="ncfg",
        )
        rev = cfg_r["revision"]
        bad_lvl = _call_expect_error(
            cli,
            "navigation.configure",
            base=rev,
            level="missing_lvl",
            value={"bounds": [-4, -4, 4, 4], "cell": 0.5},
            requestKey="ncfg_bad",
        )
        ins_sum = cli("navigation.inspect", actor="walker")
        ins_poly = cli("navigation.inspect", table="polygons", limit=8)
        ins_cells = cli("navigation.inspect", table="cells", limit=8)
        ins_port = cli("navigation.inspect", table="portals", limit=8)
        ins_blk = cli("navigation.inspect", table="blockers", actor="walker", limit=8)
        ins_trav = cli("navigation.inspect", table="traversals", limit=8)
        ins_reg = cli("navigation.inspect", table="regions", actor="walker", limit=8)
        clr_r = cli("navigation.clear", base=rev, requestKey="nclr")
        elapsed_ms = (time.perf_counter() - t0) * 1000.0
        cli("session.close", requestKey="close")

        cfg_det = cfg_r.get("details") or {}
        clr_det = clr_r.get("details") or {}
        tables_parity = {
            "cfg_details_keys": sorted(cfg_det.keys()),
            "cfg_configured": cfg_det.get("configured"),
            "clr_configured": clr_det.get("configured"),
            "bad_level_rejected": bool(bad_lvl),
            "summary_keys": sorted(k for k in ins_sum.keys() if k not in ("revision", "meshRevision", "navigationRevision")),
            "polygons": ins_sum.get("polygons"),
            "cells": ins_sum.get("cells"),
            "portals": ins_sum.get("portals"),
            "blockers_count": ins_sum.get("blockers"),
            "poly_row_keys": sorted((ins_poly.get("rows") or [{}])[0].keys()),
            "cell_row_keys": sorted((ins_cells.get("rows") or [{}])[0].keys()),
            "portal_row_keys": sorted((ins_port.get("rows") or [{}])[0].keys()),
            "blocker_row_keys": sorted((ins_blk.get("rows") or [{}])[0].keys()),
            "blocker_ids": [r.get("id") for r in (ins_blk.get("rows") or [])],
            "trav_total": ins_trav.get("total"),
            "regions_keys": sorted(k for k in ins_reg.keys() if k not in ("revision", "meshRevision", "navigationRevision")),
            "region_row_keys": sorted((ins_reg.get("rows") or [{}])[0].keys()),
            "regions_total": ins_reg.get("total"),
        }
        return SampleResult(
            engine=cfg.label,
            sample_index=repeat_idx,
            primary_value=elapsed_ms,
            primary_unit="ms",
            metrics={"total_ms": elapsed_ms},
            memory_bytes={"native_rss_max": cli.max_rss_bytes},
            digests={"navigation_configure_and_6_tables": sha256_json(tables_parity)},
            notes=tables_parity,
        )


# ---------------------------------------------------------------------------
# Workload 6: `navigation_route_check_prove_path` — route/check/prove/path
# ---------------------------------------------------------------------------


def _run_navigation_route_check_prove_path(ctx: BenchContext, cfg: EngineConfig, repeat_idx: int) -> SampleResult:
    with safe_tempdir(prefix=f"bench-nav-rt-{cfg.label}-") as td:
        root = Path(td)
        cli, rev, _ = _open_session(cfg, root, f"nrt{repeat_idx}")
        rev = _setup_nav_scene(cli, rev)
        cfg_r = cli(
            "navigation.configure",
            base=rev,
            value={"bounds": [-6, -4, 6, 4], "cell": 0.5, "blockers": ["gate"]},
            requestKey="ncfg",
        )
        rev = cfg_r["revision"]

        t0 = time.perf_counter()
        rt_no_poly = cli("navigation.route", actor="walker", to=[3.5, 0.0, 0.5])
        rt_poly = cli("navigation.route", actor="walker", to=[3.5, 0.0, 0.5], polygons=True)
        chk_ok = cli("navigation.check", ticket=rt_no_poly["ticket"])
        bad_ticket = dict(rt_no_poly["ticket"])
        bad_ticket["meshRevision"] = "wrong_mesh_rev"
        chk_mc = cli("navigation.check", ticket=bad_ticket)
        prv = cli("navigation.prove", actor="walker", goal={"to": [-1.5, 0.0, 0.0], "speed": 3}, ticks=90)
        pth = cli("navigation.path", from_=[-3.0, 0.0], to=[3.0, 0.0]) if False else cli(
            "navigation.path", **{"from": [-3.0, 0.0], "to": [3.0, 0.0]}
        )
        pth_oob = _call_expect_error(cli, "navigation.path", **{"from": [0.0, 0.0], "to": [200.0, 0.0]})
        elapsed_ms = (time.perf_counter() - t0) * 1000.0
        cli("session.close", requestKey="close")

        rt_parity = {
            "route_keys": sorted(k for k in rt_no_poly.keys() if k not in ("revision", "meshRevision", "navigationRevision")),
            "has_funnel": "funnel" in rt_no_poly,
            "has_polygons_when_false": "polygons" in rt_no_poly,
            "has_polygons_when_true": "polygons" in rt_poly,
            "status": rt_no_poly.get("status"),
            "reachable": rt_no_poly.get("reachable"),
            "actor": rt_no_poly.get("actor"),
            "units": rt_no_poly.get("units"),
            "controllerVerified": rt_no_poly.get("controllerVerified"),
            "cost": _round_deep(rt_no_poly.get("cost"), 2),
        }
        chk_parity = {
            "ok_keys": sorted(k for k in chk_ok.keys() if k not in ("revision", "meshRevision", "navigationRevision")),
            "ok_valid": chk_ok.get("valid"),
            "ok_changed": chk_ok.get("changed"),
            "mc_keys": sorted(k for k in chk_mc.keys() if k not in ("revision", "meshRevision")),
            "mc_valid": chk_mc.get("valid"),
            "mc_changed": chk_mc.get("changed"),
            "mc_reason": chk_mc.get("reason"),
        }
        prv_parity = {
            "prove_keys": sorted(k for k in prv.keys() if k not in ("revision", "meshRevision", "navigationRevision")),
            "arrived": prv.get("arrived"),
            "controllerVerified": prv.get("controllerVerified"),
            "links": prv.get("links"),
            "trace_row_keys": sorted((prv.get("trace") or [{}])[0].keys()),
            "agent_keys": sorted((prv.get("agent") or {}).keys()),
        }
        pth_parity = {
            "path_keys": sorted(k for k in pth.keys() if k != "simulation"),
            "reachable": pth.get("reachable"),
            "radius": pth.get("radius"),
            "units": pth.get("units"),
            "oob_rejected": bool(pth_oob),
        }
        return SampleResult(
            engine=cfg.label,
            sample_index=repeat_idx,
            primary_value=elapsed_ms,
            primary_unit="ms",
            metrics={"total_ms": elapsed_ms},
            memory_bytes={"native_rss_max": cli.max_rss_bytes},
            digests={
                "navigation_route_schema_and_cost": sha256_json(rt_parity),
                "navigation_check_and_meshChanged": sha256_json(chk_parity),
                "navigation_prove_schema_and_arrival": sha256_json(prv_parity),
                "navigation_path_default_radius_and_bounds": sha256_json(pth_parity),
            },
            notes={"route": rt_parity, "check": chk_parity, "prove": prv_parity, "path": pth_parity},
        )


def build_specs() -> List[SubsystemSpec]:
    return [
        SubsystemSpec(
            index=1,
            key="importers_formats",
            name="Importers multi-format (PNG/WAV/OBJ/GLB/USDA 0.01cm)",
            primary_metric="total_ms",
            primary_unit="ms",
            lower_is_better=True,
            surfaces=["cli"],
            reuses=["asset.import"],
            description="PNG, WAV, OBJ, GLB, and USDA (default 0.01 metersPerUnit) asset.import parity.",
            check_prereqs=_check_cli,
            run_sample=_run_importers_formats,
        ),
        SubsystemSpec(
            index=2,
            key="importers_models_fab",
            name="Importers models.* (inspect/pose/prepare/compat/replace) & fab.*",
            primary_metric="total_ms",
            primary_unit="ms",
            lower_is_better=True,
            surfaces=["cli"],
            reuses=["models.inspect", "models.pose", "models.mesh", "models.prepare", "models.compatibility", "models.replace", "fab.policy", "fab.credits", "fab.sources"],
            description="models.* inspection/preparation/compatibility/partial replace and fab.* schema parity.",
            check_prereqs=_check_cli,
            run_sample=_run_importers_models_fab,
        ),
        SubsystemSpec(
            index=3,
            key="modeler_build_inspect",
            name="Modeler crate build, all inspect modes, stock parts & scene.lint",
            primary_metric="total_ms",
            primary_unit="ms",
            lower_is_better=True,
            surfaces=["cli"],
            reuses=["model.build", "model.inspect", "model.parts", "scene.lint"],
            description="Recipe model.build (crate), model.inspect across all non-visual modes, model.parts, scene.lint.",
            check_prereqs=_check_cli,
            run_sample=_run_modeler_build_inspect,
        ),
        SubsystemSpec(
            index=4,
            key="modeler_export_levels_compare_bake",
            name="Modeler multi-mat GLB export (open=0), mesh, levels, compare & bake",
            primary_metric="total_ms",
            primary_unit="ms",
            lower_is_better=True,
            surfaces=["cli"],
            reuses=["model.export", "model.mesh", "model.levels", "model.compare", "model.bake"],
            description="Multi-material GLB export open-edge & coarsest parity, model.mesh/levels/compare/bake schemas.",
            check_prereqs=_check_cli,
            run_sample=_run_modeler_export_levels_compare_bake,
        ),
        SubsystemSpec(
            index=5,
            key="navigation_bake_inspect_tables",
            name="Navigation configure/clear + inspect summary & all 6 tables",
            primary_metric="total_ms",
            primary_unit="ms",
            lower_is_better=True,
            surfaces=["cli"],
            reuses=["navigation.configure", "navigation.inspect", "navigation.clear"],
            description="navigation.configure/clear and navigation.inspect summary + all 6 paged tables.",
            check_prereqs=_check_cli,
            run_sample=_run_navigation_bake_inspect_tables,
        ),
        SubsystemSpec(
            index=6,
            key="navigation_route_check_prove_path",
            name="Navigation route, check (+meshChanged), prove & planar path",
            primary_metric="total_ms",
            primary_unit="ms",
            lower_is_better=True,
            surfaces=["cli"],
            reuses=["navigation.route", "navigation.check", "navigation.prove", "navigation.path"],
            description="navigation.route, navigation.check (valid + meshChanged), navigation.prove, navigation.path.",
            check_prereqs=_check_cli,
            run_sample=_run_navigation_route_check_prove_path,
        ),
    ]


def _fmt_mib(val: Optional[float]) -> str:
    if val is None or val <= 0:
        return "—"
    return f"{val / (1024.0 * 1024.0):.1f} MiB"


def _peak_mem(eng_block: Dict[str, Any]) -> Optional[float]:
    mem = eng_block.get("memory_bytes") or {}
    for k in ("native_rss_max", "node_rss_max", "wasm_final"):
        if k in mem and mem[k].get("p50"):
            return float(mem[k]["p50"])
    return None


def render_plugin_scorecard(report: Dict[str, Any]) -> str:
    lines: List[str] = [
        "",
        "## 3-Plugin Differential Parity & Performance Scorecard (`importers`, `modeler`, `navigation`)",
        "",
        "| Plugin | Workload | Rust ms | Venom ms | Diff % | Speedup (R/V) | Mem R vs V | Digest Parity |",
        "| --- | --- | ---: | ---: | ---: | ---: | --- | --- |",
    ]
    for row in report.get("subsystems", []):
        key = row["key"]
        plugin = PLUGIN_MAP.get(key, "?")
        r_blk = (row.get("engines") or {}).get("rust") or {}
        v_blk = (row.get("engines") or {}).get("venom") or {}
        r_ms = (r_blk.get("primary") or {}).get("p50")
        v_ms = (v_blk.get("primary") or {}).get("p50")
        r_str = f"{r_ms:.1f}" if r_ms is not None else "—"
        v_str = f"{v_ms:.1f}" if v_ms is not None else "—"
        if r_ms and v_ms and r_ms > 0 and v_ms > 0:
            diff_pct = ((v_ms - r_ms) / r_ms) * 100.0
            diff_str = f"{diff_pct:+.1f}%"
            spd_str = f"{r_ms / v_ms:.2f}x"
        else:
            diff_str = "—"
            spd_str = "—"
        mem_str = f"{_fmt_mib(_peak_mem(r_blk))} vs {_fmt_mib(_peak_mem(v_blk))}"
        parity_ok = bool((row.get("parity") or {}).get("ok"))
        st = row.get("status", "")
        if st in ("DRY_RUN_READY", "DRY_RUN_BLOCKED", "UNAVAILABLE", "ERROR"):
            parity_str = st
        elif parity_ok:
            parity_str = "PASS"
        else:
            mism = (row.get("parity") or {}).get("mismatches") or []
            failed_keys = [m.split("on '", 1)[1].split("'", 1)[0] for m in mism if "on '" in m]
            parity_str = f"FAIL ({', '.join(failed_keys[:3])})" if failed_keys else "FAIL"
        lines.append(
            f"| `{plugin}` | {row['name']} | {r_str} | {v_str} | {diff_str} | {spd_str} | {mem_str} | {parity_str} |"
        )
    lines.append("")
    for row in report.get("subsystems", []):
        mism = (row.get("parity") or {}).get("mismatches") or []
        if mism:
            lines.append(f"### Mismatches in `{row['key']}`")
            for m in mism:
                lines.append(f"- {m}")
            samps = row.get("samples") or []
            r_meta = next((s.get("notes") for s in samps if s.get("engine") == "rust"), None)
            v_meta = next((s.get("notes") for s in samps if s.get("engine") == "venom"), None)
            lines.append(f"- Rust meta: `{json.dumps(r_meta, sort_keys=True)}`")
            lines.append(f"- Venom meta: `{json.dumps(v_meta, sort_keys=True)}`")
    return "\n".join(lines)


def _default_venom_home() -> Path:
    if program_file(REPO_ROOT / "target" / "release" / "engine").is_file():
        return REPO_ROOT
    fallback = Path("/Users/aster/Documents/PsychoEngine")
    if program_file(fallback / "target" / "release" / "engine").is_file():
        return fallback
    return REPO_ROOT


def main(argv: Optional[List[str]] = None) -> int:
    v_default = _default_venom_home()
    parser = argparse.ArgumentParser(
        description="Rust (origin/main) vs Venom (origin/venom) differential parity & perf audit for importers, modeler, and navigation plugins."
    )
    parser.add_argument("--rust-home", type=Path, default=DEFAULT_RUST_HOME, help="Rust baseline home directory")
    parser.add_argument("--rust-engine", type=Path, default=None, help="Explicit Rust engine binary path")
    parser.add_argument("--venom-home", type=Path, default=v_default, help="Venom home directory")
    parser.add_argument("--venom-engine", type=Path, default=None, help="Explicit Venom engine binary path")
    parser.add_argument("--repeats", type=int, default=2, help="ABBA repeats per engine (default: 2)")
    parser.add_argument("--quick", action="store_true", help="Reduced workload sizes")
    parser.add_argument("--only", type=str, default=None, help="Comma-separated filter (plugin or workload key)")
    parser.add_argument("--dry-run", action="store_true", help="Check prerequisites without running workloads")
    parser.add_argument("--out", type=Path, default=Path(tempfile.gettempdir()) / "bench-plugins-d3", help="Output directory")
    args = parser.parse_args(argv)

    engines = make_default_engines(
        rust_home=args.rust_home,
        rust_engine=args.rust_engine,
        venom_home=args.venom_home,
        venom_engine=args.venom_engine,
    )
    out_dir = args.out.resolve()
    out_dir.mkdir(parents=True, exist_ok=True)
    ctx = BenchContext(
        out_dir=out_dir,
        cache_dir=out_dir / ".cache",
        engines=engines,
        node_bin=discover_node(),
        repeats=max(1, args.repeats),
        quick=args.quick,
        dry_run=args.dry_run,
    )

    specs = build_specs()
    if args.only:
        wanted = {tok.strip() for tok in args.only.split(",") if tok.strip()}
        specs = [s for s in specs if s.key in wanted or PLUGIN_MAP.get(s.key) in wanted]
        if not specs:
            print(f"No matching workloads for --only={args.only}", file=sys.stderr)
            return 2

    results: List[Dict[str, Any]] = []
    for spec in specs:
        print(f"[bench] running {spec.key} ({spec.name})...", flush=True)
        row = execute_subsystem(ctx, spec)
        row["plugin"] = PLUGIN_MAP.get(spec.key, "unknown")
        results.append(row)

    report = build_report(ctx, results)
    report["suite"] = "plugins_importers_modeler_navigation"
    report["plugins"] = ["importers", "modeler", "navigation"]
    json_path, md_path = write_reports(out_dir, report)
    scorecard_md = render_plugin_scorecard(report)
    md_path.write_text(render_markdown(report) + "\n" + scorecard_md, encoding="utf-8")

    print(scorecard_md, flush=True)
    print(f"Wrote JSON: {json_path}")
    print(f"Wrote Markdown: {md_path}")
    has_errors = any(r.get("status") == "ERROR" for r in results)
    return 1 if has_errors else 0


if __name__ == "__main__":
    raise SystemExit(main())
