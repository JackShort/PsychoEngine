"""Subsystem 08: Navigation — 3D NavMesh bake, multi-room pathfinding queries, and controller proof.

Builds a deterministic multi-room obstacle maze with doorway gaps and elevation
features, then benchmarks:
1. `navigation.configure` (3D walkable polygon, portal & clearance bake),
2. `navigation.route` (batch of 12–24 cross-arena pathfinding queries),
3. `navigation.prove` (controller-driven physical path proof),
while verifying identical polygon/cell counts and quantized route digests.
"""
from __future__ import annotations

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


def _arena_ops(size: float) -> List[Dict[str, Any]]:
    """Deterministic multi-room obstacle layout with doorways and pillars."""
    ops: List[Dict[str, Any]] = [
        {"op": "terrain.configure", "value": {"form": "flat", "elevation": 0, "water": "dry"}},
        {
            "op": "create",
            "id": "walker",
            "at": [-size + 2.0, 0.9, -size + 2.0],
            "components": {
                "Body": {"kind": "kinematic", "shape": {"type": "capsule", "radius": 0.3, "halfHeight": 0.6}},
                "Driver": {},
                "Visual": {"kind": "capsule", "size": [0.6, 1.8, 0.6], "color": "#e04a2f"},
            },
        },
    ]
    # Interior dividing walls with staggered doorways
    wall_specs = [
        ("div_x1_a", [-6.0, 1.5, -size * 0.55], [0.5, 1.5, size * 0.35]),
        ("div_x1_b", [-6.0, 1.5, size * 0.45], [0.5, 1.5, size * 0.45]),
        ("div_x2_a", [6.0, 1.5, -size * 0.45], [0.5, 1.5, size * 0.45]),
        ("div_x2_b", [6.0, 1.5, size * 0.55], [0.5, 1.5, size * 0.35]),
        ("div_z1_a", [-11.0, 1.5, 0.0], [4.0, 1.5, 0.5]),
        ("div_z1_b", [0.0, 1.5, 4.0], [4.5, 1.5, 0.5]),
        ("div_z1_c", [11.0, 1.5, -3.0], [4.0, 1.5, 0.5]),
    ]
    for wid, pos, half in wall_specs:
        ops.append(
            {
                "op": "create",
                "id": wid,
                "at": pos,
                "components": {
                    "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": half}},
                    "Visual": {"kind": "box", "size": [2 * h for h in half], "color": "#7b8490"},
                },
            }
        )
    # Deterministic pillar grid creating dense polygon fragmentation
    idx = 0
    for gz in range(-3, 4):
        for gx in range(-3, 4):
            px, pz = gx * 4.2, gz * 4.2
            if abs(px - (-6.0)) < 1.6 or abs(px - 6.0) < 1.6:
                continue
            if abs(px) < 1.0 and abs(pz) < 1.0:
                continue
            ops.append(
                {
                    "op": "create",
                    "id": f"col_{idx:02d}",
                    "at": [round(px, 2), 1.2, round(pz, 2)],
                    "components": {
                        "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": [0.55, 1.2, 0.55]}},
                        "Visual": {"kind": "box", "size": [1.1, 2.4, 1.1], "color": "#9da5b0"},
                    },
                }
            )
            idx += 1
    return ops


def _check_prereqs(ctx: BenchContext, cfg: EngineConfig) -> Tuple[bool, str]:
    avail = cfg.availability()
    if not avail["engine_ready"]:
        return False, f"engine binary missing: {avail['engine']}"
    return True, "native CLI navigation.configure / navigation.route / navigation.prove ready"


def _run_sample(ctx: BenchContext, cfg: EngineConfig, sample_idx: int) -> SampleResult:
    half = 16.0 if ctx.quick else 24.0
    cell = 0.5 if ctx.quick else 0.35
    query_pairs = [
        ([-half + 2.0, 0.0, -half + 2.0], [half - 2.0, 0.0, half - 2.0]),
        ([-half + 2.0, 0.0, half - 2.0], [half - 2.0, 0.0, -half + 2.0]),
        ([0.0, 0.0, -half + 2.0], [0.0, 0.0, half - 2.0]),
        ([-half + 2.0, 0.0, 0.0], [half - 2.0, 0.0, 0.0]),
        ([-10.0, 0.0, -10.0], [10.0, 0.0, 10.0]),
        ([-10.0, 0.0, 10.0], [10.0, 0.0, -10.0]),
        ([0.0, 0.0, 0.0], [half - 2.0, 0.0, half - 2.0]),
        ([0.0, 0.0, 0.0], [-half + 2.0, 0.0, -half + 2.0]),
    ]
    if not ctx.quick:
        query_pairs = query_pairs + [(b, a) for a, b in query_pairs]

    with safe_tempdir(prefix=f"bench-nav-{cfg.label}-") as tmp:
        work = Path(tmp)
        client = EngineClient(cfg, work / "state")
        project = work / "project"
        client("project.create", path=str(project), id="bench_nav", template="blank", requestKey="new")
        opened = client("session.open", project=str(project), requestKey="open")
        client.session = opened["session"]

        rev = client(
            "scene.patch", base=opened["revision"], ops=_arena_ops(half), requestKey="arena"
        )["revision"]

        # 1. Bake 3D navmesh
        nav_cfg = {
            "bounds": [-half, -half, half, half],
            "cell": cell,
            "expansionsPerTick": 4096,
        }
        baked, bake_meta = client.call_timed(
            "navigation.configure", base=rev, value=nav_cfg, requestKey="bake"
        )
        nav_rev = baked["revision"]
        info = client("navigation.inspect", revision=nav_rev)
        stats = info.get("stats") or {}

        # 2. Pathfinding route batch
        route_ms: List[float] = []
        route_summaries: List[Any] = []
        total_out_bytes = 0
        for idx, (src, dst) in enumerate(query_pairs):
            res, meta = client.call_timed(
                "navigation.route", revision=nav_rev, **{"from": src, "to": dst, "polygons": True}
            )
            route_ms.append(meta["wall_ms"])
            total_out_bytes += meta["output_bytes"]
            pts = res.get("path") or []
            route_summaries.append(
                {
                    "i": idx,
                    "status": res.get("status"),
                    "reachable": res.get("reachable"),
                    "waypoints": len(pts),
                    "end": [round(float(v), 2) for v in pts[-1]] if pts else None,
                }
            )

        # 3. Controller path proof
        prove_res, prove_meta = client.call_timed(
            "navigation.prove",
            revision=nav_rev,
            actor="walker",
            goal={"to": [half - 2.0, 0.0, half - 2.0], "speed": 6.0},
            ticks=240 if ctx.quick else 480,
        )

        route_p50 = float(statistics.median(route_ms))
        return SampleResult(
            engine=cfg.label,
            sample_index=sample_idx,
            primary_value=float(bake_meta["wall_ms"]),
            primary_unit="ms",
            metrics={
                "navmesh_bake_ms": float(bake_meta["wall_ms"]),
                "route_p50_ms": route_p50,
                "route_max_ms": max(route_ms),
                "prove_ms": float(prove_meta["wall_ms"]),
                "accepted_cells": float(stats.get("accepted") or 0),
                "polygons": float(stats.get("polygons") or 0),
            },
            digests={
                "accepted_cells": str(stats.get("accepted")),
                "polygons": str(stats.get("polygons")),
                "routes_sha256": sha256_json(route_summaries),
                "prove_result": sha256_json(
                    {
                        "controllerVerified": prove_res.get("controllerVerified"),
                        "arrived": prove_res.get("arrived"),
                    }
                ),
            },
            memory_bytes={"native_rss_max": client.max_rss_bytes},
            bytes_copied=total_out_bytes,
            notes={"cell": cell, "bounds_half": half, "queries": len(query_pairs)},
        )


BENCHMARK = SubsystemSpec(
    index=8,
    key="navigation",
    name="Navigation",
    primary_metric="navmesh_bake_ms",
    primary_unit="ms",
    lower_is_better=True,
    surfaces=["Native CLI (navigation.configure, navigation.route, navigation.prove)"],
    reuses=["tests/e2e/stream_navigation.py", "tests/plugins/navigation_sdk.mjs"],
    description="3D obstacle-course navmesh bake, multi-room A*/funnel route query batch, and controller path proof.",
    check_prereqs=_check_prereqs,
    run_sample=_run_sample,
    root_cause_hint="Inspect voxel heightfield rasterization, contour/polygon merging, portal graph A*, or funnel smoothing",
)

if __name__ == "__main__":
    run_standalone_suite(BENCHMARK)
