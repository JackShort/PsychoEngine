"""Subsystem 10: Asset Processing — GPU texture block compression, virtual tiles, GLB import & Brotli packing.

Exercises BOTH:
1. Wasm texture block encoding (`encode_blocks` for BC7, ETC2, ASTC) via
   `suites/js/assets_wasm.mjs` with exact SHA-256 verification and bytes-copied telemetry.
2. Native CLI procedural surface PNG import (reusing `virtual_texturing.py`
   texture generator) + procedural GLB import (`large_scene.py` office generator) +
   `build.create` Brotli/scenery packing.
"""
from __future__ import annotations

from pathlib import Path
import struct
import sys
import tempfile
from typing import Any, Dict, List, Tuple
import zlib

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from common import (  # noqa: E402
    BenchContext,
    EngineClient,
    EngineConfig,
    JS_DIR,
    ROOT,
    SampleResult,
    SubsystemSpec,
    run_standalone_suite,
    safe_tempdir,
)


def _make_surface_png(edge: int) -> bytes:
    """Deterministic fine-grid PBR surface PNG matching tests/e2e/virtual_texturing.py."""
    def chunk(key: bytes, raw: bytes) -> bytes:
        return struct.pack(">I", len(raw)) + key + raw + struct.pack(">I", zlib.crc32(key + raw))

    head = struct.pack(">IIBBBBB", edge, edge, 8, 2, 0, 0, 0)
    dark = bytes([18, 18, 18]) * edge
    rows: List[bytes] = []
    for y in range(edge):
        if y % 16 == 0:
            rows.append(b"\x00" + dark)
            continue
        cy = y // 64
        line = bytearray(edge * 3)
        for x in range(edge):
            if x % 16 == 0:
                line[3 * x : 3 * x + 3] = b"\x12\x12\x12"
            else:
                cx = x // 64
                line[3 * x] = 60 + (cx * 37) % 160
                line[3 * x + 1] = 60 + (cy * 53) % 160
                line[3 * x + 2] = 60 + ((cx + cy) * 29) % 160
        rows.append(b"\x00" + bytes(line))
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", head)
        + chunk(b"IDAT", zlib.compress(b"".join(rows), 6))
        + chunk(b"IEND", b"")
    )


def _check_prereqs(ctx: BenchContext, cfg: EngineConfig) -> Tuple[bool, str]:
    avail = cfg.availability()
    if ctx.node_bin is None:
        return False, "Node.js not found"
    if not avail["client_ready"] and not avail["web_export_ready"]:
        return False, f"Wasm client missing: {avail['client']}"
    return True, "Wasm encode_blocks ready" + (" + native CLI surface/GLB/Brotli pack" if avail["engine_ready"] else "")


def _native_asset_pack(ctx: BenchContext, cfg: EngineConfig) -> Dict[str, Any]:
    sys.path.insert(0, str(ROOT / "tests/e2e"))
    from large_scene import office  # noqa: E402

    tex_edge = 512 if ctx.quick else 2048
    glb_tris = 45_000 if ctx.quick else 180_000

    with safe_tempdir(prefix=f"bench-assets-{cfg.label}-") as tmp:
        work = Path(tmp)
        client = EngineClient(cfg, work / "state")
        project = work / "project"
        client("project.create", path=str(project), id="bench_assets", template="blank", requestKey="new")
        opened = client("session.open", project=str(project), requestKey="open")
        client.session = opened["session"]

        assets_dir = project / "assets"
        assets_dir.mkdir(exist_ok=True)
        png_bytes = _make_surface_png(tex_edge)
        (assets_dir / "tile_grid.png").write_bytes(png_bytes)
        actual_tris = office(assets_dir / "office0.glb", seed=1, triangles=glb_tris)
        glb_bytes = (assets_dir / "office0.glb").stat().st_size

        imp_tex, tex_meta = client.call_timed(
            "asset.import",
            base=opened["revision"],
            id="tile_grid",
            path="assets/tile_grid.png",
            author="Bench",
            license="CC0-1.0",
            distribute=True,
            requestKey="imp-tex",
            settings={"kind": "surface", "textureEdge": tex_edge},
        )
        imp_glb, glb_meta = client.call_timed(
            "asset.import",
            base=imp_tex["revision"],
            id="office0",
            path="assets/office0.glb",
            author="Bench",
            license="CC0-1.0",
            distribute=True,
            requestKey="imp-glb",
            settings={"visual": True, "triangles": 500000, "clustered": True},
        )
        rev = client(
            "scene.patch",
            base=imp_glb["revision"],
            requestKey="place",
            ops=[
                {"op": "create", "id": "bldg", "at": [0, 0, -25], "components": {"Visual": {"kind": "model", "asset": "office0"}}},
                {"op": "create", "id": "plate", "at": [0, 0.05, 0], "components": {"Visual": {"kind": "plane", "size": [4, 1, 4], "material": "tile_grid"}}},
            ],
        )["revision"]

        job = client("build.create", revision=rev, requestKey="pack")
        done, build_ms = client.await_build(job, timeout=300)
        build_id = done.get("build") or (done.get("result") or {}).get("build")
        build_dir = project / ".engine/builds" / build_id
        packed_bytes = sum(p.stat().st_size for p in build_dir.rglob("*") if p.is_file()) if build_dir.is_dir() else 0

        return {
            "native_tex_import_ms": float(tex_meta["wall_ms"]),
            "native_glb_import_ms": float(glb_meta["wall_ms"]),
            "native_pack_build_ms": float(build_ms),
            "native_input_bytes": len(png_bytes) + glb_bytes,
            "native_packed_bytes": packed_bytes,
            "native_glb_triangles": float(actual_tris),
            "native_rss_max": client.max_rss_bytes,
        }


def _run_sample(ctx: BenchContext, cfg: EngineConfig, sample_idx: int) -> SampleResult:
    app_dir = ctx.ensure_blank_app(cfg)
    if app_dir is None:
        raise RuntimeError(f"No Wasm client available for {cfg.label}")
    args: List[Any] = [app_dir]
    if ctx.quick:
        args.append("--quick")
    payload, proc = ctx.run_node(JS_DIR / "assets_wasm.mjs", args, timeout=240)
    pf = payload["perFormat"]

    metrics: Dict[str, float] = {
        "wasm_encode_total_p50_ms": float(payload["totalEncodeP50Ms"]),
        "wasm_bc7_p50_ms": float(pf["bc7"]["p50Ms"]),
        "wasm_bc7_mpix_s": float(pf["bc7"]["mpixPerSec"]),
        "wasm_etc2_p50_ms": float(pf["etc2"]["p50Ms"]),
        "wasm_astc_p50_ms": float(pf["astc"]["p50Ms"]),
    }
    digests = dict(payload["digests"])
    memory_bytes: Dict[str, Any] = {
        "wasm_initial": int(payload["memoryBytes"]["initial"]),
        "wasm_final": int(payload["memoryBytes"]["final"]),
        "node_rss_max": int(proc["max_rss_bytes"]),
    }
    bytes_copied = int(payload["bytesCopied"])

    if cfg.availability()["engine_ready"]:
        native = _native_asset_pack(ctx, cfg)
        metrics["native_tex_import_ms"] = native["native_tex_import_ms"]
        metrics["native_glb_import_ms"] = native["native_glb_import_ms"]
        metrics["native_pack_build_ms"] = native["native_pack_build_ms"]
        memory_bytes["native_rss_max"] = int(native["native_rss_max"])
        bytes_copied += int(native["native_input_bytes"]) + int(native["native_packed_bytes"])

    return SampleResult(
        engine=cfg.label,
        sample_index=sample_idx,
        primary_value=float(payload["totalEncodeP50Ms"]),
        primary_unit="ms",
        metrics=metrics,
        digests=digests,
        engine_specific_digests={"wasm_sha256": str(payload["wasmSha256"])},
        memory_bytes=memory_bytes,
        bytes_copied=bytes_copied,
        notes={"edge": payload["edge"], "formats": list(pf.keys())},
    )


BENCHMARK = SubsystemSpec(
    index=10,
    key="assets",
    name="Asset processing",
    primary_metric="wasm_encode_total_p50_ms",
    primary_unit="ms",
    lower_is_better=True,
    surfaces=["WebAssembly (BC7/ETC2/ASTC encode_blocks)", "Native CLI (PNG surface + GLB import + Brotli build pack)"],
    reuses=["tests/e2e/virtual_texturing.py", "tests/e2e/large_scene.py", "suites/js/assets_wasm.mjs"],
    description="GPU texture block encoding (BC7/ETC2/ASTC), virtual tile surface import, clustered GLB cook, and Brotli packing.",
    check_prereqs=_check_prereqs,
    run_sample=_run_sample,
    root_cause_hint="Inspect BC7/ETC2/ASTC encoder loops, PNG/Brotli compression levels, or Wasm scratch buffer copies",
)

if __name__ == "__main__":
    run_standalone_suite(BENCHMARK)
