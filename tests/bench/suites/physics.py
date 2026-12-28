"""Subsystem 02: Physics — 1,000-body simulation stepping, contact stacks, and ray/sweep/overlap queries.

Reuses the 1,000-body fixture suite of `tests/e2e/city-worker.mjs` (`stationary`,
`sparse`, `falling`, plus rigid-body contact stack) via `suites/js/physics_wasm.mjs`,
AND benchmarks native CLI `run.step` + `physics.query` (ray, sweep, overlap) when
the engine CLI binary is available.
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
    JS_DIR,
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
    return True, "Wasm client ready" + (" + native CLI physics.query" if avail["engine_ready"] else " (Wasm only)")


def _native_physics_queries(ctx: BenchContext, cfg: EngineConfig) -> Dict[str, Any]:
    """Run deterministic native physics stepping + ray/sweep/overlap query batch."""
    with safe_tempdir(prefix=f"bench-phys-{cfg.label}-") as tmp:
        work = Path(tmp)
        client = EngineClient(cfg, work / "state")
        project = work / "project"
        client("project.create", path=str(project), id="bench_phys", template="blank", requestKey="new")
        opened = client("session.open", project=str(project), requestKey="open")
        client.session = opened["session"]

        ops: List[Dict[str, Any]] = [
            {"op": "terrain.configure", "value": {"form": "flat", "elevation": 0, "water": "dry"}},
            {"op": "game.set", "field": "play.physics", "value": {"gravity": [0, -9.81, 0]}},
        ]
        # Build a deterministic 48-box static + 24-sphere dynamic field
        for i in range(48):
            gx, gz = (i % 8) - 3.5, (i // 8) - 2.5
            ops.append(
                {
                    "op": "create",
                    "id": f"wall_{i:02d}",
                    "at": [gx * 2.2, 1.0, gz * 2.2],
                    "components": {
                        "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": [0.45, 1.0, 0.45]}},
                        "Visual": {"kind": "box", "size": [0.9, 2.0, 0.9], "color": "#7b8490"},
                    },
                }
            )
        for i in range(24):
            ops.append(
                {
                    "op": "create",
                    "id": f"ball_{i:02d}",
                    "at": [(i % 6 - 2.5) * 1.1, 3.0 + (i // 6) * 0.8, (i // 6 - 1.5) * 1.1],
                    "components": {
                        "Driver": {},
                        "Body": {"kind": "dynamic", "shape": {"type": "sphere", "radius": 0.25}, "terrain": True},
                        "Visual": {"kind": "sphere", "size": [0.5, 0.5, 0.5], "color": "#d06a30"},
                    },
                }
            )
        rev = client("scene.patch", base=opened["revision"], ops=ops, requestKey="scene")["revision"]
        run_id = client("run.start", revision=rev, seed=1, seat=0, requestKey="start")["run"]
        step_ticks = 60 if ctx.quick else 180
        step_res, step_meta = client.call_timed(
            "run.step", run=run_id, expectedTick=0, ticks=step_ticks, requestKey="step"
        )

        queries = [
            {"type": "ray", "origin": [-10, 0.8, z], "direction": [1, 0, 0], "distance": 24}
            for z in (-5.5, -3.3, -1.1, 1.1, 3.3, 5.5)
        ] + [
            {"type": "ray", "origin": [x, 8.0, 0.0], "direction": [0, -1, 0], "distance": 12}
            for x in (-3.0, -1.0, 1.0, 3.0)
        ]
        if ctx.quick:
            queries = queries[:5]

        q_times: List[float] = []
        hit_summary: List[Any] = []
        for q in queries:
            q_res, q_meta = client.call_timed("physics.query", run=run_id, query=q)
            q_times.append(q_meta["wall_ms"])
            hits = q_res.get("hits") or []
            hit_summary.append([(h.get("entity"), round(float(h.get("distance", 0.0)), 4)) for h in hits[:4]])

        return {
            "native_step_ms": step_meta["wall_ms"],
            "native_step_ms_per_tick": step_meta["wall_ms"] / step_ticks,
            "native_query_p50_ms": float(statistics.median(q_times)),
            "native_rss_max": client.max_rss_bytes,
            "native_step_digest": str(step_res["digest"]),
            "native_query_hits_sha256": sha256_json(hit_summary),
        }


def _run_sample(ctx: BenchContext, cfg: EngineConfig, sample_idx: int) -> SampleResult:
    app_dir = ctx.ensure_blank_app(cfg)
    if app_dir is None:
        raise RuntimeError(f"No Wasm client available for {cfg.label}")
    args: List[Any] = [app_dir, cfg.orders_filename]
    if ctx.quick:
        args.append("--quick")
    payload, proc = ctx.run_node(JS_DIR / "physics_wasm.mjs", args, timeout=240)
    sc = payload["scenarios"]

    metrics: Dict[str, float] = {
        "falling_1000_p50_ms": float(sc["falling"]["p50Ms"]),
        "falling_1000_p95_ms": float(sc["falling"]["p95Ms"]),
        "stationary_1000_p50_ms": float(sc["stationary"]["p50Ms"]),
        "sparse_1000_p50_ms": float(sc["sparse"]["p50Ms"]),
        "contacts_180_p50_ms": float(sc["contacts"]["p50Ms"]),
        "contacts_180_p95_ms": float(sc["contacts"]["p95Ms"]),
        "seek_mid_ms": float(sc["falling"]["seekMidMs"]),
    }
    digests = dict(payload["digests"])
    memory_bytes: Dict[str, Any] = {
        "wasm_initial": int(payload["memoryBytes"]["initial"]),
        "wasm_peak": int(payload["memoryBytes"]["peak"]),
        "wasm_final": int(payload["memoryBytes"]["final"]),
        "node_rss_max": int(proc["max_rss_bytes"]),
    }

    if cfg.availability()["engine_ready"]:
        native = _native_physics_queries(ctx, cfg)
        metrics["native_step_ms_per_tick"] = float(native["native_step_ms_per_tick"])
        metrics["native_query_p50_ms"] = float(native["native_query_p50_ms"])
        memory_bytes["native_rss_max"] = int(native["native_rss_max"])
        digests["native_step_digest"] = native["native_step_digest"]
        digests["native_query_hits"] = native["native_query_hits_sha256"]

    return SampleResult(
        engine=cfg.label,
        sample_index=sample_idx,
        primary_value=float(sc["falling"]["p50Ms"]),
        primary_unit="ms",
        metrics=metrics,
        digests=digests,
        engine_specific_digests={"wasm_sha256": str(payload["wasmSha256"])},
        memory_bytes=memory_bytes,
        bytes_copied=int(payload["bytesCopied"]),
        notes={"warmup": payload["warmup"], "count": payload["count"]},
    )


BENCHMARK = SubsystemSpec(
    index=2,
    key="physics",
    name="Physics",
    primary_metric="falling_1000_p50_ms",
    primary_unit="ms",
    lower_is_better=True,
    surfaces=["WebAssembly (1,000-body stepping + contacts)", "Native CLI (run.step + physics.query)"],
    reuses=["tests/e2e/city-worker.mjs", "suites/js/physics_wasm.mjs"],
    description="1,000-body stationary/sparse/falling stepping, 180-body rigid contact stack, and native raycast queries.",
    check_prereqs=_check_prereqs,
    run_sample=_run_sample,
    root_cause_hint="Inspect broadphase/narrowphase contact solving, body transform publication, or Wasm allocator churn",
)

if __name__ == "__main__":
    run_standalone_suite(BENCHMARK)
