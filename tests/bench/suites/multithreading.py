"""Subsystem 14: Multithreading — Wasm threaded worker pool & native multi-thread build scaling.

Combines:
1. Wasm atomics-enabled player (`target/client-threaded/`) running real Node
   `worker_threads` (`pe_cpu_run`, `pe_prepare_run`, `pe_discard_run`, `PendingTick`)
   against serial execution on 1,024 emitters & 3,072 actors via
   `suites/js/threading_wasm.mjs` (adapted from `tests/e2e/threaded-player.mjs`),
   verifying byte-identical digest parity between serial and multi-worker runs.
2. Native multi-core scaling probe comparing `RAYON_NUM_THREADS=1` vs default/4
   threads on a parallel asset cook when the native CLI is available.
"""
from __future__ import annotations

import os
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
)


def _check_prereqs(ctx: BenchContext, cfg: EngineConfig) -> Tuple[bool, str]:
    avail = cfg.availability()
    if ctx.node_bin is None:
        return False, "Node.js not found"
    if not avail["client_threaded_ready"]:
        return False, f"threaded Wasm client missing: {avail['client_threaded']}"
    return True, "threaded Wasm client ready" + (" + native thread scaling probe" if avail["engine_ready"] else "")


def _native_thread_scaling(ctx: BenchContext, cfg: EngineConfig) -> Dict[str, Any]:
    """Compare single-threaded vs multi-threaded native dense GLB cook."""
    sys.path.insert(0, str(ROOT / "tests/e2e"))
    from dense_geometry import dense  # noqa: E402

    density = 72 if ctx.quick else 160
    threads_hi = min(4, os.cpu_count() or 4)
    times: Dict[int, float] = {}
    max_rss = 0

    for n_threads in (1, threads_hi):
        with safe_tempdir(prefix=f"bench-mt-{cfg.label}-{n_threads}t-") as tmp:
            work = Path(tmp)
            client = EngineClient(
                cfg,
                work / "state",
                extra_env={"RAYON_NUM_THREADS": str(n_threads), "PE_THREADS": str(n_threads)},
            )
            project = work / "project"
            client("project.create", path=str(project), id="bench_mt", template="blank", requestKey="new")
            opened = client("session.open", project=str(project), requestKey="open")
            client.session = opened["session"]
            glb = project / "assets/dense.glb"
            glb.parent.mkdir(exist_ok=True)
            dense(glb, density, density * 4 // 5)
            _, meta = client.call_timed(
                "asset.import",
                base=opened["revision"],
                id="dense",
                path="assets/dense.glb",
                author="Bench",
                license="CC0-1.0",
                distribute=True,
                requestKey="imp",
                settings={"visual": True, "triangles": 500000, "clustered": True},
            )
            times[n_threads] = float(meta["wall_ms"])
            max_rss = max(max_rss, client.max_rss_bytes)

    t1, tn = times[1], times[threads_hi]
    return {
        "native_1t_ms": t1,
        "native_nt_ms": tn,
        "native_threads": float(threads_hi),
        "native_scaling_speedup": t1 / tn if tn > 0 else 1.0,
        "native_rss_max": max_rss,
    }


def _run_sample(ctx: BenchContext, cfg: EngineConfig, sample_idx: int) -> SampleResult:
    blank_app = ctx.ensure_blank_app(cfg) if cfg.availability()["engine_ready"] else None
    orders_dir = blank_app if (blank_app and (blank_app / cfg.orders_filename).is_file()) else cfg.client_threaded
    args: List[Any] = [cfg.client_threaded, orders_dir / cfg.orders_filename]
    if ctx.quick:
        args.append("--quick")
    payload, proc = ctx.run_node(JS_DIR / "threading_wasm.mjs", args, timeout=240)
    em = payload["emitters"]
    ac = payload["actors"]

    metrics: Dict[str, float] = {
        "wasm_threaded_emitters_tick_p50_ms": float(em["threadedTickP50Ms"]),
        "wasm_serial_emitters_tick_p50_ms": float(em["serialTickP50Ms"]),
        "wasm_emitters_speedup": float(em["speedup"]),
        "wasm_emitters_publish_p50_ms": float(em["publishTickP50Ms"]),
        "wasm_emitters_helped": float(em["helped"]),
        "wasm_threaded_actors_tick_p50_ms": float(ac["threadedTickP50Ms"]),
        "wasm_serial_actors_tick_p50_ms": float(ac["serialTickP50Ms"]),
        "wasm_actors_speedup": float(ac["speedup"]),
        "wasm_actors_helped": float(ac["helped"]),
    }
    digests = dict(payload["digests"])
    memory_bytes: Dict[str, Any] = {
        "wasm_initial": int(payload["memoryBytes"]["initial"]),
        "wasm_final": int(payload["memoryBytes"]["final"]),
        "node_rss_max": int(proc["max_rss_bytes"]),
    }

    if cfg.availability()["engine_ready"]:
        native = _native_thread_scaling(ctx, cfg)
        metrics["native_1t_cook_ms"] = native["native_1t_ms"]
        metrics["native_nt_cook_ms"] = native["native_nt_ms"]
        metrics["native_scaling_speedup"] = native["native_scaling_speedup"]
        memory_bytes["native_rss_max"] = int(native["native_rss_max"])

    return SampleResult(
        engine=cfg.label,
        sample_index=sample_idx,
        primary_value=float(em["threadedTickP50Ms"]),
        primary_unit="ms",
        metrics=metrics,
        digests=digests,
        engine_specific_digests={"wasm_sha256": str(payload["wasmSha256"])},
        memory_bytes=memory_bytes,
        bytes_copied=int(payload["bytesCopied"]),
        notes={"worker_count": payload["workerCount"]},
    )


BENCHMARK = SubsystemSpec(
    index=14,
    key="multithreading",
    name="Multithreading",
    primary_metric="wasm_threaded_emitters_tick_p50_ms",
    primary_unit="ms",
    lower_is_better=True,
    surfaces=["WebAssembly Atomics (PendingTick + draw helper workers)", "Native CLI (1-thread vs N-thread scaling)"],
    reuses=["tests/e2e/threaded-player.mjs", "tests/e2e/threaded-worker.mjs", "suites/js/threading_wasm.mjs"],
    description="Detached Wasm simulation + helper worker pool speedup/parity on 1,024 emitters & 3,072 actors, plus native thread scaling.",
    check_prereqs=_check_prereqs,
    run_sample=_run_sample,
    root_cause_hint="Inspect Atomics.wait/notify wakeup latency, work-stealing granularity, snapshot retirement, or lock contention",
)

if __name__ == "__main__":
    run_standalone_suite(BENCHMARK)
