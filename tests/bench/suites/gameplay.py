"""Subsystem 12: Gameplay Execution — Controls, saves, snapshots, params/triggers, scripts & worker lookahead.

Combines:
1. Wasm controls (2,000–12,000 ticks), `save()`, `seek()`, out-of-order command
   branching, 64-slot typed params/triggers, and detached worker lookahead via
   `suites/js/gameplay_wasm.mjs` (mirroring `city-inputs.mjs`, `city-params.mjs`,
   and `city-worker.mjs`).
2. Native CLI scripted gameplay on `tests/fixtures/bell-yard` (`route.play` for
   `miss` & `ring`, reusing `tests/e2e/bell_parity.py`) with snapshot/restore timing.
"""
from __future__ import annotations

from pathlib import Path
import shutil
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
    return True, "Wasm gameplay ready" + (" + native CLI bell-yard routes" if avail["engine_ready"] else "")


def _native_bell_yard(ctx: BenchContext, cfg: EngineConfig) -> Dict[str, Any]:
    """Run bell-yard `miss` and `ring` scripted routes from cfg.home (reusing bell_parity.py)."""
    fixture_src = cfg.home / "tests/fixtures/bell-yard"
    if not fixture_src.is_dir():
        return {}
    with safe_tempdir(prefix=f"bench-bell-{cfg.label}-") as tmp:
        work = Path(tmp)
        project = work / "bell-yard"
        shutil.copytree(fixture_src, project, ignore=shutil.ignore_patterns(".engine", "dist"))
        client = EngineClient(cfg, work / "state")
        opened = client("session.open", project=str(project), requestKey="open")
        client.session = opened["session"]

        miss_res, miss_meta = client.call_timed("route.play", route="miss", requestKey="miss")
        ring_res, ring_meta = client.call_timed("route.play", route="ring", requestKey="ring")
        if miss_res.get("verdict") != "pass" or ring_res.get("verdict") != "pass":
            raise RuntimeError(f"bell-yard route failed: miss={miss_res.get('verdict')} ring={ring_res.get('verdict')}")

        # Also time run.start + run.snapshot + run.restore
        run_id = client("run.start", revision=opened["revision"], seed=1, seat=0, requestKey="run")["run"]
        client("run.step", run=run_id, expectedTick=0, ticks=60, requestKey="step60")
        snap, snap_meta = client.call_timed("run.snapshot", run=run_id, expectedTick=60, requestKey="snap")
        client("run.step", run=run_id, expectedTick=60, ticks=60, requestKey="step120")
        restored, restore_meta = client.call_timed(
            "run.restore", run=run_id, expectedTick=120, snapshot=snap["snapshot"], requestKey="restore"
        )
        return {
            "bell_miss_ms": float(miss_meta["wall_ms"]),
            "bell_ring_ms": float(ring_meta["wall_ms"]),
            "snapshot_ms": float(snap_meta["wall_ms"]),
            "restore_ms": float(restore_meta["wall_ms"]),
            "bell_miss_digest": str(miss_res["status"]["digest"]),
            "bell_ring_digest": str(ring_res["status"]["digest"]),
            "bell_restore_digest": str(restored["digest"]),
            "native_rss_max": client.max_rss_bytes,
        }


def _run_sample(ctx: BenchContext, cfg: EngineConfig, sample_idx: int) -> SampleResult:
    app_dir = ctx.ensure_blank_app(cfg)
    if app_dir is None:
        raise RuntimeError(f"No Wasm client available for {cfg.label}")
    args: List[Any] = [app_dir, cfg.orders_filename]
    if ctx.quick:
        args.append("--quick")
    payload, proc = ctx.run_node(JS_DIR / "gameplay_wasm.mjs", args, timeout=240)

    metrics: Dict[str, float] = {
        "controls_us_per_tick_p50": float(payload["controlsUsPerTickP50"]),
        "controls_us_per_tick_p95": float(payload["controlsUsPerTickP95"]),
        "save_p50_ms": float(payload["saveP50Ms"]),
        "save_p95_ms": float(payload["saveP95Ms"]),
        "seek_half_ms": float(payload["seekHalfMs"]),
        "params_dense_us_per_tick_p50": float(payload["paramsDenseUsPerTickP50"]),
        "params_dense_us_per_tick_p95": float(payload["paramsDenseUsPerTickP95"]),
        "save_bytes_final": float(payload["saveBytesFinal"]),
    }
    if payload.get("workerLookaheadUs") is not None:
        metrics["worker_lookahead_us"] = float(payload["workerLookaheadUs"])

    digests = dict(payload["digests"])
    memory_bytes: Dict[str, Any] = {
        "wasm_initial": int(payload["memoryBytes"]["initial"]),
        "wasm_final": int(payload["memoryBytes"]["final"]),
        "node_rss_max": int(proc["max_rss_bytes"]),
    }
    bytes_copied = int(payload["bytesCopied"])

    if cfg.availability()["engine_ready"]:
        bell = _native_bell_yard(ctx, cfg)
        if bell:
            metrics["native_bell_miss_ms"] = bell["bell_miss_ms"]
            metrics["native_bell_ring_ms"] = bell["bell_ring_ms"]
            metrics["native_snapshot_ms"] = bell["snapshot_ms"]
            metrics["native_restore_ms"] = bell["restore_ms"]
            memory_bytes["native_rss_max"] = int(bell["native_rss_max"])
            digests["bell_miss_digest"] = bell["bell_miss_digest"]
            digests["bell_ring_digest"] = bell["bell_ring_digest"]
            digests["bell_restore_digest"] = bell["bell_restore_digest"]

    return SampleResult(
        engine=cfg.label,
        sample_index=sample_idx,
        primary_value=float(payload["controlsUsPerTickP50"]),
        primary_unit="us/tick",
        metrics=metrics,
        digests=digests,
        engine_specific_digests={"wasm_sha256": str(payload["wasmSha256"])},
        memory_bytes=memory_bytes,
        bytes_copied=bytes_copied,
        notes={"control_ticks": payload["controlTicks"]},
    )


BENCHMARK = SubsystemSpec(
    index=12,
    key="gameplay",
    name="Gameplay execution",
    primary_metric="controls_us_per_tick_p50",
    primary_unit="us/tick",
    lower_is_better=True,
    surfaces=["WebAssembly (controls/save/seek/params/lookahead)", "Native CLI (bell-yard scripts + snapshot/restore)"],
    reuses=[
        "tests/e2e/bell_parity.py",
        "tests/e2e/city-inputs.mjs",
        "tests/e2e/city-params.mjs",
        "tests/e2e/city-worker.mjs",
    ],
    description="Scripted gameplay routes (bell-yard), 12K-tick control journals, save/seek branching, 64-slot params/triggers & worker lookahead.",
    check_prereqs=_check_prereqs,
    run_sample=_run_sample,
    root_cause_hint="Inspect input journal encoding, JSON save serialization, param/trigger dispatch, or script FFI bridge",
)

if __name__ == "__main__":
    run_standalone_suite(BENCHMARK)
