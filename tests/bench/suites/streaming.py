"""Subsystem 11: Scene Loading & Streaming — Cold Wasm world load, 4,096-cell streaming & incremental build reuse.

Combines:
1. Wasm cold compile + `initSync` + 6,000–24,265-entity synthetic city `new Game()`
   load latency (`suites/js/streaming_wasm.mjs`, matching `city_parity.py`).
2. Native CLI 4,096-cell streamed world `level.inspect` (`tests/e2e/levels_stream.py`)
   plus cold vs single-office incremental `build.create` reuse (`tests/e2e/large_scene.py`).
"""
from __future__ import annotations

from pathlib import Path
import sys
import tempfile
from typing import Any, Dict, List, Tuple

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
    sha256_json,
)


def _check_prereqs(ctx: BenchContext, cfg: EngineConfig) -> Tuple[bool, str]:
    avail = cfg.availability()
    if ctx.node_bin is None:
        return False, "Node.js not found"
    if not avail["client_ready"] and not avail["web_export_ready"]:
        return False, f"Wasm client missing: {avail['client']}"
    return True, "Wasm cold scene load ready" + (" + native 4,096-cell streaming & incremental build" if avail["engine_ready"] else "")


def _native_streaming_and_incremental(ctx: BenchContext, cfg: EngineConfig) -> Dict[str, Any]:
    sys.path.insert(0, str(ROOT / "tests/e2e"))
    from large_scene import office  # noqa: E402

    # 1. 4,096-cell streamed grid authoring & level.inspect (no custom script needed)
    with safe_tempdir(prefix=f"bench-stream-{cfg.label}-") as tmp:
        work = Path(tmp)
        client = EngineClient(cfg, work / "state")
        project = work / "stream_project"
        client("project.create", path=str(project), id="bench_stream", template="blank", requestKey="new")
        opened = client("session.open", project=str(project), requestKey="open")
        client.session = opened["session"]

        half = 32
        extent = {"min": [-half, 0, -half], "max": [half - 1, 0, half - 1]}
        stamps = [
            {"id": "crate", "prefab": "crate", "count": 3, "seed": 4, "margin": 2, "spacing": 3, "yaw": True, "skipInitial": True},
            {"id": "pillar", "prefab": "pillar", "count": 1, "chance": 0.35, "seed": 7, "margin": 4, "skipInitial": True},
        ]
        cells = {
            "size": 32,
            "origins": {"start": [0, 0, 0]},
            "focus": "hero",
            "terrain": {"segments": 16, "seed": 9, "relief": 1.2, "ridges": 10},
            "stream": {
                "extent": extent,
                "assign": True,
                "stamps": stamps,
                "budget": {"maxLive": 25, "loadsPerTick": 4, "maxEntities": 4096, "maxParked": 64},
                "far": {"cells": 24, "standins": 2048},
            },
        }
        ops = [
            {"op": "terrain.configure", "value": {"form": "flat", "water": "dry"}},
            {
                "op": "create",
                "id": "hero",
                "at": [0, 0.9, 0],
                "components": {
                    "Body": {"kind": "kinematic", "shape": {"type": "capsule", "radius": 0.3, "halfHeight": 0.6}},
                    "Driver": {},
                    "Visual": {"kind": "capsule", "size": [0.6, 1.8, 0.6], "color": "#e04a2f"},
                },
            },
            {
                "op": "prefab.define",
                "prefab": "crate",
                "components": {
                    "Transform": {"translation": [0, 0.6, 0]},
                    "Visual": {"kind": "box", "size": [1.2, 1.2, 1.2], "color": "#a0703c"},
                    "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": [0.6, 0.6, 0.6]}},
                },
            },
            {
                "op": "prefab.define",
                "prefab": "pillar",
                "components": {
                    "Transform": {"translation": [0, 2.5, 0]},
                    "Visual": {"kind": "box", "size": [1.2, 5.0, 1.2], "color": "#d8d2c4"},
                    "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": [0.6, 2.5, 0.6]}},
                },
            },
            {
                "op": "level.configure",
                "value": {
                    "version": 1,
                    "initial": "start",
                    "shared": ["camera", "hero"],
                    "references": ["hero"],
                    "scenes": {"start": {}},
                    "cells": cells,
                },
            },
        ]
        client("scene.patch", base=opened["revision"], ops=ops, requestKey="atlas")
        layout, inspect_meta = client.call_timed("level.inspect")
        far, far_meta = client.call_timed("level.inspect", id="c24_0_9", at=[0, 0, 0])

        # 2. Cold vs incremental single-office rebuild (reusing large_scene.py office())
        offices = 2 if ctx.quick else 4
        tris = 40_000 if ctx.quick else 120_000
        inc_client = EngineClient(cfg, work / "inc_state")
        inc_proj = work / "inc_project"
        inc_client("project.create", path=str(inc_proj), id="bench_inc", template="blank", requestKey="new")
        inc_open = inc_client("session.open", project=str(inc_proj), requestKey="open")
        inc_client.session = inc_open["session"]
        (inc_proj / "assets").mkdir(exist_ok=True)
        rev = inc_open["revision"]
        place_ops: List[Dict[str, Any]] = []
        for k in range(offices):
            office(inc_proj / f"assets/office{k}.glb", seed=k, triangles=tris)
            rev = inc_client(
                "asset.import",
                base=rev,
                id=f"office{k}",
                path=f"assets/office{k}.glb",
                author="Bench",
                license="CC0-1.0",
                distribute=True,
                requestKey=f"imp-{k}",
                settings={"visual": True, "triangles": 500000, "clustered": True},
            )["revision"]
            place_ops.append(
                {
                    "op": "create",
                    "id": f"b_{k}",
                    "at": [k * 45.0, 0, -40.0],
                    "components": {"Visual": {"kind": "model", "asset": f"office{k}"}},
                }
            )
        rev = inc_client("scene.patch", base=rev, ops=place_ops, requestKey="place")["revision"]
        _, cold_build_ms = inc_client.await_build(
            inc_client("build.create", revision=rev, requestKey="cold"), timeout=300
        )

        # Modify office 0 and measure incremental rebuild + linkedFiles reuse
        office(inc_proj / "assets/office0.glb", seed=1000, triangles=tris + 10_000)
        rev2 = inc_client(
            "asset.import",
            base=rev,
            id="office0",
            path="assets/office0.glb",
            author="Bench",
            license="CC0-1.0",
            distribute=True,
            requestKey="change-0",
            settings={"visual": True, "triangles": 500000, "clustered": True},
        )["revision"]
        inc_job, inc_build_ms = inc_client.await_build(
            inc_client("build.create", revision=rev2, requestKey="inc"), timeout=300
        )
        reuse = (inc_job.get("result") or inc_job).get("reuse") or {}

        return {
            "cells_total": int(layout["cells"]),
            "opening_live": len(layout["opening"]["live"]),
            "level_inspect_ms": float(inspect_meta["wall_ms"]),
            "far_cell_inspect_ms": float(far_meta["wall_ms"]),
            "far_entities": int(far.get("entities") or 0),
            "cold_build_ms": float(cold_build_ms),
            "incremental_build_ms": float(inc_build_ms),
            "linked_files_reused": int(reuse.get("linkedFiles") or 0),
            "native_rss_max": max(client.max_rss_bytes, inc_client.max_rss_bytes),
            "stream_digest": sha256_json(
                {
                    "cells": layout["cells"],
                    "opening": len(layout["opening"]["live"]),
                    "far_entities": far.get("entities"),
                }
            ),
        }


def _run_sample(ctx: BenchContext, cfg: EngineConfig, sample_idx: int) -> SampleResult:
    app_dir = ctx.ensure_blank_app(cfg)
    if app_dir is None:
        raise RuntimeError(f"No Wasm client available for {cfg.label}")
    args: List[Any] = [app_dir, cfg.orders_filename]
    if ctx.quick:
        args.append("--quick")
    payload, proc = ctx.run_node(JS_DIR / "streaming_wasm.mjs", args, timeout=240)

    metrics: Dict[str, float] = {
        "wasm_scene_load_p50_ms": float(payload["loadP50Ms"]),
        "wasm_scene_load_p95_ms": float(payload["loadP95Ms"]),
        "wasm_compile_ms": float(payload["compileMs"]),
        "wasm_init_ms": float(payload["initMs"]),
        "wasm_cold_total_ms": float(payload["coldTotalMs"]),
        "wasm_first5_steps_p50_ms": float(payload["first5StepsP50Ms"]),
        "entity_count": float(payload["entityCount"]),
    }
    digests = dict(payload["digests"])
    memory_bytes: Dict[str, Any] = {
        "wasm_initial": int(payload["memoryBytes"]["initial"]),
        "wasm_peak": int(payload["memoryBytes"]["peak"]),
        "wasm_final": int(payload["memoryBytes"]["final"]),
        "node_rss_max": int(proc["max_rss_bytes"]),
    }
    bytes_copied = int(payload["bytesCopied"])

    if cfg.availability()["engine_ready"]:
        native = _native_streaming_and_incremental(ctx, cfg)
        metrics["native_level_inspect_4096_ms"] = native["level_inspect_ms"]
        metrics["native_far_cell_inspect_ms"] = native["far_cell_inspect_ms"]
        metrics["native_cold_build_ms"] = native["cold_build_ms"]
        metrics["native_incremental_build_ms"] = native["incremental_build_ms"]
        metrics["native_linked_files_reused"] = float(native["linked_files_reused"])
        memory_bytes["native_rss_max"] = int(native["native_rss_max"])
        digests["native_stream_layout"] = native["stream_digest"]

    return SampleResult(
        engine=cfg.label,
        sample_index=sample_idx,
        primary_value=float(payload["loadP50Ms"]),
        primary_unit="ms",
        metrics=metrics,
        digests=digests,
        engine_specific_digests={"wasm_sha256": str(payload["wasmSha256"])},
        memory_bytes=memory_bytes,
        bytes_copied=bytes_copied,
        notes={"entity_count": payload["entityCount"], "world_bytes": payload["worldBytes"]},
    )


BENCHMARK = SubsystemSpec(
    index=11,
    key="streaming",
    name="Scene loading & streaming",
    primary_metric="wasm_scene_load_p50_ms",
    primary_unit="ms",
    lower_is_better=True,
    surfaces=["WebAssembly (cold 6K–24K entity world load)", "Native CLI (4,096-cell streaming + incremental build reuse)"],
    reuses=["tests/e2e/large_scene.py", "tests/e2e/levels_stream.py", "suites/js/streaming_wasm.mjs"],
    description="Cold Wasm compilation & 24,265-entity world load, 4,096-cell stream catalog inspect, and incremental build reuse.",
    check_prereqs=_check_prereqs,
    run_sample=_run_sample,
    root_cause_hint="Inspect JSON scene deserialization, ECS archetype/entity insertion, cell stamping, or content-addressed cache lookup",
)

if __name__ == "__main__":
    run_standalone_suite(BENCHMARK)
