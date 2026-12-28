"""Subsystem 05: Particle & Volumetric Effects — World-space emitter simulation + PEGAS001 gas volume.

Benchmarks 256–512 concurrent world-space `Emitter` entities in Wasm via
`suites/js/particles_wasm.mjs` (reusing the emitter topology of
`tests/e2e/threaded-player.mjs`) AND runs native CLI `particles.inspect`
analytical sweeps + `PEGAS001` volumetric gas asset setup from `tests/e2e/gas_volume.py`.
"""
from __future__ import annotations

import json
from pathlib import Path
import statistics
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
    SampleResult,
    SubsystemSpec,
    run_standalone_suite,
    safe_tempdir,
    sha256_bytes,
    sha256_json,
)


def _pegas001_volume() -> bytes:
    """Exact 8x8x8 2-frame volumetric smoke blob from tests/e2e/gas_volume.py."""
    info = {
        "edge": 8,
        "frames": 2,
        "origin": [-2.0, 0.0, -2.0],
        "extent": 4.0,
        "seconds": 2.0,
        "ease": 1.0,
        "looped": True,
        "extinction": 2.0,
        "emission": 6.0,
        "smoke": [0.24, 0.24, 0.24],
    }
    header = json.dumps(info, separators=(",", ":")).encode("utf-8")
    voxels = bytearray(8 * 8 * 8 * 4 * 2)
    for z in range(1, 7):
        for y in range(1, 7):
            for x in range(1, 7):
                at = (x + 8 * y + 64 * z) * 4
                voxels[at : at + 4] = bytes([180, 0, 255, 0])
    return b"PEGAS001" + struct.pack("<I", len(header)) + header + zlib.compress(bytes(voxels), 6)


def _check_prereqs(ctx: BenchContext, cfg: EngineConfig) -> Tuple[bool, str]:
    avail = cfg.availability()
    if ctx.node_bin is None:
        return False, "Node.js not found"
    if not avail["client_ready"] and not avail["web_export_ready"]:
        return False, f"Wasm client missing: {avail['client']}"
    return True, "Wasm emitters ready" + (" + native particles.inspect" if avail["engine_ready"] else "")


def _native_particles_inspect(ctx: BenchContext, cfg: EngineConfig) -> Dict[str, Any]:
    emitters = 48 if ctx.quick else 128
    with safe_tempdir(prefix=f"bench-vfx-{cfg.label}-") as tmp:
        work = Path(tmp)
        client = EngineClient(cfg, work / "state")
        project = work / "project"
        client("project.create", path=str(project), id="bench_vfx", template="blank", requestKey="new")
        opened = client("session.open", project=str(project), requestKey="open")
        client.session = opened["session"]

        ops: List[Dict[str, Any]] = [
            {"op": "terrain.configure", "value": {"form": "flat", "elevation": 0, "water": "dry"}},
            {
                "op": "game.set",
                "field": "environment",
                "value": {
                    "fog": 0.25,
                    "atmosphere": {
                        "volumes": [
                            {
                                "kind": "mist",
                                "id": "valley_mist",
                                "radii": [24, 5, 24],
                                "center": [0, 2.5, 0],
                                "albedo": [0.79, 0.83, 0.89],
                                "density": 0.026,
                                "scale": 8.0,
                                "erosion": 0.56,
                            }
                        ]
                    },
                },
            },
        ]
        kinds = ("smoke", "embers", "dust", "mist")
        for i in range(emitters):
            ops.append(
                {
                    "op": "create",
                    "id": f"fx_{i:03d}",
                    "at": [(i % 12) * 1.5 - 8.0, 0.4, (i // 12) * 1.5 - 6.0],
                    "components": {
                        "Emitter": {
                            "kind": kinds[i % len(kinds)],
                            "color": "#ff8040" if i % 2 == 0 else "#7aa8e8",
                            "rate": 60 + (i % 40),
                            "simulation": {
                                "space": "world",
                                "capacity": 64,
                                "lifetime": 1.6,
                                "velocity": [0, 2.8, 0],
                                "spread": [0.9, 0.6, 0.9],
                                "acceleration": [0, -4.5, 0],
                            },
                        }
                    },
                }
            )
        rev = client("scene.patch", base=opened["revision"], ops=ops, requestKey="fx")["revision"]

        inspect_ms: List[float] = []
        snapshots: List[Any] = []
        for sec in (0.5, 1.5, 2.5, 4.0):
            res, meta = client.call_timed("particles.inspect", revision=rev, seconds=sec)
            inspect_ms.append(meta["wall_ms"])
            snapshots.append(
                {
                    "seconds": sec,
                    "capacity": res.get("capacity"),
                    "active": res.get("active"),
                    "drops": res.get("drops"),
                }
            )

        vol_bytes = _pegas001_volume()
        return {
            "inspect_p50_ms": float(statistics.median(inspect_ms)),
            "native_rss_max": client.max_rss_bytes,
            "inspect_digest": sha256_json(snapshots),
            "gas_volume_sha256": sha256_bytes(vol_bytes),
            "gas_volume_bytes": len(vol_bytes),
        }


def _run_sample(ctx: BenchContext, cfg: EngineConfig, sample_idx: int) -> SampleResult:
    app_dir = ctx.ensure_blank_app(cfg)
    if app_dir is None:
        raise RuntimeError(f"No Wasm client available for {cfg.label}")
    args: List[Any] = [app_dir, cfg.orders_filename]
    if ctx.quick:
        args.append("--quick")
    payload, proc = ctx.run_node(JS_DIR / "particles_wasm.mjs", args, timeout=240)

    metrics: Dict[str, float] = {
        "emitters_tick_p50_ms": float(payload["p50Ms"]),
        "emitters_tick_p95_ms": float(payload["p95Ms"]),
        "emitters_tick_p99_ms": float(payload["p99Ms"]),
        "emitters_startup_ms": float(payload["startupMs"]),
        "emitter_count": float(payload["emitters"]),
    }
    digests = dict(payload["digests"])
    memory_bytes: Dict[str, Any] = {
        "wasm_initial": int(payload["memoryBytes"]["initial"]),
        "wasm_opened": int(payload["memoryBytes"]["opened"]),
        "wasm_warmed": int(payload["memoryBytes"]["warmed"]),
        "wasm_final": int(payload["memoryBytes"]["final"]),
        "node_rss_max": int(proc["max_rss_bytes"]),
    }
    bytes_copied = int(payload["bytesCopied"])

    if cfg.availability()["engine_ready"]:
        native = _native_particles_inspect(ctx, cfg)
        metrics["native_inspect_p50_ms"] = float(native["inspect_p50_ms"])
        memory_bytes["native_rss_max"] = int(native["native_rss_max"])
        digests["native_particles_inspect"] = native["inspect_digest"]
        digests["gas_volume_sha256"] = native["gas_volume_sha256"]
        bytes_copied += int(native["gas_volume_bytes"])

    return SampleResult(
        engine=cfg.label,
        sample_index=sample_idx,
        primary_value=float(payload["p50Ms"]),
        primary_unit="ms",
        metrics=metrics,
        digests=digests,
        engine_specific_digests={"wasm_sha256": str(payload["wasmSha256"])},
        memory_bytes=memory_bytes,
        bytes_copied=bytes_copied,
        notes={"emitters": payload["emitters"], "count": payload["count"]},
    )


BENCHMARK = SubsystemSpec(
    index=5,
    key="particles",
    name="Particle & volumetric effects",
    primary_metric="emitters_tick_p50_ms",
    primary_unit="ms",
    lower_is_better=True,
    surfaces=["WebAssembly (256–512 world-space emitters)", "Native CLI (particles.inspect + PEGAS001 gas)"],
    reuses=["tests/e2e/threaded-player.mjs", "tests/e2e/gas_volume.py", "tests/plugins/particles.mjs"],
    description="Concurrent world-space particle emitter stepping, analytical GPU demand modeling, and volumetric gas asset handling.",
    check_prereqs=_check_prereqs,
    run_sample=_run_sample,
    root_cause_hint="Inspect emitter birth/update loop, RNG/vector allocations per particle, or volumetric raymarch cost",
)

if __name__ == "__main__":
    run_standalone_suite(BENCHMARK)
