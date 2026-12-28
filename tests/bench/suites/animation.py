"""Subsystem 03: Animation — Locomotion database bake, motion matching search, and IK/layer posing.

Reuses the procedural humanoid rig and 7 locomotion clips (`idle`, `walk`, `run`,
`start`, `stop`, `left`, `right`, `wave`) from `tests/plugins/model_locomotion.py`
and measures `models.prepare`, `models.match` (internal µs & CLI latency), and
`models.pose` (layered clips + look-at + 2-bone IK + foot planting).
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
    ROOT,
    SampleResult,
    SubsystemSpec,
    run_standalone_suite,
    safe_tempdir,
    sha256_json,
)


def _robot_model_spec() -> Dict[str, Any]:
    """Exact procedural character & 7-clip locomotion dataset from tests/plugins/model_locomotion.py."""
    sys.path.insert(0, str(ROOT / "tests/plugins"))
    from model_locomotion import robot  # noqa: E402

    return robot()


def _check_prereqs(ctx: BenchContext, cfg: EngineConfig) -> Tuple[bool, str]:
    avail = cfg.availability()
    if not avail["engine_ready"]:
        return False, f"engine binary missing: {avail['engine']}"
    return True, "native CLI models.prepare / models.match / models.pose ready"


def _run_sample(ctx: BenchContext, cfg: EngineConfig, sample_idx: int) -> SampleResult:
    data = _robot_model_spec()
    match_probes = 6 if ctx.quick else 16
    match_iters = 32 if ctx.quick else 64
    pose_probes = 4 if ctx.quick else 12

    with safe_tempdir(prefix=f"bench-anim-{cfg.label}-") as tmp:
        work = Path(tmp)
        client = EngineClient(cfg, work / "state")
        project = work / "project"
        client("project.create", path=str(project), id="bench_anim", template="blank", requestKey="new")
        opened = client("session.open", project=str(project), requestKey="open")
        client.session = opened["session"]

        # 1. Prepare humanoid rig + skinning + locomotion feature database
        prep, prep_meta = client.call_timed(
            "models.prepare", base=opened["revision"], requestKey="walker", **data
        )
        loco = prep["details"]["report"]["locomotion"]
        feature_bytes = int(loco["matchFeatureBytes"])

        # 2. Motion-matching search benchmark across walk->run, idle->start, run->stop, walk->turn
        by_kind: Dict[str, List[Dict[str, Any]]] = {}
        for row in loco["tracks"]:
            by_kind.setdefault(row["kind"], []).append(row)
        walk_track, run_track = sorted(by_kind["cycle"], key=lambda r: r["speed"])[:2]
        walk_clip, run_clip = walk_track["clip"], run_track["clip"]
        run_speed = float(run_track["speed"])

        match_micros: List[float] = []
        graph_micros: List[float] = []
        match_wall_ms: List[float] = []
        match_choices: List[Any] = []
        for i in range(match_probes):
            res, meta = client.call_timed(
                "models.match",
                id="walker",
                clip=walk_clip,
                seconds=round(0.089 * i, 6),
                iterations=match_iters,
                query={"velocity": [0, 0, run_speed], "facing": [0, 1]},
            )
            match_wall_ms.append(meta["wall_ms"])
            match_micros.append(float(res["match"]["micros"]))
            graph_micros.append(float(res["graph"]["micros"]))
            match_choices.append(
                {
                    "i": i,
                    "match_clip": res["match"]["clip"],
                    "match_frame": res["match"]["frame"],
                    "graph_clip": res["graph"]["clip"],
                    "graph_frame": res["graph"]["frame"],
                    "candidates": res["match"]["candidates"],
                }
            )

        # 3. Pose evaluation: layered clip + head look-at + 2-bone arm IK + locomotion foot planting
        pose_wall_ms: List[float] = []
        pose_summary: List[Any] = []
        for i in range(pose_probes):
            sec = round(0.12 + 0.07 * i, 4)
            res, meta = client.call_timed(
                "models.pose",
                id="walker",
                clip="idle",
                seconds=sec,
                limit=2,
                animation={
                    "locomotion": {"mode": "manual"},
                    "layers": [{"clip": "wave", "mask": "spine", "weight": 0.6}],
                    "look": [{"node": "head", "target": [0.15, 1.42, 1.0]}],
                    "ik": [
                        {
                            "root": "arm.R",
                            "joint": "elbow.R",
                            "end": "wrist.R",
                            "target": [-0.46, 1.19, 0.3],
                            "pole": [-0.65, 0.95, 0.0],
                        }
                    ],
                },
            )
            pose_wall_ms.append(meta["wall_ms"])
            s = res["summary"]
            pose_summary.append(
                {
                    "sec": sec,
                    "look": s["look"],
                    "layers": s["layers"],
                    "ik": s["ik"],
                    "unresolved": s["unresolvedTargets"],
                    "plants": s["locomotion"]["plants"],
                }
            )

        match_us_p50 = float(statistics.median(match_micros))
        graph_us_p50 = float(statistics.median(graph_micros))
        pose_ms_p50 = float(statistics.median(pose_wall_ms))
        return SampleResult(
            engine=cfg.label,
            sample_index=sample_idx,
            primary_value=pose_ms_p50,
            primary_unit="ms",
            metrics={
                "pose_cli_p50_ms": pose_ms_p50,
                "match_cli_p50_ms": float(statistics.median(match_wall_ms)),
                "match_internal_p50_us": match_us_p50,
                "graph_internal_p50_us": graph_us_p50,
                "prepare_cook_ms": float(prep_meta["wall_ms"]),
                "locomotion_samples": float(loco["samples"]),
            },
            digests={
                "locomotion_samples": str(loco["samples"]),
                "match_choices_sha256": sha256_json(match_choices),
                "pose_summary_sha256": sha256_json(pose_summary),
            },
            memory_bytes={
                "native_rss_max": client.max_rss_bytes,
                "match_feature_bytes": feature_bytes,
            },
            bytes_copied=feature_bytes,
            notes={"match_probes": match_probes, "match_iterations": match_iters, "pose_probes": pose_probes},
        )


BENCHMARK = SubsystemSpec(
    index=3,
    key="animation",
    name="Animation",
    primary_metric="pose_cli_p50_ms",
    primary_unit="ms",
    lower_is_better=True,
    surfaces=["Native CLI (models.prepare, models.match, models.pose)"],
    reuses=["tests/plugins/model_locomotion.py", "tests/plugins/visual_diagnostics.py"],
    description="Locomotion database bake, motion-matching nearest-pose search (µs), and layered IK + foot-planting pose solve.",
    check_prereqs=_check_prereqs,
    run_sample=_run_sample,
    root_cause_hint="Inspect motion-matching KD/linear scan SIMD/vectorization, quaternion blending, or two-bone IK solver",
)

if __name__ == "__main__":
    run_standalone_suite(BENCHMARK)
