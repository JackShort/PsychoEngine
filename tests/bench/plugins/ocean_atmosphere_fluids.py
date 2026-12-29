#!/usr/bin/env python3
"""Differential Functional & Performance Parity Benchmark for 4 PsychoEngine Plugins:
  1. ocean        (spectral waves, river/hydrology, OceanHull/OceanPiece/OceanRock buoyancy, queries, rollback)
  2. atmosphere   (dynamic 3D climate grid, regions/clouds/surfaces/lightning, cooker, transitions, queries, rollback)
  3. fluids       (multi-solver gas3d/shallow/flip3d/gas2d simulation, cooker, queries, rollback)
  4. fluid-studio (GPU sparse-brick simulation fluid.build, fluid.inspect, PEGAS001 volume bake, flipbook film bake, fluid.export)

Drives BOTH Rust (`origin/main`) and Venom (`origin/venom`) engines on identical
deterministic inputs using ABBA alternating execution, peak RSS telemetry, and
cryptographic output parity verification via `tests/bench/common.py`.

Example:
  python3 -B tests/bench/plugins/ocean_atmosphere_fluids.py \\
    --rust-home /tmp/pe-rust-bench --repeats 2 --out /tmp/bench-plugins-p1
"""
from __future__ import annotations

import argparse
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import statistics
import struct
import sys
import time
from typing import Any, Dict, List, Optional, Sequence, Tuple
import zlib

BENCH_ROOT = Path(__file__).resolve().parents[1]
REPO_ROOT = Path(__file__).resolve().parents[3]
if str(BENCH_ROOT) not in sys.path:
    sys.path.insert(0, str(BENCH_ROOT))

from common import (  # noqa: E402
    BenchContext,
    DEFAULT_RUST_HOME,
    EngineClient,
    EngineConfig,
    INVESTIGATE_THRESHOLD_PCT,
    PRIORITY_THRESHOLD_PCT,
    SampleResult,
    SubsystemSpec,
    build_report,
    discover_browser_env,
    discover_node,
    execute_subsystem,
    make_default_engines,
    program_file,
    render_markdown,
    safe_tempdir,
    sha256_bytes,
    sha256_json,
)

# ---------------------------------------------------------------------------
# Pure-Python PNG RGBA decoder (zero third-party deps) for pixel-exact parity
# ---------------------------------------------------------------------------


def _paeth(a: int, b: int, c: int) -> int:
    p = a + b - c
    pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
    if pa <= pb and pa <= pc:
        return a
    if pb <= pc:
        return b
    return c


def decode_png_rgba(path: Path) -> Tuple[int, int, int, bytes]:
    """Decode an 8-bit PNG into raw unfiltered scanline bytes (RGB/RGBA)."""
    data = path.read_bytes()
    if data[:8] != b"\x89PNG\r\n\x1a\n":
        raise ValueError(f"Not a PNG file: {path}")
    pos = 8
    width = height = bit_depth = color_type = 0
    idat = bytearray()
    while pos + 8 <= len(data):
        length, ctype = struct.unpack_from(">I4s", data, pos)
        pos += 8
        chunk = data[pos : pos + length]
        pos += length + 4  # skip CRC
        if ctype == b"IHDR":
            width, height, bit_depth, color_type, comp, filt, interlace = struct.unpack(">IIBBBBB", chunk)
            if bit_depth != 8 or comp != 0 or filt != 0 or interlace != 0:
                raise ValueError(f"Unsupported PNG format in {path}: {bit_depth}/{color_type}/{interlace}")
        elif ctype == b"IDAT":
            idat.extend(chunk)
        elif ctype == b"IEND":
            break
    channels = {0: 1, 2: 3, 4: 2, 6: 4}.get(color_type)
    if channels is None:
        raise ValueError(f"Unsupported PNG color_type={color_type} in {path}")
    raw = zlib.decompress(bytes(idat))
    stride = width * channels
    out = bytearray(height * stride)
    prev = bytearray(stride)
    idx = 0
    for y in range(height):
        ftype = raw[idx]
        idx += 1
        row = bytearray(raw[idx : idx + stride])
        idx += stride
        if ftype == 0:
            pass
        elif ftype == 1:
            for i in range(channels, stride):
                row[i] = (row[i] + row[i - channels]) & 0xFF
        elif ftype == 2:
            for i in range(stride):
                row[i] = (row[i] + prev[i]) & 0xFF
        elif ftype == 3:
            for i in range(stride):
                left = row[i - channels] if i >= channels else 0
                row[i] = (row[i] + ((left + prev[i]) >> 1)) & 0xFF
        elif ftype == 4:
            for i in range(stride):
                left = row[i - channels] if i >= channels else 0
                up = prev[i]
                ul = prev[i - channels] if i >= channels else 0
                row[i] = (row[i] + _paeth(left, up, ul)) & 0xFF
        else:
            raise ValueError(f"Unknown PNG filter {ftype} in {path}")
        out[y * stride : (y + 1) * stride] = row
        prev = row
    return width, height, channels, bytes(out)


def f32_exact(x: float) -> float:
    """Round-trip through IEEE-754 single precision and canonicalize -0.0 -> 0.0."""
    v = struct.unpack("<f", struct.pack("<f", float(x)))[0]
    return 0.0 if v == 0.0 else v


def q_f32(x: float, ndigits: int = 4) -> float:
    v = round(f32_exact(x), ndigits)
    return 0.0 if v == 0.0 else v


def canonical_f32_tree(val: Any, ndigits: Optional[int] = None) -> Any:
    if isinstance(val, dict):
        return {k: canonical_f32_tree(v, ndigits) for k, v in sorted(val.items())}
    if isinstance(val, list):
        return [canonical_f32_tree(x, ndigits) for x in val]
    if type(val) in (float, int) and abs(val) < (1 << 24):
        return q_f32(float(val), ndigits) if ndigits is not None else f32_exact(float(val))
    return val


def find_pegas001_voxels(project_dir: Path) -> Tuple[Optional[Dict[str, Any]], Optional[str], int]:
    """Locate a PEGAS001 gas volume blob in project store/assets and return (header, voxels_sha256, bytes)."""
    for root_sub in (project_dir / ".engine/blobs", project_dir / "assets"):
        if not root_sub.is_dir():
            continue
        for f in sorted(root_sub.rglob("*")):
            if not f.is_file() or f.stat().st_size < 16:
                continue
            with f.open("rb") as fh:
                magic = fh.read(8)
            if magic == b"PEGAS001":
                blob = f.read_bytes()
                hlen = struct.unpack_from("<I", blob, 8)[0]
                header = json.loads(blob[12 : 12 + hlen].decode("utf-8"))
                raw_voxels = zlib.decompress(blob[12 + hlen :])
                return header, sha256_bytes(raw_voxels), len(blob)
    return None, None, 0


def _resolve_authoring_player(cfg: EngineConfig, override: Optional[Path]) -> Optional[Path]:
    if override is not None:
        p = program_file(override.resolve())
        return p if p.is_file() else None
    candidates: List[Path] = [
        cfg.home / "target/native/authoring/psychoengine-player",
        cfg.engine.resolve().parents[1] / "native/authoring/psychoengine-player",
    ]
    if cfg.is_rust:
        candidates.append(Path("/tmp/pe-rust-fluid-authoring/release/psychoengine-player"))
    else:
        candidates.append(Path("/Users/aster/Documents/PsychoEngine/target/native/authoring/psychoengine-player"))
    for cand in candidates:
        p = program_file(cand)
        if p.is_file() and os.access(p, os.X_OK):
            return p.resolve()
    return None


# Global map populated by CLI parser so SubsystemSpec callbacks can locate authoring players
AUTHORING_PLAYERS: Dict[str, Optional[Path]] = {"rust": None, "venom": None}


def _check_engine(ctx: BenchContext, cfg: EngineConfig) -> Tuple[bool, str]:
    av = cfg.availability()
    if not av["engine_ready"]:
        return False, f"engine binary missing: {av['engine']}"
    return True, "native CLI engine ready"


def _check_fluid_studio(ctx: BenchContext, cfg: EngineConfig) -> Tuple[bool, str]:
    av = cfg.availability()
    if not av["engine_ready"]:
        return False, f"engine binary missing: {av['engine']}"
    ap = _resolve_authoring_player(cfg, AUTHORING_PLAYERS.get(cfg.label))
    if ap is None:
        return (
            False,
            f"authoring player with fluid-studio missing for {cfg.label} "
            f"(pass --{cfg.label}-authoring-player or build target/native/authoring/psychoengine-player)",
        )
    return True, f"native CLI + GPU authoring player ready ({ap.name})"


def _await_fluid(client: EngineClient, answer: Dict[str, Any], timeout: float = 300.0) -> Tuple[Dict[str, Any], float]:
    """Wait for a fluid.* response if it returned a background job handle."""
    if "job" not in answer:
        return answer, 0.0
    t0 = time.perf_counter()
    deadline = time.monotonic() + timeout
    job_id = answer["job"]
    while True:
        rem_ms = int((deadline - time.monotonic()) * 1000)
        if rem_ms < 1:
            raise TimeoutError(f"[{client.cfg.label}] fluid job {job_id} timed out")
        st = client("job.wait", job=job_id, timeoutMs=min(rem_ms, 120000))
        if st.get("state") not in ("queued", "running"):
            if st.get("state") != "succeeded":
                raise RuntimeError(f"[{client.cfg.label}] fluid job {job_id} failed: {json.dumps(st)[:1200]}")
            return st["result"], (time.perf_counter() - t0) * 1000.0


# ===========================================================================
# 1. OCEAN WORKLOADS
# ===========================================================================

RUST_OCEAN_SCRIPT = """return {step(f){
  const o = f.plugin("ocean").methods
  if (f.tick === 1) {
    o.airflow("gust", {enabled: true, mean: [-8.0, 0.0, 2.0], gust: [-3.0, 0.0, 1.0], sourceTick: 1, responseTicks: 30, rain: 0.2})
  }
  if (f.tick === 20 || f.tick === 60 || f.tick === 100) {
    o.ripple("r" + f.tick, {point: [2.0, 1.0], amplitude: 0.45, radius: 0.8})
  }
  let hSum = 0.0, dSum = 0.0, wetCount = 0
  for (let i = 0; i < 8; i++) {
    const x = -12.0 + i * 3.5
    const s = o.surface({point: [x, 0.0, 2.0]})
    const smp = o.sample({point: [x, 0.0, -18.0]})
    if (s.wet) { wetCount += 1; hSum += s.height }
    if (smp.wet) { dSum += smp.waterDepth }
  }
  const st = o.status({})
  const fl = o.flow({})
  return {state: {
    wetCount,
    hSum: Math.round(hSum * 1000) / 1000,
    dSum: Math.round(dSum * 1000) / 1000,
    impulses: st.impulses || 0,
    hulls: st.hulls || 0,
    rocks: st.rocks || 0,
    windX: Math.round((fl.wind ? fl.wind[0] : 0) * 1000) / 1000,
  }}
}}"""

VENOM_OCEAN_SCRIPT = r"""@derive(std.Json)
pub struct State {
    pub wetCount: i32 = 0i32
    pub hSum: f64 = 0.0
    pub dSum: f64 = 0.0
    pub impulses: u32 = 0u32
    pub hulls: u32 = 0u32
    pub rocks: u32 = 0u32
    pub windX: f64 = 0.0
}
@derive(std.Json)
struct Air { enabled: bool, mean: [f32; 3], gust: [f32; 3], sourceTick: u32, responseTicks: u32, rain: f32 }
@derive(std.Json)
struct Rip { point: [f32; 2], amplitude: f32, radius: f32 }
@derive(std.Json)
struct At { point: [f32; 3] }
@derive(std.Json)
struct Surf { wet: bool, height: f32 }
@derive(std.Json)
struct Smp { wet: bool, waterDepth: f32 }
@derive(std.Json)
struct Stat { impulses: u32 = 0u32, hulls: u32 = 0u32, rocks: u32 = 0u32 }
@derive(std.Json)
struct Flw { wind: [f32; 3] = [0.0f32, 0.0f32, 0.0f32] }
@derive(std.Json)
struct Empty {}

pub fn step(mut s: State, mut f: pe.Frame) {
    let o = f.plugin("ocean")
    if f.tick == 1u32 {
        o.call(mut f, "gust", "airflow", Air { enabled: true, mean: [-8.0f32, 0.0f32, 2.0f32], gust: [-3.0f32, 0.0f32, 1.0f32], sourceTick: 1u32, responseTicks: 30u32, rain: 0.2f32 })
    }
    if f.tick == 20u32 || f.tick == 60u32 || f.tick == 100u32 {
        let t = f.tick
        o.call(mut f, "r${t}", "ripple", Rip { point: [2.0f32, 1.0f32], amplitude: 0.45f32, radius: 0.8f32 })
    }
    let h_sum: f64 = 0.0
    let d_sum: f64 = 0.0
    let wc: i32 = 0i32
    for i in 0u32..8u32 {
        let x = -12.0f32 + i.to_f32() * 3.5f32
        if o.query<At, Surf>(mut f, "surface", At { point: [x, 0.0f32, 2.0f32] }) is .Some(sr) {
            if sr.wet { wc += 1i32; h_sum += sr.height.to_f64() }
        }
        if o.query<At, Smp>(mut f, "sample", At { point: [x, 0.0f32, -18.0f32] }) is .Some(sm) {
            if sm.wet { d_sum += sm.waterDepth.to_f64() }
        }
    }
    s.wetCount = wc
    s.hSum = (h_sum * 1000.0).round() / 1000.0
    s.dSum = (d_sum * 1000.0).round() / 1000.0
    if o.query<Empty, Stat>(mut f, "status", Empty {}) is .Some(st) {
        s.impulses = st.impulses
        s.hulls = st.hulls
        s.rocks = st.rocks
    }
    if o.query<Empty, Flw>(mut f, "flow", Empty {}) is .Some(fl) {
        s.windX = (fl.wind[0u64].to_f64() * 1000.0).round() / 1000.0
    }
}
"""


def _run_ocean_sim(ctx: BenchContext, cfg: EngineConfig, sample_idx: int) -> SampleResult:
    total_ticks = 120 if ctx.quick else 240
    mid_tick = total_ticks // 2
    n_hulls = 16 if ctx.quick else 24
    n_pieces = 8 if ctx.quick else 16
    n_rocks = 8

    with safe_tempdir(prefix=f"bench-ocean-sim-{cfg.label}-") as tmp:
        work = Path(tmp)
        client = EngineClient(cfg, work / "state")
        project = work / "project"
        client("project.create", path=str(project), id="bench_ocean", template="blank", requestKey="new")
        opened = client("session.open", project=str(project), requestKey="open")
        client.session = opened["session"]
        rev = opened["revision"]

        desc, desc_meta = client.call_timed("ocean.describe")
        passage = desc["presets"]["passage"]

        wcfg, cfg_meta = client.call_timed(
            "water.configure",
            base=rev,
            value={
                "spectral": passage,
                "bodies": [
                    {
                        "id": "channel",
                        "kind": "river",
                        "points": [[-40, 0.35, -25], [40, 0.35, -25]],
                        "width": 12,
                        "speed": 1.6,
                    }
                ],
                "ripples": [
                    {"tick": 15, "point": [0, 0], "amplitude": 0.5, "radius": 1.2},
                    {"tick": 90, "point": [5, -5], "amplitude": 0.4, "radius": 1.0},
                ],
            },
            requestKey="wcfg",
        )
        rev = wcfg["revision"]

        ops: List[Dict[str, Any]] = [
            {"op": "terrain.configure", "value": {"form": "flat", "water": "dry", "elevation": -16}},
            {"op": "game.set", "field": "play.physics", "value": {"gravity": [0, -9.81, 0]}},
        ]
        for i in range(n_hulls):
            ops.append(
                {
                    "op": "create",
                    "id": f"hull_{i:02d}",
                    "at": [(i % 6 - 2.5) * 14.0, 16.0, (i // 6 - 1.5) * 12.0],
                    "components": {
                        "Driver": {},
                        "Body": {
                            "kind": "dynamic",
                            "shape": {"type": "box", "halfExtents": [4.0, 1.5, 1.8]},
                            "mass": 24000.0,
                            "canSleep": False,
                            "buoyancy": 0,
                            "terrain": False,
                            "velocity": [2.0, 0.0, 0.0],
                        },
                        "PluginData": {"ocean.Hull": {"drag": [0.25, 0.85, 0.9], "ballast": 0.6}},
                    },
                }
            )
        for i in range(n_pieces):
            ops.append(
                {
                    "op": "create",
                    "id": f"piece_{i:02d}",
                    "at": [(i % 8 - 3.5) * 4.0, 16.2, 24.0 + (i // 8) * 4.0],
                    "components": {
                        "Driver": {},
                        "Body": {
                            "kind": "dynamic",
                            "shape": {"type": "box", "halfExtents": [0.5, 0.35, 0.5]},
                            "mass": 120.0,
                            "canSleep": False,
                            "buoyancy": 0,
                            "terrain": False,
                        },
                        "PluginData": {
                            "ocean.Piece": {
                                "model": 1,
                                "column": [0.0, 0.0, 0.0, 0.7],
                                "halfExtents": [0.5, 0.35, 0.5],
                                "density": 1025.0,
                                "drag": [0.6, 0.6, 0.6],
                            }
                        },
                    },
                }
            )
        for i in range(n_rocks):
            ops.append(
                {
                    "op": "create",
                    "id": f"rock_{i:02d}",
                    "at": [(i - 3.5) * 7.0, 14.0, -10.0],
                    "components": {
                        "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": [1.5, 3.0, 1.5]}},
                        "PluginData": {"ocean.Rock": {"radius": 1.8, "top": 2.5}},
                    },
                }
            )
        rev = client("scene.patch", base=rev, ops=ops, requestKey="scene")["revision"]

        # Authoring-time water.sample on 16 points
        sample_pts = [[(i % 4 - 1.5) * 8.0, 0.0, (i // 4 - 1.5) * 8.0] for i in range(16)]
        ws_res, ws_meta = client.call_timed("water.sample", revision=rev, tick=60, points=sample_pts)

        # Pure simulation: run to midpoint, snapshot, run to end, restore midpoint, re-run to end
        run_id = client("run.start", revision=rev, seed=42, seat=0, requestKey="start")["run"]
        s1, s1_meta = client.call_timed(
            "run.step", run=run_id, expectedTick=0, ticks=mid_tick, requestKey="step1"
        )
        if s1.get("error"):
            raise RuntimeError(f"ocean step1 error: {s1}")
        snap, snap_meta = client.call_timed(
            "run.snapshot", run=run_id, expectedTick=mid_tick, requestKey="snap_mid"
        )
        snap_id = snap["snapshot"]
        s2, s2_meta = client.call_timed(
            "run.step", run=run_id, expectedTick=mid_tick, ticks=total_ticks - mid_tick, requestKey="step2"
        )
        if s2.get("error"):
            raise RuntimeError(f"ocean step2 error: {s2}")
        end_digest = str(s2["digest"])

        # Collect live water.query (32 pts across ocean + river) and all dynamic body poses
        query_pts = [[(i % 6 - 2.5) * 10.0, 0.0, (i // 6 - 1.5) * 10.0] for i in range(24)] + [
            [-30.0 + i * 8.0, 0.35, -25.0] for i in range(8)
        ]
        wq_res, wq_meta = client.call_timed("water.query", run=run_id, points=query_pts)
        actors = client("play.actors", run=run_id, limit=80)["rows"]
        poses = {
            r["id"]: [f32_exact(v) for v in (r["translation"] + r["rotation"] + r["velocity"] + r["angularVelocity"])]
            for r in sorted(actors, key=lambda row: row["id"])
            if r["id"].startswith(("hull_", "piece_"))
        }

        # Rollback verification: restore midpoint snapshot and re-step to end
        _, rest_meta = client.call_timed(
            "run.restore",
            run=run_id,
            expectedTick=total_ticks,
            snapshot=snap_id,
            requestKey="restore_mid",
        )
        s2_re, _ = client.call_timed(
            "run.step", run=run_id, expectedTick=mid_tick, ticks=total_ticks - mid_tick, requestKey="step2_replay"
        )
        rollback_ok = str(s2_re["digest"]) == end_digest

        step_total_ms = float(s1_meta["wall_ms"]) + float(s2_meta["wall_ms"])
        step_rss_max = max(int(s1_meta["max_rss_bytes"]), int(s2_meta["max_rss_bytes"]))
        return SampleResult(
            engine=cfg.label,
            sample_index=sample_idx,
            primary_value=step_total_ms,
            primary_unit="ms",
            metrics={
                "step_total_ms": step_total_ms,
                "step_ms_per_tick": step_total_ms / total_ticks,
                "water_configure_ms": float(cfg_meta["wall_ms"]),
                "water_sample_16_ms": float(ws_meta["wall_ms"]),
                "water_query_32_ms": float(wq_meta["wall_ms"]),
                "snapshot_restore_ms": float(snap_meta["wall_ms"]) + float(rest_meta["wall_ms"]),
                "ocean_describe_ms": float(desc_meta["wall_ms"]),
            },
            digests={
                "body_poses_exact_f32_sha256": sha256_json(poses),
                "water_sample_f32_sha256": sha256_json(canonical_f32_tree(ws_res.get("samples"))),
                "water_query_f32_sha256": sha256_json(canonical_f32_tree(wq_res.get("samples"))),
                "rollback_deterministic": str(rollback_ok),
            },
            engine_specific_digests={"run_digest": end_digest},
            memory_bytes={"native_rss_max": client.max_rss_bytes, "step_rss_max": step_rss_max},
            notes={
                "ticks": total_ticks,
                "hulls": n_hulls,
                "pieces": n_pieces,
                "rocks": n_rocks,
                "hull_00_pos": poses.get("hull_00", [])[:3],
            },
        )


def _run_ocean_script(ctx: BenchContext, cfg: EngineConfig, sample_idx: int) -> SampleResult:
    ticks = 90 if ctx.quick else 180
    src = RUST_OCEAN_SCRIPT if cfg.is_rust else VENOM_OCEAN_SCRIPT
    with safe_tempdir(prefix=f"bench-ocean-scr-{cfg.label}-") as tmp:
        work = Path(tmp)
        client = EngineClient(cfg, work / "state")
        project = work / "project"
        client("project.create", path=str(project), id="bench_ocean_scr", template="blank", requestKey="new")
        opened = client("session.open", project=str(project), requestKey="open")
        client.session = opened["session"]
        rev = opened["revision"]

        desc = client("ocean.describe")
        rev = client(
            "water.configure",
            base=rev,
            value={
                "spectral": desc["presets"]["passage"],
                "bodies": [
                    {"id": "channel", "kind": "river", "points": [[-30, 0.35, -18], [30, 0.35, -18]], "width": 10, "speed": 1.2}
                ],
            },
            requestKey="wcfg",
        )["revision"]
        ops: List[Dict[str, Any]] = [
            {"op": "terrain.configure", "value": {"form": "flat", "water": "dry", "elevation": -14}},
            {"op": "game.set", "field": "play.physics", "value": {"gravity": [0, -9.81, 0]}},
            {"op": "game.set", "field": "rules", "value": "game"},
            {"op": "script.set", "id": "game", "source": src},
        ]
        for i in range(16):
            ops.append(
                {
                    "op": "create",
                    "id": f"hull_{i:02d}",
                    "at": [(i % 4 - 1.5) * 14.0, 14.0, (i // 4 - 1.5) * 10.0],
                    "components": {
                        "Driver": {},
                        "Body": {
                            "kind": "dynamic",
                            "shape": {"type": "box", "halfExtents": [4.0, 1.5, 1.8]},
                            "mass": 24000.0,
                            "canSleep": False,
                            "buoyancy": 0,
                            "terrain": False,
                            "velocity": [2.5, 0.0, 0.0],
                        },
                        "PluginData": {"ocean.Hull": {"drag": [0.25, 0.85, 0.9], "ballast": 0.6}},
                    },
                }
            )
        for i in range(8):
            ops.append(
                {
                    "op": "create",
                    "id": f"piece_{i:02d}",
                    "at": [-10.0 + i * 2.8, 14.2, 18.0],
                    "components": {
                        "Driver": {},
                        "Body": {
                            "kind": "dynamic",
                            "shape": {"type": "box", "halfExtents": [0.5, 0.35, 0.5]},
                            "mass": 120.0,
                            "canSleep": False,
                            "buoyancy": 0,
                            "terrain": False,
                        },
                        "PluginData": {
                            "ocean.Piece": {
                                "model": 1,
                                "column": [0.0, 0.0, 0.0, 0.7],
                                "halfExtents": [0.5, 0.35, 0.5],
                                "density": 1025.0,
                                "drag": [0.6, 0.6, 0.6],
                            }
                        },
                    },
                }
            )
        for i in range(4):
            ops.append(
                {
                    "op": "create",
                    "id": f"rock_{i:02d}",
                    "at": [-9.0 + i * 6.0, 12.0, -8.0],
                    "components": {
                        "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": [1.5, 3.0, 1.5]}},
                        "PluginData": {"ocean.Rock": {"radius": 1.8, "top": 2.5}},
                    },
                }
            )
        rev = client("scene.patch", base=rev, ops=ops, requestKey="scene")["revision"]
        run_id = client("run.start", revision=rev, seed=42, seat=0, requestKey="start")["run"]
        step, step_meta = client.call_timed("run.step", run=run_id, expectedTick=0, ticks=ticks, requestKey="step")
        if step.get("error"):
            raise RuntimeError(f"ocean_script error: {step}")
        state = client("play.inspect", run=run_id).get("state") or {}
        h0 = client("play.actors", run=run_id, id="hull_00")["rows"][0]
        p0 = client("play.actors", run=run_id, id="piece_00")["rows"][0]
        return SampleResult(
            engine=cfg.label,
            sample_index=sample_idx,
            primary_value=float(step_meta["wall_ms"]),
            primary_unit="ms",
            metrics={
                "step_total_ms": float(step_meta["wall_ms"]),
                "step_ms_per_tick": float(step_meta["wall_ms"]) / ticks,
            },
            digests={
                "script_state_sha256": sha256_json(canonical_f32_tree(state, ndigits=3)),
                "hero_poses_f32_sha256": sha256_json(
                    {
                        "hull_00": [f32_exact(x) for x in h0["translation"] + h0["rotation"]],
                        "piece_00": [f32_exact(x) for x in p0["translation"] + p0["rotation"]],
                    }
                ),
            },
            engine_specific_digests={"run_digest": str(step["digest"])},
            memory_bytes={"native_rss_max": client.max_rss_bytes, "step_rss_max": int(step_meta["max_rss_bytes"])},
            notes={"ticks": ticks, "state": state},
        )


# ===========================================================================
# 2. ATMOSPHERE WORKLOADS
# ===========================================================================

RUST_ATMO_SCRIPT = """return {step(f){
  const w = f.plugin("atmosphere").methods
  if (f.tick === 1) {
    w.configure("cfg", {seed: 73, layers: 2, lanes: 255, windAxis: [1, 0, 0], resolution: [12, 6, 12], center: [0, 30, 0], span: [160, 60, 160]})
    w.setRegion("r1", {id: 1, mask: 262164, priority: 10, center: [-45, 20, 0], radii: [55, 30, 55], fade: 15, rain: 0.9, wind: [14, 0, 4], gust: [3.5, 0.4, 1.5], turbulence: 0.6})
    w.setRegion("r2", {id: 2, mask: 262164, priority: 5, center: [55, 15, 10], radii: [35, 25, 35], fade: 12, snow: 0.6, wind: [-6, 0, 8]})
    w.setCloud("c1", {id: 10, center: [0, 60, 0], extent: [120, 30, 120], coverage: 0.75, density: 0.65, drift: [4, 0, 1]})
    w.setSurface("s1", {id: 20, center: [22, 0, 0], radii: [10, 4, 10], shelter: true, wetness: 0.1})
    w.transition("t1", {id: 1, cloud: false, field: 8192, value: [15, 20, 0], duration: 120, easing: 1})
    w.strike("b1", {id: 5, startTick: 10, point: [0, 0, -20], height: 80, intensity: 0.9, attack: 2, decay: 16, seed: 11, listener: [343, 0, -20], speed: 343, lightLumens: 120000})
  }
  const s0 = w.sample({point: [0, 2, 0]})
  const s1 = w.sample({point: [22, 2, 0]})
  const s2 = w.sample({point: [55, 2, 10]})
  const fld = w.field({point: [0, 10, 0]})
  const ev = w.events({})
  const bdg = w.budget({})
  return {state: {
    rain0: Math.round(s0.rain * 10000) / 10000,
    wind0x: Math.round(s0.wind[0] * 1000) / 1000,
    sheltered1: !!s1.sheltered,
    snow2: Math.round(s2.snow * 10000) / 10000,
    fldRain: Math.round(fld.rain * 10000) / 10000,
    evFound: !!ev.found,
    thunderDelay: ev.found ? (ev.thunderTick - ev.tick) : 0,
    regions: bdg.regions || 0,
    clouds: bdg.clouds || 0,
  }}
}}"""

VENOM_ATMO_SCRIPT = r"""@derive(std.Json)
pub struct State {
    pub rain0: f64 = 0.0
    pub wind0x: f64 = 0.0
    pub sheltered1: bool = false
    pub snow2: f64 = 0.0
    pub fldRain: f64 = 0.0
    pub evFound: bool = false
    pub thunderDelay: u32 = 0u32
    pub regions: u32 = 0u32
    pub clouds: u32 = 0u32
}
@derive(std.Json)
struct Cfg { seed: u32, layers: u32, lanes: u32, windAxis: [f32; 3], resolution: [u32; 3], center: [f32; 3], span: [f32; 3] }
@derive(std.Json)
struct Reg1 { id: u32, mask: u32, priority: i32, center: [f32; 3], radii: [f32; 3], fade: f32, rain: f32, wind: [f32; 3], gust: [f32; 3], turbulence: f32 }
@derive(std.Json)
struct Reg2 { id: u32, mask: u32, priority: i32, center: [f32; 3], radii: [f32; 3], fade: f32, snow: f32, wind: [f32; 3] }
@derive(std.Json)
struct Cld { id: u32, center: [f32; 3], extent: [f32; 3], coverage: f32, density: f32, drift: [f32; 3] }
@derive(std.Json)
struct Surf { id: u32, center: [f32; 3], radii: [f32; 3], shelter: bool, wetness: f32 }
@derive(std.Json)
struct Trans { id: u32, cloud: bool, field: u32, value: [f32; 3], duration: u32, easing: u32 }
@derive(std.Json)
struct Bolt { id: u32, startTick: u32, point: [f32; 3], height: f32, intensity: f32, attack: u32, decay: u32, seed: u32, listener: [f32; 3], speed: f32, lightLumens: f32 }
@derive(std.Json)
struct At { point: [f32; 3] }
@derive(std.Json)
struct Sample { rain: f32, snow: f32, wind: [f32; 3], sheltered: bool }
@derive(std.Json)
struct Field { rain: f32 }
@derive(std.Json)
struct Events { found: bool, tick: u32, thunderTick: u32 }
@derive(std.Json)
struct Budget { regions: u32 = 0u32, clouds: u32 = 0u32 }
@derive(std.Json)
struct All {}

priv fn r4(x: f64) -> f64 { (x * 10000.0).round() / 10000.0 }
priv fn r3(x: f64) -> f64 { (x * 1000.0).round() / 1000.0 }

pub fn step(mut s: State, mut f: pe.Frame) {
    let w = f.plugin("atmosphere")
    if f.tick == 1u32 {
        w.call(mut f, "cfg", "configure", Cfg { seed: 73u32, layers: 2u32, lanes: 255u32, windAxis: [1.0f32, 0.0f32, 0.0f32], resolution: [12u32, 6u32, 12u32], center: [0.0f32, 30.0f32, 0.0f32], span: [160.0f32, 60.0f32, 160.0f32] })
        w.call(mut f, "r1", "setRegion", Reg1 { id: 1u32, mask: 262164u32, priority: 10i32, center: [-45.0f32, 20.0f32, 0.0f32], radii: [55.0f32, 30.0f32, 55.0f32], fade: 15.0f32, rain: 0.9f32, wind: [14.0f32, 0.0f32, 4.0f32], gust: [3.5f32, 0.4f32, 1.5f32], turbulence: 0.6f32 })
        w.call(mut f, "r2", "setRegion", Reg2 { id: 2u32, mask: 262164u32, priority: 5i32, center: [55.0f32, 15.0f32, 10.0f32], radii: [35.0f32, 25.0f32, 35.0f32], fade: 12.0f32, snow: 0.6f32, wind: [-6.0f32, 0.0f32, 8.0f32] })
        w.call(mut f, "c1", "setCloud", Cld { id: 10u32, center: [0.0f32, 60.0f32, 0.0f32], extent: [120.0f32, 30.0f32, 120.0f32], coverage: 0.75f32, density: 0.65f32, drift: [4.0f32, 0.0f32, 1.0f32] })
        w.call(mut f, "s1", "setSurface", Surf { id: 20u32, center: [22.0f32, 0.0f32, 0.0f32], radii: [10.0f32, 4.0f32, 10.0f32], shelter: true, wetness: 0.1f32 })
        w.call(mut f, "t1", "transition", Trans { id: 1u32, cloud: false, field: 8192u32, value: [15.0f32, 20.0f32, 0.0f32], duration: 120u32, easing: 1u32 })
        w.call(mut f, "b1", "strike", Bolt { id: 5u32, startTick: 10u32, point: [0.0f32, 0.0f32, -20.0f32], height: 80.0f32, intensity: 0.9f32, attack: 2u32, decay: 16u32, seed: 11u32, listener: [343.0f32, 0.0f32, -20.0f32], speed: 343.0f32, lightLumens: 120000.0f32 })
    }
    if w.query<At, Sample>(mut f, "sample", At { point: [0.0f32, 2.0f32, 0.0f32] }) is .Some(s0) {
        s.rain0 = r4(s0.rain.to_f64())
        s.wind0x = r3(s0.wind[0u64].to_f64())
    }
    if w.query<At, Sample>(mut f, "sample", At { point: [22.0f32, 2.0f32, 0.0f32] }) is .Some(s1) {
        s.sheltered1 = s1.sheltered
    }
    if w.query<At, Sample>(mut f, "sample", At { point: [55.0f32, 2.0f32, 10.0f32] }) is .Some(s2) {
        s.snow2 = r4(s2.snow.to_f64())
    }
    if w.query<At, Field>(mut f, "field", At { point: [0.0f32, 10.0f32, 0.0f32] }) is .Some(fld) {
        s.fldRain = r4(fld.rain.to_f64())
    }
    if w.query<All, Events>(mut f, "events", All {}) is .Some(ev) {
        s.evFound = ev.found
        s.thunderDelay = if ev.found { ev.thunderTick - ev.tick } else { 0u32 }
    }
    if w.query<All, Budget>(mut f, "budget", All {}) is .Some(bdg) {
        s.regions = bdg.regions
        s.clouds = bdg.clouds
    }
}
"""


def _run_atmosphere_sim(ctx: BenchContext, cfg: EngineConfig, sample_idx: int) -> SampleResult:
    total_ticks = 120 if ctx.quick else 240
    mid_tick = total_ticks // 2

    with safe_tempdir(prefix=f"bench-atmo-sim-{cfg.label}-") as tmp:
        work = Path(tmp)
        client = EngineClient(cfg, work / "state")
        project = work / "project"
        client("project.create", path=str(project), id="bench_atmo", template="blank", requestKey="new")
        opened = client("session.open", project=str(project), requestKey="open")
        client.session = opened["session"]
        rev = opened["revision"]

        # 1. Authoring cooker pipeline
        created, m_cr = client.call_timed("atmosphere.create", preset="harbour")
        deck = created["source"]
        edited, m_ed = client.call_timed(
            "atmosphere.edit",
            source=deck,
            appendStrike={
                "issue": 620,
                "id": 99,
                "point": [12, 0, -25],
                "height": 85,
                "intensity": 0.9,
                "attack": 2,
                "decay": 18,
                "seed": 19,
            },
        )
        deck2 = edited["source"]
        val, m_val = client.call_timed("atmosphere.validate", source=deck2)
        frames, m_fr = client.call_timed("atmosphere.frames", source=deck2, ticks=[1, 60, 120, 300, 600])
        comp, m_cp = client.call_timed("atmosphere.compile", source=deck2, start=1, count=32, layers=2)
        tl, m_tl = client.call_timed("atmosphere.timeline", source=deck2, listener=[12, 2, 318])
        cooker_ms = sum(m["wall_ms"] for m in (m_cr, m_ed, m_val, m_fr, m_cp, m_tl))

        # 2. Pure-sim dynamic 16x8x16 climate grid (2,048 cells) + 8 regions + 4 clouds + 4 surfaces + 2 strikes
        rev = client(
            "atmosphere.configure",
            base=rev,
            value={
                "seed": 73,
                "layers": 2,
                "lanes": 255,
                "windAxis": [1, 0, 0],
                "center": [0, 40, 0],
                "span": [160, 80, 160],
                "resolution": [12, 6, 12] if ctx.quick else [16, 8, 16],
            },
            requestKey="acfg",
        )["revision"]

        ops: List[Dict[str, Any]] = [{"op": "terrain.configure", "value": {"form": "flat", "water": "dry"}}]
        for i in range(8):
            ops.append(
                {
                    "op": "create",
                    "id": f"reg_{i}",
                    "at": [(i - 3.5) * 18.0, 20.0, (i % 2 - 0.5) * 30.0],
                    "components": {
                        "PluginData": {
                            "atmosphere.WeatherRegion": {
                                "id": 10 + i,
                                "shape": (i % 3) + 1,
                                "radii": [35.0, 25.0, 35.0],
                                "priority": i,
                                "fade": 10.0,
                                "offset": [0, 0, 0],
                                "follow": False,
                                "orient": False,
                                "rain": 0.4 + 0.05 * i,
                                "wind": [8.0 + i, 0.0, -3.0 + i],
                                "gust": [3.0, 0.5, 2.0],
                                "turbulence": 0.7,
                            }
                        }
                    },
                }
            )
        for i in range(4):
            ops.append(
                {
                    "op": "create",
                    "id": f"cld_{i}",
                    "at": [(i - 1.5) * 35.0, 50.0, 0.0],
                    "components": {
                        "PluginData": {
                            "atmosphere.CloudVolume": {
                                "id": 50 + i,
                                "extent": [60.0, 25.0, 60.0],
                                "shape": (i % 4) + 1,
                                "seed": 10 + i,
                                "coverage": 0.7,
                                "density": 0.8,
                                "anvil": 0.3,
                                "erosion": 0.4,
                                "softness": 0.5,
                                "deformation": 0.5,
                                "drift": [5.0, 0.0, 1.5],
                                "shadow": 0.6,
                                "procedural": True,
                                "layer": (i % 2) + 1,
                                "offset": [0, 0, 0],
                                "follow": False,
                            }
                        }
                    },
                }
            )
        for i in range(4):
            ops.append(
                {
                    "op": "create",
                    "id": f"surf_{i}",
                    "at": [(i - 1.5) * 20.0, 0.0, 0.0],
                    "components": {
                        "PluginData": {
                            "atmosphere.SurfaceReceiver": {
                                "id": 80 + i,
                                "radii": [10.0, 4.0, 10.0],
                                "wetness": 0.8,
                                "standing": 0.2,
                                "snowCover": 0.1,
                                "shelter": (i % 2 == 0),
                                "offset": [0, 0, 0],
                                "follow": False,
                                "orient": False,
                            }
                        }
                    },
                }
            )
        for i in range(2):
            ops.append(
                {
                    "op": "create",
                    "id": f"bolt_{i}",
                    "at": [10.0 * i, 0.0, -15.0],
                    "components": {
                        "PluginData": {
                            "atmosphere.LightningAnchor": {
                                "id": 100 + i,
                                "startTick": 20 + i * 80,
                                "height": 80.0,
                                "intensity": 0.9,
                                "attack": 2,
                                "decay": 18,
                                "seed": 7 + i,
                                "speed": 343.0,
                                "cue": 0,
                                "lightLumens": 120000.0,
                                "lightRadius": 50.0,
                                "offset": [0, 0, 0],
                            }
                        }
                    },
                }
            )
        rev = client("scene.patch", base=rev, ops=ops, requestKey="scene")["revision"]

        run_id = client("run.start", revision=rev, seed=7, seat=0, requestKey="start")["run"]
        s1, s1_meta = client.call_timed("run.step", run=run_id, expectedTick=0, ticks=mid_tick, requestKey="step1")
        snap, snap_meta = client.call_timed("run.snapshot", run=run_id, expectedTick=mid_tick, requestKey="snap")
        s2, s2_meta = client.call_timed(
            "run.step", run=run_id, expectedTick=mid_tick, ticks=total_ticks - mid_tick, requestKey="step2"
        )
        end_digest = str(s2["digest"])

        # Rollback verification
        _, rest_meta = client.call_timed(
            "run.restore",
            run=run_id,
            expectedTick=total_ticks,
            snapshot=snap["snapshot"],
            requestKey="restore",
        )
        s2_re, _ = client.call_timed(
            "run.step", run=run_id, expectedTick=mid_tick, ticks=total_ticks - mid_tick, requestKey="step2_re"
        )
        rollback_ok = str(s2_re["digest"]) == end_digest

        # 64-point 3D atmosphere.sample batch
        sample_pts = [
            [(ix - 1.5) * 24.0, 2.0 + iy * 16.0, (iz - 1.5) * 24.0]
            for ix in range(4)
            for iy in range(4)
            for iz in range(4)
        ]
        asamp, asamp_meta = client.call_timed("atmosphere.sample", revision=rev, tick=total_ticks, points=sample_pts)

        step_total_ms = float(s1_meta["wall_ms"]) + float(s2_meta["wall_ms"])
        step_rss_max = max(int(s1_meta["max_rss_bytes"]), int(s2_meta["max_rss_bytes"]))
        return SampleResult(
            engine=cfg.label,
            sample_index=sample_idx,
            primary_value=step_total_ms,
            primary_unit="ms",
            metrics={
                "step_total_ms": step_total_ms,
                "step_ms_per_tick": step_total_ms / total_ticks,
                "cooker_pipeline_ms": float(cooker_ms),
                "atmosphere_sample_64_ms": float(asamp_meta["wall_ms"]),
                "snapshot_restore_ms": float(snap_meta["wall_ms"]) + float(rest_meta["wall_ms"]),
            },
            digests={
                "run_digest_exact": end_digest,
                "atmosphere_sample_64_sha256": sha256_json(canonical_f32_tree(asamp.get("samples"))),
                "cooker_frames_sha256": sha256_json(canonical_f32_tree(frames.get("frames"), ndigits=4)),
                "cooker_timeline_strikes": str(len(tl.get("strikes") or [])),
                "cooker_valid": str(bool(val.get("ok"))),
                "cooker_calls": str(len((comp.get("plan") or comp).get("calls") or [])),
                "rollback_deterministic": str(rollback_ok),
            },
            memory_bytes={"native_rss_max": client.max_rss_bytes, "step_rss_max": step_rss_max},
            notes={"ticks": total_ticks},
        )


def _run_atmosphere_script(ctx: BenchContext, cfg: EngineConfig, sample_idx: int) -> SampleResult:
    ticks = 90 if ctx.quick else 180
    src = RUST_ATMO_SCRIPT if cfg.is_rust else VENOM_ATMO_SCRIPT
    with safe_tempdir(prefix=f"bench-atmo-scr-{cfg.label}-") as tmp:
        work = Path(tmp)
        client = EngineClient(cfg, work / "state")
        project = work / "project"
        client("project.create", path=str(project), id="bench_atmo_scr", template="blank", requestKey="new")
        opened = client("session.open", project=str(project), requestKey="open")
        client.session = opened["session"]
        rev = client("atmosphere.configure", base=opened["revision"], value={}, requestKey="acfg")["revision"]
        rev = client(
            "scene.patch",
            base=rev,
            requestKey="scene",
            ops=[
                {"op": "terrain.configure", "value": {"form": "flat", "water": "dry"}},
                {"op": "game.set", "field": "rules", "value": "game"},
                {"op": "script.set", "id": "game", "source": src},
            ],
        )["revision"]
        run_id = client("run.start", revision=rev, seed=7, seat=0, requestKey="start")["run"]
        step, step_meta = client.call_timed("run.step", run=run_id, expectedTick=0, ticks=ticks, requestKey="step")
        if step.get("error"):
            raise RuntimeError(f"atmosphere_script error: {step}")
        state = client("play.inspect", run=run_id).get("state") or {}
        return SampleResult(
            engine=cfg.label,
            sample_index=sample_idx,
            primary_value=float(step_meta["wall_ms"]),
            primary_unit="ms",
            metrics={
                "step_total_ms": float(step_meta["wall_ms"]),
                "step_ms_per_tick": float(step_meta["wall_ms"]) / ticks,
            },
            digests={
                "script_state_sha256": sha256_json(canonical_f32_tree(state, ndigits=4)),
            },
            engine_specific_digests={"run_digest": str(step["digest"])},
            memory_bytes={"native_rss_max": client.max_rss_bytes, "step_rss_max": int(step_meta["max_rss_bytes"])},
            notes={"ticks": ticks, "state": state},
        )


# ===========================================================================
# 3. FLUIDS WORKLOADS
# ===========================================================================


def _fluids_pure_scripts(quick: bool, ticks: int) -> Tuple[str, str]:
    g3 = [12, 12, 12] if quick else [16, 16, 16]
    sh = [16, 1, 16] if quick else [24, 1, 24]
    fl = [8, 8, 8] if quick else [10, 10, 10]
    fp = 192 if quick else 320
    g2 = [24, 24, 1] if quick else [32, 32, 1]

    rust_src = f"""return {{step(f){{
  const fl = f.plugin("fluids").methods
  if (f.tick === 1) {{
    fl.create("r1", {{region: 1, solver: 2, material: 11212505, mode: 3, resolution: {g3}, size: [4.0, 4.0, 4.0], center: [0, 2.0, 0], seed: 41, openFaces: 8, maxSpeed: 7}})
    fl.material("m1", {{region: 1, density: 0.74, viscosity: 3e-5, tint: [0.23, 0.185, 0.142], extinction: 3.25, ior: 1, emission: 5.4, dissipation: 0.24, cooling: 1.63, buoyancy: 4.1, vorticity: 1.05}})
    fl.emitter("em1", {{region: 1, id: 1, center: [0, 0.3, 0], flowM3s: 2.3, velocity: [0, 2.1, 0], heat: 1}})
    fl.collider("col1", {{region: 1, id: 1, target: "baffle", half: [0.5, 0.2, 0.5]}})
    fl.boundary("bnd1", {{region: 1, provider: 1, wind: [0.85, 0, 0.25], stamp: 1}})
    fl.create("r2", {{region: 2, solver: 3, material: 13015568, mode: 3, resolution: {sh}, size: [8.0, 2.0, 8.0], center: [10, 1.0, 0], seed: 41, initialVolume: 18.0}})
    fl.material("m2", {{region: 2, density: 1000, viscosity: 1e-6, tint: [0.048, 0.35, 0.48], extinction: 0.66, ior: 1.333, emission: 0}})
    fl.emitter("em2", {{region: 2, id: 2, center: [8.5, 0.3, 0], flowM3s: 0.8, shape: 2, half: [0.8, 0.4, 0.8]}})
    fl.drain("dr2", {{region: 2, id: 3, center: [11.5, 0.3, 0], flowM3s: 0.3, shape: 2, half: [0.6, 0.4, 0.6]}})
    fl.watch("w2", {{region: 2, id: 4, center: [10, 0.25, 0], half: [0.8, 0.2, 0.8]}})
    fl.create("r3", {{region: 3, solver: 5, material: 13015568, mode: 3, resolution: {fl}, size: [3.2, 3.2, 3.2], center: [-10, 1.6, 0], seed: 41, particles: {fp}, initialVolume: 1.5, returnTicks: 40}})
    fl.material("m3", {{region: 3, density: 1000, viscosity: 1e-6, tint: [0.048, 0.35, 0.48], extinction: 0.66, ior: 1.333, emission: 0}})
    fl.emitter("em3", {{region: 3, id: 5, center: [-10.4, 0.4, 0], flowM3s: 0.04, velocity: [1.1, 4.2, 0.2], supply: 1}})
    fl.field("fld3", {{region: 3, id: 6, kind: 9, center: [-10, 1.6, 0], half: [1.5, 1.5, 1.5], axis: [0, 1, 0], strength: 6.0, falloff: 0.5}})
    fl.create("r4", {{region: 4, solver: 1, material: 3516890, mode: 3, resolution: {g2}, size: [6.4, 6.4, 0.54], center: [0, 3.2, -10], seed: 41}})
    fl.material("m4", {{region: 4, density: 0.78, viscosity: 1e-5, tint: [0.126, 0.23, 0.948], extinction: 3.45, ior: 1, emission: 1.8, cooling: 0.44, buoyancy: 0.4, dissipation: 0.57, vorticity: 0.8}})
    fl.emitter("em4", {{region: 4, id: 7, center: [0.8, 2.2, -10], flowM3s: 0.6, velocity: [0, 1.9, 0], heat: 1}})
    fl.field("fld4", {{region: 4, id: 8, kind: 9, center: [0, 3.2, -10], half: [2.8, 2.8, 1.0], axis: [0, 0, 1], strength: 8.5, falloff: 0.5}})
  }}
  let acc = f.state.acc || 0, rej = f.state.rej || 0
  if (f.tick === 2) {{
    for (const [k, v] of Object.entries(f.results)) {{ if (v.accepted) acc++; else rej++; }}
    return {{state: {{...f.state, acc, rej}}}}
  }}
  if (f.tick !== {ticks}) return {{}}
  const v2 = fl.volume({{region: 2}}), v3 = fl.volume({{region: 3}})
  const s1 = fl.sample({{region: 1, point: [0, 1.2, 0]}})
  const s4 = fl.sample({{region: 4, point: [0.8, 2.6, -10]}})
  const vis = fl.visibility({{region: 1, start: [-1.8, 1.2, 0], end: [1.8, 1.2, 0], steps: 16}})
  const fa = fl.fieldAt({{region: 3, point: [-9.5, 1.6, 0], id: 6}})
  const c2 = fl.contact({{region: 2, id: 4}})
  return {{state: {{
    acc, rej,
    r2Vol: Math.round((v2.contained||0)*10000)/10000,
    r3Vol: Math.round((v3.contained||0)*10000)/10000,
    s1Heat: Math.round((s1.heat||0)*10000)/10000,
    s4Heat: Math.round((s4.heat||0)*10000)/10000,
    vis: Math.round((vis.transmittance||0)*10000)/10000,
    faZ: Math.round(((fa.acceleration && fa.acceleration[2])||0)*1000)/1000,
    c2Wet: !!(c2.contact || c2.submerged || c2.wet),
  }}}}
}}}}"""

    g3_s = json.dumps(g3, separators=(",", ":"))
    sh_s = json.dumps(sh, separators=(",", ":"))
    fl_s = json.dumps(fl, separators=(",", ":"))
    g2_s = json.dumps(g2, separators=(",", ":"))

    venom_src = f"""@derive(std.Json)
pub struct State {{
    pub acc: i32 = 0i32
    pub rej: i32 = 0i32
    pub r2Vol: f64 = 0.0
    pub r3Vol: f64 = 0.0
    pub s1Heat: f64 = 0.0
    pub s4Heat: f64 = 0.0
    pub vis: f64 = 0.0
    pub faZ: f64 = 0.0
    pub c2Wet: bool = false
}}
priv fn jv(s: str) -> std.json.Value {{ std.json.Value.parse(s) catch {{ _ => .Null }} }}
priv fn num(v: std.json.Value, k: str) -> f64 {{ (v.get(k) catch {{ _ => .Null }}).as_f64() ?? 0.0 }}
priv fn r4(x: f64) -> f64 {{ (x * 10000.0).round() / 10000.0 }}
priv fn r3(x: f64) -> f64 {{ (x * 1000.0).round() / 1000.0 }}
pub fn step(mut s: State, mut f: pe.Frame) {{
    let fl = f.plugin("fluids")
    if f.tick == 1u32 {{
        fl.call(mut f, "r1", "create", jv("{{\\"region\\":1,\\"solver\\":2,\\"material\\":11212505,\\"mode\\":3,\\"resolution\\":{g3_s},\\"size\\":[4.0,4.0,4.0],\\"center\\":[0,2.0,0],\\"seed\\":41,\\"openFaces\\":8,\\"maxSpeed\\":7}}"))
        fl.call(mut f, "m1", "material", jv("{{\\"region\\":1,\\"density\\":0.74,\\"viscosity\\":0.00003,\\"tint\\":[0.23,0.185,0.142],\\"extinction\\":3.25,\\"ior\\":1,\\"emission\\":5.4,\\"dissipation\\":0.24,\\"cooling\\":1.63,\\"buoyancy\\":4.1,\\"vorticity\\":1.05}}"))
        fl.call(mut f, "em1", "emitter", jv("{{\\"region\\":1,\\"id\\":1,\\"center\\":[0,0.3,0],\\"flowM3s\\":2.3,\\"velocity\\":[0,2.1,0],\\"heat\\":1}}"))
        fl.call(mut f, "col1", "collider", jv("{{\\"region\\":1,\\"id\\":1,\\"target\\":\\"baffle\\",\\"half\\":[0.5,0.2,0.5]}}"))
        fl.call(mut f, "bnd1", "boundary", jv("{{\\"region\\":1,\\"provider\\":1,\\"wind\\":[0.85,0,0.25],\\"stamp\\":1}}"))
        fl.call(mut f, "r2", "create", jv("{{\\"region\\":2,\\"solver\\":3,\\"material\\":13015568,\\"mode\\":3,\\"resolution\\":{sh_s},\\"size\\":[8.0,2.0,8.0],\\"center\\":[10,1.0,0],\\"seed\\":41,\\"initialVolume\\":18.0}}"))
        fl.call(mut f, "m2", "material", jv("{{\\"region\\":2,\\"density\\":1000,\\"viscosity\\":0.000001,\\"tint\\":[0.048,0.35,0.48],\\"extinction\\":0.66,\\"ior\\":1.333,\\"emission\\":0}}"))
        fl.call(mut f, "em2", "emitter", jv("{{\\"region\\":2,\\"id\\":2,\\"center\\":[8.5,0.3,0],\\"flowM3s\\":0.8,\\"shape\\":2,\\"half\\":[0.8,0.4,0.8]}}"))
        fl.call(mut f, "dr2", "drain", jv("{{\\"region\\":2,\\"id\\":3,\\"center\\":[11.5,0.3,0],\\"flowM3s\\":0.3,\\"shape\\":2,\\"half\\":[0.6,0.4,0.6]}}"))
        fl.call(mut f, "w2", "watch", jv("{{\\"region\\":2,\\"id\\":4,\\"center\\":[10,0.25,0],\\"half\\":[0.8,0.2,0.8]}}"))
        fl.call(mut f, "r3", "create", jv("{{\\"region\\":3,\\"solver\\":5,\\"material\\":13015568,\\"mode\\":3,\\"resolution\\":{fl_s},\\"size\\":[3.2,3.2,3.2],\\"center\\":[-10,1.6,0],\\"seed\\":41,\\"particles\\":{fp},\\"initialVolume\\":1.5,\\"returnTicks\\":40}}"))
        fl.call(mut f, "m3", "material", jv("{{\\"region\\":3,\\"density\\":1000,\\"viscosity\\":0.000001,\\"tint\\":[0.048,0.35,0.48],\\"extinction\\":0.66,\\"ior\\":1.333,\\"emission\\":0}}"))
        fl.call(mut f, "em3", "emitter", jv("{{\\"region\\":3,\\"id\\":5,\\"center\\":[-10.4,0.4,0],\\"flowM3s\\":0.04,\\"velocity\\":[1.1,4.2,0.2],\\"supply\\":1}}"))
        fl.call(mut f, "fld3", "field", jv("{{\\"region\\":3,\\"id\\":6,\\"kind\\":9,\\"center\\":[-10,1.6,0],\\"half\\":[1.5,1.5,1.5],\\"axis\\":[0,1,0],\\"strength\\":6.0,\\"falloff\\":0.5}}"))
        fl.call(mut f, "r4", "create", jv("{{\\"region\\":4,\\"solver\\":1,\\"material\\":3516890,\\"mode\\":3,\\"resolution\\":{g2_s},\\"size\\":[6.4,6.4,0.54],\\"center\\":[0,3.2,-10],\\"seed\\":41}}"))
        fl.call(mut f, "m4", "material", jv("{{\\"region\\":4,\\"density\\":0.78,\\"viscosity\\":0.00001,\\"tint\\":[0.126,0.23,0.948],\\"extinction\\":3.45,\\"ior\\":1,\\"emission\\":1.8,\\"cooling\\":0.44,\\"buoyancy\\":0.4,\\"dissipation\\":0.57,\\"vorticity\\":0.8}}"))
        fl.call(mut f, "em4", "emitter", jv("{{\\"region\\":4,\\"id\\":7,\\"center\\":[0.8,2.2,-10],\\"flowM3s\\":0.6,\\"velocity\\":[0,1.9,0],\\"heat\\":1}}"))
        fl.call(mut f, "fld4", "field", jv("{{\\"region\\":4,\\"id\\":8,\\"kind\\":9,\\"center\\":[0,3.2,-10],\\"half\\":[2.8,2.8,1.0],\\"axis\\":[0,0,1],\\"strength\\":8.5,\\"falloff\\":0.5}}"))
    }}
    if f.tick == 2u32 {{
        for tag in ["r1","m1","em1","col1","bnd1","r2","m2","em2","dr2","w2","r3","m3","em3","fld3","r4","m4","em4","fld4"] {{
            if f.result<std.json.Value>(tag) is .Some(ack) {{
                if (ack.get("accepted") catch {{ _ => .Null }}).as_bool() ?? false {{ s.acc += 1i32 }} else {{ s.rej += 1i32 }}
            }}
        }}
        return
    }}
    if f.tick != {ticks}u32 {{ return }}
    let v2 = fl.query<std.json.Value, std.json.Value>(mut f, "volume", jv("{{\\"region\\":2}}")) ?? .Null
    let v3 = fl.query<std.json.Value, std.json.Value>(mut f, "volume", jv("{{\\"region\\":3}}")) ?? .Null
    let s1 = fl.query<std.json.Value, std.json.Value>(mut f, "sample", jv("{{\\"region\\":1,\\"point\\":[0,1.2,0]}}")) ?? .Null
    let s4 = fl.query<std.json.Value, std.json.Value>(mut f, "sample", jv("{{\\"region\\":4,\\"point\\":[0.8,2.6,-10]}}")) ?? .Null
    let vis = fl.query<std.json.Value, std.json.Value>(mut f, "visibility", jv("{{\\"region\\":1,\\"start\\":[-1.8,1.2,0],\\"end\\":[1.8,1.2,0],\\"steps\\":16}}")) ?? .Null
    let fa = fl.query<std.json.Value, std.json.Value>(mut f, "fieldAt", jv("{{\\"region\\":3,\\"point\\":[-9.5,1.6,0],\\"id\\":6}}")) ?? .Null
    let c2 = fl.query<std.json.Value, std.json.Value>(mut f, "contact", jv("{{\\"region\\":2,\\"id\\":4}}")) ?? .Null
    s.r2Vol = r4(num(v2, "contained"))
    s.r3Vol = r4(num(v3, "contained"))
    s.s1Heat = r4(num(s1, "heat"))
    s.s4Heat = r4(num(s4, "heat"))
    s.vis = r4(num(vis, "transmittance"))
    let accv = fa.get("acceleration") catch {{ _ => .Null }}
    s.faZ = r3((accv.at(2u64) catch {{ _ => .Null }}).as_f64() ?? 0.0)
    s.c2Wet = ((c2.get("contact") catch {{ _ => .Null }}).as_bool() ?? false) || ((c2.get("submerged") catch {{ _ => .Null }}).as_bool() ?? false) || ((c2.get("wet") catch {{ _ => .Null }}).as_bool() ?? false)
}}
"""
    return rust_src, venom_src


RUST_FLUIDS_QUERY_SCRIPT = """return {step(f){
  const fl = f.plugin("fluids").methods
  if (f.tick === 1) {
    fl.create("r1", {region: 1, solver: 2, material: 11212505, mode: 3, resolution: [10, 12, 10], size: [3.2, 4.0, 3.2], center: [0, 2.0, 0], seed: 41, openFaces: 8, maxSpeed: 7})
    fl.material("m1", {region: 1, density: 0.74, viscosity: 3e-5, tint: [0.23, 0.185, 0.142], extinction: 3.25, ior: 1, emission: 5.4, dissipation: 0.24, cooling: 1.63, buoyancy: 4.1, vorticity: 1.05})
    fl.emitter("em1", {region: 1, id: 1, center: [0, 0.3, 0], flowM3s: 2.3, velocity: [0, 2.1, 0], heat: 1})
    fl.collider("col1", {region: 1, id: 1, target: "baffle", half: [0.4, 0.15, 0.4]})
    fl.boundary("bnd1", {region: 1, provider: 1, wind: [0.85, 0, 0.25], stamp: 1})
    fl.create("r2", {region: 2, solver: 3, material: 13015568, mode: 3, resolution: [16, 1, 16], size: [6.0, 2.0, 6.0], center: [10, 1.0, 0], seed: 41, initialVolume: 12.0})
    fl.material("m2", {region: 2, density: 1000, viscosity: 1e-6, tint: [0.048, 0.35, 0.48], extinction: 0.66, ior: 1.333, emission: 0})
    fl.emitter("em2", {region: 2, id: 2, center: [8.5, 0.3, 0], flowM3s: 0.8, shape: 2, half: [0.8, 0.4, 0.8]})
    fl.drain("dr2", {region: 2, id: 3, center: [11.5, 0.3, 0], flowM3s: 0.3, shape: 2, half: [0.6, 0.4, 0.6]})
    fl.watch("w2", {region: 2, id: 4, center: [10, 0.25, 0], half: [0.8, 0.2, 0.8]})
    fl.create("r3", {region: 3, solver: 5, material: 13015568, mode: 3, resolution: [8, 8, 8], size: [3.2, 3.2, 3.2], center: [-10, 1.6, 0], seed: 41, particles: 192, initialVolume: 1.2, returnTicks: 40})
    fl.material("m3", {region: 3, density: 1000, viscosity: 1e-6, tint: [0.048, 0.35, 0.48], extinction: 0.66, ior: 1.333, emission: 0})
    fl.emitter("em3", {region: 3, id: 5, center: [-10.4, 0.4, 0], flowM3s: 0.04, velocity: [1.1, 4.2, 0.2], supply: 1})
    fl.field("fld3", {region: 3, id: 6, kind: 9, center: [-10, 1.6, 0], half: [1.5, 1.5, 1.5], axis: [0, 1, 0], strength: 6.0, falloff: 0.5})
    fl.create("r4", {region: 4, solver: 1, material: 3516890, mode: 3, resolution: [32, 32, 1], size: [6.4, 6.4, 0.54], center: [0, 3.2, -10], seed: 41})
    fl.material("m4", {region: 4, density: 0.78, viscosity: 1e-5, tint: [0.126, 0.23, 0.948], extinction: 3.45, ior: 1, emission: 1.8, cooling: 0.44, buoyancy: 0.4, dissipation: 0.57, vorticity: 0.8})
    fl.emitter("em4", {region: 4, id: 7, center: [0.8, 2.2, -10], flowM3s: 0.6, velocity: [0, 1.9, 0], heat: 1})
    fl.field("fld4", {region: 4, id: 8, kind: 9, center: [0, 3.2, -10], half: [2.8, 2.8, 1.0], axis: [0, 0, 1], strength: 8.5, falloff: 0.5})
  }
  if (f.tick === 45) {
    fl.boundary("bnd2", {region: 1, provider: 1, wind: [-0.9, 0, 0.4], stamp: 45})
  }
  let acc = 0, rej = 0
  for (const [k, v] of Object.entries(f.results)) { if (v.accepted) acc++; else rej++; }
  const v2 = fl.volume({region: 2}), v3 = fl.volume({region: 3})
  const s1 = fl.sample({region: 1, point: [0, 1.2, 0]})
  const vis = fl.visibility({region: 1, start: [-1.5, 1.2, 0], end: [1.5, 1.2, 0], steps: 16})
  const rad = fl.radiation({region: 1})
  const c2 = fl.contact({region: 2, id: 4})
  const fa = fl.fieldAt({region: 3, point: [-9.5, 1.6, 0], id: 6})
  return {state: {
    acc: (f.state.acc || 0) + acc, rej: (f.state.rej || 0) + rej,
    r2Vol: Math.round((v2.contained || 0) * 10000) / 10000,
    r3Vol: Math.round((v3.contained || 0) * 10000) / 10000,
    s1Heat: Math.round((s1.heat || 0) * 10000) / 10000,
    visTrans: Math.round((vis.transmittance || 0) * 10000) / 10000,
    radLum: Math.round((rad.lumens || rad.totalLumens || 0) * 100) / 100,
    c2Wet: !!(c2.contact || c2.submerged || c2.wet),
    faZ: Math.round(((fa.acceleration && fa.acceleration[2]) || 0) * 1000) / 1000,
  }}
}}"""

VENOM_FLUIDS_QUERY_SCRIPT = r"""@derive(std.Json)
pub struct State {
    pub acc: i32 = 0i32
    pub rej: i32 = 0i32
    pub r2Vol: f64 = 0.0
    pub r3Vol: f64 = 0.0
    pub s1Heat: f64 = 0.0
    pub visTrans: f64 = 0.0
    pub radLum: f64 = 0.0
    pub c2Wet: bool = false
    pub faZ: f64 = 0.0
}
priv fn jv(s: str) -> std.json.Value { std.json.Value.parse(s) catch { _ => .Null } }
priv fn num(v: std.json.Value, k: str) -> f64 { (v.get(k) catch { _ => .Null }).as_f64() ?? 0.0 }
priv fn r4(x: f64) -> f64 { (x * 10000.0).round() / 10000.0 }
priv fn r2(x: f64) -> f64 { (x * 100.0).round() / 100.0 }
priv fn r3(x: f64) -> f64 { (x * 1000.0).round() / 1000.0 }
pub fn step(mut s: State, mut f: pe.Frame) {
    let fl = f.plugin("fluids")
    if f.tick == 1u32 {
        fl.call(mut f, "r1", "create", jv("{\"region\":1,\"solver\":2,\"material\":11212505,\"mode\":3,\"resolution\":[10,12,10],\"size\":[3.2,4.0,3.2],\"center\":[0,2.0,0],\"seed\":41,\"openFaces\":8,\"maxSpeed\":7}"))
        fl.call(mut f, "m1", "material", jv("{\"region\":1,\"density\":0.74,\"viscosity\":0.00003,\"tint\":[0.23,0.185,0.142],\"extinction\":3.25,\"ior\":1,\"emission\":5.4,\"dissipation\":0.24,\"cooling\":1.63,\"buoyancy\":4.1,\"vorticity\":1.05}"))
        fl.call(mut f, "em1", "emitter", jv("{\"region\":1,\"id\":1,\"center\":[0,0.3,0],\"flowM3s\":2.3,\"velocity\":[0,2.1,0],\"heat\":1}"))
        fl.call(mut f, "col1", "collider", jv("{\"region\":1,\"id\":1,\"target\":\"baffle\",\"half\":[0.4,0.15,0.4]}"))
        fl.call(mut f, "bnd1", "boundary", jv("{\"region\":1,\"provider\":1,\"wind\":[0.85,0,0.25],\"stamp\":1}"))
        fl.call(mut f, "r2", "create", jv("{\"region\":2,\"solver\":3,\"material\":13015568,\"mode\":3,\"resolution\":[16,1,16],\"size\":[6.0,2.0,6.0],\"center\":[10,1.0,0],\"seed\":41,\"initialVolume\":12.0}"))
        fl.call(mut f, "m2", "material", jv("{\"region\":2,\"density\":1000,\"viscosity\":0.000001,\"tint\":[0.048,0.35,0.48],\"extinction\":0.66,\"ior\":1.333,\"emission\":0}"))
        fl.call(mut f, "em2", "emitter", jv("{\"region\":2,\"id\":2,\"center\":[8.5,0.3,0],\"flowM3s\":0.8,\"shape\":2,\"half\":[0.8,0.4,0.8]}"))
        fl.call(mut f, "dr2", "drain", jv("{\"region\":2,\"id\":3,\"center\":[11.5,0.3,0],\"flowM3s\":0.3,\"shape\":2,\"half\":[0.6,0.4,0.6]}"))
        fl.call(mut f, "w2", "watch", jv("{\"region\":2,\"id\":4,\"center\":[10,0.25,0],\"half\":[0.8,0.2,0.8]}"))
        fl.call(mut f, "r3", "create", jv("{\"region\":3,\"solver\":5,\"material\":13015568,\"mode\":3,\"resolution\":[8,8,8],\"size\":[3.2,3.2,3.2],\"center\":[-10,1.6,0],\"seed\":41,\"particles\":192,\"initialVolume\":1.2,\"returnTicks\":40}"))
        fl.call(mut f, "m3", "material", jv("{\"region\":3,\"density\":1000,\"viscosity\":0.000001,\"tint\":[0.048,0.35,0.48],\"extinction\":0.66,\"ior\":1.333,\"emission\":0}"))
        fl.call(mut f, "em3", "emitter", jv("{\"region\":3,\"id\":5,\"center\":[-10.4,0.4,0],\"flowM3s\":0.04,\"velocity\":[1.1,4.2,0.2],\"supply\":1}"))
        fl.call(mut f, "fld3", "field", jv("{\"region\":3,\"id\":6,\"kind\":9,\"center\":[-10,1.6,0],\"half\":[1.5,1.5,1.5],\"axis\":[0,1,0],\"strength\":6.0,\"falloff\":0.5}"))
        fl.call(mut f, "r4", "create", jv("{\"region\":4,\"solver\":1,\"material\":3516890,\"mode\":3,\"resolution\":[32,32,1],\"size\":[6.4,6.4,0.54],\"center\":[0,3.2,-10],\"seed\":41}"))
        fl.call(mut f, "m4", "material", jv("{\"region\":4,\"density\":0.78,\"viscosity\":0.00001,\"tint\":[0.126,0.23,0.948],\"extinction\":3.45,\"ior\":1,\"emission\":1.8,\"cooling\":0.44,\"buoyancy\":0.4,\"dissipation\":0.57,\"vorticity\":0.8}"))
        fl.call(mut f, "em4", "emitter", jv("{\"region\":4,\"id\":7,\"center\":[0.8,2.2,-10],\"flowM3s\":0.6,\"velocity\":[0,1.9,0],\"heat\":1}"))
        fl.call(mut f, "fld4", "field", jv("{\"region\":4,\"id\":8,\"kind\":9,\"center\":[0,3.2,-10],\"half\":[2.8,2.8,1.0],\"axis\":[0,0,1],\"strength\":8.5,\"falloff\":0.5}"))
    }
    if f.tick == 45u32 {
        fl.call(mut f, "bnd2", "boundary", jv("{\"region\":1,\"provider\":1,\"wind\":[-0.9,0,0.4],\"stamp\":45}"))
    }
    if f.tick == 2u32 {
        for tag in ["r1","m1","em1","col1","bnd1","r2","m2","em2","dr2","w2","r3","m3","em3","fld3","r4","m4","em4","fld4"] {
            if f.result<std.json.Value>(tag) is .Some(ack) {
                if (ack.get("accepted") catch { _ => .Null }).as_bool() ?? false { s.acc += 1i32 } else { s.rej += 1i32 }
            }
        }
    }
    if f.tick == 46u32 {
        if f.result<std.json.Value>("bnd2") is .Some(ack) {
            if (ack.get("accepted") catch { _ => .Null }).as_bool() ?? false { s.acc += 1i32 } else { s.rej += 1i32 }
        }
    }
    let v2 = fl.query<std.json.Value, std.json.Value>(mut f, "volume", jv("{\"region\":2}")) ?? .Null
    let v3 = fl.query<std.json.Value, std.json.Value>(mut f, "volume", jv("{\"region\":3}")) ?? .Null
    let s1 = fl.query<std.json.Value, std.json.Value>(mut f, "sample", jv("{\"region\":1,\"point\":[0,1.2,0]}")) ?? .Null
    let vis = fl.query<std.json.Value, std.json.Value>(mut f, "visibility", jv("{\"region\":1,\"start\":[-1.5,1.2,0],\"end\":[1.5,1.2,0],\"steps\":16}")) ?? .Null
    let rad = fl.query<std.json.Value, std.json.Value>(mut f, "radiation", jv("{\"region\":1}")) ?? .Null
    let c2 = fl.query<std.json.Value, std.json.Value>(mut f, "contact", jv("{\"region\":2,\"id\":4}")) ?? .Null
    let fa = fl.query<std.json.Value, std.json.Value>(mut f, "fieldAt", jv("{\"region\":3,\"point\":[-9.5,1.6,0],\"id\":6}")) ?? .Null
    s.r2Vol = r4(num(v2, "contained"))
    s.r3Vol = r4(num(v3, "contained"))
    s.s1Heat = r4(num(s1, "heat"))
    s.visTrans = r4(num(vis, "transmittance"))
    let rl = num(rad, "lumens")
    if rl == 0.0 { rl = num(rad, "totalLumens") }
    s.radLum = r2(rl)
    s.c2Wet = ((c2.get("contact") catch { _ => .Null }).as_bool() ?? false) || ((c2.get("submerged") catch { _ => .Null }).as_bool() ?? false) || ((c2.get("wet") catch { _ => .Null }).as_bool() ?? false)
    let accv = fa.get("acceleration") catch { _ => .Null }
    s.faZ = r3((accv.at(2u64) catch { _ => .Null }).as_f64() ?? 0.0)
}
"""


def _run_fluids_sim(ctx: BenchContext, cfg: EngineConfig, sample_idx: int) -> SampleResult:
    ticks = 60 if ctx.quick else 120
    mid_tick = ticks // 2
    rust_src, venom_src = _fluids_pure_scripts(ctx.quick, ticks)
    src = rust_src if cfg.is_rust else venom_src

    with safe_tempdir(prefix=f"bench-fluids-sim-{cfg.label}-") as tmp:
        work = Path(tmp)
        client = EngineClient(cfg, work / "state")
        project = work / "project"
        client("project.create", path=str(project), id="bench_fluids", template="blank", requestKey="new")
        opened = client("session.open", project=str(project), requestKey="open")
        client.session = opened["session"]
        rev = opened["revision"]

        # 1. Cooker benchmark across 4 core presets
        cooker_ms = 0.0
        preset_plans: Dict[str, Any] = {}
        for preset in ("fire", "flood", "fountain", "vortex"):
            comp, m_c = client.call_timed("fluids.compile", preset=preset)
            bdg, m_b = client.call_timed("fluids.budget", preset=preset)
            cooker_ms += float(m_c["wall_ms"]) + float(m_b["wall_ms"])
            plan = comp.get("plan") or {}
            preset_plans[preset] = {
                "ok": bool(plan.get("ok")),
                "calls": len(plan.get("calls") or []),
                "regions": len(plan.get("regions") or []),
                "budget_ok": bool(bdg.get("ok", True)),
            }

        # 2. 4-solver pure simulation + snapshot/restore rollback
        rev = client("fluids.configure", base=rev, value={}, requestKey="fcfg")["revision"]
        rev = client(
            "scene.patch",
            base=rev,
            requestKey="scene",
            ops=[
                {"op": "terrain.configure", "value": {"form": "flat", "water": "dry"}},
                {
                    "op": "create",
                    "id": "baffle",
                    "at": [0.2, 1.8, 0.0],
                    "components": {"Visual": {"kind": "box", "size": [1.0, 0.4, 1.0], "color": "#888888"}},
                },
                {"op": "game.set", "field": "rules", "value": "game"},
                {"op": "script.set", "id": "game", "source": src},
            ],
        )["revision"]

        run_id = client("run.start", revision=rev, seed=13, seat=0, requestKey="start")["run"]
        s1, s1_meta = client.call_timed("run.step", run=run_id, expectedTick=0, ticks=mid_tick, requestKey="step1")
        if s1.get("error"):
            raise RuntimeError(f"fluids step1 error: {s1}")
        snap, snap_meta = client.call_timed("run.snapshot", run=run_id, expectedTick=mid_tick, requestKey="snap")
        s2, s2_meta = client.call_timed(
            "run.step", run=run_id, expectedTick=mid_tick, ticks=ticks - mid_tick, requestKey="step2"
        )
        if s2.get("error"):
            raise RuntimeError(f"fluids step2 error: {s2}")
        end_digest = str(s2["digest"])
        state = client("play.inspect", run=run_id).get("state") or {}

        # Rollback check
        _, rest_meta = client.call_timed(
            "run.restore",
            run=run_id,
            expectedTick=ticks,
            snapshot=snap["snapshot"],
            requestKey="restore",
        )
        s2_re, _ = client.call_timed(
            "run.step", run=run_id, expectedTick=mid_tick, ticks=ticks - mid_tick, requestKey="step2_re"
        )
        rollback_ok = str(s2_re["digest"]) == end_digest

        step_total_ms = float(s1_meta["wall_ms"]) + float(s2_meta["wall_ms"])
        step_rss_max = max(int(s1_meta["max_rss_bytes"]), int(s2_meta["max_rss_bytes"]))
        return SampleResult(
            engine=cfg.label,
            sample_index=sample_idx,
            primary_value=step_total_ms,
            primary_unit="ms",
            metrics={
                "step_total_ms": step_total_ms,
                "step_ms_per_tick": step_total_ms / ticks,
                "cooker_4presets_ms": cooker_ms,
                "snapshot_restore_ms": float(snap_meta["wall_ms"]) + float(rest_meta["wall_ms"]),
            },
            digests={
                "solver_state_sha256": sha256_json(canonical_f32_tree(state, ndigits=4)),
                "cooker_plans_sha256": sha256_json(preset_plans),
                "rollback_deterministic": str(rollback_ok),
            },
            engine_specific_digests={"run_digest": end_digest},
            memory_bytes={"native_rss_max": client.max_rss_bytes, "step_rss_max": step_rss_max},
            notes={"ticks": ticks, "state": state},
        )


def _run_fluids_script(ctx: BenchContext, cfg: EngineConfig, sample_idx: int) -> SampleResult:
    ticks = 60 if ctx.quick else 90
    src = RUST_FLUIDS_QUERY_SCRIPT if cfg.is_rust else VENOM_FLUIDS_QUERY_SCRIPT
    with safe_tempdir(prefix=f"bench-fluids-scr-{cfg.label}-") as tmp:
        work = Path(tmp)
        client = EngineClient(cfg, work / "state")
        project = work / "project"
        client("project.create", path=str(project), id="bench_fl_scr", template="blank", requestKey="new")
        opened = client("session.open", project=str(project), requestKey="open")
        client.session = opened["session"]
        rev = client("fluids.configure", base=opened["revision"], value={}, requestKey="fcfg")["revision"]
        rev = client(
            "scene.patch",
            base=rev,
            requestKey="scene",
            ops=[
                {"op": "terrain.configure", "value": {"form": "flat", "water": "dry"}},
                {
                    "op": "create",
                    "id": "baffle",
                    "at": [0.2, 1.8, 0.0],
                    "components": {"Visual": {"kind": "box", "size": [0.8, 0.3, 0.8], "color": "#888888"}},
                },
                {"op": "game.set", "field": "rules", "value": "game"},
                {"op": "script.set", "id": "game", "source": src},
            ],
        )["revision"]
        run_id = client("run.start", revision=rev, seed=13, seat=0, requestKey="start")["run"]
        step, step_meta = client.call_timed("run.step", run=run_id, expectedTick=0, ticks=ticks, requestKey="step")
        if step.get("error"):
            raise RuntimeError(f"fluids_script error: {step}")
        state = client("play.inspect", run=run_id).get("state") or {}
        return SampleResult(
            engine=cfg.label,
            sample_index=sample_idx,
            primary_value=float(step_meta["wall_ms"]),
            primary_unit="ms",
            metrics={
                "step_total_ms": float(step_meta["wall_ms"]),
                "step_ms_per_tick": float(step_meta["wall_ms"]) / ticks,
            },
            digests={"script_state_sha256": sha256_json(canonical_f32_tree(state, ndigits=4))},
            engine_specific_digests={"run_digest": str(step["digest"])},
            memory_bytes={"native_rss_max": client.max_rss_bytes, "step_rss_max": int(step_meta["max_rss_bytes"])},
            notes={"ticks": ticks, "state": state},
        )


# ===========================================================================
# 4. FLUID-STUDIO WORKLOADS (Hardware GPU Sparse-Brick Solver & Bakes)
# ===========================================================================


def _fluid_studio_recipe(quick: bool) -> str:
    cell = 0.05 if quick else 0.04
    secs = 0.6 if quick else 1.0
    warm = 0.3 if quick else 0.5
    return (
        "const p = params({ fuel: 0.7 })\n"
        f"fluid({{ cell: {cell}, seconds: {secs}, fps: 24, warm: {warm}, seed: 1 }})\n"
        "ground()\n"
        'source("fire", sphere(0.2).at(0, 0.2, 0), { fuel: p.fuel, heat: 1400, smoke: 0.25 })\n'
        "burning({ rate: 4, soot: 0.4, expand: 1.2 })\n"
        "turbulence({ strength: 1.5, scale: 0.3 })\n"
        f"repeat({{ seconds: {secs}, blend: 0.4 }})\n"
    )


def _run_fluid_studio_build_vol(ctx: BenchContext, cfg: EngineConfig, sample_idx: int) -> SampleResult:
    ap = _resolve_authoring_player(cfg, AUTHORING_PLAYERS.get(cfg.label))
    if ap is None:
        raise RuntimeError(f"Authoring player missing for {cfg.label}")
    recipe = _fluid_studio_recipe(ctx.quick)
    vol_frames = 8 if ctx.quick else 16

    with safe_tempdir(prefix=f"bench-fstudio-vol-{cfg.label}-") as tmp:
        work = Path(tmp)
        client = EngineClient(cfg, work / "state", extra_env={"PSYCHOENGINE_PLAYER_BIN": str(ap)})
        project = work / "project"
        client("project.create", path=str(project), id="bench_fstudio", template="blank", requestKey="new")
        opened = client("session.open", project=str(project), requestKey="open")
        client.session = opened["session"]
        rev = opened["revision"]

        fb_raw, fb_meta = client.call_timed(
            "fluid.build",
            base=rev,
            id="camp",
            source=recipe,
            quality="standard",
            waitMs=240000,
            requestKey="build",
        )
        fb, fb_wait = _await_fluid(client, fb_raw)
        if fb.get("failed"):
            raise RuntimeError(f"[{cfg.label}] fluid.build failed: {fb}")
        fb_ms = float(fb_meta["wall_ms"]) + fb_wait
        rev = fb["revision"]

        ins_raw, ins_meta = client.call_timed("fluid.inspect", id="camp", what="numbers", limit=100)
        ins, ins_wait = _await_fluid(client, ins_raw)
        ins_ms = float(ins_meta["wall_ms"]) + ins_wait

        bkv_raw, bkv_meta = client.call_timed(
            "fluid.bake",
            base=rev,
            id="camp",
            **{"as": "camp-vol"},
            entity="camp_gas",
            position=[2, 0, 0],
            volumeEdge=24,
            frames=vol_frames,
            license="CC0-1.0",
            author="Bench",
            waitMs=240000,
            requestKey="bake_vol",
        )
        bkv, bkv_wait = _await_fluid(client, bkv_raw)
        bkv_ms = float(bkv_meta["wall_ms"]) + bkv_wait

        header, voxels_sha, pegas_bytes = find_pegas001_voxels(project)
        if voxels_sha is None:
            raise RuntimeError(f"[{cfg.label}] PEGAS001 volume blob not found after fluid.bake")

        total_ms = fb_ms + bkv_ms
        return SampleResult(
            engine=cfg.label,
            sample_index=sample_idx,
            primary_value=total_ms,
            primary_unit="ms",
            metrics={
                "build_plus_vol_bake_ms": total_ms,
                "fluid_build_ms": fb_ms,
                "gpu_solver_took_ms": float(fb.get("took") or 0.0) * 1000.0,
                "fluid_inspect_numbers_ms": ins_ms,
                "fluid_bake_vol_ms": bkv_ms,
                "bricks": float(fb.get("bricks") or 0),
                "cells": float(fb.get("cells") or 0),
                "pegas_bytes": float(pegas_bytes),
            },
            digests={
                "sim_volume_digest": str(fb["digest"]),
                "sim_summary": sha256_json(
                    {
                        "frames": int(fb.get("frames") or 0),
                        "bricks": int(fb.get("bricks") or 0),
                        "cells": int(fb.get("cells") or 0),
                        "hottest": q_f32(float(fb.get("hottest") or 0.0), 1),
                        "smoke": q_f32(float(fb.get("smoke") or 0.0), 4),
                        "rows": len(ins.get("rows") or []),
                    }
                ),
                "pegas001_voxels_sha256": voxels_sha,
                "pegas001_header_sha256": sha256_json(canonical_f32_tree(header, ndigits=4)),
            },
            memory_bytes={"native_rss_max": client.max_rss_bytes},
            bytes_copied=pegas_bytes,
            notes={"card": fb.get("card"), "vol_frames": vol_frames},
        )


def _run_fluid_studio_film_bake(ctx: BenchContext, cfg: EngineConfig, sample_idx: int) -> SampleResult:
    ap = _resolve_authoring_player(cfg, AUTHORING_PLAYERS.get(cfg.label))
    if ap is None:
        raise RuntimeError(f"Authoring player missing for {cfg.label}")
    recipe = _fluid_studio_recipe(ctx.quick)
    film_frames = 8 if ctx.quick else 16

    with safe_tempdir(prefix=f"bench-fstudio-film-{cfg.label}-") as tmp:
        work = Path(tmp)
        client = EngineClient(cfg, work / "state", extra_env={"PSYCHOENGINE_PLAYER_BIN": str(ap)})
        project = work / "project"
        client("project.create", path=str(project), id="bench_fstudio_film", template="blank", requestKey="new")
        opened = client("session.open", project=str(project), requestKey="open")
        client.session = opened["session"]
        rev = opened["revision"]

        fb_raw = client(
            "fluid.build",
            base=rev,
            id="camp",
            source=recipe,
            quality="standard",
            channels=[],
            views=[],
            waitMs=240000,
            requestKey="build",
        )
        fb, _ = _await_fluid(client, fb_raw)
        rev = fb["revision"]

        # 1. Cold film bake (GPU raymarch 3 channels * frames + .film pack + optical flow + Fire fit + BC7 MAT1)
        bk1_raw, bk1_meta = client.call_timed(
            "fluid.bake",
            base=rev,
            id="camp",
            **{"as": "camp-film"},
            entity="camp_fx",
            position=[0, 0, 0],
            view="front",
            frames=film_frames,
            size=512,
            light=True,
            license="CC0-1.0",
            author="Bench",
            waitMs=240000,
            requestKey="bake_cold",
        )
        bk1, bk1_wait = _await_fluid(client, bk1_raw)
        bk1_ms = float(bk1_meta["wall_ms"]) + bk1_wait
        rev = bk1["revision"]

        # 2. Warm .film cache re-bake (isolates pure CPU optical flow + Fire fit + BC7 MAT1 + preview PNG)
        bk2_raw, bk2_meta = client.call_timed(
            "fluid.bake",
            base=rev,
            id="camp",
            **{"as": "camp-film-warm"},
            entity="camp_fx2",
            position=[3, 0, 0],
            view="front",
            frames=film_frames,
            size=512,
            light=True,
            license="CC0-1.0",
            author="Bench",
            waitMs=240000,
            requestKey="bake_warm",
        )
        bk2, bk2_wait = _await_fluid(client, bk2_raw)
        bk2_ms = float(bk2_meta["wall_ms"]) + bk2_wait

        # 3. Export PNGs + JSON sidecar and hash exact decoded RGBA pixel buffers
        exp, exp_meta = client.call_timed(
            "fluid.export",
            asset="camp-film",
            path="dist/camp.png",
            replace=True,
            requestKey="export",
        )
        decoded_pngs: Dict[str, str] = {}
        export_bytes = 0
        for fentry in sorted(exp.get("files") or [], key=lambda x: x["path"]):
            p = project / fentry["path"]
            export_bytes += p.stat().st_size
            if p.suffix == ".png":
                w, h, ch, raw_rgba = decode_png_rgba(p)
                decoded_pngs[p.name] = f"{w}x{h}x{ch}:{sha256_bytes(raw_rgba)}"

        light_lumens = (bk1.get("light") or {}).get("Light", {}).get("lumens")
        return SampleResult(
            engine=cfg.label,
            sample_index=sample_idx,
            primary_value=bk1_ms,
            primary_unit="ms",
            metrics={
                "film_bake_cold_ms": bk1_ms,
                "film_bake_warm_cpu_ms": bk2_ms,
                "film_bake_gpu_est_ms": max(0.0, bk1_ms - bk2_ms),
                "fluid_export_ms": float(exp_meta["wall_ms"]),
                "mat1_bytes": float(bk1.get("bytes") or 0),
                "export_bytes": float(export_bytes),
            },
            digests={
                "mat1_bytes": str(bk1.get("bytes")),
                "sheet_sha256": sha256_json(canonical_f32_tree(bk1.get("sheet"), ndigits=3)),
                "light_lumens": str(q_f32(float(light_lumens or 0.0), 2)),
                "decoded_png_rgba_sha256": sha256_json(decoded_pngs),
            },
            memory_bytes={"native_rss_max": client.max_rss_bytes},
            bytes_copied=int(bk1.get("bytes") or 0) + export_bytes,
            notes={"film_frames": film_frames, "decoded_pngs": decoded_pngs},
        )


# ===========================================================================
# DIFFERENTIAL API PARITY PROBES (captures known/discovered functional gaps)
# ===========================================================================


def run_api_parity_probes(ctx: BenchContext) -> List[Dict[str, Any]]:
    """Run fast deterministic differential probes for functional parity bugs across all 4 plugins."""
    probes: List[Dict[str, Any]] = []
    if ctx.only != "both" or ctx.dry_run:
        return probes
    r_cfg, v_cfg = ctx.engines["rust"], ctx.engines["venom"]
    if not (r_cfg.availability()["engine_ready"] and v_cfg.availability()["engine_ready"]):
        return probes

    # Probe 1: atmosphere.query live run state (Venom bug: ignores `run`, samples static tick 0)
    atmo_q: Dict[str, Any] = {}
    for label, cfg, src in (
        ("rust", r_cfg, RUST_ATMO_SCRIPT),
        ("venom", v_cfg, VENOM_ATMO_SCRIPT),
    ):
        with safe_tempdir(prefix=f"probe-aq-{label}-") as tmp:
            w = Path(tmp)
            c = EngineClient(cfg, w / "st")
            c("project.create", path=str(w / "p"), id="paq", template="blank", requestKey="new")
            op = c("session.open", project=str(w / "p"), requestKey="open")
            c.session = op["session"]
            rev = c("atmosphere.configure", base=op["revision"], value={}, requestKey="ac")["revision"]
            rev = c(
                "scene.patch",
                base=rev,
                requestKey="sc",
                ops=[
                    {"op": "terrain.configure", "value": {"form": "flat", "water": "dry"}},
                    {"op": "game.set", "field": "rules", "value": "game"},
                    {"op": "script.set", "id": "game", "source": src},
                ],
            )["revision"]
            rid = c("run.start", revision=rev, seed=7, seat=0, requestKey="st")["run"]
            c("run.step", run=rid, expectedTick=0, ticks=30, requestKey="sp")
            aq = c("atmosphere.query", run=rid, points=[[0, 2, 0]])
            atmo_q[label] = {
                "tick": aq.get("tick"),
                "rain": q_f32(float((aq.get("samples") or [{}])[0].get("rain", 0.0)), 4),
                "wind0": q_f32(float(((aq.get("samples") or [{}])[0].get("wind") or [0])[0]), 3),
            }
    probes.append(
        {
            "plugin": "atmosphere",
            "probe": "atmosphere.query live run inspection",
            "pass": atmo_q["rust"] == atmo_q["venom"],
            "rust": atmo_q["rust"],
            "venom": atmo_q["venom"],
            "root_cause": (
                "plugins/atmosphere/src/author.blood:1293-1306,1637-1720 ignores `run` arg and samples static tick 0"
                if atmo_q["rust"] != atmo_q["venom"]
                else "PASS"
            ),
        }
    )

    # Probe 2: ocean.spectrum & ocean.trim cooker output parity
    oc_cook: Dict[str, Any] = {}
    for label, cfg in (("rust", r_cfg), ("venom", v_cfg)):
        with safe_tempdir(prefix=f"probe-oc-{label}-") as tmp:
            w = Path(tmp)
            c = EngineClient(cfg, w / "st")
            c("project.create", path=str(w / "p"), id="poc", template="blank", requestKey="new")
            op = c("session.open", project=str(w / "p"), requestKey="open")
            c.session = op["session"]
            sp = c("ocean.spectrum", preset="passage")
            tr = c("ocean.trim", preset="passage")
            oc_cook[label] = {
                "spectrum_keys": sorted(sp.keys()),
                "hs": q_f32(float(sp.get("significantHeightM") or sp.get("hsM") or 0.0), 3),
                "trim_keys": sorted(tr.keys()),
            }
    probes.append(
        {
            "plugin": "ocean",
            "probe": "ocean.spectrum & ocean.trim cooker parity",
            "pass": oc_cook["rust"] == oc_cook["venom"],
            "rust": oc_cook["rust"],
            "venom": oc_cook["venom"],
            "root_cause": (
                "plugins/ocean/src/author.blood:458-530 uses 64-mode discrete waves + weatherWind=0 damping + wrong trim field names (mass vs massKg)"
                if oc_cook["rust"] != oc_cook["venom"]
                else "PASS"
            ),
        }
    )

    # Probe 3: fluid-studio duplicate "revision" JSON key on volume bake + fluid.export replace:false
    r_ap = _resolve_authoring_player(r_cfg, AUTHORING_PLAYERS.get("rust"))
    v_ap = _resolve_authoring_player(v_cfg, AUTHORING_PLAYERS.get("venom"))
    if r_ap and v_ap:
        fs_dup: Dict[str, Any] = {}
        fs_exp: Dict[str, Any] = {}
        mini_recipe = (
            'fluid({ cell: 0.06, seconds: 0.4, fps: 24, warm: 0.1, seed: 1 })\n'
            'source("s", sphere(0.15).at(0, 0.2, 0), { smoke: 0.6, heat: 600 })\n'
        )
        for label, cfg, ap in (("rust", r_cfg, r_ap), ("venom", v_cfg, v_ap)):
            with safe_tempdir(prefix=f"probe-fs-{label}-") as tmp:
                w = Path(tmp)
                c = EngineClient(cfg, w / "st", extra_env={"PSYCHOENGINE_PLAYER_BIN": str(ap)})
                proj = w / "p"
                c("project.create", path=str(proj), id="pfs", template="blank", requestKey="new")
                op = c("session.open", project=str(proj), requestKey="open")
                c.session = op["session"]
                fb, _ = _await_fluid(
                    c,
                    c("fluid.build", base=op["revision"], id="mini", source=mini_recipe, quality="draft", channels=[], views=[], waitMs=120000, requestKey="fb"),
                )
                # Raw stdout check for duplicate "revision" key in volume bake
                import subprocess as _sp

                payload = json.dumps(
                    {
                        "session": c.session,
                        "base": fb["revision"],
                        "id": "mini",
                        "as": "mini-vol",
                        "volumeEdge": 24,
                        "frames": 4,
                        "license": "CC0-1.0",
                        "author": "Bench",
                        "waitMs": 120000,
                        "requestKey": "bkv",
                    }
                )
                p = _sp.run(
                    [str(c.binary), "fluid.bake", "--args", "-"],
                    input=payload,
                    text=True,
                    capture_output=True,
                    env=c.env,
                    timeout=180,
                )
                dup_keys: List[str] = []

                def _hook(pairs: List[Tuple[str, Any]]) -> Dict[str, Any]:
                    seen = set()
                    d: Dict[str, Any] = {}
                    for k, v in pairs:
                        if k in seen:
                            dup_keys.append(k)
                        seen.add(k)
                        d[k] = v
                    return d

                if p.returncode == 0:
                    json.loads(p.stdout, object_pairs_hook=_hook)
                fs_dup[label] = {"rc": p.returncode, "duplicate_json_keys": sorted(set(dup_keys))}

                # Test fluid.export replace:false refusal when existing file differs
                bkf, _ = _await_fluid(
                    c,
                    c("fluid.bake", base=json.loads(p.stdout)["revision"], id="mini", **{"as": "mini-film"}, frames=4, size=512, light=False, license="CC0-1.0", author="Bench", waitMs=120000, requestKey="bkf"),
                )
                target = proj / "dist/conflict.png"
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_bytes(b"PREEXISTING_DIFFERENT_BYTES")
                refused = False
                try:
                    c("fluid.export", asset="mini-film", path="dist/conflict.png", replace=False, requestKey="exp_c")
                except RuntimeError:
                    refused = True
                fs_exp[label] = {"refused_overwrite_when_replace_false": refused}
        probes.append(
            {
                "plugin": "fluid-studio",
                "probe": "fluid.bake(vol) valid JSON (no duplicate revision key)",
                "pass": fs_dup["rust"] == fs_dup["venom"] and not fs_dup["venom"]["duplicate_json_keys"],
                "rust": fs_dup["rust"],
                "venom": fs_dup["venom"],
                "root_cause": (
                    "plugins/fluid-studio/src/volume_bake.blood:220,225 emits base `revision` while ctx.lean=true appends new `revision` at targets/pe/src/errands.blood:467-471"
                    if fs_dup["venom"]["duplicate_json_keys"]
                    else "PASS"
                ),
            }
        )
        probes.append(
            {
                "plugin": "fluid-studio",
                "probe": "fluid.export respects replace=false on differing file",
                "pass": fs_exp["rust"] == fs_exp["venom"],
                "rust": fs_exp["rust"],
                "venom": fs_exp["venom"],
                "root_cause": (
                    "targets/pe/src/errands.blood:160-176 overwrites unconditionally without checking replace_export/export_exists"
                    if fs_exp["rust"] != fs_exp["venom"]
                    else "PASS"
                ),
            }
        )

    return probes


# ===========================================================================
# SUITE REGISTRY & CLI RUNNER
# ===========================================================================

PLUGIN_SPECS: List[Tuple[str, SubsystemSpec]] = [
    (
        "ocean",
        SubsystemSpec(
            index=1,
            key="ocean_sim",
            name="Ocean (pure multi-body buoyancy + river + rollback)",
            primary_metric="step_total_ms",
            primary_unit="ms",
            lower_is_better=True,
            surfaces=["Native CLI (water.configure, water.sample, 24 OceanHull + 16 OceanPiece + 8 OceanRock, water.query, snapshot/restore)"],
            reuses=["plugins/ocean/examples/use.venom", "tests/e2e/bounded-water.mjs"],
            description="Spectral wave + river hydrology with 40 floating dynamic bodies, live water.query, and rollback.",
            check_prereqs=_check_engine,
            run_sample=_run_ocean_sim,
            root_cause_hint="Inspect ocean bodies_of(physics) deep-copy in world_plugin.blood:101-124 or geometry.blood heap Vecs",
        ),
    ),
    (
        "ocean",
        SubsystemSpec(
            index=2,
            key="ocean_script",
            name="Ocean (scripted airflow + ripples + 16 queries/tick)",
            primary_metric="step_total_ms",
            primary_unit="ms",
            lower_is_better=True,
            surfaces=["Native CLI (16 OceanHull + 8 OceanPiece + per-tick surface/sample/status/flow)"],
            reuses=["plugins/ocean/examples/use.venom"],
            description="Script-driven airflow coupling, transient ripples, and 16 per-tick water queries over 180 ticks.",
            check_prereqs=_check_engine,
            run_sample=_run_ocean_script,
            root_cause_hint="Inspect ocean script query dispatch or hydro coupling",
        ),
    ),
    (
        "atmosphere",
        SubsystemSpec(
            index=3,
            key="atmosphere_sim",
            name="Atmosphere (dynamic 16x8x16 climate grid + cooker + rollback)",
            primary_metric="step_total_ms",
            primary_unit="ms",
            lower_is_better=True,
            surfaces=["Native CLI (atmosphere.{create,edit,validate,frames,compile,timeline,configure,sample}, 2,048-cell grid, rollback)"],
            reuses=["plugins/atmosphere/presets/harbour.json"],
            description="2,048-cell dynamic 3D weather grid with 8 regions, 4 clouds, 4 surfaces, 2 strikes, cooker, 64-pt sample & rollback.",
            check_prereqs=_check_engine,
            run_sample=_run_atmosphere_sim,
            root_cause_hint="Inspect edit.blood:887-889 FieldDef allocs or sim.blood:456 sync_world_anchor per-tick copies",
        ),
    ),
    (
        "atmosphere",
        SubsystemSpec(
            index=4,
            key="atmosphere_script",
            name="Atmosphere (scripted weather transitions + lightning + queries)",
            primary_metric="step_total_ms",
            primary_unit="ms",
            lower_is_better=True,
            surfaces=["Native CLI (scripted transition/strike + per-tick sample/field/events/budget)"],
            reuses=["plugins/atmosphere/examples/use.venom"],
            description="Script-animated storm front transition, lightning strike, shelter & per-tick air/wind/field queries.",
            check_prereqs=_check_engine,
            run_sample=_run_atmosphere_script,
            root_cause_hint="Inspect atmosphere script query JSON canonicalization (json_util.blood:218-221)",
        ),
    ),
    (
        "fluids",
        SubsystemSpec(
            index=5,
            key="fluids_sim",
            name="Fluids (4-solver gas3d/shallow/flip3d/gas2d + cooker + rollback)",
            primary_metric="step_total_ms",
            primary_unit="ms",
            lower_is_better=True,
            surfaces=["Native CLI (fluids.{compile,budget,configure}, 4 concurrent solvers, snapshot/restore)"],
            reuses=["plugins/fluids/examples/study.game.venom"],
            description="4 concurrent fluid domains (gas3d 16^3, shallow 24x24, flip3d 10^3 w/ 320 parcels, gas2d 32^2) + cooker + rollback.",
            check_prereqs=_check_engine,
            run_sample=_run_fluids_sim,
            root_cause_hint="Inspect project.blood:258-282 16 Vec allocs/substep or world_plugin.blood:113-140 Terrain double-clone",
        ),
    ),
    (
        "fluids",
        SubsystemSpec(
            index=6,
            key="fluids_script",
            name="Fluids (4-solver interactive + 7 queries/tick)",
            primary_metric="step_total_ms",
            primary_unit="ms",
            lower_is_better=True,
            surfaces=["Native CLI (4 fluid solvers + per-tick volume/sample/visibility/radiation/contact/fieldAt)"],
            reuses=["plugins/fluids/examples/study.game.venom"],
            description="4 concurrent fluid solvers with 7 plugin queries per tick over 90 ticks.",
            check_prereqs=_check_engine,
            run_sample=_run_fluids_script,
            root_cause_hint="Inspect fluids query JSON round-trip (json_util.blood:268-271)",
        ),
    ),
    (
        "fluid-studio",
        SubsystemSpec(
            index=7,
            key="fluid_studio_build_vol",
            name="Fluid-Studio (GPU 3D sim fluid.build + inspect + PEGAS001 vol bake)",
            primary_metric="build_plus_vol_bake_ms",
            primary_unit="ms",
            lower_is_better=True,
            surfaces=["Native CLI + Hardware GPU authoring player (fluid.build, fluid.inspect, fluid.bake volumeEdge=24)"],
            reuses=["tests/e2e/fluid_studio.py"],
            description="GPU sparse-brick 3D campfire simulation (675k cells), frame telemetry inspect, and PEGAS001 3D volume bake.",
            check_prereqs=_check_fluid_studio,
            run_sample=_run_fluid_studio_build_vol,
            root_cause_hint="Inspect gpu_fluid_host.blood pop_min_free O(B^2) or host_pack_lattice",
        ),
    ),
    (
        "fluid-studio",
        SubsystemSpec(
            index=8,
            key="fluid_studio_film_bake",
            name="Fluid-Studio (GPU flipbook film bake + warm CPU re-bake + export)",
            primary_metric="film_bake_cold_ms",
            primary_unit="ms",
            lower_is_better=True,
            surfaces=["Native CLI + Hardware GPU authoring player (fluid.bake 512px film cold/warm, fluid.export PNG/JSON)"],
            reuses=["tests/e2e/fluid_studio.py"],
            description="16-frame 512px flipbook film bake (GPU raymarch + optical flow + Fire lamp + BC7 MAT1) + warm re-bake + PNG export.",
            check_prereqs=_check_fluid_studio,
            run_sample=_run_fluid_studio_film_bake,
            root_cause_hint="Single-threaded BC7 (art/bc7.blood) + unconfigured SimPool in pe + single-threaded ground_light (ground.blood:602-652) + detached job_worker overhead (fluid_jobs.blood:116) + bit-by-bit PNG CRC32/Filter-0 (sheet.blood:329-373)",
        ),
    ),
]


def _fmt_ms(v: Optional[float]) -> str:
    if v is None:
        return "—"
    return f"{v:.1f} ms" if v >= 100 else f"{v:.2f} ms"


def _fmt_mib(v: Optional[float]) -> str:
    if v is None or v <= 0:
        return "—"
    return f"{v / (1024.0 * 1024.0):.1f} MiB"


def render_plugin_scorecard(report: Dict[str, Any], probes: List[Dict[str, Any]]) -> str:
    lines: List[str] = [
        "# 4-Plugin Differential Parity & Performance Scorecard (`ocean`, `atmosphere`, `fluids`, `fluid-studio`)",
        "",
        f"Generated: `{report['generated_utc']}`  ",
        f"Host: `{report['host']['platform']}` ({report['host']['cpu_count']} CPUs)  ",
        f"Mode: `only={report['config']['only']}`, `repeats={report['config']['repeats']}` (ABBA blocks), `quick={report['config']['quick']}`",
        "",
        "## Head-to-Head Scorecard",
        "",
        "| Plugin | Workload | Rust p50 | Venom p50 | Diff % | Speedup (R/V) | Peak RSS (R vs V) | Digest Parity | Status |",
        "| --- | --- | ---: | ---: | ---: | ---: | --- | --- | --- |",
    ]
    key_to_plugin = {spec.key: pl for pl, spec in PLUGIN_SPECS}
    for row in report["subsystems"]:
        pl = key_to_plugin.get(row["key"], row["key"])
        r_eng = row.get("engines", {}).get("rust", {})
        v_eng = row.get("engines", {}).get("venom", {})
        r_p50 = (r_eng.get("primary") or {}).get("p50")
        v_p50 = (v_eng.get("primary") or {}).get("p50")
        delta = row.get("delta_pct")
        diff_s = f"{delta:+.2f}%" if delta is not None else "—"
        spd_s = f"{(r_p50 / v_p50):.2f}x" if (r_p50 and v_p50 and v_p50 > 0) else "—"
        r_mem = r_eng.get("memory_bytes") or {}
        v_mem = v_eng.get("memory_bytes") or {}
        r_rss = (r_mem.get("step_rss_max") or r_mem.get("native_rss_max") or {}).get("p50")
        v_rss = (v_mem.get("step_rss_max") or v_mem.get("native_rss_max") or {}).get("p50")
        r_tot = (r_mem.get("native_rss_max") or {}).get("p50")
        v_tot = (v_mem.get("native_rss_max") or {}).get("p50")
        if "step_rss_max" in r_mem and r_tot and v_tot and (abs(v_tot - (v_rss or 0)) > 20 * 1024 * 1024):
            mem_s = f"{_fmt_mib(r_rss)} vs {_fmt_mib(v_rss)} (compile: {_fmt_mib(v_tot)})"
        else:
            mem_s = f"{_fmt_mib(r_rss)} vs {_fmt_mib(v_rss)}"
        par_s = "PASS" if row.get("parity", {}).get("ok") else "FAIL"
        lines.append(
            f"| `{pl}` | {row['name']} | {_fmt_ms(r_p50)} | {_fmt_ms(v_p50)} | "
            f"{diff_s} | {spd_s} | {mem_s} | `{par_s}` | `{row['status']}` |"
        )

    lines.extend(["", "## Sub-Metric Breakdown (p50)", ""])
    for row in report["subsystems"]:
        engines = row.get("engines") or {}
        if not engines:
            continue
        lines.append(f"### {row['index']:02d}. {row['name']} (`{row['key']}`)")
        lines.append("")
        lines.append("| Metric | Rust p50 | Venom p50 | Diff % |")
        lines.append("| --- | ---: | ---: | ---: |")
        r_m = (engines.get("rust") or {}).get("metrics") or {}
        v_m = (engines.get("venom") or {}).get("metrics") or {}
        for mk in sorted(set(r_m) | set(v_m)):
            rv = (r_m.get(mk) or {}).get("p50")
            vv = (v_m.get(mk) or {}).get("p50")
            ds = f"{((vv - rv) / abs(rv) * 100.0):+.2f}%" if (rv and vv is not None and rv != 0) else "—"
            rs = f"{rv:.2f}" if rv is not None else "—"
            vs = f"{vv:.2f}" if vv is not None else "—"
            lines.append(f"| `{mk}` | {rs} | {vs} | {ds} |")
        if not row.get("parity", {}).get("ok"):
            lines.append("")
            lines.append(f"**Parity mismatches:** `{'; '.join(row.get('parity', {}).get('mismatches', []))}`")
        lines.append("")

    if probes:
        lines.extend(
            [
                "## Functional Parity Bug Probes",
                "",
                "| Plugin | Probe | Verdict | Root Cause |",
                "| --- | --- | --- | --- |",
            ]
        )
        for pr in probes:
            v = "PASS" if pr["pass"] else "PARITY_FAIL"
            rc = str(pr.get("root_cause", "—")).replace("|", "/")
            lines.append(f"| `{pr['plugin']}` | {pr['probe']} | `{v}` | {rc} |")
        lines.append("")

    lines.extend(["---", "", render_markdown(report)])
    return "\n".join(lines)


def _default_venom_home() -> Path:
    if (REPO_ROOT / "target/release/engine").is_file():
        return REPO_ROOT
    fallback = Path("/Users/aster/Documents/PsychoEngine")
    if (fallback / "target/release/engine").is_file():
        return fallback
    return REPO_ROOT


def _default_rust_home() -> Path:
    bench = Path("/tmp/pe-rust-bench")
    if (bench / "target/release/engine").is_file():
        return bench
    return DEFAULT_RUST_HOME


def main(argv: Optional[List[str]] = None) -> int:
    v_home_default = _default_venom_home()
    r_home_default = _default_rust_home()

    parser = argparse.ArgumentParser(
        description="Differential functional & performance parity benchmark for ocean, atmosphere, fluids, and fluid-studio."
    )
    parser.add_argument("--rust-home", type=Path, default=r_home_default)
    parser.add_argument("--rust-engine", type=Path)
    parser.add_argument("--rust-client", type=Path)
    parser.add_argument("--rust-authoring-player", type=Path)
    parser.add_argument("--venom-home", type=Path, default=v_home_default)
    parser.add_argument("--venom-engine", type=Path, default=v_home_default / "target/release/engine")
    parser.add_argument("--venom-client", type=Path, default=v_home_default / "target/client")
    parser.add_argument("--venom-authoring-player", type=Path)
    parser.add_argument("--plugins", default="all", help="comma-separated subset of ocean,atmosphere,fluids,fluid-studio or 'all'")
    parser.add_argument("--only", choices=["both", "venom", "rust"], default="both")
    parser.add_argument("--repeats", type=int, default=2, help="ABBA blocks per workload (default: 2 -> 4 samples/engine)")
    parser.add_argument("--quick", action="store_true")
    parser.add_argument("--dry-run", action="store_true")
    parser.add_argument("--skip-probes", action="store_true")
    parser.add_argument("--out", type=Path, default=REPO_ROOT / "target/bench-report/plugins-p1")
    args = parser.parse_args(argv)

    AUTHORING_PLAYERS["rust"] = args.rust_authoring_player
    AUTHORING_PLAYERS["venom"] = args.venom_authoring_player

    engines = make_default_engines(
        rust_home=args.rust_home,
        rust_engine=args.rust_engine,
        venom_home=args.venom_home,
        venom_engine=args.venom_engine,
        rust_client=args.rust_client,
        venom_client=args.venom_client,
    )
    out_dir = args.out.resolve()
    ctx = BenchContext(
        out_dir=out_dir,
        cache_dir=out_dir / "_cache",
        engines=engines,
        only=args.only,
        repeats=max(1, args.repeats),
        quick=args.quick,
        dry_run=args.dry_run,
        node_bin=discover_node(),
        browser_env=discover_browser_env(),
    )

    wanted = {p.strip().lower() for p in args.plugins.split(",") if p.strip()}
    selected = [spec for pl, spec in PLUGIN_SPECS if "all" in wanted or pl in wanted or spec.key in wanted]
    if not selected:
        parser.error(f"No matching workloads for --plugins={args.plugins}")

    print(
        f"[plugins-p1] Running {len(selected)} workload(s) | only={ctx.only} | repeats={ctx.repeats} | quick={ctx.quick}",
        flush=True,
    )
    for label in ctx.active_labels():
        av = engines[label].availability()
        ap = _resolve_authoring_player(engines[label], AUTHORING_PLAYERS.get(label))
        print(
            f"[plugins-p1]   {label:<5}: cli={'OK' if av['engine_ready'] else 'MISSING'} ({av['engine']}) "
            f"authoring_player={'OK' if ap else 'MISSING'}",
            flush=True,
        )

    results: List[Dict[str, Any]] = []
    t_start = time.perf_counter()
    warmed_engines: set[str] = set()
    for spec in selected:
        if not ctx.dry_run and not spec.key.startswith("fluid_studio_"):
            # Untimed 1-sample warmup per active engine to stabilize OS page cache and script compilation caches
            for label in ctx.active_labels():
                ok, _ = spec.check_prereqs(ctx, ctx.engines[label])
                if ok:
                    try:
                        spec.run_sample(ctx, ctx.engines[label], -1)
                    except Exception:
                        pass
        elif not ctx.dry_run:
            # Lightweight binary/page-cache warmup for GPU fluid-studio workloads
            for label in ctx.active_labels():
                if label not in warmed_engines and ctx.engines[label].availability()["engine_ready"]:
                    with safe_tempdir(prefix=f"bench-warm-{label}-") as _wtmp:
                        try:
                            EngineClient(ctx.engines[label], Path(_wtmp) / "st")("doctor")
                        except Exception:
                            pass
                    warmed_engines.add(label)
        print(f"[plugins-p1] -> [{spec.index:02d}/{len(PLUGIN_SPECS):02d}] {spec.key} ...", flush=True)
        row = execute_subsystem(ctx, spec)
        results.append(row)
        r_p50 = row.get("engines", {}).get("rust", {}).get("primary", {}).get("p50")
        v_p50 = row.get("engines", {}).get("venom", {}).get("primary", {}).get("p50")
        delta = row.get("delta_pct")
        print(
            f"[plugins-p1] <- [{spec.index:02d}/{len(PLUGIN_SPECS):02d}] {spec.key:<24} "
            f"rust={_fmt_ms(r_p50):<11} venom={_fmt_ms(v_p50):<11} "
            f"diff={(f'{delta:+.2f}%' if delta is not None else '—'):<9} status={row['status']}",
            flush=True,
        )

    probes = [] if args.skip_probes else run_api_parity_probes(ctx)
    report = build_report(ctx, results)
    report["charter"]["subsystems_total"] = len(selected)
    report["api_parity_probes"] = probes

    out_dir.mkdir(parents=True, exist_ok=True)
    json_path = out_dir / "report.json"
    md_path = out_dir / "report.md"
    md_text = render_plugin_scorecard(report, probes)
    json_path.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    md_path.write_text(md_text, encoding="utf-8")

    print("", flush=True)
    print(md_text, flush=True)
    print(f"[plugins-p1] Completed in {time.perf_counter() - t_start:.1f}s -> {json_path} & {md_path}", flush=True)

    has_error = any(r["status"] in ("ERROR", "PARITY_FAIL") for r in results)
    return 1 if has_error else 0


if __name__ == "__main__":
    raise SystemExit(main())
