"""Subsystem 06: Lighting — Multi-light local illumination, sun shadow cascades, and DDGI bounce.

Constructs a deterministic lit hall with an open sunlit doorway, reflective metal
and matte stone surfaces, and 32–96 local point/spot lights (pure `scene.patch`
JSON so Rust and Venom consume identical inputs). Benchmarks native headless
WebGPU `render.capture` across direct + indirect bounce views and `sky.inspect`.
Also documents/supports `scripts/lighting_trial.py` and `tests/e2e/light-profile.mjs`
for full ABBA browser GI trials.
"""
from __future__ import annotations

import math
from pathlib import Path
import statistics
import sys
import tempfile
from typing import Any, Dict, List, Tuple

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from common import (  # noqa: E402
    BenchContext,
    EngineClient,
    EngineConfig,
    SampleResult,
    SubsystemSpec,
    run_standalone_suite,
    safe_tempdir,
    sha256_json,
)


def _lighting_scene_ops(lamp_count: int) -> List[Dict[str, Any]]:
    ops: List[Dict[str, Any]] = [
        {"op": "terrain.configure", "value": {"form": "flat", "elevation": 0, "water": "dry", "turf": "#3e4248"}},
        {
            "op": "game.set",
            "field": "environment",
            "value": {
                "sun": [0.42, 0.68, 0.60],
                "sunStrength": 5.0,
                "fog": 0.08,
                "exposure": 1.0,
                "clouds": 0.2,
                "vegetation": 0.0,
            },
        },
        # Sunlit gallery room with an open doorway on +Z for DDGI bounce light
        {
            "op": "create",
            "id": "floor",
            "at": [0, 0.05, 0],
            "components": {"Visual": {"kind": "box", "size": [18, 0.1, 18], "color": "#b8b2a6", "roughness": 0.78}},
        },
        {
            "op": "create",
            "id": "ceiling",
            "at": [0, 5.2, 0],
            "components": {"Visual": {"kind": "box", "size": [18, 0.2, 18], "color": "#d4d0c8", "roughness": 0.85}},
        },
        {
            "op": "create",
            "id": "wall_back",
            "at": [0, 2.6, -9.0],
            "components": {"Visual": {"kind": "box", "size": [18, 5.2, 0.3], "color": "#c95b45", "roughness": 0.82}},
        },
        {
            "op": "create",
            "id": "wall_left",
            "at": [-9.0, 2.6, 0],
            "components": {"Visual": {"kind": "box", "size": [0.3, 5.2, 18], "color": "#4574a8", "roughness": 0.80}},
        },
        {
            "op": "create",
            "id": "wall_right",
            "at": [9.0, 2.6, 0],
            "components": {
                "Visual": {"kind": "box", "size": [0.3, 5.2, 18], "color": "#d8dce2", "roughness": 0.18, "metallic": 0.92}
            },
        },
        # Front wall split around a 4m wide sunlit doorway
        {
            "op": "create",
            "id": "front_left",
            "at": [-5.5, 2.6, 9.0],
            "components": {"Visual": {"kind": "box", "size": [7.0, 5.2, 0.3], "color": "#c8c2b7", "roughness": 0.82}},
        },
        {
            "op": "create",
            "id": "front_right",
            "at": [5.5, 2.6, 9.0],
            "components": {"Visual": {"kind": "box", "size": [7.0, 5.2, 0.3], "color": "#c8c2b7", "roughness": 0.82}},
        },
        # Shadow-casting interior pillars
        {
            "op": "create",
            "id": "pillar_a",
            "at": [-3.0, 2.6, -2.0],
            "components": {"Visual": {"kind": "cylinder", "size": [1.0, 5.2, 1.0], "color": "#e0dbd2", "roughness": 0.55}},
        },
        {
            "op": "create",
            "id": "pillar_b",
            "at": [3.0, 2.6, 1.5],
            "components": {"Visual": {"kind": "box", "size": [1.2, 2.4, 1.2], "color": "#9fa8b4", "roughness": 0.25, "metallic": 0.7}},
        },
        {"op": "component.set", "entity": "camera", "component": "Transform", "value": {"translation": [0, 2.0, 7.2]}},
        {"op": "component.set", "entity": "camera", "component": "Camera", "value": {"target": [0, 1.6, -6.0], "fov": 68}},
    ]
    palette = ["#ffd9a0", "#a6d8ff", "#ffae80", "#d4ffba"]
    cols = max(4, int(math.sqrt(lamp_count)))
    for i in range(lamp_count):
        gx = (i % cols) / max(1, cols - 1) * 14.0 - 7.0
        gz = (i // cols) / max(1, (lamp_count - 1) // cols) * 14.0 - 7.0
        ops.append(
            {
                "op": "create",
                "id": f"lamp_{i:03d}",
                "at": [round(gx, 3), 3.6 + (i % 3) * 0.35, round(gz, 3)],
                "components": {
                    "Light": {
                        "color": palette[i % len(palette)],
                        "lumens": 900 + (i % 5) * 250,
                        "radius": 6.5,
                    }
                },
            }
        )
    return ops


def _check_prereqs(ctx: BenchContext, cfg: EngineConfig) -> Tuple[bool, str]:
    avail = cfg.availability()
    if not avail["engine_ready"]:
        return False, f"engine binary missing: {avail['engine']}"
    return True, "native CLI multi-light + DDGI render.capture ready"


def _run_sample(ctx: BenchContext, cfg: EngineConfig, sample_idx: int) -> SampleResult:
    lamp_count = 32 if ctx.quick else 96
    warmup = 16 if ctx.quick else 48
    resolution = [480, 270] if ctx.quick else [960, 540]
    with safe_tempdir(prefix=f"bench-light-{cfg.label}-") as tmp:
        work = Path(tmp)
        client = EngineClient(cfg, work / "state")
        project = work / "project"
        client("project.create", path=str(project), id="bench_light", template="blank", requestKey="new")
        opened = client("session.open", project=str(project), requestKey="open")
        client.session = opened["session"]

        ops = _lighting_scene_ops(lamp_count)
        rev = client("scene.patch", base=opened["revision"], ops=ops, requestKey="lights")["revision"]

        views = [
            ("hall_bounce", {"eye": [0, 2.0, 7.2], "target": [0, 1.6, -6.0], "fov": 68}),
            ("metal_corner", {"eye": [-5.0, 2.2, 5.0], "target": [6.5, 2.0, -3.5], "fov": 60}),
            ("pillars_shadow", {"eye": [5.5, 2.8, -5.5], "target": [-2.0, 1.5, 4.0], "fov": 64}),
        ]
        if ctx.quick:
            views = views[:2]

        capture_ms: List[float] = []
        img_digests: List[str] = []
        total_bytes = 0
        for name, cam in views:
            shot, meta = client.call_timed(
                "render.capture",
                revision=rev,
                backend="native",
                camera=cam,
                tick=0,
                warmup=warmup,
                resolution=resolution,
                requestKey=f"light-{name}",
            )
            capture_ms.append(meta["wall_ms"])
            img = shot.get("image") or {}
            img_digests.append(str(img.get("digest") or sha256_json(shot)))
            total_bytes += int(img.get("bytes") or 0)

        p50 = float(statistics.median(capture_ms))
        return SampleResult(
            engine=cfg.label,
            sample_index=sample_idx,
            primary_value=p50,
            primary_unit="ms",
            metrics={
                "ddgi_capture_p50_ms": p50,
                "ddgi_capture_max_ms": max(capture_ms),
                "ddgi_capture_total_ms": sum(capture_ms),
                "lamp_count": float(lamp_count),
                "warmup_frames": float(warmup),
            },
            digests={
                "scene_ops_sha256": sha256_json(ops),
                "lamp_count": str(lamp_count),
            },
            engine_specific_digests={"image_digests": ",".join(img_digests)},
            memory_bytes={"native_rss_max": client.max_rss_bytes},
            bytes_copied=total_bytes,
            notes={"resolution": resolution, "views": [v[0] for v in views]},
        )


BENCHMARK = SubsystemSpec(
    index=6,
    key="lighting",
    name="Lighting",
    primary_metric="ddgi_capture_p50_ms",
    primary_unit="ms",
    lower_is_better=True,
    surfaces=["Native Headless WebGPU (DDGI + 32–96 local lights + sun shadows)", "Browser GI trial (lighting_trial.py)"],
    reuses=["tests/e2e/baked_light.py", "tests/e2e/light-profile.mjs", "scripts/lighting_trial.py"],
    description="Multi-light gallery (32–96 local lights, sun cascades, metal reflection, DDGI indirect bounce warmup).",
    check_prereqs=_check_prereqs,
    run_sample=_run_sample,
    root_cause_hint="Inspect DDGI probe trace/update shaders, light cluster binning, or sun shadow cascade refresh",
)

if __name__ == "__main__":
    run_standalone_suite(BENCHMARK)
