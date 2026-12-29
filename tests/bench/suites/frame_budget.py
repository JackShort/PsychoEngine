"""Opt-In Guard Suite: Frame Budget — GPU Upload Attribution, 1T vs 4T Draw Prepare, and Worker Step Tail Latency.

Monitors the three real-game performance faults exposed by dense scenes
(24,265-entity / 1,000-moving-unit city, reusing `tests/e2e/linked_turn.py`,
`tests/e2e/skinned_bend.py`, and `tests/e2e/city-worker.mjs`):

  A. Per-frame GPU upload byte attribution (`cold_frame0_upload_bytes`,
     `steady_static_upload_bytes_per_frame`, `steady_moving_1k_upload_bytes_per_frame`,
     and sorted `top_upload_buffers` with exact writes/bytes/% per buffer label) via
     an instrumented mock WebGPU device in Node.js (zero edits to `web/player.mjs`).
  B. Live `draw()` CPU prepare time & multi-core scaling (`1T` vs `4T` using real
     Node `worker_threads` running `pe_prepare_help`), reporting `prepare_1t_p50_ms`,
     `prepare_4t_p50_ms`, `multicore_speedup_x`, and `helper_active_ratio`.
  C. Worker simulation step `p50`, `p95`, `p99`, and `checkpoint_spike_ratio = p99 / p50`
     across 120-tick checkpoint retention boundaries (360–600 ticks).
"""
from __future__ import annotations

import json
from pathlib import Path
import shutil
import sys
from typing import Any, Dict, List, Optional, Tuple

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
    safe_rmtree,
    sha256_json,
)

PROBE_SCRIPT = JS_DIR / "frame-budget-probe.mjs"


def _find_app_dir(web_root: Path) -> Optional[Path]:
    if not web_root or not web_root.is_dir():
        return None
    if (web_root / "world.json").is_file():
        return web_root
    apps = sorted(web_root.glob("app-*"))
    for app in apps:
        if (app / "world.json").is_file():
            return app
    return None


def _is_moving_city_app(app_dir: Optional[Path]) -> bool:
    if app_dir is None or not (app_dir / "world.json").is_file():
        return False
    try:
        world = json.loads((app_dir / "world.json").read_text(encoding="utf-8"))
        entities = world.get("scene", {}).get("entities", [])
        if len(entities) != 24265:
            return False
        moving = sum(
            1 for ent in entities if ent.get("components", {}).get("Body", {}).get("kind") == "dynamic"
        )
        return moving >= 1000
    except Exception:
        return False


def _ensure_moving_city_app(ctx: BenchContext, cfg: EngineConfig) -> Path:
    """Return an exported 24,265-entity / 1,000-moving-unit city `app-*` directory.

    Reuses `add_city()` from `tests/e2e/linked_turn.py` and `bend()` from
    `tests/e2e/skinned_bend.py` so the scene matches the real dense animated
    moving-unit stress benchmark 1:1.
    """
    if cfg.web_export is not None:
        existing = _find_app_dir(cfg.web_export)
        if _is_moving_city_app(existing):
            return existing  # type: ignore[return-value]

    cache_root = ctx.cache_dir / f"city-moving-1k-{cfg.label}"
    cached = _find_app_dir(cache_root / "city/dist/web")
    if _is_moving_city_app(cached):
        return cached  # type: ignore[return-value]

    # Also allow reusing a shared cross-engine city export cache if the engine binary
    # is unavailable but a sibling engine's export exists (world.json + meshes are identical;
    # Venom works with empty orders when orders.venom is absent).
    if not cfg.availability()["engine_ready"]:
        if cfg.web_export is not None:
            existing = _find_app_dir(cfg.web_export)
            if existing is not None:
                return existing
        for alt in ("venom", "rust"):
            alt_app = _find_app_dir(ctx.cache_dir / f"city-moving-1k-{alt}" / "city/dist/web")
            if _is_moving_city_app(alt_app):
                return alt_app  # type: ignore[return-value]
        raise RuntimeError(
            f"Cannot export 24,265-entity moving city: engine binary missing at {cfg.engine} "
            f"and no --{cfg.label}-web export was provided."
        )

    if cache_root.exists():
        safe_rmtree(cache_root)
    cache_root.mkdir(parents=True, exist_ok=True)

    sys.path.insert(0, str(ROOT / "tests/e2e"))
    sys.path.insert(0, str(ROOT / "scripts"))
    from linked_turn import add_city  # noqa: E402
    from skinned_bend import bend  # noqa: E402

    client = EngineClient(cfg, cache_root / "state")
    template, project = cache_root / "blank", cache_root / "city"
    client("project.create", path=str(template), id="city_budget", template="blank", requestKey="city-new")
    shutil.copytree(template, project, ignore=shutil.ignore_patterns(".engine", "dist"))
    add_city(project, roster=1000, foreground=0)

    opened = client("session.open", project=str(project), requestKey="city-open")
    client.session = opened["session"]
    revision = opened["revision"]

    (project / "assets").mkdir(exist_ok=True)
    bend(
        project / "assets/recruit.glb",
        height=0.28,
        radius=0.043,
        lift=0.14,
        around=8,
        along=8,
        turn=0.7,
    )
    revision = client(
        "asset.import",
        base=revision,
        id="recruit",
        path="assets/recruit.glb",
        author="Bench",
        license="CC0-1.0",
        distribute=True,
        requestKey="city-recruit",
        settings={"visual": True, "triangles": 2000},
    )["revision"]

    ops: List[Dict[str, Any]] = []
    for i in range(1000):
        direction = 1 if i % 2 else -1
        ops.append(
            {
                "op": "create",
                "id": f"unit{i}",
                "at": [(i % 40 - 19.5) * 0.144, 0.4, (i // 40 - 12) * 0.145],
                "components": {
                    "Visual": {"kind": "model", "asset": "recruit", "clip": "bend"},
                    "Driver": {},
                    "Body": {
                        "kind": "dynamic",
                        "shape": {"type": "sphere", "radius": 0.04},
                        "mask": 0,
                        "terrain": False,
                        "gravityScale": 0,
                        "velocity": [direction * 0.03, 0, direction * 0.08],
                    },
                },
            }
        )
    revision = client("scene.patch", base=revision, ops=ops, requestKey="city-roster")["revision"]
    job, _ = client.await_build(
        client("build.create", revision=revision, requestKey="city-build"),
        timeout=1600,
    )
    client("export.web", build=job["build"], path="dist/web", requestKey="city-web")
    app_dir = _find_app_dir(project / "dist/web")
    if app_dir is None:
        raise RuntimeError(f"Expected app-* under {project / 'dist/web'} after export.web")
    return app_dir


def _check_prereqs(ctx: BenchContext, cfg: EngineConfig) -> Tuple[bool, str]:
    avail = cfg.availability()
    if ctx.node_bin is None:
        return False, "Node.js not found"
    if not avail["client_ready"] and not avail["client_threaded_ready"]:
        return False, f"Wasm client missing: {avail['client']} and {avail['client_threaded']}"
    if not avail["web_export_ready"] and not avail["engine_ready"]:
        return False, f"need --{cfg.label}-web or built engine binary ({avail['engine']}) to export 24,265-entity city"
    parts = ["upload-attribution" if not cfg.is_rust else "worker-step"]
    if avail["client_threaded_ready"]:
        parts.append("1T-vs-4T-prepare")
    parts.append("worker-step-p99")
    return True, "ready (" + ", ".join(parts) + ")"


def _fmt_bytes_human(n: float) -> str:
    if n >= 1024 * 1024:
        return f"{n / (1024 * 1024):.3f} MiB ({int(n):,} B)"
    if n >= 1024:
        return f"{n / 1024:.2f} KiB ({int(n):,} B)"
    return f"{int(n):,} B"


def _render_guard_markdown(engine: str, sample_idx: int, data: Dict[str, Any]) -> str:
    upload = data.get("upload") or {}
    prep1 = data.get("prepare_1t") or {}
    prep4 = data.get("prepare_4t") or {}
    step = data.get("worker_step") or {}

    lines: List[str] = [
        f"# Frame-Budget Guard Report (`{engine}`, sample {sample_idx})",
        "",
        f"- **Entities:** `{upload.get('entities', '—')}` (`{upload.get('movingEntities', '—')}` dynamic moving units)",
        f"- **Wasm SHA-256:** `{(upload.get('wasmSha256') or step.get('wasmSha256') or '—')[:16]}`",
        "",
        "## A. Per-Frame GPU Upload Byte Attribution",
        "",
    ]
    if upload:
        lines.extend([
            "| Phase | Buffer Upload / Frame | Writes / Frame | Stream Payload / Frame | Draw CPU p50 |",
            "| --- | ---: | ---: | ---: | ---: |",
            f"| Cold Frame 0 | {_fmt_bytes_human(upload.get('cold_frame0_upload_bytes', 0))} | — | {_fmt_bytes_human(upload.get('cold_frame0_payload_bytes', 0))} | — |",
            f"| Steady Still (fixed camera) | {_fmt_bytes_human(upload.get('steady_still_upload_bytes_per_frame', 0))} | — | — | — |",
            f"| Steady Static (camera pan) | {_fmt_bytes_human(upload.get('steady_static_upload_bytes_per_frame', 0))} | {upload.get('steady_static_writes_per_frame', 0):.1f} | {_fmt_bytes_human(upload.get('steady_static_payload_bytes_per_frame', 0))} | {upload.get('steady_static_draw_p50_ms', 0):.2f} ms |",
            f"| Steady Moving (1,000 units) | {_fmt_bytes_human(upload.get('steady_moving_1k_upload_bytes_per_frame', 0))} | {upload.get('steady_moving_1k_writes_per_frame', 0):.1f} | {_fmt_bytes_human(upload.get('steady_moving_1k_payload_bytes_per_frame', 0))} | {upload.get('steady_moving_1k_draw_p50_ms', 0):.2f} ms |",
            "",
            "### Top Upload Buffers (Steady 1,000-Moving-Unit Frame)",
            "",
            "| Buffer Label | Writes / Frame | Bytes / Frame | Share |",
            "| --- | ---: | ---: | ---: |",
        ])
        for row in upload.get("top_upload_buffers") or []:
            lines.append(
                f"| `{row['label']}` | {row['writes_per_frame']:.2f} | "
                f"{_fmt_bytes_human(row['bytes_per_frame'])} | {row['pct_of_frame']:.2f}% |"
            )
        lines.extend([
            "",
            "### Top Upload Buffers (Steady Static Camera-Pan Frame)",
            "",
            "| Buffer Label | Writes / Frame | Bytes / Frame | Share |",
            "| --- | ---: | ---: | ---: |",
        ])
        for row in upload.get("steady_static_top_buffers") or []:
            lines.append(
                f"| `{row['label']}` | {row['writes_per_frame']:.2f} | "
                f"{_fmt_bytes_human(row['bytes_per_frame'])} | {row['pct_of_frame']:.2f}% |"
            )
    else:
        lines.append("_Upload attribution unavailable for this engine in headless Node WebGPU._")

    lines.extend([
        "",
        "## B. Live `draw()` CPU Prepare Time & Multi-Core Scaling (`1T` vs `4T`)",
        "",
    ])
    if prep1:
        p1 = prep1.get("draw", {}).get("p50", 0.0)
        m1 = prep1.get("draw", {}).get("mean", 0.0)
        p4 = prep4.get("draw", {}).get("p50") if prep4 else None
        m4 = prep4.get("draw", {}).get("mean") if prep4 else None
        speedup = (p1 / p4) if (p4 and p4 > 0) else None
        mean_speedup = (m1 / m4) if (m4 and m4 > 0) else None
        bd1 = prep1.get("breakdownP50Ms")
        bd4 = prep4.get("breakdownP50Ms") if prep4 else None
        fmt_bd = lambda b: f"{b[0]:.2f} / {b[1]:.2f} / {b[2]:.2f} ms" if b else "—"
        lines.extend([
            "| Config | Threads | Draw p50 | Draw mean | Draw p95 | Pose / Inst / Light p50 | Speedup (p50 / mean) | Helped Chunks / Frame | Helper Active Ratio |",
            "| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |",
            f"| `1T` baseline | {prep1.get('threadsActive', 1)} | {p1:.3f} ms | {m1:.3f} ms | {prep1.get('draw', {}).get('p95', 0):.3f} ms | {fmt_bd(bd1)} | 1.00x / 1.00x | {prep1.get('drawHelpedChunksPerFrame', 0):.2f} | 0.0% |",
        ])
        if prep4:
            lines.append(
                f"| `4T` threaded | {prep4.get('threadsActive', 4)} | {p4:.3f} ms | {m4:.3f} ms | "
                f"{prep4.get('draw', {}).get('p95', 0):.3f} ms | {fmt_bd(bd4)} | {speedup:.2f}x / {mean_speedup:.2f}x | "
                f"{prep4.get('drawHelpedChunksPerFrame', 0):.2f} | "
                f"{prep4.get('helperActiveRatio', 0) * 100.0:.1f}% |"
            )
    else:
        lines.append("_Draw prepare timing unavailable for this engine in headless Node WebGPU._")

    lines.extend([
        "",
        "## C. Worker Simulation Step Latency & Checkpoint Retention Spikes",
        "",
        "| Path | Ticks | Step p50 | Step p95 | Step p99 | Checkpoint Max | Spike Ratio (`p99/p50`) | Boundary Ratio |",
        "| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |",
        f"| `{step.get('executionPath', '—')}` | {step.get('ticks', 0)} | "
        f"{step.get('step_p50_ms', 0):.3f} ms | {step.get('step_p95_ms', 0):.3f} ms | "
        f"{step.get('step_p99_ms', 0):.3f} ms | {step.get('checkpoint_max_ms', 0):.3f} ms | "
        f"{step.get('checkpoint_spike_ratio', 0):.2f}x | {step.get('checkpoint_boundary_ratio', 0):.2f}x |",
        "",
    ])
    return "\n".join(lines)


def _run_sample(ctx: BenchContext, cfg: EngineConfig, sample_idx: int) -> SampleResult:
    app_dir = _ensure_moving_city_app(ctx, cfg)
    avail = cfg.availability()
    base_client = cfg.client if avail["client_ready"] else cfg.client_threaded
    threaded_client = cfg.client_threaded if avail["client_threaded_ready"] else base_client
    quick_flag = ["--quick"] if ctx.quick else []

    max_rss = 0
    upload_data: Optional[Dict[str, Any]] = None
    prep_1t: Optional[Dict[str, Any]] = None
    prep_4t: Optional[Dict[str, Any]] = None
    probe_errors: List[str] = []

    # A. Per-frame GPU upload byte attribution (Venom Wasm CommandStream via mock WebGPU device).
    try:
        upload_data, proc_up = ctx.run_node(
            PROBE_SCRIPT,
            ["--mode", "upload", "--client", base_client, "--app", app_dir, "--orders", cfg.orders_filename, *quick_flag],
            timeout=300,
        )
        max_rss = max(max_rss, int(proc_up["max_rss_bytes"]))
    except Exception as exc:
        if not cfg.is_rust:
            raise
        probe_errors.append(f"upload(rust): {exc}")

    # B. Live draw() CPU prepare time (1T vs 4T).
    try:
        prep_1t, proc_p1 = ctx.run_node(
            PROBE_SCRIPT,
            [
                "--mode", "prepare", "--threads", "1",
                "--client", threaded_client, "--app", app_dir, "--orders", cfg.orders_filename,
                *quick_flag,
            ],
            timeout=300,
        )
        max_rss = max(max_rss, int(proc_p1["max_rss_bytes"]))
        if avail["client_threaded_ready"]:
            prep_4t, proc_p4 = ctx.run_node(
                PROBE_SCRIPT,
                [
                    "--mode", "prepare", "--threads", "4",
                    "--client", threaded_client, "--app", app_dir, "--orders", cfg.orders_filename,
                    *quick_flag,
                ],
                timeout=300,
            )
            max_rss = max(max_rss, int(proc_p4["max_rss_bytes"]))
    except Exception as exc:
        if not cfg.is_rust:
            raise
        probe_errors.append(f"prepare(rust): {exc}")

    # C. Worker simulation step p50 / p95 / p99 & checkpoint tail latency.
    step_data, proc_step = ctx.run_node(
        PROBE_SCRIPT,
        ["--mode", "worker-step", "--client", base_client, "--app", app_dir, "--orders", cfg.orders_filename, *quick_flag],
        timeout=300,
    )
    max_rss = max(max_rss, int(proc_step["max_rss_bytes"]))

    # Persist dedicated guard attribution artifacts (JSON + Markdown) for easy diffing.
    guard_dir = ctx.out_dir / "frame_budget"
    guard_dir.mkdir(parents=True, exist_ok=True)
    combined = {
        "engine": cfg.label,
        "sample_index": sample_idx,
        "upload": upload_data,
        "prepare_1t": prep_1t,
        "prepare_4t": prep_4t,
        "worker_step": step_data,
        "probe_errors": probe_errors,
    }
    json_out = guard_dir / f"guard-{cfg.label}-{sample_idx}.json"
    md_out = guard_dir / f"guard-{cfg.label}-{sample_idx}.md"
    json_out.write_text(json.dumps(combined, indent=2) + "\n", encoding="utf-8")
    md_out.write_text(_render_guard_markdown(cfg.label, sample_idx, combined), encoding="utf-8")

    metrics: Dict[str, float] = {
        "step_p50_ms": float(step_data["step_p50_ms"]),
        "step_p95_ms": float(step_data["step_p95_ms"]),
        "step_p99_ms": float(step_data["step_p99_ms"]),
        "step_max_ms": float(step_data["step_max_ms"]),
        "checkpoint_p50_ms": float(step_data["checkpoint_p50_ms"]),
        "checkpoint_max_ms": float(step_data["checkpoint_max_ms"]),
        "checkpoint_spike_ratio": float(step_data["checkpoint_spike_ratio"]),
        "checkpoint_boundary_ratio": float(step_data["checkpoint_boundary_ratio"]),
    }

    if upload_data is not None:
        moving_bytes = float(upload_data["steady_moving_1k_upload_bytes_per_frame"])
        static_bytes = float(upload_data["steady_static_upload_bytes_per_frame"])
        still_bytes = float(upload_data["steady_still_upload_bytes_per_frame"])
        cold_bytes = float(upload_data["cold_frame0_upload_bytes"])
        metrics.update(
            {
                "cold_frame0_upload_bytes": cold_bytes,
                "steady_still_upload_bytes_per_frame": still_bytes,
                "steady_static_upload_bytes_per_frame": static_bytes,
                "steady_moving_1k_upload_bytes_per_frame": moving_bytes,
                "steady_moving_1k_upload_mib": moving_bytes / (1024.0 * 1024.0),
                "steady_static_upload_mib": static_bytes / (1024.0 * 1024.0),
                "steady_static_writes_per_frame": float(upload_data["steady_static_writes_per_frame"]),
                "steady_moving_1k_writes_per_frame": float(upload_data["steady_moving_1k_writes_per_frame"]),
                "steady_moving_1k_payload_bytes_per_frame": float(upload_data["steady_moving_1k_payload_bytes_per_frame"]),
            }
        )

    if prep_1t is not None:
        p1 = float(prep_1t["draw"]["p50"])
        m1 = float(prep_1t["draw"]["mean"])
        metrics["prepare_1t_p50_ms"] = p1
        metrics["prepare_1t_mean_ms"] = m1
        metrics["prepare_1t_p95_ms"] = float(prep_1t["draw"]["p95"])
        if prep_1t.get("breakdownP50Ms"):
            bd1 = prep_1t["breakdownP50Ms"]
            metrics["prepare_1t_pose_p50_ms"] = float(bd1[0])
            metrics["prepare_1t_instances_p50_ms"] = float(bd1[1])
            metrics["prepare_1t_lighting_p50_ms"] = float(bd1[2])
        if prep_4t is not None:
            p4 = float(prep_4t["draw"]["p50"])
            m4 = float(prep_4t["draw"]["mean"])
            metrics["prepare_4t_p50_ms"] = p4
            metrics["prepare_4t_mean_ms"] = m4
            metrics["prepare_4t_p95_ms"] = float(prep_4t["draw"]["p95"])
            metrics["multicore_speedup_x"] = (p1 / p4) if p4 > 0 else 1.0
            metrics["multicore_mean_speedup_x"] = (m1 / m4) if m4 > 0 else 1.0
            metrics["helper_active_ratio"] = float(prep_4t["helperActiveRatio"])
            metrics["draw_helped_chunks_per_frame"] = float(prep_4t["drawHelpedChunksPerFrame"])
            if prep_4t.get("breakdownP50Ms"):
                bd4 = prep_4t["breakdownP50Ms"]
                metrics["prepare_4t_pose_p50_ms"] = float(bd4[0])
                metrics["prepare_4t_instances_p50_ms"] = float(bd4[1])
                metrics["prepare_4t_lighting_p50_ms"] = float(bd4[2])

    primary_mib = metrics.get("steady_moving_1k_upload_mib", float(step_data["step_p99_ms"]))
    primary_unit = "MiB/f" if "steady_moving_1k_upload_mib" in metrics else "ms"

    digests: Dict[str, str] = {
        "worker_step_digest": str(step_data["digest"]),
        "worker_step_ledger_sha256": str(step_data["ledgerSha256"]),
    }
    if upload_data is not None:
        digests["moving_city_digest"] = str(upload_data["digest"])
    if prep_1t is not None and prep_4t is not None:
        if prep_1t["digest"] != prep_4t["digest"]:
            raise RuntimeError(
                f"1T vs 4T draw prepare simulation digest mismatch: {prep_1t['digest']} vs {prep_4t['digest']}"
            )
        digests["prepare_1t_4t_digest"] = str(prep_4t["digest"])

    mem_bytes: Dict[str, Optional[int]] = {
        "wasm_step_initial": int(step_data["memoryBytes"]["initial"]),
        "wasm_step_final": int(step_data["memoryBytes"]["final"]),
        "node_rss_max": max_rss,
    }
    if upload_data is not None:
        mem_bytes["wasm_upload_final"] = int(upload_data["memoryBytes"]["final"])

    return SampleResult(
        engine=cfg.label,
        sample_index=sample_idx,
        primary_value=primary_mib,
        primary_unit=primary_unit,
        metrics=metrics,
        digests=digests,
        engine_specific_digests={
            "wasm_sha256": str(step_data["wasmSha256"]),
            "top_upload_buffers_sha256": sha256_json(upload_data["top_upload_buffers"]) if upload_data else "none",
        },
        memory_bytes=mem_bytes,
        bytes_copied=int(upload_data["steady_moving_1k_upload_bytes_per_frame"]) if upload_data else int(step_data["worldBytes"]),
        notes={
            "guard_json": str(json_out),
            "guard_md": str(md_out),
            "top_upload_buffers": (upload_data or {}).get("top_upload_buffers", [])[:10],
            "steady_static_top_buffers": (upload_data or {}).get("steady_static_top_buffers", [])[:10],
            "checkpoint_ticks": step_data.get("checkpoint_ticks", []),
            "probe_errors": probe_errors,
        },
    )


BENCHMARK = SubsystemSpec(
    index=16,
    key="frame_budget",
    name="Frame Budget & Upload Guards",
    primary_metric="steady_moving_1k_upload_mib",
    primary_unit="MiB/f",
    lower_is_better=True,
    surfaces=[
        "Wasm CommandStream Upload Attribution (24,265-entity / 1,000-moving-unit city)",
        "Wasm Threaded Draw Prepare (1T vs 4T worker_threads)",
        "Wasm Detached Simulation Step Tail Latency (120-tick checkpoint boundaries)",
    ],
    reuses=[
        "tests/e2e/linked_turn.py",
        "tests/e2e/skinned_bend.py",
        "tests/e2e/city-worker.mjs",
        "suites/js/frame-budget-probe.mjs",
    ],
    description=(
        "Real-game frame-budget guardrails: per-buffer GPU upload attribution, "
        "1T vs 4T live draw() CPU prepare scaling, and worker step p50/p95/p99 checkpoint tail latency."
    ),
    check_prereqs=_check_prereqs,
    run_sample=_run_sample,
    root_cause_hint=(
        "Inspect top_upload_buffers in frame_budget/guard-*.md for unconditional full-buffer uploads, "
        "helper_active_ratio for single-core draw prepare bottlenecks, and checkpoint_spike_ratio for retention spikes"
    ),
)

if __name__ == "__main__":
    run_standalone_suite(BENCHMARK)
