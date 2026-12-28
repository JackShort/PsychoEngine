"""Subsystem 13: Memory Management — Wasm linear memory retention, checkpoint eviction, leak churn & native RSS.

Mirrors the 3,106-tick snapshot retention window and 8 forward/backward seeks
from `tests/e2e/city-parity.mjs` plus repeated `Game` create/advance/free churn
via `suites/js/memory_wasm.mjs`, tracking exact Wasm linear memory watermarks
(initial, opened, after_forward, peak, final, retention growth, churn growth)
and native CLI RSS. References `tests/e2e/texture_pool.py` and
`tests/e2e/geometry_pool.py` for desktop GPU pool pressure runs.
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
    SampleResult,
    SubsystemSpec,
    run_standalone_suite,
    safe_tempdir,
)


def _check_prereqs(ctx: BenchContext, cfg: EngineConfig) -> Tuple[bool, str]:
    avail = cfg.availability()
    if ctx.node_bin is None:
        return False, "Node.js not found"
    if not avail["client_ready"] and not avail["web_export_ready"]:
        return False, f"Wasm client missing: {avail['client']}"
    return True, "Wasm retention & leak churn ready" + (" + native RSS probe" if avail["engine_ready"] else "")


def _native_rss_probe(ctx: BenchContext, cfg: EngineConfig) -> Dict[str, Any]:
    ticks = 240 if ctx.quick else 720
    with safe_tempdir(prefix=f"bench-mem-{cfg.label}-") as tmp:
        work = Path(tmp)
        client = EngineClient(cfg, work / "state")
        project = work / "project"
        client("project.create", path=str(project), id="bench_mem", template="blank", requestKey="new")
        opened = client("session.open", project=str(project), requestKey="open")
        client.session = opened["session"]

        ops: List[Dict[str, Any]] = [
            {"op": "terrain.configure", "value": {"form": "flat", "elevation": 0, "water": "dry"}}
        ]
        for i in range(200):
            ops.append(
                {
                    "op": "create",
                    "id": f"m_{i:03d}",
                    "at": [(i % 20) * 1.1, 1.0, (i // 20) * 1.1],
                    "components": {
                        "Driver": {},
                        "Body": {
                            "kind": "dynamic",
                            "shape": {"type": "sphere", "radius": 0.08},
                            "mask": 0,
                            "terrain": False,
                            "gravityScale": 0,
                            "velocity": [0.04, 0, -0.06],
                        },
                    },
                }
            )
        rev = client("scene.patch", base=opened["revision"], ops=ops, requestKey="scene")["revision"]
        run_id = client("run.start", revision=rev, seed=1, seat=0, requestKey="start")["run"]
        step, step_meta = client.call_timed("run.step", run=run_id, expectedTick=0, ticks=ticks, requestKey="step")
        return {
            "native_rss_max": client.max_rss_bytes,
            "native_long_step_ms": float(step_meta["wall_ms"]),
            "native_digest": str(step["digest"]),
        }


def _run_sample(ctx: BenchContext, cfg: EngineConfig, sample_idx: int) -> SampleResult:
    app_dir = ctx.ensure_blank_app(cfg)
    if app_dir is None:
        raise RuntimeError(f"No Wasm client available for {cfg.label}")
    args: List[Any] = [app_dir, cfg.orders_filename]
    if ctx.quick:
        args.append("--quick")
    payload, proc = ctx.run_node(JS_DIR / "memory_wasm.mjs", args, timeout=240)
    mem = payload["memoryBytes"]
    peak_mib = float(mem["peak"]) / (1024.0 * 1024.0)

    metrics: Dict[str, float] = {
        "wasm_peak_mib": peak_mib,
        "wasm_opened_mib": float(mem["opened"]) / (1024.0 * 1024.0),
        "wasm_final_mib": float(mem["final"]) / (1024.0 * 1024.0),
        "retention_growth_mib": float(payload["retentionGrowthBytes"]) / (1024.0 * 1024.0),
        "churn_growth_kib": float(payload["churnGrowthBytes"]) / 1024.0,
        "checkpoint_p50_ms": float(payload["checkpointP50Ms"]),
        "seek_p50_ms": float(payload["seekP50Ms"]),
        "seek_p95_ms": float(payload["seekP95Ms"]),
        "growth_events": float(payload["growthEventsCount"]),
    }
    digests = dict(payload["digests"])
    memory_bytes: Dict[str, Any] = {
        "wasm_initial": int(mem["initial"]),
        "wasm_opened": int(mem["opened"]),
        "wasm_after_forward": int(mem["after_forward"]),
        "wasm_peak": int(mem["peak"]),
        "wasm_final": int(mem["final"]),
        "node_rss_max": int(proc["max_rss_bytes"]),
    }

    if cfg.availability()["engine_ready"]:
        native = _native_rss_probe(ctx, cfg)
        metrics["native_rss_mib"] = float(native["native_rss_max"]) / (1024.0 * 1024.0)
        metrics["native_long_step_ms"] = native["native_long_step_ms"]
        memory_bytes["native_rss_max"] = int(native["native_rss_max"])
        digests["native_long_run_digest"] = native["native_digest"]

    return SampleResult(
        engine=cfg.label,
        sample_index=sample_idx,
        primary_value=peak_mib,
        primary_unit="MiB",
        metrics=metrics,
        digests=digests,
        engine_specific_digests={"wasm_sha256": str(payload["wasmSha256"])},
        memory_bytes=memory_bytes,
        bytes_copied=int(payload["bytesCopied"]),
        notes={"entity_count": payload["entityCount"], "total_ticks": payload["totalTicks"]},
    )


BENCHMARK = SubsystemSpec(
    index=13,
    key="memory",
    name="Memory management",
    primary_metric="wasm_peak_mib",
    primary_unit="MiB",
    lower_is_better=True,
    surfaces=[
        "WebAssembly (3,106-tick snapshot retention + eviction + leak churn)",
        "Native CLI (max RSS)",
        "Desktop GPU pools (texture_pool.py / geometry_pool.py)",
    ],
    reuses=[
        "tests/e2e/city-parity.mjs",
        "tests/e2e/texture_pool.py",
        "tests/e2e/geometry_pool.py",
        "suites/js/memory_wasm.mjs",
    ],
    description="Wasm linear memory growth across 3,106-tick checkpoint retention/eviction, 8 seeks, alloc/free churn, and native RSS.",
    check_prereqs=_check_prereqs,
    run_sample=_run_sample,
    root_cause_hint="Inspect snapshot ring-buffer eviction, allocator fragmentation, free-list reuse, or retained clone buffers",
)

if __name__ == "__main__":
    run_standalone_suite(BENCHMARK)
