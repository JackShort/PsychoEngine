#!/usr/bin/env python3
"""Differential functional parity & performance benchmark suite for 3 plugins:
  1. `cinema`  — Multi-shot cutscene timeline CLI (`sequence.validate`/`sample`)
                 + Wasm `Game` 360-frame `SequencePlayer` step/seek/scrub.
  2. `network` — Multi-seat lockstep + physics + lag-comp CLI (`network.*`),
                 Wasm `NetPredict`/`NetFrames`/`NetReplica` (`0xB1` binary delta),
                 and projected relevancy + LOS occlusion + seeded jitter channel.
  3. `pcg`     — Poisson-disk terrain scatter (`geometry.scatter`), multi-LOD
                 curve sweep (`geometry.sweep`), multi-stage PCG graph
                 (`geometry.pcg`), 2-storey interior (`geometry.interior`), and
                 polygon boolean/offset (`geometry.polygon`).

Runs ABBA-interleaved repeats against Rust (`origin/rust`) and Venom
(`origin/main`), records median latency, diff %, speedup (R/V), peak memory/RSS,
and exact deterministic digest parity, and emits canonical `report.json` +
`report.md` via `tests/bench/common.py`.

Example:
  python3 -B tests/bench/plugins/cinema_network_pcg.py \\
      --rust-home /tmp/pe-rust-bench --repeats 2 --out /tmp/bench-plugins-p4
"""
from __future__ import annotations

import argparse
import base64
import json
import math
import shutil
import struct
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from typing import Any, Dict, List, Optional, Tuple

BENCH_DIR = Path(__file__).resolve().parents[1]
REPO_ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(BENCH_DIR))

from common import (  # noqa: E402
    DEFAULT_RUST_HOME,
    ROOT,
    BenchContext,
    EngineClient,
    EngineConfig,
    SampleResult,
    SubsystemSpec,
    build_report,
    discover_node,
    execute_subsystem,
    make_default_engines,
    render_markdown,
    run_measured,
    safe_tempdir,
    sha256_json,
    write_reports,
)

# ---------------------------------------------------------------------------
# Canonical IEEE-754 float normalization helpers
# ---------------------------------------------------------------------------


def _f32_canonical(val: float) -> Any:
    """Round any finite float through IEEE-754 binary32 (normalizing ±1e-12 zero
    noise and -0.0 -> +0.0) so Rust `serde_json` f64-widened f32 formatting and
    Venom `fmt_f32_shortest` compare bit-identically when their underlying
    32-bit floats match."""
    f = float(val)
    if not math.isfinite(f):
        return str(f)
    if abs(f) < 1e-12:
        f = 0.0
    bits = struct.unpack("<I", struct.pack("<f", f))[0]
    if bits == 0x80000000:
        bits = 0
    return f"f32:{bits:08x}"


def _canon_f32(obj: Any) -> Any:
    """Recursively canonicalize floats to IEEE-754 binary32 hex bit patterns."""
    if isinstance(obj, bool) or obj is None or isinstance(obj, str):
        return obj
    if isinstance(obj, int):
        return obj
    if isinstance(obj, float):
        return _f32_canonical(obj)
    if isinstance(obj, list):
        return [_canon_f32(x) for x in obj]
    if isinstance(obj, dict):
        return {k: _canon_f32(obj[k]) for k in sorted(obj.keys())}
    return obj


def _canon_round(obj: Any, digits: int = 4) -> Any:
    """Recursively round floats to fixed decimal digits for coarse tolerance checks."""
    if isinstance(obj, bool) or obj is None or isinstance(obj, str) or isinstance(obj, int):
        return obj
    if isinstance(obj, float):
        r = round(obj, digits)
        return 0.0 if r == 0.0 else r
    if isinstance(obj, list):
        return [_canon_round(x, digits) for x in obj]
    if isinstance(obj, dict):
        return {k: _canon_round(obj[k], digits) for k in sorted(obj.keys())}
    return obj


# ---------------------------------------------------------------------------
# Prerequisite helpers
# ---------------------------------------------------------------------------


def _check_cli(ctx: BenchContext, cfg: EngineConfig) -> Tuple[bool, str]:
    avail = cfg.availability()
    if not avail["engine_ready"]:
        return False, f"engine binary missing: {avail['engine']}"
    return True, f"CLI ready ({cfg.engine})"


def _check_wasm_and_cli(ctx: BenchContext, cfg: EngineConfig) -> Tuple[bool, str]:
    avail = cfg.availability()
    if ctx.node_bin is None:
        return False, "Node.js binary not found"
    if not avail["client_ready"]:
        return False, f"Wasm client missing: {avail['client']}"
    if cfg.label == "rust" and not avail["engine_ready"]:
        return False, f"Rust engine needed to compile orders.psbc: {avail['engine']}"
    return True, f"Wasm client ready ({cfg.client})"


def _check_wasm_only(ctx: BenchContext, cfg: EngineConfig) -> Tuple[bool, str]:
    avail = cfg.availability()
    if ctx.node_bin is None:
        return False, "Node.js binary not found"
    if not avail["client_ready"]:
        return False, f"Wasm client missing: {avail['client']}"
    return True, f"Wasm client ready ({cfg.client})"


def _check_cli_and_wasm(ctx: BenchContext, cfg: EngineConfig) -> Tuple[bool, str]:
    avail = cfg.availability()
    if ctx.node_bin is None:
        return False, "Node.js binary not found"
    if not avail["engine_ready"]:
        return False, f"engine binary missing: {avail['engine']}"
    if not avail["client_ready"]:
        return False, f"Wasm client missing: {avail['client']}"
    return True, f"CLI + Wasm client ready ({cfg.engine})"


# ---------------------------------------------------------------------------
# Cached project/build helpers (one-time per engine in ctx.cache_dir; untimed)
# ---------------------------------------------------------------------------


def _ensure_rust_native_orders(ctx: BenchContext, cfg: EngineConfig) -> Optional[Path]:
    """Compile a minimal `orders.psbc` once for Rust Wasm `Game` (~650ms) via
    `budgets.target = 'native'` (avoids slow multi-minute web brotli bundling)."""
    if cfg.label != "rust":
        return None
    cache_path = ctx.cache_dir / "cinema_orders_rust" / "orders.psbc"
    if cache_path.is_file():
        return cache_path
    cache_path.parent.mkdir(parents=True, exist_ok=True)
    with safe_tempdir(prefix="bench-orders-rust-") as td:
        tmp = Path(td)
        proj = tmp / "proj"
        cli = EngineClient(cfg, tmp / "state")
        cli("project.create", path=str(proj), template="blank", requestKey="create")
        opened = cli("session.open", project=str(proj), requestKey="open")
        cli.session = opened["session"]
        patched = cli(
            "scene.patch",
            base=opened["revision"],
            requestKey="native",
            ops=[{"op": "game.set", "field": "budgets", "value": {"target": "native"}}],
        )
        job = cli("build.create", revision=patched["revision"], requestKey="build")
        end = cli("job.wait", job=job["id"], timeoutMs=180000)
        if end.get("state") != "succeeded":
            raise RuntimeError(f"Rust native orders.psbc build failed: {end}")
        bdir = proj / ".engine" / "builds" / end["build"]
        orders = next(bdir.rglob("orders.psbc"))
        shutil.copy2(orders, cache_path)
        cli("session.close", requestKey="close")
    return cache_path


def _ensure_sealed_network_project(ctx: BenchContext, cfg: EngineConfig) -> Tuple[Path, str]:
    """Create & seal a deterministic multi-actor/physics/wall network arena once per
    engine using `budgets.target = 'native'` so timed ABBA samples measure pure
    `network.*` execution rather than one-time `build.create` packaging."""
    base_dir = ctx.cache_dir / f"net_arena_{cfg.label}"
    meta_file = base_dir / "meta.json"
    proj_dir = base_dir / "proj"
    if meta_file.is_file() and proj_dir.is_dir():
        meta = json.loads(meta_file.read_text(encoding="utf-8"))
        return proj_dir, str(meta["build"])

    if base_dir.exists():
        shutil.rmtree(base_dir)
    base_dir.mkdir(parents=True, exist_ok=True)

    with safe_tempdir(prefix=f"bench-net-setup-{cfg.label}-") as td:
        cli = EngineClient(cfg, Path(td) / "state")
        cli("project.create", path=str(proj_dir), template="blank", requestKey="create")
        opened = cli("session.open", project=str(proj_dir), requestKey="open")
        cli.session = opened["session"]
        patched = cli(
            "scene.patch",
            base=opened["revision"],
            requestKey="arena",
            ops=[
                {"op": "game.set", "field": "budgets", "value": {"target": "native"}},
                {"op": "terrain.configure", "value": {"form": "flat", "elevation": 0, "water": "dry"}},
                {
                    "op": "create",
                    "id": "p0",
                    "at": [-8, 1, 0],
                    "components": {
                        "Visual": {"kind": "box", "size": [1, 2, 1], "color": "#22aa44"},
                        "Driver": {"visibility": "all"},
                    },
                },
                {
                    "op": "create",
                    "id": "p1",
                    "at": [8, 1, 0],
                    "components": {
                        "Visual": {"kind": "box", "size": [1, 2, 1], "color": "#4466ee"},
                        "Driver": {"visibility": "all"},
                    },
                },
                {
                    "op": "create",
                    "id": "p0Secret",
                    "at": [-8, 1, 0],
                    "components": {"Driver": {"visibility": "owner", "data": {"cards": "aces"}}},
                },
                {
                    "op": "create",
                    "id": "p1Secret",
                    "at": [8, 1, 0],
                    "components": {"Driver": {"visibility": "owner", "data": {"cards": "kings"}}},
                },
                {
                    "op": "create",
                    "id": "vault",
                    "at": [0, 1, 0],
                    "components": {"Driver": {"visibility": "serverOnly", "data": {"key": "s42"}}},
                },
                {
                    "op": "create",
                    "id": "farActor",
                    "at": [200, 1, 0],
                    "components": {"Driver": {"visibility": "all"}},
                },
                {
                    "op": "create",
                    "id": "wall",
                    "at": [0, 2, 0],
                    "components": {
                        "Visual": {"kind": "box", "size": [1, 6, 14], "color": "#888888"},
                        "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": [0.5, 3, 7]}},
                    },
                },
                {
                    "op": "create",
                    "id": "ball",
                    "at": [-4, 4, 2],
                    "components": {
                        "Visual": {"kind": "sphere", "size": [1, 1, 1], "color": "#ee4422"},
                        "Body": {
                            "kind": "dynamic",
                            "shape": {"type": "sphere", "radius": 0.5},
                            "mass": 1.0,
                        },
                    },
                },
            ],
        )
        job = cli("build.create", revision=patched["revision"], requestKey="build")
        end = cli("job.wait", job=job["id"], timeoutMs=180000)
        if end.get("state") != "succeeded":
            raise RuntimeError(f"[{cfg.label}] sealed network arena build failed: {end}")
        build_id = str(end["build"])
        cli("session.close", requestKey="close")
    meta_file.write_text(json.dumps({"build": build_id}, indent=2), encoding="utf-8")
    return proj_dir, build_id


# ===========================================================================
# WORKLOAD 1: `cinema` — CLI Multi-Shot Timeline Evaluation (300 frames)
# ===========================================================================


def _read_artifact_json(cli: EngineClient, art_id: str) -> Any:
    raw_chunks: List[bytes] = []
    offset = 0
    while True:
        page = cli("artifact.read", id=art_id, offset=offset, bytes=262144)
        enc = page.get("encoding")
        data = page.get("data")
        if enc == "base64" and isinstance(data, str):
            raw_chunks.append(base64.b64decode(data))
        elif isinstance(data, str):
            raw_chunks.append(data.encode("utf-8"))
        elif isinstance(data, (dict, list)):
            return data
        nxt = page.get("next")
        if nxt is None or int(nxt) <= offset:
            break
        offset = int(nxt)
    return json.loads(b"".join(raw_chunks).decode("utf-8")) if raw_chunks else {}


def _read_sequence_sample_rows(cli: EngineClient, res: Dict[str, Any]) -> List[Dict[str, Any]]:
    """Read all rows from `sequence.sample`, handling both Venom inline `rows` and
    Rust spilled single- or multi-page `artifact` pagination (`artifact.read`)."""
    if isinstance(res.get("rows"), list) and len(res["rows"]) > 0:
        return res["rows"]
    art_id = res.get("artifact")
    if isinstance(art_id, dict):
        art_id = art_id.get("id")
    if not art_id:
        return list(res.get("rows") or [])
    parsed = _read_artifact_json(cli, str(art_id))
    if isinstance(parsed, list):
        return parsed
    if isinstance(parsed, dict):
        if isinstance(parsed.get("rows"), list):
            return parsed["rows"]
        if isinstance(parsed.get("pages"), list):
            rows: List[Dict[str, Any]] = []
            for p in parsed["pages"]:
                if isinstance(p, dict) and isinstance(p.get("rows"), list):
                    rows.extend(p["rows"])
                elif isinstance(p, dict) and isinstance(p.get("artifact"), str):
                    sub = _read_artifact_json(cli, p["artifact"])
                    if isinstance(sub, dict) and isinstance(sub.get("rows"), list):
                        rows.extend(sub["rows"])
                    elif isinstance(sub, list):
                        rows.extend(sub)
            return rows
    return []


def _film_code(timeline: Dict[str, Any]) -> str:
    """Scene code with the two figures, the pillar and this film."""

    def raw(value: Any) -> str:
        return 'r##"' + json.dumps(value, separators=(",", ":")) + '"##'

    def rows(values: List[Dict[str, Any]]) -> str:
        return ", ".join(f"fields().with({raw(v)})" for v in values)

    shots = ",\n        ".join(
        f'shot("{s["id"]}", {float(s["range"][0])}, {float(s["range"][1])}, []).with({raw({k: v for k, v in s.items() if k not in ("id", "range")})})'
        for s in timeline["shots"]
    )
    fps = ", ".join(str(float(v)) for v in timeline["fps"])
    return f"""pub fn scene() needs {{ Scene }} {{
    terrain(land("flat", elevation: 0.0, water: "dry"))
    place("hero", shape(box([1.0, 2.0, 1.0]), color: "#2fa84f"), [0.0, 1.0, 0.0], with: [driver()])
    place("villain", shape(box([1.0, 2.0, 1.0]), color: "#aa3344"), [0.0, 1.0, -3.0], with: [driver()])
    place("pillar", shape(box([0.9, 3.0, 0.9]), color: "#cc8833"), [3.5, 1.5, -1.5])
    film("bench_film", [
        {shots}
    ], fps: [{fps}], sounds: [{rows(timeline["cues"])}], markers: [{rows(timeline["markers"])}], more: fields().text("title", "{timeline["title"]}"))
}}
"""


def _run_cinema_timeline_cli(ctx: BenchContext, cfg: EngineConfig, sample_idx: int) -> SampleResult:
    # 360 frames full (180 frames quick): wide + orbit (240f transport+damping) + chase (follow/lights/sightline)
    f_wide = 60
    f_orbit = 60 if ctx.quick else 240
    f_chase = 60
    total_frames = f_wide + f_orbit + f_chase
    t1 = f_wide
    t2 = f_wide + f_orbit
    t3 = total_frames

    timeline = {
        "version": 1,
        "fps": [24, 1],
        "title": "BenchCutscene",
        "shots": [
            {
                "id": "wide",
                "range": [0, t1],
                "startTick": 0,
                "speed": 1,
                "tracks": {
                    "eye": {
                        "interpolation": "cubic",
                        "keys": [
                            {"frame": 0, "value": [-6, 3.5, 11]},
                            {"frame": t1 // 2, "value": [0, 4.5, 9]},
                            {"frame": t1, "value": [6, 2.5, 10]},
                        ],
                        "additive": [
                            {
                                "weight": 1.0,
                                "interpolation": "cubic",
                                "keys": [
                                    {"frame": 0, "value": [0, 0, 0]},
                                    {"frame": t1 // 3, "value": [0.15, -0.08, 0.05]},
                                    {"frame": (2 * t1) // 3, "value": [-0.12, 0.09, -0.04]},
                                    {"frame": t1, "value": [0, 0, 0]},
                                ],
                            }
                        ],
                    },
                    "target": {
                        "interpolation": "linear",
                        "keys": [
                            {"frame": 0, "value": [-1, 1.2, 0]},
                            {"frame": t1, "value": [1, 1.4, 0]},
                        ],
                    },
                    "focalMm": {
                        "interpolation": "cubic",
                        "keys": [{"frame": 0, "value": 28}, {"frame": t1, "value": 50}],
                    },
                    "exposure": {
                        "interpolation": "linear",
                        "keys": [{"frame": 0, "value": 1.0}, {"frame": t1, "value": 1.35}],
                    },
                    "fog": {
                        "interpolation": "linear",
                        "keys": [{"frame": 0, "value": 0.2}, {"frame": t1, "value": 0.6}],
                    },
                },
                "actors": {
                    "hero": {
                        "tracks": {
                            "translation": {
                                "interpolation": "linear",
                                "keys": [
                                    {"frame": 0, "value": [-3, 1, 0]},
                                    {"frame": t1, "value": [2, 1, 0.5]},
                                ],
                            }
                        }
                    }
                },
            },
            {
                "id": "orbit",
                "range": [t1, t2],
                "startTick": 240,
                "speed": 0.5,
                "stabilization": {"version": 1, "mode": "transport"},
                "framing": {
                    "subjects": ["hero", "villain"],
                    "safe": [0.12, 0.12, 0.88, 0.88],
                    "dampingFrames": 4,
                },
                "tracks": {
                    "eye": {
                        "interpolation": "cubic",
                        "keys": [
                            {"frame": t1, "value": [0, 9.5, 3.5]},
                            {"frame": t1 + f_orbit // 2, "value": [0.5, 9.0, -3.5]},
                            {"frame": t2, "value": [5, 4.5, -7]},
                        ],
                    },
                    "target": {
                        "interpolation": "linear",
                        "keys": [
                            {"frame": t1, "value": [2, 1.2, 0]},
                            {"frame": t2, "value": [-1.5, 1.6, -1.5]},
                        ],
                    },
                    "roll": {
                        "interpolation": "linear",
                        "keys": [{"frame": t1, "value": 0.0}, {"frame": t2, "value": 0.15}],
                    },
                    "aperture": 2.0,
                    "focusMeters": {
                        "interpolation": "linear",
                        "keys": [{"frame": t1, "value": 5.0}, {"frame": t2, "value": 11.0}],
                    },
                },
            },
            {
                "id": "chase",
                "range": [t2, t3],
                "startTick": 480,
                "speed": 1,
                "follow": "hero",
                "lookAt": "villain",
                "focusOn": "hero",
                "framing": {"subjects": ["hero", "villain"], "safe": [0.1, 0.1, 0.9, 0.9]},
                "tracks": {
                    "eye": [0, 1.0, 5.5],
                    "focalMm": 55,
                    "aperture": 2.2,
                },
                "lights": {
                    "key": {
                        "color": "#ffaa66",
                        "follow": "hero",
                        "tracks": {
                            "position": [2.0, 3.5, 2.0],
                            "lumens": {
                                "interpolation": "linear",
                                "keys": [{"frame": t2, "value": 450}, {"frame": t3, "value": 900}],
                            },
                            "radius": 12.0,
                        },
                    }
                },
                "actors": {
                    "hero": {
                        "tracks": {
                            "translation": {
                                "interpolation": "linear",
                                "keys": [
                                    {"frame": t2, "value": [-2.0, 1.0, 2.0]},
                                    {"frame": t2 + f_chase // 2, "value": [0.0, 1.0, 2.0]},
                                    {"frame": t3, "value": [2.0, 1.0, 2.0]},
                                ],
                            }
                        }
                    }
                },
            },
        ],
        "cues": [{"frame": f, "cue": f"beat_{i}"} for i, f in enumerate(range(0, total_frames, 15))],
        "markers": [{"frame": f, "label": f"m_{i}"} for i, f in enumerate(range(0, total_frames, 30))],
    }

    with safe_tempdir(prefix=f"bench-cin-cli-{cfg.label}-") as td:
        tmp = Path(td)
        proj = tmp / "proj"
        cli = EngineClient(cfg, tmp / "state")
        cli("project.create", path=str(proj), template="blank", requestKey="create")
        opened = cli("session.open", project=str(proj), requestKey="open")
        cli.session = opened["session"]
        if cfg.is_rust:
            patched = cli(
                "scene.patch",
                base=opened["revision"],
                requestKey="scene",
                ops=[
                    {"op": "terrain.configure", "value": {"form": "flat", "elevation": 0, "water": "dry"}},
                    {
                        "op": "create",
                        "id": "hero",
                        "at": [0, 1, 0],
                        "components": {
                            "Visual": {"kind": "box", "size": [1.0, 2.0, 1.0], "color": "#2fa84f"},
                            "Driver": {},
                        },
                    },
                    {
                        "op": "create",
                        "id": "villain",
                        "at": [0, 1, -3],
                        "components": {
                            "Visual": {"kind": "box", "size": [1.0, 2.0, 1.0], "color": "#aa3344"},
                            "Driver": {},
                        },
                    },
                    {
                        "op": "create",
                        "id": "pillar",
                        "at": [3.5, 1.5, -1.5],
                        "components": {
                            "Visual": {"kind": "box", "size": [0.9, 3.0, 0.9], "color": "#cc8833"},
                        },
                    },
                ],
            )
            created = cli(
                "sequence.create",
                base=patched["revision"],
                requestKey="seq_create",
                sequence="bench_film",
                timeline=timeline,
            )
        else:
            cli("scene.build", base=opened["revision"], requestKey="code", source=_film_code(timeline))

        # Timed phase: validate + sample full 300-frame timeline + per-shot orbit timing
        val_res, val_meta = cli.call_timed(
            "sequence.validate",
            sequence="bench_film",
            width=1920,
            height=1080,
        )
        orbit_res, orbit_meta = cli.call_timed(
            "sequence.sample",
            sequence="bench_film",
            shot="orbit",
            stride=1,
            width=1920,
            height=1080,
        )
        all_res, all_meta = cli.call_timed(
            "sequence.sample",
            sequence="bench_film",
            stride=1,
            width=1920,
            height=1080,
            measures=["trajectory", "screenBounds", "composition", "depthOfField", "clearance", "obstruction", "focus"],
        )
        rows = _read_sequence_sample_rows(cli, all_res)
        cli("session.close", requestKey="close")

        # Extract core spline/camera/actor/cues/markers/DOF projection vs lights & clearance
        core_rows = []
        lights_and_clearance = []
        for row in rows:
            views = row.get("views") or [row]
            v0 = views[0] if views else {}
            cam = v0.get("camera") or {}
            subs = v0.get("subjects") or []
            core_rows.append(
                {
                    "frame": row.get("frame"),
                    "shot": v0.get("shot"),
                    "camera": {
                        k: cam.get(k)
                        for k in ("eye", "target", "up", "fov", "focalMm", "roll", "aperture", "focusMeters", "exposure", "actors")
                        if k in cam
                    },
                    "subject_dofs": [
                        {
                            "id": s.get("id"),
                            "dof": {
                                k: (s.get("depthOfField") or {}).get(k)
                                for k in ("nearMeters", "farMeters", "diameterPx")
                                if isinstance(s.get("depthOfField"), dict) and k in s["depthOfField"]
                            },
                        }
                        for s in subs
                        if isinstance(s, dict)
                    ],
                }
            )
            cl = v0.get("clearance") or {}
            lights_and_clearance.append(
                {
                    "frame": row.get("frame"),
                    "filmLights": cam.get("filmLights") or cam.get("lights"),
                    "movingBounds": cl.get("movingBounds"),
                    "sightLines": [
                        (s.get("id"), (s.get("sightLine") or {}).get("status"), (s.get("sightLine") or {}).get("blocker"))
                        for s in subs
                        if isinstance(s, dict)
                    ],
                }
            )

        validate_ms = float(val_meta["wall_ms"])
        orbit_ms = float(orbit_meta["wall_ms"])
        sample_all_ms = float(all_meta["wall_ms"])
        total_ms = validate_ms + sample_all_ms

        return SampleResult(
            engine=cfg.label,
            sample_index=sample_idx,
            primary_value=total_ms,
            primary_unit="ms",
            metrics={
                "validate_plus_sample_ms": total_ms,
                "validate_ms": validate_ms,
                "sample_all_ms": sample_all_ms,
                "sample_orbit_transport_ms": orbit_ms,
                "frame_count": float(len(rows)),
            },
            digests={
                "core_camera_actor_dof_f32": sha256_json(_canon_f32(core_rows)),
                "lights_and_clearance_occlusion": sha256_json(_canon_f32(lights_and_clearance)),
            },
            engine_specific_digests={
                "validate_ok": str(bool(val_res.get("valid", val_res.get("ok", True)))),
                "has_artifact_spill": str(bool(all_res.get("artifact"))),
            },
            memory_bytes={"native_rss_max": int(cli.max_rss_bytes)},
            notes={"frames": total_frames, "rows_read": len(rows)},
        )


# ===========================================================================
# WORKLOAD 2: `cinema` — Wasm `Game` 360-Frame SequencePlayer Step/Seek/Scrub
# ===========================================================================

_WASM_CINEMA_MJS = r"""
import { createHash } from 'node:crypto'
import { existsSync, readFileSync } from 'node:fs'
import { performance } from 'node:perf_hooks'
import { pathToFileURL } from 'node:url'

const [clientDir, ordersPath, quickFlag] = process.argv.slice(2)
const quick = quickFlag === '1'
const framesPerShot = quick ? 60 : 120
const f1 = framesPerShot
const f2 = framesPerShot * 2
const f3 = framesPerShot * 3

const player = await import(pathToFileURL(clientDir + '/player.js').href)
const wasmBytes = readFileSync(clientDir + '/player_bg.wasm')
const initRes = player.initSync({ module: new WebAssembly.Module(wasmBytes) })
const exportsObj = initRes?.exports ?? initRes
const memBytes = () => exportsObj?.memory?.buffer?.byteLength ?? 0

const orders = ordersPath && existsSync(ordersPath) ? new Uint8Array(readFileSync(ordersPath)) : new Uint8Array()

const project = {
  scripts: { game: '' },
  assets: {},
  game: {
    schema: 1,
    id: 'bench_cin_wasm',
    name: 'Bench Cinema Wasm',
    scene: 'main',
    rules: 'game',
    seed: 1,
    tickLimit: 2400,
    environment: { waterY: -10 },
    terrain: { form: 'flat', elevation: 0, water: 'dry' },
    play: {
      state: {},
      sdk: { version: 1 },
      controls: { move: true, actions: [] },
      triggers: { cue_t: { writers: ['sequence'] } },
    },
  },
  scene: {
    schema: 1,
    scene: 'main',
    entities: [
      {
        id: 'camera',
        name: 'Camera',
        tags: [],
        components: {
          Transform: { translation: [0, 8, 16], rotation: [0, 0, 0, 1], scale: [1, 1, 1] },
          Camera: { target: [0, 1, 0], fov: 50 },
        },
      },
      {
        id: 'hero',
        name: 'Hero',
        tags: [],
        components: {
          Transform: { translation: [0, 1, 0], rotation: [0, 0, 0, 1], scale: [1, 1, 1] },
          Visual: { kind: 'box', size: [1, 2, 1], color: '#2fa84f' },
          Driver: {},
        },
      },
      {
        id: 'pillar',
        name: 'Pillar',
        tags: [],
        components: {
          Transform: { translation: [2, 1.5, -1], rotation: [0, 0, 0, 1], scale: [1, 1, 1] },
          Visual: { kind: 'box', size: [0.8, 3, 0.8], color: '#cc6622' },
        },
      },
    ],
  },
}

const seq = {
  version: 1,
  fps: [24, 1],
  title: 'WasmSeqBench',
  shots: [
    {
      id: 's1',
      range: [0, f1],
      startTick: 0,
      speed: 1,
      tracks: {
        eye: {
          interpolation: 'cubic',
          keys: [
            { frame: 0, value: [-5, 3, 10] },
            { frame: f1 / 2, value: [0, 4, 8] },
            { frame: f1, value: [5, 2, 10] },
          ],
        },
        target: {
          interpolation: 'linear',
          keys: [
            { frame: 0, value: [-1, 1, 0] },
            { frame: f1, value: [1, 1.5, 0] },
          ],
        },
        focalMm: {
          interpolation: 'cubic',
          keys: [{ frame: 0, value: 28 }, { frame: f1, value: 55 }],
        },
        exposure: {
          interpolation: 'linear',
          keys: [{ frame: 0, value: 1.0 }, { frame: f1, value: 1.4 }],
        },
      },
      actors: {
        hero: {
          tracks: {
            translation: {
              interpolation: 'linear',
              keys: [{ frame: 0, value: [-3, 1, 0] }, { frame: f1, value: [3, 1, 0] }],
            },
          },
        },
      },
    },
    {
      id: 's2',
      range: [f1, f2],
      startTick: 300,
      speed: 0.5,
      camera: 'camera',
      stabilization: { version: 1, mode: 'transport' },
      tracks: {
        eye: {
          interpolation: 'cubic',
          keys: [
            { frame: f1, value: [0, 9, 3] },
            { frame: f1 + framesPerShot / 2, value: [0, 9, -3] },
            { frame: f2, value: [4, 4, -6] },
          ],
        },
        target: {
          interpolation: 'linear',
          keys: [{ frame: f1, value: [3, 1, 0] }, { frame: f2, value: [-2, 2, -2] }],
        },
        roll: {
          interpolation: 'linear',
          keys: [{ frame: f1, value: 0 }, { frame: f2, value: 0.12 }],
        },
        focusMeters: {
          interpolation: 'linear',
          keys: [{ frame: f1, value: 5 }, { frame: f2, value: 12 }],
        },
      },
    },
    {
      id: 's3',
      range: [f2, f3],
      startTick: 450,
      speed: 1,
      follow: 'hero',
      lookAt: 'hero',
      tracks: {
        eye: [0, 0.8, 4.5],
        focalMm: 60,
        aperture: 1.8,
        'gain.music': {
          interpolation: 'linear',
          keys: [{ frame: f2, value: 1.0 }, { frame: f3, value: 0.2 }],
        },
      },
      actors: {
        hero: {
          tracks: {
            translation: {
              interpolation: 'cubic',
              keys: [
                { frame: f2, value: [-2, 1, -1.5] },
                { frame: f3, value: [4, 1, 2] },
              ],
            },
          },
        },
      },
    },
  ],
  cues: Array.from({ length: Math.floor(f3 / 15) }, (_, i) => ({ frame: i * 15, cue: 'beat_' + i })),
  markers: Array.from({ length: Math.floor(f3 / 30) }, (_, i) => ({ frame: i * 30, label: 'm_' + i })),
  triggers: Array.from({ length: Math.floor(f3 / 30) }, (_, i) => ({ frame: i * 30 + 5, name: 'cue_t', detail: { idx: i } })),
  subtitles: [
    { range: [0, f1], text: { en: 'Act 1' } },
    { range: [f1, f3], text: { en: 'Act 2' } },
  ],
}

const f32Buf = new ArrayBuffer(4)
const f32View = new Float32Array(f32Buf)
const u32View = new Uint32Array(f32Buf)
function f32Hex(v) {
  f32View[0] = v
  let bits = u32View[0]
  if (bits === 0x80000000) bits = 0
  return 'f32:' + bits.toString(16).padStart(8, '0')
}
function canonF32(v) {
  if (v === null || typeof v === 'boolean' || typeof v === 'string') return v
  if (typeof v === 'number') return Number.isInteger(v) ? v : f32Hex(v)
  if (Array.isArray(v)) return v.map(canonF32)
  const out = {}
  for (const k of Object.keys(v).sort()) out[k] = canonF32(v[k])
  return out
}
const sha = obj => createHash('sha256').update(JSON.stringify(obj)).digest('hex')

const memInit = memBytes()
const t0 = performance.now()
const g = new player.Game(JSON.stringify(project), orders)
g.load_sequence(JSON.stringify(seq))
g.sequence_play()

const s1s2Samples = []
const s3Samples = []
const probeSet = new Set([0, Math.floor(f1 / 2), f1 - 2, f1, f1 + Math.floor(framesPerShot / 2), f2 - 2, f2, f2 + Math.floor(framesPerShot / 2), f3 - 1])
let bytesOut = 0
for (let i = 0; i < f3; i++) {
  const s = g.sequence_step(1 / 24)
  bytesOut += s.length
  if (probeSet.has(i)) {
    const parsed = JSON.parse(s)
    if (parsed.shot !== 's3') s1s2Samples.push(parsed)
    else s3Samples.push(parsed)
  }
}
const tStepEnd = performance.now()

const seek1 = JSON.parse(g.sequence_seek_frame(f1 * 0.625))
const seek2 = JSON.parse(g.sequence_seek_frame(f1 + framesPerShot * 0.625))
g.sequence_set_speed(-1)
let revLast = null
for (let i = 0; i < 24; i++) {
  const rs = g.sequence_step(1 / 24)
  bytesOut += rs.length
  if (i === 23) revLast = JSON.parse(rs)
}
const status = JSON.parse(g.sequence_status())
const totalMs = performance.now() - t0
const stepMs = tStepEnd - t0
const seekMs = totalMs - stepMs
const memFinal = memBytes()
g.free()

console.log(JSON.stringify({
  totalMs,
  stepMs,
  seekMs,
  frames: f3,
  bytesOut,
  memoryBytes: { wasm_initial: memInit, wasm_final: memFinal },
  digests: {
    s1_s2_spline_transport_seek_f32: sha(canonF32({ s1s2Samples, seek1, seek2, revLast, subtitle: status.subtitle })),
    s3_follow_actors_f32: sha(canonF32(s3Samples)),
  },
}))
"""


def _run_cinema_player_wasm(ctx: BenchContext, cfg: EngineConfig, sample_idx: int) -> SampleResult:
    orders_path = _ensure_rust_native_orders(ctx, cfg)
    with safe_tempdir(prefix=f"bench-cin-wasm-{cfg.label}-") as td:
        script = Path(td) / "cinema_wasm.mjs"
        script.write_text(_WASM_CINEMA_MJS, encoding="utf-8")
        payload, proc = ctx.run_node(
            script,
            [cfg.client, str(orders_path) if orders_path else "", "1" if ctx.quick else "0"],
            timeout=120,
        )
    return SampleResult(
        engine=cfg.label,
        sample_index=sample_idx,
        primary_value=float(payload["totalMs"]),
        primary_unit="ms",
        metrics={
            "wasm_seq_total_ms": float(payload["totalMs"]),
            "wasm_seq_step_ms": float(payload["stepMs"]),
            "wasm_seq_seek_scrub_ms": float(payload["seekMs"]),
            "frames": float(payload["frames"]),
        },
        digests=dict(payload["digests"]),
        memory_bytes={
            "wasm_initial": int(payload["memoryBytes"]["wasm_initial"]),
            "wasm_final": int(payload["memoryBytes"]["wasm_final"]),
            "node_rss_max": int(proc["max_rss_bytes"]),
        },
        bytes_copied=int(payload["bytesOut"]),
    )


# ===========================================================================
# WORKLOAD 3: `network` — CLI Multi-Seat Lockstep + Physics + Lag-Comp Rewind
# ===========================================================================


def _run_network_lockstep_cli(ctx: BenchContext, cfg: EngineConfig, sample_idx: int) -> SampleResult:
    sealed_proj, build_id = _ensure_sealed_network_project(ctx, cfg)
    batches = 3 if ctx.quick else 6
    ticks_per_batch = 40
    total_ticks = batches * ticks_per_batch

    with safe_tempdir(prefix=f"bench-net-lock-{cfg.label}-") as td:
        tmp = Path(td)
        proj = tmp / "proj"
        shutil.copytree(sealed_proj, proj)
        cli = EngineClient(cfg, tmp / "state")
        opened_sess = cli("session.open", project=str(proj), requestKey=f"open_lock_{sample_idx}")
        cli.session = opened_sess["session"]

        t0 = time.perf_counter()
        opened = cli(
            "network.open",
            requestKey="no1",
            build=build_id,
            mode="lockstep",
            seed=42,
            seats=[
                {"axes": ["moveX", "moveY"], "entities": ["p0"]},
                {"axes": ["moveX", "moveY"], "entities": ["p1"]},
            ],
            compactInputs=True,
            snapshotTicks=10,
            maxPrediction=8,
            lagTicks=64,
            link={"latency": 2, "jitter": 0, "loss": 0.0, "seed": 77},
            retainRecording=True,
        )
        net = opened["network"]
        hs = opened["handshake"]
        cli("network.join", network=net, client="c0", seat=0, handshake=hs, requestKey="j0")
        cli("network.join", network=net, client="c1", seat=1, handshake=hs, requestKey="j1")

        adv_ms_total = 0.0
        for step in range(batches):
            tk = step * ticks_per_batch + 1
            cli(
                "network.input",
                network=net,
                client="c0",
                tick=tk,
                sequence=step + 1,
                input={"moveX": round(0.75 * ((-1) ** step), 3), "moveY": -0.25},
                requestKey=f"i0_{step}",
            )
            cli(
                "network.input",
                network=net,
                client="c1",
                tick=tk,
                sequence=step + 1,
                input={"moveX": -0.5, "moveY": round(0.5 * ((-1) ** step), 3)},
                requestKey=f"i1_{step}",
            )
            _, adv_meta = cli.call_timed(
                "network.advance",
                network=net,
                ticks=ticks_per_batch,
                requestKey=f"a_{step}",
            )
            adv_ms_total += float(adv_meta["wall_ms"])

        actors_res = cli("network.actors", network=net)
        qry_res, qry_meta = cli.call_timed(
            "network.query",
            network=net,
            tick=total_ticks - 20,
            query={"type": "ray", "origin": [-8, 1.5, 0], "direction": [1, 0, 0], "distance": 20.0},
        )
        rec_res = cli("network.recording", network=net)
        cli("network.close", network=net, requestKey="cl1")
        total_ms = (time.perf_counter() - t0) * 1000.0
        cli("session.close", requestKey=f"close_lock_{sample_idx}")

        rows = actors_res.get("rows") or actors_res.get("actors") or []
        actors_norm = sorted(
            [
                {
                    "id": a.get("id") or a.get("entity"),
                    "at": a.get("at") or a.get("translation"),
                }
                for a in rows
            ],
            key=lambda x: str(x["id"]),
        )
        qry_norm = {
            "sampleTick": qry_res.get("sampleTick"),
            "ageTicks": qry_res.get("ageTicks"),
            "hits": qry_res.get("hits"),
        }
        rec_inputs = (rec_res.get("recording") or {}).get("inputs") or []

        return SampleResult(
            engine=cfg.label,
            sample_index=sample_idx,
            primary_value=total_ms,
            primary_unit="ms",
            metrics={
                "lockstep_total_ms": total_ms,
                "advance_ms": adv_ms_total,
                "lag_query_ms": float(qry_meta["wall_ms"]),
                "ticks": float(total_ticks),
                "us_per_tick": (adv_ms_total * 1000.0) / float(total_ticks),
            },
            digests={
                "actors_pose_f32": sha256_json(_canon_f32(actors_norm)),
                "lag_comp_ray_query_f32": sha256_json(_canon_f32(qry_norm)),
                "recording_inputs": sha256_json(_canon_f32(rec_inputs)),
            },
            memory_bytes={"native_rss_max": int(cli.max_rss_bytes)},
            notes={"ticks": total_ticks, "recorded_inputs": len(rec_inputs)},
        )


# ===========================================================================
# WORKLOAD 4: `network` — Wasm NetPredict + NetFrames + NetReplica (0xB1)
# ===========================================================================

_WASM_NET_MJS = r"""
import { createHash } from 'node:crypto'
import { readFileSync } from 'node:fs'
import { performance } from 'node:perf_hooks'
import { pathToFileURL } from 'node:url'

const [clientDir, quickFlag] = process.argv.slice(2)
const quick = quickFlag === '1'
const predictTicks = quick ? 120 : 300
const reconcileEvery = 6
const frameCount = quick ? 20 : 60
const replicaFrames = quick ? 60 : 200
const replicaEnts = quick ? 32 : 64

const player = await import(pathToFileURL(clientDir + '/player.js').href)
const wasmBytes = readFileSync(clientDir + '/player_bg.wasm')
const initRes = player.initSync({ module: new WebAssembly.Module(wasmBytes) })
const exportsObj = initRes?.exports ?? initRes
const memBytes = () => exportsObj?.memory?.buffer?.byteLength ?? 0

const f32Buf = new ArrayBuffer(4)
const f32View = new Float32Array(f32Buf)
const u32View = new Uint32Array(f32Buf)
function f32Hex(v) {
  f32View[0] = v
  let bits = u32View[0]
  if (bits === 0x80000000) bits = 0
  return 'f32:' + bits.toString(16).padStart(8, '0')
}
function canonF32(v) {
  if (v === null || typeof v === 'boolean' || typeof v === 'string') return v
  if (typeof v === 'number') return Number.isInteger(v) ? v : f32Hex(v)
  if (Array.isArray(v)) return v.map(canonF32)
  const out = {}
  for (const k of Object.keys(v).sort()) out[k] = canonF32(v[k])
  return out
}
const sha = obj => createHash('sha256').update(JSON.stringify(obj)).digest('hex')

const memInit = memBytes()
let totalBytesCopied = 0

// 1. NetPredict: 300 ticks + periodic server reconciliation + rollback/replay + smoothing
const tPred0 = performance.now()
const pred = new player.NetPredict(JSON.stringify({ speed: 6.0, hasCollider: false, custom: false }))
pred.command('reset', JSON.stringify({ pose: { at: [0, 0, 0], velocity: [0, 0, 0] }, ack: 0, preserve: false }))
const reconSummaries = []
let sx = 0, sz = 0
for (let t = 1; t <= predictTicks; t++) {
  const mx = Math.sin(t * 0.13)
  const mz = Math.cos(t * 0.09)
  const outP = pred.command('predict', JSON.stringify({ seq: t, tick: t, input: { moveX: mx, moveY: mz }, dt: 1 / 60 }))
  totalBytesCopied += outP.length
  sx += mx * 0.1
  sz += mz * 0.1
  if (t % reconcileEvery === 0) {
    const authAck = t - 2
    const drift = (t % 24 === 0) ? 0.35 : 0.01
    const r = pred.command('reconcile', JSON.stringify({
      pose: { at: [sx + drift, 0, sz - drift * 0.5], velocity: [mx * 2, 0, mz * 2] },
      ack: authAck,
      force: false,
    }))
    totalBytesCopied += r.length
    reconSummaries.push(JSON.parse(r))
  }
  pred.command('smooth', JSON.stringify({ dt: 1 / 60 }))
}
const predFinal = JSON.parse(pred.command('visual', 'null'))
const predTelemetry = JSON.parse(pred.command('telemetry', 'null'))
const predMs = performance.now() - tPred0
if (typeof pred.free === 'function') pred.free()

// 2. NetFrames: 60 x 8 KiB datagram split + deterministic out-of-order reassembly
const payloads = []
for (let i = 0; i < frameCount; i++) {
  const buf = new Uint8Array(8192)
  for (let j = 0; j < buf.length; j++) buf[j] = (i * 31 + j * 17 + 7) & 0xff
  payloads.push(buf)
}
const tFrm0 = performance.now()
const frames = new player.NetFrames()
const frameHash = createHash('sha256')
let shardCount = 0
for (let i = 0; i < payloads.length; i++) {
  const count = frames.split(i + 1, payloads[i])
  if (!count || count <= 0) throw new Error(`NetFrames.split returned ${count}`)
  shardCount += count
  const shards = []
  for (let k = 0; k < count; k++) shards.push(frames.part(k))
  // Feed shards in deterministic reversed order to stress reassembly buffer
  let outBytes = null
  for (let k = shards.length - 1; k >= 0; k--) {
    const pkt = shards[k]
    totalBytesCopied += pkt.byteLength
    const done = frames.accept(pkt)
    if (done && done.byteLength > 0) outBytes = done
  }
  if (!outBytes || outBytes.byteLength !== payloads[i].byteLength) {
    throw new Error(`NetFrames reassembly mismatch on frame ${i}`)
  }
  frameHash.update(outBytes)
}
const framesMs = performance.now() - tFrm0
if (typeof frames.free === 'function') frames.free()

// 3. NetReplica: 200 frames x 64 entities 0xB1 binary delta decode
function writeUvarint(out, v) {
  let n = v >>> 0
  while (n >= 0x80) { out.push((n & 0x7f) | 0x80); n >>>= 7 }
  out.push(n)
}
function writeIvarint(out, v) {
  const s = v | 0
  writeUvarint(out, ((s << 1) ^ (s >> 31)) >>> 0)
}
function writeStr(out, str) {
  const b = new TextEncoder().encode(str)
  writeUvarint(out, b.length)
  for (const x of b) out.push(x)
}
function makeB1(tick, baseline, nEnts) {
  const out = [0xb1, 1, (baseline ? 1 : 0) | (1 << 6) | (1 << 7)]
  writeUvarint(out, tick > 0 ? tick - 1 : 0)
  writeUvarint(out, tick)
  writeUvarint(out, tick)
  writeUvarint(out, tick)
  writeUvarint(out, tick + 1)
  out.push(0)
  writeUvarint(out, 1)
  out.push(0)
  if (baseline) {
    writeUvarint(out, nEnts)
    for (let i = 1; i <= nEnts; i++) { writeUvarint(out, i); writeStr(out, 'actor_' + i) }
  } else {
    writeUvarint(out, 0)
  }
  writeUvarint(out, nEnts)
  for (let i = 1; i <= nEnts; i++) {
    writeUvarint(out, i)
    writeUvarint(out, baseline ? 1 : (1 | 256))
    if (baseline) {
      writeIvarint(out, i * 1000)
      writeIvarint(out, 0)
      writeIvarint(out, -i * 500)
    } else {
      writeIvarint(out, 15 + (i % 7))
      writeIvarint(out, 0)
      writeIvarint(out, -5)
    }
  }
  writeUvarint(out, 0)
  writeUvarint(out, tick)
  writeUvarint(out, tick)
  return new Uint8Array(out)
}
const b1Packets = []
for (let t = 1; t <= replicaFrames; t++) b1Packets.push(makeB1(t, t === 1, replicaEnts))

const tRep0 = performance.now()
const rep = new player.NetReplica('[]', '[]')
let lastDecodedStr = ''
for (const pkt of b1Packets) {
  totalBytesCopied += pkt.byteLength
  lastDecodedStr = rep.decode(pkt)
  totalBytesCopied += lastDecodedStr.length
}
const replicaMs = performance.now() - tRep0
rep.free()

const lastDecoded = JSON.parse(lastDecodedStr)
const changedWireOrder = (lastDecoded.changed || []).map(pair => pair[0])
const changedByNumericId = [...(lastDecoded.changed || [])].sort((a, b) => a[0] - b[0])
const memFinal = memBytes()

console.log(JSON.stringify({
  totalMs: predMs + framesMs + replicaMs,
  predMs,
  framesMs,
  replicaMs,
  shardCount,
  bytesCopied: totalBytesCopied,
  memoryBytes: { wasm_initial: memInit, wasm_final: memFinal },
  digests: {
    predict_reconcile_f32: sha(canonF32({ reconSummaries, predFinal, predTelemetry })),
    frames_reassembly_sha256: frameHash.digest('hex'),
    replica_entities_canonical_f32: sha(canonF32({ frame: lastDecoded.frame, changed: changedByNumericId, removed: lastDecoded.removed })),
    replica_changed_wire_order: sha(changedWireOrder),
  },
}))
"""


def _run_network_wasm_codec_predict(ctx: BenchContext, cfg: EngineConfig, sample_idx: int) -> SampleResult:
    with safe_tempdir(prefix=f"bench-net-wasm-{cfg.label}-") as td:
        script = Path(td) / "net_wasm.mjs"
        script.write_text(_WASM_NET_MJS, encoding="utf-8")
        payload, proc = ctx.run_node(script, [cfg.client, "1" if ctx.quick else "0"], timeout=120)
    return SampleResult(
        engine=cfg.label,
        sample_index=sample_idx,
        primary_value=float(payload["totalMs"]),
        primary_unit="ms",
        metrics={
            "wasm_net_total_ms": float(payload["totalMs"]),
            "wasm_predict_ms": float(payload["predMs"]),
            "wasm_frames_ms": float(payload["framesMs"]),
            "wasm_replica_b1_ms": float(payload["replicaMs"]),
            "shards": float(payload["shardCount"]),
        },
        digests=dict(payload["digests"]),
        memory_bytes={
            "wasm_initial": int(payload["memoryBytes"]["wasm_initial"]),
            "wasm_final": int(payload["memoryBytes"]["wasm_final"]),
            "node_rss_max": int(proc["max_rss_bytes"]),
        },
        bytes_copied=int(payload["bytesCopied"]),
    )


# ===========================================================================
# WORKLOAD 5: `network` — Projected Relevancy, Redaction, LOS Occlusion & Jitter
# ===========================================================================

_WS_SYNC_MJS = r"""
import fs from 'node:fs'
import { pathToFileURL } from 'node:url'

const [root, clientDir, wsUrl, invite, hsJson] = process.argv.slice(2)
const player = await import(pathToFileURL(clientDir + '/player.js').href)
const mod = new WebAssembly.Module(fs.readFileSync(clientDir + '/player_bg.wasm'))
player.initSync({ module: mod })
const netMod = await import(pathToFileURL(root + '/web/network.mjs').href)
netMod.connectNetwork(player, mod)
if (!globalThis.location) globalThis.location = { href: 'http://127.0.0.1/' }

const ws = new netMod.WebSocketTransport(invite, { url: wsUrl })
try {
  const sync = await ws.exchange({ op: 'sync', handshake: JSON.parse(hsJson) })
  const entities = (sync.entities || []).map(e => e.id).sort()
  console.log(JSON.stringify({ entities }))
} finally {
  ws.close()
}
"""


def _run_network_projected_occlusion_cli(ctx: BenchContext, cfg: EngineConfig, sample_idx: int) -> SampleResult:
    sealed_proj, build_id = _ensure_sealed_network_project(ctx, cfg)
    with safe_tempdir(prefix=f"bench-net-proj-{cfg.label}-") as td:
        tmp = Path(td)
        proj = tmp / "proj"
        shutil.copytree(sealed_proj, proj)
        ws_script = tmp / "ws_sync.mjs"
        ws_script.write_text(_WS_SYNC_MJS, encoding="utf-8")

        cli = EngineClient(cfg, tmp / "state")
        opened_sess = cli("session.open", project=str(proj), requestKey=f"open_proj_{sample_idx}")
        cli.session = opened_sess["session"]

        t0 = time.perf_counter()
        # Part A: Projected mode with spatial radius=40, owner/serverOnly redaction, AND occlusion=true
        opened = cli(
            "network.open",
            requestKey="no_proj",
            build=build_id,
            mode="projected",
            seed=42,
            diagnostics="off",
            snapshotTicks=1,
            relevancy={
                "cellSize": 16,
                "radius": 40,
                "dormancyTicks": 3,
                "byteBudget": 4096,
                "occlusion": True,
                "occlusionEyeHeight": 1.5,
            },
            seats=[
                {"axes": ["moveX"], "entities": ["p0", "p0Secret"], "team": "blue"},
                {"axes": ["moveY"], "entities": ["p1", "p1Secret"], "team": "red"},
            ],
        )
        net, hs = opened["network"], opened["handshake"]
        cli("network.join", network=net, client="alice", seat=0, handshake=hs, requestKey="j0")
        cli("network.join", network=net, client="bob", seat=1, handshake=hs, requestKey="j1")
        host = cli(
            "network.listen",
            network=net,
            clients=["alice", "bob"],
            transport="ws",
            bind="127.0.0.1:0",
            ttlSeconds=30,
            requestKey="ls",
        )
        try:
            ws_payload, ws_proc = ctx.run_node(
                ws_script,
                [REPO_ROOT, cfg.client, host["wsUrl"], host["invitations"]["alice"], json.dumps(hs)],
                timeout=20,
            )
            visible_entities = list(ws_payload["entities"])
        finally:
            try:
                cli("network.unlisten", network=net, listener=host["listener"], requestKey="un")
            except Exception:
                pass
            try:
                cli("network.close", network=net, requestKey="cl_proj")
            except Exception:
                pass

        # Part B: Seeded link jitter channel delivery parity check (latency=2, jitter=1, seed=77)
        o_jit = cli(
            "network.open",
            requestKey="no_jit",
            build=build_id,
            mode="lockstep",
            seed=42,
            seats=[
                {"axes": ["moveX", "moveY"], "entities": ["p0"]},
                {"axes": ["moveX", "moveY"], "entities": ["p1"]},
            ],
            compactInputs=True,
            snapshotTicks=10,
            link={"latency": 2, "jitter": 1, "loss": 0.0, "seed": 77},
            retainRecording=True,
        )
        nj, hj = o_jit["network"], o_jit["handshake"]
        cli("network.join", network=nj, client="c0", seat=0, handshake=hj, requestKey="jj0")
        cli("network.join", network=nj, client="c1", seat=1, handshake=hj, requestKey="jj1")
        cli("network.input", network=nj, client="c0", tick=1, sequence=1, input={"moveX": 0.75, "moveY": -0.25}, requestKey="ji0")
        cli("network.input", network=nj, client="c1", tick=1, sequence=1, input={"moveX": -0.5, "moveY": 0.5}, requestKey="ji1")
        cli("network.advance", network=nj, ticks=20, requestKey="ja1")
        rec_jit = cli("network.recording", network=nj)
        cli("network.close", network=nj, requestKey="cl_jit")

        total_ms = (time.perf_counter() - t0) * 1000.0
        cli("session.close", requestKey=f"close_proj_{sample_idx}")

        redaction_ok = {
            "has_own": "p0" in visible_entities and "p0Secret" in visible_entities and "wall" in visible_entities,
            "redacted_secret": "vault" not in visible_entities and "p1Secret" not in visible_entities,
            "culled_far": "farActor" not in visible_entities,
        }
        jit_inputs = (rec_jit.get("recording") or {}).get("inputs") or []

        return SampleResult(
            engine=cfg.label,
            sample_index=sample_idx,
            primary_value=total_ms,
            primary_unit="ms",
            metrics={
                "projected_and_jitter_ms": total_ms,
                "alice_visible_count": float(len(visible_entities)),
                "jitter_recorded_inputs": float(len(jit_inputs)),
            },
            digests={
                "projected_redaction_and_radius": sha256_json(redaction_ok),
                "projected_occlusion_entities": sha256_json(visible_entities),
                "impaired_jitter_schedule": sha256_json(_canon_f32(jit_inputs)),
            },
            memory_bytes={
                "native_rss_max": int(cli.max_rss_bytes),
                "node_rss_max": int(ws_proc["max_rss_bytes"]),
            },
            notes={"alice_visible": visible_entities, "jitter_ticks": [x.get("tick") for x in jit_inputs]},
        )


# ===========================================================================
# WORKLOAD 6: `pcg` — Poisson-Disk Scatter (6,000 slots) + Multi-LOD Sweep
# ===========================================================================


def _run_pcg_scatter_sweep_cli(ctx: BenchContext, cfg: EngineConfig, sample_idx: int) -> SampleResult:
    scatter_count = 1500 if ctx.quick else 6000
    bounds = [-60, -60, 60, 60] if ctx.quick else [-120, -120, 120, 120]

    with safe_tempdir(prefix=f"bench-pcg-sc-{cfg.label}-") as td:
        tmp = Path(td)
        proj = tmp / "proj"
        cli = EngineClient(cfg, tmp / "state")
        cli("project.create", path=str(proj), template="blank", requestKey="create")
        opened = cli("session.open", project=str(proj), requestKey="open")
        cli.session = opened["session"]
        cli(
            "scene.patch",
            base=opened["revision"],
            requestKey="terrain",
            ops=[{"op": "terrain.configure", "value": {"form": "hills", "water": "sea"}}],
        )

        # Timed phase: heavy Poisson-disk scatter + 96-segment multi-LOD sweep
        sc_res, sc_meta = cli.call_timed(
            "geometry.scatter",
            items=[
                {
                    "state": {"seed": 777, "stream": "forest"},
                    "count": scatter_count,
                    "spacing": 2.5,
                    "attempts": 10,
                    "bounds": bounds,
                    "maxSlopeDegrees": 30.0,
                    "maxWaterDepth": 0.0,
                }
            ],
        )
        sw_res, sw_meta = cli.call_timed(
            "geometry.sweep",
            items=[
                {
                    "curve": {
                        "kind": "catmullRom",
                        "points": [[0, 0.2, 0], [10, 1.0, 5], [20, 0.2, -5], [30, 2.0, 8], [40, 0.2, 0]],
                        "widths": [1.0, 1.4, 1.1, 1.3, 1.0],
                    },
                    "profile": [[-1.5, 0], [-0.5, 0.1], [0.5, 0.1], [1.5, 0]],
                    "segments": 96,
                    "lods": [48, 24],
                }
            ],
            buffers=True,
        )
        cli("session.close", requestKey="close")

        sc_row = (sc_res.get("rows") or [{}])[0]
        sw_row = (sw_res.get("rows") or [{}])[0]
        # Strip `digest` from levels for pure geometry buffer parity check, and check raw digests separately
        sw_levels_no_digest = [
            {k: v for k, v in lvl.items() if k != "digest"} for lvl in (sw_row.get("levels") or [])
        ]
        sw_raw_digests = [lvl.get("digest") for lvl in (sw_row.get("levels") or [])]

        sc_ms = float(sc_meta["wall_ms"])
        sw_ms = float(sw_meta["wall_ms"])
        total_ms = sc_ms + sw_ms

        return SampleResult(
            engine=cfg.label,
            sample_index=sample_idx,
            primary_value=total_ms,
            primary_unit="ms",
            metrics={
                "scatter_plus_sweep_ms": total_ms,
                "scatter_ms": sc_ms,
                "sweep_ms": sw_ms,
                "scatter_accepted": float(sc_row.get("accepted", 0)),
            },
            digests={
                "scatter_placements_f32": sha256_json(_canon_f32(sc_row)),
                "sweep_geometry_buffers_f32": sha256_json(
                    _canon_f32({"levels": sw_levels_no_digest, "buffers": sw_row.get("buffers")})
                ),
                "sweep_lod_digests": sha256_json(sw_raw_digests),
            },
            memory_bytes={"native_rss_max": int(cli.max_rss_bytes)},
            notes={"scatter_requested": scatter_count, "scatter_accepted": sc_row.get("accepted")},
        )


# ===========================================================================
# WORKLOAD 7: `pcg` — Multi-Stage PCG Graph + 2-Storey Interior + Polygon Ops
# ===========================================================================


def _regular_ngon(n: int, radius: float, cx: float = 0.0, cy: float = 0.0) -> List[List[float]]:
    return [
        [round(cx + radius * math.cos(2.0 * math.pi * i / n), 4), round(cy + radius * math.sin(2.0 * math.pi * i / n), 4)]
        for i in range(n)
    ]


def _run_pcg_graph_interior_poly_cli(ctx: BenchContext, cfg: EngineConfig, sample_idx: int) -> SampleResult:
    max_inst = 250 if ctx.quick else 1000
    rand_count = 400 if ctx.quick else 1600
    bounds = [-50, -50, 50, 50] if ctx.quick else [-100, -100, 100, 100]

    poly_48_a = _regular_ngon(48, 20.0, 0.0, 0.0)
    poly_48_b = _regular_ngon(48, 12.0, 8.0, 4.0)
    poly_32 = _regular_ngon(32, 20.0, 0.0, 0.0)

    with safe_tempdir(prefix=f"bench-pcg-gr-{cfg.label}-") as td:
        tmp = Path(td)
        proj = tmp / "proj"
        cli = EngineClient(cfg, tmp / "state")
        cli("project.create", path=str(proj), template="blank", requestKey="create")
        opened = cli("session.open", project=str(proj), requestKey="open")
        cli.session = opened["session"]
        rev = cli(
            "scene.patch",
            base=opened["revision"],
            requestKey="terrain",
            ops=[{"op": "terrain.configure", "value": {"form": "hills", "water": "sea"}}],
        )["revision"]
        rev = cli(
            "scene.patch",
            base=rev,
            requestKey="prefab",
            ops=[{"op": "prefab.define", "prefab": "tree", "components": {
                "Transform": {"translation": [0, 1.5, 0], "rotation": [0, 0, 0, 1], "scale": [1, 1, 1]},
                "Visual": {"kind": "cylinder", "size": [0.7, 3.0, 0.7], "color": "#5a3d24"},
            }}],
        )["revision"]

        # Timed phase: geometry.pcg + geometry.interior + geometry.polygon
        pcg_res, pcg_meta = cli.call_timed(
            "geometry.pcg",
            base=rev,
            requestKey="pcg1",
            id="forest_biome",
            recipe={
                "seed": 999,
                "nodes": [
                    {"id": "grid", "type": "sample", "mode": "grid", "bounds": bounds, "spacing": 6.0},
                    {"id": "rand", "type": "sample", "bounds": bounds, "count": rand_count, "spacing": 2.5},
                    {"id": "all", "type": "merge", "inputs": ["grid", "rand"]},
                    {
                        "id": "filt",
                        "type": "filter",
                        "input": "all",
                        "maxSlopeDegrees": 30.0,
                        "maxWaterDepth": 0.0,
                        "spacing": 3.0,
                    },
                    {
                        "id": "xform",
                        "type": "transform",
                        "input": "filt",
                        "jitterTranslation": [0.4, 0.0, 0.4],
                        "yawDegrees": [0, 360],
                        "scale": [0.8, 1.3],
                        "snapTerrain": True,
                    },
                    {
                        "id": "spawn",
                        "type": "spawnPrefab",
                        "input": "xform",
                        "prefab": "tree",
                        "maxInstances": max_inst,
                    },
                ],
            },
        )
        rev = pcg_res.get("revision", rev)

        interior_res, int_meta = cli.call_timed(
            "geometry.interior",
            base=rev,
            requestKey="int1",
            id="manor",
            prefab="manor",
            blueprint={
                "storeyHeight": 3.0,
                "floors": [
                    {
                        "rooms": [
                            {"id": "hall", "bounds": [-6, -4, 0, 4]},
                            {"id": "study", "bounds": [0, -4, 6, 4]},
                        ],
                        "walls": [
                            {
                                "id": "north",
                                "from": [-6, -4],
                                "to": [6, -4],
                                "openings": [{"kind": "door", "at": 3.0, "width": 1.2, "height": 2.2}],
                            },
                            {
                                "id": "south",
                                "from": [-6, 4],
                                "to": [6, 4],
                                "openings": [
                                    {"kind": "window", "at": 3.0, "width": 1.4, "height": 1.1, "sillHeight": 0.9},
                                    {"kind": "window", "at": 9.0, "width": 1.4, "height": 1.1, "sillHeight": 0.9},
                                ],
                            },
                            {"id": "west", "from": [-6, -4], "to": [-6, 4]},
                            {"id": "east", "from": [6, -4], "to": [6, 4]},
                            {
                                "id": "mid",
                                "from": [0, -4],
                                "to": [0, 4],
                                "openings": [{"kind": "door", "at": 4.0, "width": 1.1, "height": 2.2}],
                            },
                        ],
                    },
                    {
                        "rooms": [{"id": "gallery", "bounds": [-6, -4, 6, 4]}],
                        "walls": [
                            {"id": "n2", "from": [-6, -4], "to": [6, -4]},
                            {"id": "s2", "from": [-6, 4], "to": [6, 4]},
                            {"id": "w2", "from": [-6, -4], "to": [-6, 4]},
                            {"id": "e2", "from": [6, -4], "to": [6, 4]},
                        ],
                    },
                ],
                "stairs": [
                    {"id": "grand", "fromFloor": 0, "toFloor": 1, "from": [-2.0, -2.0], "to": [-2.0, 2.5], "width": 1.4}
                ],
                "fixtures": [
                    {
                        "id": "hall_lamp",
                        "floor": 0,
                        "at": [-3, 2.5, 0],
                        "kind": "light",
                        "color": "#ffddaa",
                        "lumens": 240,
                        "radius": 8,
                    },
                    {
                        "id": "upper_lamp",
                        "floor": 1,
                        "at": [0, 2.5, 0],
                        "kind": "light",
                        "color": "#ffe8cc",
                        "lumens": 300,
                        "radius": 10,
                    },
                ],
            },
        )
        rev = interior_res.get("revision", rev)

        poly_res, poly_meta = cli.call_timed(
            "geometry.polygon",
            items=[
                {
                    "op": "subtract",
                    "regions": [{"outer": poly_48_a}],
                    "other": [{"outer": poly_48_b}],
                },
                {
                    "op": "offset",
                    "regions": [{"outer": poly_32}],
                    "distance": 2.5,
                    "join": "round",
                },
            ],
        )

        # Query spawned PCG entities (paginated up to max_inst)
        spawned_transforms: Dict[str, Any] = {}
        prefab_flags: List[bool] = []
        cursor: Optional[str] = None
        while True:
            qargs: Dict[str, Any] = {"limit": 500}
            if cursor is not None:
                qargs["cursor"] = cursor
            q = cli("scene.query", **qargs)
            for e in q.get("rows") or []:
                eid = str(e.get("id", ""))
                if eid.startswith("forest_biome--"):
                    spawned_transforms[eid] = (e.get("components") or {}).get("Transform")
                    prefab_flags.append(e.get("prefab") == "tree")
            nxt = q.get("cursor")
            if not nxt or nxt == cursor or not q.get("truncated"):
                break
            cursor = nxt
        cli("session.close", requestKey="close")

        poly_rows = poly_res.get("rows") or []
        sub_row = poly_rows[0] if len(poly_rows) > 0 else {}
        off_row = poly_rows[1] if len(poly_rows) > 1 else {}

        pcg_ms = float(pcg_meta["wall_ms"])
        int_ms = float(int_meta["wall_ms"])
        poly_ms = float(poly_meta["wall_ms"])
        total_ms = pcg_ms + int_ms + poly_ms

        return SampleResult(
            engine=cfg.label,
            sample_index=sample_idx,
            primary_value=total_ms,
            primary_unit="ms",
            metrics={
                "pcg_total_ms": total_ms,
                "pcg_graph_ms": pcg_ms,
                "interior_ms": int_ms,
                "polygon_ms": poly_ms,
                "spawned_count": float(len(spawned_transforms)),
                "round_offset_area": float(off_row.get("area", 0.0)),
            },
            digests={
                "pcg_nodes_and_transforms_f32": sha256_json(
                    _canon_f32(
                        {
                            "nodes": pcg_res.get("nodes"),
                            "count": len(spawned_transforms),
                            "transforms": spawned_transforms,
                        }
                    )
                ),
                "pcg_entity_prefab_field": sha256_json(
                    {"count": len(prefab_flags), "all_tagged_prefab_tree": all(prefab_flags) and len(prefab_flags) > 0}
                ),
                "polygon_subtract_48gon": sha256_json(_canon_round({"area": sub_row.get("area"), "count": len(sub_row.get("regions") or [])}, 4)),
                "polygon_round_offset_32gon": sha256_json(_canon_round({"area": off_row.get("area"), "regions": off_row.get("regions")}, 3)),
            },
            memory_bytes={"native_rss_max": int(cli.max_rss_bytes)},
            notes={
                "spawned": len(spawned_transforms),
                "subtract_area": sub_row.get("area"),
                "round_offset_area": off_row.get("area"),
            },
        )


# ===========================================================================
# Suite registry & Scorecard rendering
# ===========================================================================

PLUGIN_MAP: Dict[str, str] = {
    "cinema_timeline_cli": "cinema",
    "cinema_player_wasm": "cinema",
    "network_lockstep_cli": "network",
    "network_wasm_codec_predict": "network",
    "network_projected_occlusion_cli": "network",
    "pcg_scatter_sweep_cli": "pcg",
    "pcg_graph_interior_poly_cli": "pcg",
}

CURATED_ROOT_CAUSES: Dict[str, str] = {
    "cinema_timeline_cli": (
        "PARITY: Venom filmLights[].linearRgb uses IEC sRGB piecewise (plugins/cinema/src/math_ext.blood:622-643) "
        "vs Rust gamma-2.0 x*x (crates/art/src/lib.rs:39-42); Venom clearance skips Driver actors & hardcodes "
        "movingBounds=0 (plugins/cinema/src/clearance.blood:836-839,954) vs Rust (clearance.rs:39-122,209-240). "
        "PERF: Venom uncached O(N^2) parallel-transport stabilization (plugins/cinema/src/director.blood:1393-1436) "
        "vs Rust memoized stabilize::Cache (stabilize.rs:58-135)."
    ),
    "cinema_player_wasm": (
        "PARITY (Rust bug): Rust Wasm SequencePlayer::evaluate resolves follow/lookAt from raw simulation pose "
        "BEFORE shot.actors overrides (crates/world/src/sequence.rs:833-843,868-884); Venom applies shot.actors "
        "before follow/lookAt. Shots s1/s2 splines & transport match f32 bit-exact; Venom Wasm ~5-6x faster."
    ),
    "network_lockstep_cli": (
        "All actor poses, dynamic physics ball, lag-comp raycast rewind & deterministic input stream match bit-exact "
        "in f32 (jitter=0). Venom CLI is ~2.5-3x faster than Rust."
    ),
    "network_wasm_codec_predict": (
        "PARITY: Venom NetReplica.decode emits `changed` in lexicographic string key order (1,10,11..2) via "
        "SortedMap keyed by `\"${d.net_id}\"` (plugins/network/src/replica.blood:288,300,334-341) vs Rust numeric "
        "BTreeMap<u32, Mirror> (crates/world/src/network_view/replica.rs:162,178). NetPredict, NetFrames & canonical "
        "entity values match bit-exact; Venom Wasm is ~2-4x faster."
    ),
    "network_projected_occlusion_cli": (
        "PARITY: (1) Venom parses relevancy.occlusion but never implements/calls is_occluded in "
        "plugins/network/src/relevancy.blood (leaks p1 behind solid wall vs Rust relevancy.rs:224-264,511-520). "
        "(2) Channel salt hash diverges: Venom compute_channel_salt hashes `u32_le|client|dir` "
        "(plugins/network/src/transport.blood:169-178) vs Rust JSON tuple fingerprint (plugins/network/src/wire.rs:76-77)."
    ),
    "pcg_scatter_sweep_cli": (
        "PARITY: Scatter placements & sweep buffers match bit-exact in f32, but sweep levels[].digest diverges: "
        "Venom Mesh.digest hashes packed binary LE buffers (plugins/pcg/src/mesh.blood:363-385) vs Rust JSON "
        "world::fingerprint(mesh) (plugins/pcg/src/recipes.rs:48). "
        "PERF: Venom scatter is ~3-4x slower due to O(C^2) SortedMap swap-shift + string cell_key remove/insert per "
        "point (plugins/pcg/src/scatter_place.blood & packages/pe-codec/src/sorted_map.blood:117-153)."
    ),
    "pcg_graph_interior_poly_cli": (
        "PARITY: (1) Venom geometry.pcg spawned entities omit `prefab` field (plugins/pcg/src/author_graph.blood). "
        "(2) Venom geometry.polygon round-join offset diverges by ~0.094 m^2 due to min-2 arc discretization + "
        "Minkowski stroke union (plugins/pcg/src/poly_bool.blood:856,873-934) vs Rust i_overlay::LineJoin::Round(0.15) "
        "(plugins/pcg/src/gen/polygon.rs:250). "
        "PERF: O(C^2) SortedMap in pcg_graph.blood:596-600 + O(M^2) bindings in author_graph.blood + O(S^2) "
        "poly_segments.blood and poly_bool.blood."
    ),
}


def build_specs() -> List[SubsystemSpec]:
    return [
        SubsystemSpec(
            index=1,
            key="cinema_timeline_cli",
            name="Cinema: CLI Multi-Shot Timeline (360f)",
            primary_metric="validate_plus_sample_ms",
            primary_unit="ms",
            lower_is_better=True,
            surfaces=["native-cli"],
            reuses=["tests/e2e/whole_film.py"],
            description="3-shot 1920x1080 cutscene: cubic splines, additive layer, transport stabilization + damping, framing, DOF, shot lights, moving-actor sightLine/clearance.",
            check_prereqs=_check_cli,
            run_sample=_run_cinema_timeline_cli,
            root_cause_hint=CURATED_ROOT_CAUSES["cinema_timeline_cli"],
        ),
        SubsystemSpec(
            index=2,
            key="cinema_player_wasm",
            name="Cinema: Wasm Game SequencePlayer (360f+seek)",
            primary_metric="wasm_seq_total_ms",
            primary_unit="ms",
            lower_is_better=True,
            surfaces=["wasm-player"],
            reuses=["tests/unit/sequence-player.test.mjs"],
            description="Wasm Game load_sequence + 360 sequence_step + seek_frame + reverse scrub + cues/markers/triggers/subtitles + follow/lookAt.",
            check_prereqs=_check_wasm_and_cli,
            run_sample=_run_cinema_player_wasm,
            root_cause_hint=CURATED_ROOT_CAUSES["cinema_player_wasm"],
        ),
        SubsystemSpec(
            index=3,
            key="network_lockstep_cli",
            name="Network: CLI Lockstep + Physics + Lag-Comp (240t)",
            primary_metric="lockstep_total_ms",
            primary_unit="ms",
            lower_is_better=True,
            surfaces=["native-cli"],
            reuses=["tests/e2e/network-projected.mjs"],
            description="2-seat lockstep room across 240 ticks with compact inputs, dynamic physics sphere, static wall, lag-comp rewind raycast & recording.",
            check_prereqs=_check_cli,
            run_sample=_run_network_lockstep_cli,
            root_cause_hint=CURATED_ROOT_CAUSES["network_lockstep_cli"],
        ),
        SubsystemSpec(
            index=4,
            key="network_wasm_codec_predict",
            name="Network: Wasm NetPredict + NetFrames + 0xB1 NetReplica",
            primary_metric="wasm_net_total_ms",
            primary_unit="ms",
            lower_is_better=True,
            surfaces=["wasm-player"],
            reuses=["tests/unit/network-prediction-sharding.test.mjs"],
            description="300-tick rollback prediction + 50 reconciliations, 60x8KiB datagram split/out-of-order reassembly, and 200x64-entity 0xB1 binary delta decode.",
            check_prereqs=_check_wasm_only,
            run_sample=_run_network_wasm_codec_predict,
            root_cause_hint=CURATED_ROOT_CAUSES["network_wasm_codec_predict"],
        ),
        SubsystemSpec(
            index=5,
            key="network_projected_occlusion_cli",
            name="Network: Projected Relevancy, Occlusion & Jitter Channel",
            primary_metric="projected_and_jitter_ms",
            primary_unit="ms",
            lower_is_better=True,
            surfaces=["native-cli", "wasm-player"],
            reuses=["tests/e2e/network-projected.mjs"],
            description="Projected mode WS sync with serverOnly/owner redaction, spatial radius, physics LOS occlusion wall test, and seeded link jitter schedule.",
            check_prereqs=_check_cli_and_wasm,
            run_sample=_run_network_projected_occlusion_cli,
            root_cause_hint=CURATED_ROOT_CAUSES["network_projected_occlusion_cli"],
        ),
        SubsystemSpec(
            index=6,
            key="pcg_scatter_sweep_cli",
            name="PCG: Terrain Scatter (6,000 slots) + Multi-LOD Sweep",
            primary_metric="scatter_plus_sweep_ms",
            primary_unit="ms",
            lower_is_better=True,
            surfaces=["native-cli"],
            reuses=["plugins/pcg"],
            description="6,000-slot Poisson-disk scatter on hilly sea terrain (~2,048 placements) + 96-segment Catmull-Rom 3-LOD swept ribbon.",
            check_prereqs=_check_cli,
            run_sample=_run_pcg_scatter_sweep_cli,
            root_cause_hint=CURATED_ROOT_CAUSES["pcg_scatter_sweep_cli"],
        ),
        SubsystemSpec(
            index=7,
            key="pcg_graph_interior_poly_cli",
            name="PCG: 6-Node Graph (1,000 inst) + Interior + Polygon",
            primary_metric="pcg_total_ms",
            primary_unit="ms",
            lower_is_better=True,
            surfaces=["native-cli"],
            reuses=["plugins/pcg"],
            description="Multi-stage PCG DAG spawning 1,000 prefab trees + 2-storey multi-room interior with stairs/lights + 48-gon subtract & 32-gon round offset.",
            check_prereqs=_check_cli,
            run_sample=_run_pcg_graph_interior_poly_cli,
            root_cause_hint=CURATED_ROOT_CAUSES["pcg_graph_interior_poly_cli"],
        ),
    ]


def _fmt_mib(val: Optional[float]) -> str:
    if val is None or val <= 0:
        return "—"
    return f"{val / (1024.0 * 1024.0):.1f} MiB"


def _peak_mem(eng_block: Dict[str, Any]) -> Optional[float]:
    mem = eng_block.get("memory_bytes") or {}
    for k in ("native_rss_max", "node_rss_max", "wasm_final"):
        if k in mem and mem[k].get("p50"):
            return float(mem[k]["p50"])
    return None


def render_plugin_scorecard(report: Dict[str, Any]) -> str:
    lines: List[str] = [
        "",
        "## 3-Plugin Differential Parity & Performance Scorecard (`cinema`, `network`, `pcg`)",
        "",
        "| Plugin | Workload | Rust ms | Venom ms | Diff % | Speedup (R/V) | Mem R vs V | Digest Parity | Root Cause / Notes |",
        "| --- | --- | ---: | ---: | ---: | ---: | --- | --- | --- |",
    ]
    for row in report.get("subsystems", []):
        key = row["key"]
        plugin = PLUGIN_MAP.get(key, "?")
        r_blk = (row.get("engines") or {}).get("rust") or {}
        v_blk = (row.get("engines") or {}).get("venom") or {}
        r_ms = (r_blk.get("primary") or {}).get("p50")
        v_ms = (v_blk.get("primary") or {}).get("p50")
        r_str = f"{r_ms:.1f}" if r_ms is not None else "—"
        v_str = f"{v_ms:.1f}" if v_ms is not None else "—"
        if r_ms and v_ms and r_ms > 0 and v_ms > 0:
            diff_pct = ((v_ms - r_ms) / r_ms) * 100.0
            diff_str = f"{diff_pct:+.1f}%"
            spd_str = f"{r_ms / v_ms:.2f}x"
        else:
            diff_str = "—"
            spd_str = "—"
        mem_str = f"{_fmt_mib(_peak_mem(r_blk))} vs {_fmt_mib(_peak_mem(v_blk))}"
        parity_ok = bool((row.get("parity") or {}).get("ok"))
        st = row.get("status", "")
        if st in ("DRY_RUN_READY", "DRY_RUN_BLOCKED", "UNAVAILABLE", "ERROR"):
            parity_str = st
        else:
            mism = (row.get("parity") or {}).get("mismatches") or []
            if parity_ok:
                parity_str = "PASS"
            else:
                failed_keys = []
                for m in mism:
                    if "on '" in m:
                        failed_keys.append(m.split("on '", 1)[1].split("'", 1)[0])
                parity_str = f"FAIL ({', '.join(failed_keys[:3])})" if failed_keys else "FAIL"
        rc = CURATED_ROOT_CAUSES.get(key, row.get("root_cause", ""))
        lines.append(
            f"| `{plugin}` | {row['name']} | {r_str} | {v_str} | {diff_str} | {spd_str} | {mem_str} | {parity_str} | {rc} |"
        )

    lines.append("")
    lines.append("### Sub-Metric Breakdown")
    lines.append("")
    for row in report.get("subsystems", []):
        lines.append(f"- **`{row['key']}`** (`{row['status']}`):")
        r_m = ((row.get("engines") or {}).get("rust") or {}).get("metrics") or {}
        v_m = ((row.get("engines") or {}).get("venom") or {}).get("metrics") or {}
        for mk in sorted(set(r_m) | set(v_m)):
            rv = (r_m.get(mk) or {}).get("p50")
            vv = (v_m.get(mk) or {}).get("p50")
            if rv is not None and vv is not None:
                d_str = f" ({((vv - rv) / rv * 100.0):+.1f}%)" if rv > 0 else ""
                lines.append(f"  - `{mk}`: Rust={rv:.2f}, Venom={vv:.2f}{d_str}")
        mism = (row.get("parity") or {}).get("mismatches") or []
        for m in mism:
            lines.append(f"  - MISMATCH: {m}")
    lines.append("")
    return "\n".join(lines)


def main(argv: Optional[List[str]] = None) -> int:
    parser = argparse.ArgumentParser(
        description="Rust (origin/rust) vs Venom (origin/main) differential parity & performance audit for cinema, network, and pcg plugins."
    )
    parser.add_argument("--rust-home", type=Path, default=DEFAULT_RUST_HOME, help="Rust baseline home directory")
    parser.add_argument("--rust-engine", type=Path, default=None, help="Explicit Rust engine binary path")
    parser.add_argument("--rust-client", type=Path, default=None, help="Explicit Rust Wasm client dir")
    parser.add_argument("--venom-home", type=Path, default=ROOT, help="Venom home directory")
    parser.add_argument(
        "--venom-engine",
        type=Path,
        default=None,
        help="Explicit Venom engine binary path",
    )
    parser.add_argument(
        "--venom-client",
        type=Path,
        default=None,
        help="Explicit Venom Wasm client dir",
    )
    parser.add_argument("--repeats", type=int, default=2, help="ABBA repeats per engine (default: 2)")
    parser.add_argument("--quick", action="store_true", help="Reduced workload sizes for fast smoke runs")
    parser.add_argument("--only", type=str, default=None, help="Comma-separated filter (plugin name or workload key)")
    parser.add_argument("--dry-run", action="store_true", help="Check prerequisites without running workloads")
    parser.add_argument("--out", type=Path, default=Path(tempfile.gettempdir()) / "bench-plugins-p4", help="Output directory for report.json & report.md")
    args = parser.parse_args(argv)

    engines = make_default_engines(
        rust_home=args.rust_home,
        rust_engine=args.rust_engine,
        rust_client=args.rust_client,
        venom_home=args.venom_home,
        venom_engine=args.venom_engine,
        venom_client=args.venom_client,
    )
    out_dir = args.out.resolve()
    out_dir.mkdir(parents=True, exist_ok=True)
    ctx = BenchContext(
        out_dir=out_dir,
        cache_dir=out_dir / ".cache",
        engines=engines,
        node_bin=discover_node(),
        repeats=max(1, args.repeats),
        quick=args.quick,
        dry_run=args.dry_run,
    )

    specs = build_specs()
    if args.only:
        wanted = {tok.strip() for tok in args.only.split(",") if tok.strip()}
        specs = [s for s in specs if s.key in wanted or PLUGIN_MAP.get(s.key) in wanted]
        if not specs:
            print(f"No matching workloads for --only={args.only}", file=sys.stderr)
            return 2

    results: List[Dict[str, Any]] = []
    for spec in specs:
        print(f"[bench] running {spec.key} ({spec.name})...", flush=True)
        row = execute_subsystem(ctx, spec)
        row["plugin"] = PLUGIN_MAP.get(spec.key, "unknown")
        # Enrich root_cause with curated attribution on regressions/parity failures
        if row["status"] in ("PARITY_FAIL", "INVESTIGATE >5%", "PRIORITY >10%"):
            row["curated_root_cause"] = CURATED_ROOT_CAUSES.get(spec.key, "")
        results.append(row)

    report = build_report(ctx, results)
    report["suite"] = "plugins_cinema_network_pcg"
    report["plugins"] = ["cinema", "network", "pcg"]
    json_path, md_path = write_reports(out_dir, report)
    scorecard_md = render_plugin_scorecard(report)
    md_path.write_text(render_markdown(report) + "\n" + scorecard_md, encoding="utf-8")

    print(scorecard_md, flush=True)
    print(f"Wrote JSON: {json_path}")
    print(f"Wrote Markdown: {md_path}")
    has_errors = any(r.get("status") == "ERROR" for r in results)
    return 1 if has_errors else 0


if __name__ == "__main__":
    raise SystemExit(main())
