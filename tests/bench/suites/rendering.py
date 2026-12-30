"""Subsystem 01: Rendering — WebGPU frame rendering parity & timing.

Reuses `tests/e2e/city_parity.py` / `tests/e2e/city-parity.mjs` (24,265-entity
synthetic city in Chromium WebGPU with pixel parity checks) when `--browser` or
pre-exported `--rust-web` / `--venom-web` roots are provided, AND benchmarks
native headless WebGPU rendering via `render.capture` (`backend="native"`) on an
identical deterministic multi-prop architectural scene.
"""
from __future__ import annotations

import json
import os
from pathlib import Path
import shutil
import statistics
import subprocess
import sys
import tempfile
from typing import Any, Dict, List, Tuple

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from common import (  # noqa: E402
    BenchContext,
    EngineClient,
    EngineConfig,
    ROOT,
    SampleResult,
    SubsystemSpec,
    run_measured,
    run_standalone_suite,
    safe_rmtree,
    safe_tempdir,
    sha256_bytes,
    sha256_json,
)


def _city_scene_ops(prop_grid: int) -> List[Dict[str, Any]]:
    """Deterministic architectural courtyard scene (zero custom script required)."""
    colors = ["#78654b", "#867558", "#6d7761", "#616473", "#85584b"]
    ops: List[Dict[str, Any]] = [
        {"op": "terrain.configure", "value": {"form": "flat", "elevation": 0, "water": "dry", "turf": "#485566"}},
        {
            "op": "game.set",
            "field": "environment",
            "value": {
                "sun": [-0.55, 0.72, -0.42],
                "sunStrength": 4.2,
                "fog": 0.15,
                "exposure": 1.05,
                "clouds": 0.25,
                "vegetation": 0.0,
            },
        },
        {"op": "component.set", "entity": "camera", "component": "Transform", "value": {"translation": [0, 14, 28]}},
        {"op": "component.set", "entity": "camera", "component": "Camera", "value": {"target": [0, 2, -6], "fov": 50}},
    ]
    idx = 0
    half = prop_grid // 2
    for gz in range(-half, half):
        for gx in range(-half, half):
            if -1 <= gx <= 1 and -1 <= gz <= 1:
                continue
            h = 1.2 + 0.45 * ((gx * 31 + gz * 17) % 9)
            ops.append(
                {
                    "op": "create",
                    "id": f"tower_{idx:04d}",
                    "at": [gx * 3.2, h * 0.5, gz * 3.2 - 6.0],
                    "components": {
                        "Visual": {
                            "kind": "box",
                            "color": colors[idx % len(colors)],
                            "size": [1.5, h, 1.5],
                            "roughness": 0.55,
                            "metallic": 0.1 if idx % 3 == 0 else 0.0,
                        }
                    },
                }
            )
            idx += 1
    return ops


def _ensure_city_web_export(ctx: BenchContext, cfg: EngineConfig) -> Path:
    """Return an exported 24,265-entity city web root (reusing city_parity.py layout)."""
    if cfg.web_export and cfg.web_export.is_dir() and list(cfg.web_export.glob("app-*")):
        return cfg.web_export
    cache_root = ctx.cache_dir / f"city-web-{cfg.label}"
    web_dir = cache_root / "city/dist/web"
    if web_dir.is_dir() and list(web_dir.glob("app-*")):
        return web_dir
    if cache_root.exists():
        safe_rmtree(cache_root)
    cache_root.mkdir(parents=True, exist_ok=True)
    # Reuse add_city() from tests/e2e/linked_turn.py
    sys.path.insert(0, str(ROOT / "tests/e2e"))
    sys.path.insert(0, str(ROOT / "scripts"))
    from linked_turn import add_city  # noqa: E402

    client = EngineClient(cfg, cache_root / "state")
    template, project = cache_root / "blank", cache_root / "city"
    client("project.create", path=str(template), id="city", template="blank", requestKey="city")
    shutil.copytree(template, project, ignore=shutil.ignore_patterns(".engine", "dist"))
    add_city(project, roster=0, foreground=0)
    opened = client("session.open", project=str(project), requestKey="open")
    client.session = opened["session"]
    job, _ = client.await_build(
        client("build.create", revision=opened["revision"], requestKey="build"), timeout=1600
    )
    client("export.web", build=job["build"], path="dist/web", requestKey="web")
    return project / "dist/web"


def _want_browser_1440p() -> bool:
    return os.environ.get("PE_BENCH_1440P", "").strip().lower() in ("1", "true", "yes", "on")


def _check_prereqs(ctx: BenchContext, cfg: EngineConfig) -> Tuple[bool, str]:
    avail = cfg.availability()
    if _want_browser_1440p():
        if ctx.node_bin is None:
            return False, "Node.js not found for 2560x1440 browser WebGPU benchmark"
        if avail["client_ready"] or avail["web_export_ready"]:
            return True, "2560x1440 browser WebGPU harness ready (webgpu-1440p-bench.mjs)"
        return False, f"client player_bg.wasm missing: {avail['client']}"
    if ctx.browser or cfg.web_export is not None:
        if ctx.node_bin is None:
            return False, "Node.js not found for browser city-parity.mjs"
        if avail["web_export_ready"]:
            return True, "using pre-exported web city"
        if avail["engine_ready"] and avail["client_ready"]:
            return True, "ready to export city & measure in WebGPU browser"
        return False, "need --rust-web/--venom-web or built engine + client for browser rendering"
    if not avail["engine_ready"]:
        return False, f"engine binary missing: {avail['engine']}"
    return True, "native headless render.capture ready"


def _run_browser_1440p_sample(ctx: BenchContext, cfg: EngineConfig, sample_idx: int) -> SampleResult:
    frames = 20 if ctx.quick else 48
    warmup = 8 if ctx.quick else 16
    work = ctx.out_dir / "rendering" / f"browser-1440p-{sample_idx}-{cfg.label}"
    work.mkdir(parents=True, exist_ok=True)
    out_json = work / "report-1440p.json"
    script = ROOT / "tests/e2e/webgpu-1440p-bench.mjs"
    args: List[Any] = [
        "--width=2560",
        "--height=1440",
        f"--frames={frames}",
        f"--warmup={warmup}",
        "--compact",
        f"--out={out_json}",
    ]
    if cfg.client.is_dir() and (cfg.client / "player_bg.wasm").is_file():
        args.append(f"--client={cfg.client}")
    if cfg.web_export and cfg.web_export.is_dir():
        args.append(f"--web={cfg.web_export}")
        args.append(f"--orders={cfg.orders_filename}")
    else:
        scenes = os.environ.get("PE_BENCH_1440P_SCENES", "bell-yard,city-lamps,city-vis-binned")
        args.append(f"--scenes={scenes}")

    report, proc = ctx.run_node(
        script,
        args,
        timeout=max(240, (frames + warmup) * 3 + 120),
    )
    scenes_out = report.get("scenes") or []
    primary_scene = next((s for s in scenes_out if s.get("scene") == "city-lamps"), None) or (
        scenes_out[0] if scenes_out else {}
    )
    gpu_passes = primary_scene.get("gpu_passes_ms") or {}
    cpu_ms = primary_scene.get("cpu_ms") or {}
    startup = primary_scene.get("startup") or {}
    mem = primary_scene.get("memory") or {}
    fps = primary_scene.get("fps") or {}

    gpu_p50 = float(gpu_passes.get("total_gpu_ms") or 0.0)
    frame_p50 = float(startup.get("steady_frame_ms") or gpu_p50)
    metrics: Dict[str, float] = {
        "frame_p50_ms": frame_p50,
        "gpu_p50_ms": gpu_p50,
        "gpu_p95_ms": float(gpu_passes.get("total_gpu_p95_ms") or gpu_p50),
        "gpu_p99_ms": float(gpu_passes.get("total_gpu_p99_ms") or gpu_p50),
        "fps_p50": float(fps.get("effective_p50") or 0.0),
        "first_frame_ms": float(startup.get("first_frame_ms") or 0.0),
        "steady_frame_ms": frame_p50,
        "wasm_tick_p50_ms": float((cpu_ms.get("wasm_tick_ms") or {}).get("p50") or 0.0),
        "wasm_prepare_p50_ms": float((cpu_ms.get("wasm_prepare_ms") or {}).get("p50") or 0.0),
        "decode_p50_ms": float((cpu_ms.get("decode_ms") or {}).get("p50") or 0.0),
        "submit_p50_ms": float((cpu_ms.get("submit_ms") or {}).get("p50") or 0.0),
        "gpu_depth_ms": float(gpu_passes.get("depth") or 0.0),
        "gpu_forward_ms": float(gpu_passes.get("forward") or 0.0),
        "gpu_clouds_ms": float(gpu_passes.get("clouds") or 0.0),
        "gpu_compose_ms": float(gpu_passes.get("compose") or 0.0),
        "gpu_post_ms": float(gpu_passes.get("post") or 0.0),
        "validation_errors": float(report.get("validation_error_count") or 0),
        "width": 2560.0,
        "height": 1440.0,
    }
    return SampleResult(
        engine=cfg.label,
        sample_index=sample_idx,
        primary_value=frame_p50,
        primary_unit="ms",
        metrics=metrics,
        digests={
            "resolution": "2560x1440",
            "scenes_sha256": sha256_json([s.get("scene") for s in scenes_out]),
        },
        memory_bytes={
            "wasm_opened": int(mem.get("wasmMemoryOpeningBytes") or 0),
            "wasm_warmed": int(mem.get("wasmMemoryWarmedBytes") or 0),
            "wasm_final": int(mem.get("wasmMemoryBytes") or 0),
            "gpu_estimate": int(mem.get("gpuMemoryEstimateBytes") or 0),
            "native_rss_max": int(proc["max_rss_bytes"]),
        },
        bytes_copied=out_json.stat().st_size if out_json.is_file() else 0,
        notes={
            "mode": "browser-webgpu-1440p",
            "primary_scene": primary_scene.get("scene"),
            "adapter": primary_scene.get("adapter"),
            "report_path": str(out_json),
        },
    )


def _run_browser_sample(ctx: BenchContext, cfg: EngineConfig, sample_idx: int) -> SampleResult:
    web_root = _ensure_city_web_export(ctx, cfg)
    frames = 24 if ctx.quick else 96
    warmup = 16 if ctx.quick else 60
    work = ctx.out_dir / "rendering" / f"browser-{sample_idx}-{cfg.label}"
    work.mkdir(parents=True, exist_ok=True)
    prefix = work / "city"
    script = ROOT / "tests/e2e/city-parity.mjs"
    summary, proc = ctx.run_node(
        script,
        [web_root, prefix, cfg.orders_filename, "tick", frames, warmup, "frames", "static"],
        timeout=max(240, frames + warmup + 120),
    )
    row = json.loads(prefix.with_suffix(".json").read_text(encoding="utf-8"))
    report = row["report"]
    objects = report["geometry"]["visuals"]
    workload_sig = sha256_json(
        {
            "tick": row["tick"],
            "internal": report["internal"][:2],
            "entities": objects["entities"],
            "visible": objects["visible"],
            "triangles": objects["opaqueTriangles"],
        }
    )
    png_bytes = prefix.with_suffix(".png").read_bytes()
    draw_p50 = float(summary["draw"]["p50"])
    gpu_p50 = float(summary["gpu"]["p50"]) if summary.get("gpu", {}).get("p50") is not None else 0.0
    frame_p50 = float(summary["frame"]["p50"])
    step_p50 = float(summary["step"]["p50"])
    mem = summary.get("memory") or [0, 0, 0]
    return SampleResult(
        engine=cfg.label,
        sample_index=sample_idx,
        primary_value=frame_p50,
        primary_unit="ms",
        metrics={
            "frame_p50_ms": frame_p50,
            "frame_p95_ms": float(summary["frame"]["p95"] or frame_p50),
            "draw_cpu_p50_ms": draw_p50,
            "draw_cpu_p95_ms": float(summary["draw"]["p95"] or draw_p50),
            "step_cpu_p50_ms": step_p50,
            "gpu_p50_ms": gpu_p50,
            "gpu_p95_ms": float(summary.get("gpu", {}).get("p95") or gpu_p50),
            "visible_entities": float(objects["visible"]),
            "opaque_triangles": float(objects["opaqueTriangles"]),
        },
        digests={
            "workload_sha256": workload_sig,
            "pixel_sha256": sha256_bytes(png_bytes),
        },
        memory_bytes={
            "wasm_opened": int(mem[0]),
            "wasm_warmed": int(mem[1]),
            "wasm_final": int(mem[2]),
            "gpu_estimate": int(summary.get("gpuMemoryEstimate") or 0),
            "native_rss_max": int(proc["max_rss_bytes"]),
        },
        bytes_copied=len(png_bytes),
        notes={"mode": "browser-city-parity", "adapter": summary.get("adapter")},
    )


def _run_native_sample(ctx: BenchContext, cfg: EngineConfig, sample_idx: int) -> SampleResult:
    prop_grid = 8 if ctx.quick else 16
    resolution = [640, 360] if ctx.quick else [960, 540]
    captures = 2 if ctx.quick else 4
    with safe_tempdir(prefix=f"bench-render-{cfg.label}-") as tmp:
        work = Path(tmp)
        client = EngineClient(cfg, work / "state")
        project = work / "project"
        client("project.create", path=str(project), id="bench_render", template="blank", requestKey="new")
        opened = client("session.open", project=str(project), requestKey="open")
        client.session = opened["session"]
        ops = _city_scene_ops(prop_grid)
        patched = client("scene.patch", base=opened["revision"], ops=ops, requestKey="scene")
        rev = patched["revision"]

        cameras = [
            {"eye": [0, 14, 28], "target": [0, 2, -6], "fov": 50},
            {"eye": [18, 12, 22], "target": [0, 2, -6], "fov": 50},
            {"eye": [-18, 16, 18], "target": [0, 2, -6], "fov": 48},
            {"eye": [0, 26, 20], "target": [0, 0, -6], "fov": 55},
        ][:captures]

        capture_ms: List[float] = []
        image_digests: List[str] = []
        total_png_bytes = 0
        for idx, cam in enumerate(cameras):
            shot, meta = client.call_timed(
                "render.capture",
                revision=rev,
                backend="native",
                camera=cam,
                tick=0,
                warmup=4,
                resolution=resolution,
                requestKey=f"cap-{idx}",
            )
            capture_ms.append(meta["wall_ms"])
            img = shot.get("image") or {}
            digest = img.get("digest") or sha256_json(shot)
            image_digests.append(str(digest))
            total_png_bytes += int(img.get("bytes") or 0)

        p50 = float(statistics.median(capture_ms))
        return SampleResult(
            engine=cfg.label,
            sample_index=sample_idx,
            primary_value=p50,
            primary_unit="ms",
            metrics={
                "capture_p50_ms": p50,
                "capture_max_ms": max(capture_ms),
                "capture_total_ms": sum(capture_ms),
                "width": float(resolution[0]),
                "height": float(resolution[1]),
                "prop_count": float(len(ops) - 4),
            },
            digests={
                "scene_ops_sha256": sha256_json(ops),
                "resolution": f"{resolution[0]}x{resolution[1]}",
            },
            engine_specific_digests={"native_image_digests": ",".join(image_digests)},
            memory_bytes={"native_rss_max": client.max_rss_bytes},
            bytes_copied=total_png_bytes,
            notes={"mode": "native-render.capture", "captures": len(cameras)},
        )


def _run_sample(ctx: BenchContext, cfg: EngineConfig, sample_idx: int) -> SampleResult:
    if _want_browser_1440p():
        return _run_browser_1440p_sample(ctx, cfg, sample_idx)
    if ctx.browser or cfg.web_export is not None:
        return _run_browser_sample(ctx, cfg, sample_idx)
    return _run_native_sample(ctx, cfg, sample_idx)


BENCHMARK = SubsystemSpec(
    index=1,
    key="rendering",
    name="Rendering",
    primary_metric="frame_or_capture_p50",
    primary_unit="ms",
    lower_is_better=True,
    surfaces=[
        "WebGPU Browser (city-parity.mjs)",
        "WebGPU Browser 2560x1440 (webgpu-1440p-bench.mjs)",
        "Native Headless (render.capture)",
        "Desktop (scene_speed.py)",
    ],
    reuses=[
        "tests/e2e/city_parity.py",
        "tests/e2e/city-parity.mjs",
        "tests/e2e/webgpu-1440p-bench.mjs",
        "tests/e2e/scene_speed.py",
    ],
    description="24,265-entity WebGPU city rendering parity (--browser), 2560x1440 Chrome WebGPU profiling (--1440p / PE_BENCH_1440P=1) & native headless render.capture throughput.",
    check_prereqs=_check_prereqs,
    run_sample=_run_sample,
    root_cause_hint="Check draw-list sorting, shadow cascade refresh, visibility culling, or WGSL pipeline overhead",
)

if __name__ == "__main__":
    if "--1440p" in sys.argv or "--browser-1440p" in sys.argv:
        sys.argv = [a for a in sys.argv if a not in ("--1440p", "--browser-1440p")]
        os.environ["PE_BENCH_1440P"] = "1"
        if "--browser" not in sys.argv:
            sys.argv.append("--browser")
    run_standalone_suite(BENCHMARK)
