#!/usr/bin/env python3
"""W7-P3 Differential Functional & Performance Parity Suite: crowds, npc, ui.

Drives BOTH Rust (`origin/main`) and Venom (`origin/venom`) engines head-to-head
in alternating ABBA order on identical deterministic workloads for the three
plugins `crowds`, `npc`, and `ui`, emitting canonical JSON + Markdown reports
using `tests/bench/common.py`.

Usage:
    python3 -B tests/bench/plugins/crowds_npc_ui.py \\
        --rust-home /tmp/pe-rust-bench \\
        --repeats 2 \\
        --out /tmp/bench-plugins-p3
"""
from __future__ import annotations

import argparse
import json
import math
import os
import struct
import subprocess
import sys
import time
from pathlib import Path
from typing import Any, Dict, List, Optional, Sequence, Tuple

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "tests/bench"))
sys.path.insert(0, str(ROOT / "scripts"))

import common  # noqa: E402
from author import with_libraries  # noqa: E402


# ---------------------------------------------------------------------------
# Helpers: binary discovery, IEEE-754 f32 canonicalization, paging
# ---------------------------------------------------------------------------

def _discover_main_repo_root() -> Optional[Path]:
    """Locate the primary checkout root when running inside a git worktree."""
    try:
        out = subprocess.check_output(
            ["git", "-C", str(ROOT), "rev-parse", "--git-common-dir"],
            text=True,
            stderr=subprocess.DEVNULL,
        ).strip()
        if out:
            common_dir = (ROOT / out).resolve()
            if common_dir.name == ".git" and common_dir.parent.is_dir():
                return common_dir.parent
    except Exception:
        pass
    fallback = Path("/Users/aster/Documents/PsychoEngine")
    return fallback if fallback.is_dir() else None


def _default_venom_engine() -> Path:
    local = ROOT / "target/release/engine"
    if local.is_file():
        return local
    main_root = _discover_main_repo_root()
    if main_root is not None:
        cand = main_root / "target/release/engine"
        if cand.is_file():
            return cand
    return local


def _default_venom_client() -> Path:
    local = ROOT / "target/client"
    if (local / "player.js").is_file():
        return local
    main_root = _discover_main_repo_root()
    if main_root is not None:
        cand = main_root / "target/client"
        if (cand / "player.js").is_file():
            return cand
    return local


def _default_rust_home() -> Path:
    bench_home = Path("/tmp/pe-rust-bench")
    if (bench_home / "target/release/engine").is_file():
        return bench_home
    return common.DEFAULT_RUST_HOME


def f32_hex(val: float) -> str:
    """Bit-exact canonical IEEE-754 binary32 hex representation (-0.0 -> +0.0)."""
    v = struct.unpack("<f", struct.pack("<f", float(val)))[0]
    if v == 0.0:
        v = 0.0
    return struct.pack("<f", v).hex()


def canon_f32_vec(vals: Sequence[float]) -> List[str]:
    return [f32_hex(x) for x in vals]


def canon_f32_json(obj: Any) -> Any:
    """Recursively canonicalize floats to binary32 hex so Rust f64-formatted
    JSON floats and Venom shortest-f32 floats compare bit-for-bit on f32."""
    if isinstance(obj, bool) or obj is None or isinstance(obj, (int, str)):
        return obj
    if isinstance(obj, float):
        return f32_hex(obj)
    if isinstance(obj, list):
        return [canon_f32_json(x) for x in obj]
    if isinstance(obj, dict):
        return {k: canon_f32_json(obj[k]) for k in sorted(obj.keys())}
    return obj


def _check_cli_engine(_ctx: common.BenchContext, cfg: common.EngineConfig) -> Tuple[bool, str]:
    avail = cfg.availability()
    if not avail["engine_ready"]:
        return False, f"engine binary missing or not executable: {avail['engine']}"
    return True, "ok"


def _fetch_all_actors(
    client: common.EngineClient,
    run_id: str,
    fields: List[str],
    prefix: Optional[str] = None,
) -> Dict[str, Dict[str, Any]]:
    rows: Dict[str, Dict[str, Any]] = {}
    cursor: Optional[Any] = None
    while True:
        kw: Dict[str, Any] = {"run": run_id, "fields": fields, "limit": 500}
        if cursor is not None:
            kw["cursor"] = cursor
        page = client("play.actors", **kw)
        for row in page.get("rows", []):
            rid = row.get("id")
            if isinstance(rid, str) and (prefix is None or rid.startswith(prefix)):
                rows[rid] = row
        cursor = page.get("cursor")
        if not page.get("truncated") or cursor is None:
            break
    return rows


# ---------------------------------------------------------------------------
# Plugin 1: `crowds` — Workload 1A (Dense 300-agent crossing + streams)
# ---------------------------------------------------------------------------

def _crowds_crossing_scripts(ticks: int, cols: int) -> Tuple[str, str]:
    rust_src = f'''return {{step(f){{
  const crowd = f.plugin("crowds").methods
  if (f.tick === 1) {{
    crowd.configure("s1", {{group: 1, limits: [2.6, 8.0, 6.0, 0.08], seed: 11}})
    crowd.configure("s2", {{group: 2, limits: [2.6, 8.0, 6.0, 0.08], seed: 22}})
    crowd.formation("f1", {{group: 1, columns: {cols}, spacing: [1.0, 1.1]}})
    crowd.formation("f2", {{group: 2, columns: {cols}, spacing: [1.0, 1.1]}})
    crowd.move("m1", {{group: 1, stamp: 1, destination: [16, 1, 0]}})
    crowd.move("m2", {{group: 2, stamp: 2, destination: [-16, 1, 0]}})
  }}
  if (f.tick === {ticks}) {{
    const g1 = crowd.inspect({{group: 1}})
    const g2 = crowd.inspect({{group: 2}})
    const p1 = crowd.population({{stream: 1}})
    const p2 = crowd.population({{stream: 2}})
    return {{state: {{
      g1Arrived: g1.arrived, g2Arrived: g2.arrived,
      g1Done: g1.done, g2Done: g2.done,
      g1Center: g1.center, g2Center: g2.center,
      g1Conflicts: g1.conflicts, g2Conflicts: g2.conflicts,
      s1Count: p1.count, s2Count: p2.count,
      s1Arrived: p1.arrived, s2Arrived: p2.arrived,
    }}}}
  }}
  return {{}}
}}}}'''

    venom_src = f'''@derive(std.Json)
pub struct State {{
    pub g1Arrived: u32 = 0u32, pub g2Arrived: u32 = 0u32,
    pub g1Done: bool = false, pub g2Done: bool = false,
    pub g1Center: [f32; 3] = [0.0f32, 0.0f32, 0.0f32],
    pub g2Center: [f32; 3] = [0.0f32, 0.0f32, 0.0f32],
    pub g1Conflicts: u32 = 0u32, pub g2Conflicts: u32 = 0u32,
    pub s1Count: u32 = 0u32, pub s2Count: u32 = 0u32,
    pub s1Arrived: u32 = 0u32, pub s2Arrived: u32 = 0u32
}}
@derive(std.Json)
struct Setup {{ group: u32, limits: [f32; 4], seed: u32 }}
@derive(std.Json)
struct Formation {{ group: u32, columns: u32, spacing: [f32; 2] }}
@derive(std.Json)
struct MoveGroup {{ group: u32, stamp: u32, destination: [f32; 3] }}
@derive(std.Json)
struct GroupArg {{ group: u32 }}
@derive(std.Json)
struct GroupInfo {{ arrived: u32, done: bool, center: [f32; 3], conflicts: u32 }}
@derive(std.Json)
struct StreamArg {{ stream: u32 }}
@derive(std.Json)
struct PopInfo {{ count: u32, arrived: u32 }}

pub fn step(mut s: State, mut f: pe.Frame) {{
    let crowd = f.plugin("crowds")
    if f.tick == 1u32 {{
        crowd.call(mut f, "s1", "configure", Setup {{ group: 1u32, limits: [2.6f32, 8.0f32, 6.0f32, 0.08f32], seed: 11u32 }})
        crowd.call(mut f, "s2", "configure", Setup {{ group: 2u32, limits: [2.6f32, 8.0f32, 6.0f32, 0.08f32], seed: 22u32 }})
        crowd.call(mut f, "f1", "formation", Formation {{ group: 1u32, columns: {cols}u32, spacing: [1.0f32, 1.1f32] }})
        crowd.call(mut f, "f2", "formation", Formation {{ group: 2u32, columns: {cols}u32, spacing: [1.0f32, 1.1f32] }})
        crowd.call(mut f, "m1", "move", MoveGroup {{ group: 1u32, stamp: 1u32, destination: [16.0f32, 1.0f32, 0.0f32] }})
        crowd.call(mut f, "m2", "move", MoveGroup {{ group: 2u32, stamp: 2u32, destination: [-16.0f32, 1.0f32, 0.0f32] }})
    }}
    if f.tick == {ticks}u32 {{
        if crowd.query<GroupArg, GroupInfo>(mut f, "inspect", GroupArg {{ group: 1u32 }}) is .Some(v) {{
            s.g1Arrived = v.arrived; s.g1Done = v.done; s.g1Center = v.center; s.g1Conflicts = v.conflicts
        }}
        if crowd.query<GroupArg, GroupInfo>(mut f, "inspect", GroupArg {{ group: 2u32 }}) is .Some(v) {{
            s.g2Arrived = v.arrived; s.g2Done = v.done; s.g2Center = v.center; s.g2Conflicts = v.conflicts
        }}
        if crowd.query<StreamArg, PopInfo>(mut f, "population", StreamArg {{ stream: 1u32 }}) is .Some(v) {{
            s.s1Count = v.count; s.s1Arrived = v.arrived
        }}
        if crowd.query<StreamArg, PopInfo>(mut f, "population", StreamArg {{ stream: 2u32 }}) is .Some(v) {{
            s.s2Count = v.count; s.s2Arrived = v.arrived
        }}
    }}
}}'''
    return rust_src, venom_src


def run_crowds_crossing(
    ctx: common.BenchContext, cfg: common.EngineConfig, sample_idx: int
) -> common.SampleResult:
    per_group = 60 if ctx.quick else 150
    cols = 10 if ctx.quick else 15
    ticks = 120 if ctx.quick else 240
    stream_count = 100 if ctx.quick else 200
    total_agents = per_group * 2

    rust_src, venom_src = _crowds_crossing_scripts(ticks, cols)
    src = rust_src if cfg.is_rust else venom_src

    with common.safe_tempdir(prefix=f"pe-crowds-cross-{cfg.label}-") as td:
        root = Path(td)
        client = common.EngineClient(cfg, root / "state")
        r0 = client("project.create", path=str(root / "proj"), template="blank", requestKey="c1")
        client.session = client("session.open", project=str(root / "proj"), requestKey="o1")["session"]
        try:
            rev = client(
                "crowds.configure",
                base=r0["revision"],
                value={
                    "streams": [
                        {
                            "stream": 1, "origin": [-16, 0, -12], "direction": [1, 0, 0],
                            "distance": 32.0, "columns": 4, "count": stream_count,
                            "speed": [1.4, 1.8], "seed": 11,
                        },
                        {
                            "stream": 2, "origin": [16, 0, 12], "direction": [-1, 0, 0],
                            "distance": 32.0, "columns": 4, "count": stream_count,
                            "speed": [1.4, 1.8], "seed": 22,
                        },
                    ],
                },
                requestKey="cc1",
            )["revision"]

            ops: List[Dict[str, Any]] = [
                {"op": "terrain.configure", "value": {"form": "flat", "water": "dry"}},
                {"op": "game.set", "field": "rules", "value": "game"},
                {"op": "script.set", "id": "game", "source": src},
                {
                    "op": "create", "id": "pillar_n", "at": [0.0, 1.0, 3.2],
                    "components": {
                        "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": [1.0, 1.5, 1.0]}},
                        "PluginData": {"crowds.Obstacle": {"margin": 0.4, "weight": 2.0}},
                    },
                },
                {
                    "op": "create", "id": "pillar_s", "at": [0.0, 1.0, -3.2],
                    "components": {
                        "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": [1.0, 1.5, 1.0]}},
                        "PluginData": {"crowds.Obstacle": {"margin": 0.4, "weight": 2.0}},
                    },
                },
            ]
            mid = 1
            z_half = (cols - 1) * 0.5
            for g in (1, 2):
                for k in range(per_group):
                    row = k // cols
                    col = k % cols
                    x = (-18.0 + row * 1.0) if g == 1 else (18.0 - row * 1.0)
                    z = (col - z_half) * 1.0
                    ops.append({
                        "op": "create",
                        "id": f"a{mid:03d}",
                        "at": [x, 1.0, z],
                        "components": {
                            "Body": {
                                "kind": "dynamic", "gravityScale": 0, "terrain": False,
                                "friction": 0, "mass": 70,
                                "shape": {"type": "sphere", "radius": 0.27},
                            },
                            "PluginData": {"crowds.Member": {"id": mid, "group": g}},
                        },
                    })
                    mid += 1

            rev = client("scene.patch", base=rev, ops=ops, requestKey="sp1")["revision"]
            run_id = client("run.start", revision=rev, requestKey="rs1")["run"]
            step_res, step_meta = client.call_timed(
                "run.step", run=run_id, expectedTick=0, ticks=ticks, requestKey="st1"
            )
            if step_res.get("error"):
                raise RuntimeError(f"crowds step error: {step_res['error']}")
            if step_res.get("tick") != ticks:
                raise RuntimeError(f"crowds expected tick {ticks}, got {step_res.get('tick')}")
            ri = client("run.inspect", run=run_id)
            if ri.get("error"):
                raise RuntimeError(f"crowds run error: {ri['error']}")
            insp = client("play.inspect", run=run_id)
            actors = _fetch_all_actors(client, run_id, ["translation", "velocity"], prefix="a")
            if len(actors) != total_agents:
                raise RuntimeError(f"expected {total_agents} crowd actors, got {len(actors)}")

            canon_actors = {
                aid: {
                    "t": canon_f32_vec(actors[aid]["translation"]),
                    "v": canon_f32_vec(actors[aid]["velocity"]),
                }
                for aid in sorted(actors.keys())
            }
            raw_state = dict(insp.get("state") or {})
            for vec_key in ("g1Center", "g2Center"):
                if isinstance(raw_state.get(vec_key), list):
                    raw_state[vec_key] = canon_f32_vec(raw_state[vec_key])
            canon_state = canon_f32_json(raw_state)
            actors_sha = common.sha256_json(canon_actors)
            state_sha = common.sha256_json(canon_state)

            return common.SampleResult(
                engine=cfg.label,
                sample_index=sample_idx,
                primary_value=float(step_meta["wall_ms"]),
                primary_unit="ms",
                metrics={
                    "step_wall_ms": float(step_meta["wall_ms"]),
                    "step_user_ms": float(step_meta["user_ms"]),
                    "step_sys_ms": float(step_meta["sys_ms"]),
                    "ms_per_tick": float(step_meta["wall_ms"]) / float(ticks),
                    "agents": float(total_agents),
                    "stream_pedestrians": float(stream_count * 2),
                    "ticks": float(ticks),
                },
                digests={
                    "agents_f32_sha256": actors_sha,
                    "group_state_sha256": state_sha,
                },
                engine_specific_digests={
                    "run_digest": str(step_res.get("digest", "")),
                },
                memory_bytes={
                    "native_rss_max": int(step_meta["max_rss_bytes"]),
                    "client_rss_max": int(client.max_rss_bytes),
                },
                notes={
                    "agents": total_agents,
                    "ticks": ticks,
                    "state": insp.get("state"),
                },
            )
        finally:
            try:
                client("session.close", requestKey="cl1")
            except Exception:
                pass


# ---------------------------------------------------------------------------
# Plugin 1: `crowds` — Workload 1B (Cooker + Navmesh Coupling + live crowds.query)
# ---------------------------------------------------------------------------

def run_crowds_nav_and_query(
    ctx: common.BenchContext, cfg: common.EngineConfig, sample_idx: int
) -> common.SampleResult:
    n_agents = 30 if ctx.quick else 60
    cols = 5 if ctx.quick else 6
    ticks = 60 if ctx.quick else 120

    rust_src = f'''return {{step(f){{
  const crowd = f.plugin("crowds").methods
  if (f.tick === 1) {{
    crowd.configure("s1", {{group: 1, limits: [2.4, 7.0, 6.0, 0.08], seed: 11}})
    crowd.formation("f1", {{group: 1, columns: {cols}, spacing: [1.1, 1.2]}})
    crowd.move("m1", {{group: 1, stamp: 1, destination: [10, 0.27, 0]}})
  }}
  return {{}}
}}}}'''
    venom_src = f'''@derive(std.Json)
pub struct State {{ pub ok: bool = true }}
@derive(std.Json)
struct Setup {{ group: u32, limits: [f32; 4], seed: u32 }}
@derive(std.Json)
struct Formation {{ group: u32, columns: u32, spacing: [f32; 2] }}
@derive(std.Json)
struct MoveGroup {{ group: u32, stamp: u32, destination: [f32; 3] }}
pub fn step(mut _s: State, mut f: pe.Frame) {{
    let crowd = f.plugin("crowds")
    if f.tick == 1u32 {{
        crowd.call(mut f, "s1", "configure", Setup {{ group: 1u32, limits: [2.4f32, 7.0f32, 6.0f32, 0.08f32], seed: 11u32 }})
        crowd.call(mut f, "f1", "formation", Formation {{ group: 1u32, columns: {cols}u32, spacing: [1.1f32, 1.2f32] }})
        crowd.call(mut f, "m1", "move", MoveGroup {{ group: 1u32, stamp: 1u32, destination: [10.0f32, 0.27f32, 0.0f32] }})
    }}
}}'''
    src = rust_src if cfg.is_rust else venom_src

    with common.safe_tempdir(prefix=f"pe-crowds-nav-{cfg.label}-") as td:
        root = Path(td)
        client = common.EngineClient(cfg, root / "state")
        r0 = client("project.create", path=str(root / "proj"), template="blank", requestKey="c1")
        client.session = client("session.open", project=str(root / "proj"), requestKey="o1")["session"]
        try:
            # 1) Cooker parity check (crowds.create + crowds.plan)
            created_recipe, create_meta = client.call_timed("crowds.create", preset="arena")
            planned, plan_meta = client.call_timed("crowds.plan", source=created_recipe["source"])

            # 2) Navmesh-coupled crowds simulation + live crowds.query
            rev = client("crowds.configure", base=r0["revision"], value={}, requestKey="cc1")["revision"]
            ops: List[Dict[str, Any]] = [
                {"op": "terrain.configure", "value": {"form": "flat", "water": "dry"}},
                {
                    "op": "game.set",
                    "field": "play",
                    "value": {
                        "sdk": {"version": 1},
                        "navigation": {"bounds": [-16, -10, 16, 10], "cell": 0.5},
                    },
                },
                {"op": "game.set", "field": "rules", "value": "game"},
                {"op": "script.set", "id": "game", "source": src},
                {
                    "op": "game.set",
                    "field": "pluginConfigs",
                    "value": {"crowds": {"active": True}, "navigation": True},
                },
                {
                    "op": "create", "id": "wall_mid", "at": [0.0, 1.0, 0.0],
                    "components": {
                        "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": [0.8, 1.5, 2.5]}},
                        "PluginData": {"crowds.Obstacle": {"margin": 0.4, "weight": 2.0}},
                    },
                },
            ]
            for k in range(n_agents):
                ops.append({
                    "op": "create",
                    "id": f"m{k+1:03d}",
                    "at": [-12.0 + (k // cols) * 0.9, 0.27, (k % cols - (cols - 1) * 0.5) * 1.1],
                    "components": {
                        "Body": {
                            "kind": "dynamic", "gravityScale": 0, "terrain": False,
                            "friction": 0, "mass": 70,
                            "shape": {"type": "sphere", "radius": 0.27},
                        },
                        "PluginData": {"crowds.Member": {"id": k + 1, "group": 1}},
                    },
                })
            rev = client("scene.patch", base=rev, ops=ops, requestKey="sp1")["revision"]
            run_id = client("run.start", revision=rev, requestKey="rs1")["run"]
            _, step_meta = client.call_timed(
                "run.step", run=run_id, expectedTick=0, ticks=ticks, requestKey="st1"
            )
            cq_res, cq_meta = client.call_timed("crowds.query", run=run_id, group=1)
            actors = _fetch_all_actors(client, run_id, ["translation", "velocity"], prefix="m")

            canon_actors = {
                aid: {
                    "t": canon_f32_vec(actors[aid]["translation"]),
                    "v": canon_f32_vec(actors[aid]["velocity"]),
                }
                for aid in sorted(actors.keys())
            }
            cq_summary = {
                "tick": cq_res.get("tick"),
                "active": cq_res.get("active"),
                "members": cq_res.get("members"),
                "hasGroup": isinstance(cq_res.get("group"), dict),
                "groupMembers": (cq_res.get("group") or {}).get("members") if isinstance(cq_res.get("group"), dict) else None,
            }
            total_ms = float(create_meta["wall_ms"]) + float(plan_meta["wall_ms"]) + float(step_meta["wall_ms"]) + float(cq_meta["wall_ms"])

            return common.SampleResult(
                engine=cfg.label,
                sample_index=sample_idx,
                primary_value=float(step_meta["wall_ms"]),
                primary_unit="ms",
                metrics={
                    "step_wall_ms": float(step_meta["wall_ms"]),
                    "cook_create_ms": float(create_meta["wall_ms"]),
                    "cook_plan_ms": float(plan_meta["wall_ms"]),
                    "crowds_query_ms": float(cq_meta["wall_ms"]),
                    "total_wall_ms": total_ms,
                },
                digests={
                    "cooker_doc_sha256": str(planned.get("documentSha256", "")),
                    "nav_agents_f32_sha256": common.sha256_json(canon_actors),
                    "crowds_query_live_sha256": common.sha256_json(cq_summary),
                },
                memory_bytes={
                    "native_rss_max": int(max(step_meta["max_rss_bytes"], cq_meta["max_rss_bytes"])),
                    "client_rss_max": int(client.max_rss_bytes),
                },
                notes={"crowds_query": cq_summary},
            )
        finally:
            try:
                client("session.close", requestKey="cl1")
            except Exception:
                pass


# ---------------------------------------------------------------------------
# Plugin 2: `npc` — Shared 48-NPC Squad Scene Builder
# ---------------------------------------------------------------------------

def _build_npc_scene_ops(
    n_guards: int, n_targets: int, ticks: int, is_rust: bool
) -> Tuple[List[Dict[str, Any]], List[str]]:
    agents_cfg: Dict[str, Any] = {}
    targets_cfg: Dict[str, Any] = {}
    ops: List[Dict[str, Any]] = [{"op": "terrain.configure", "value": {"form": "flat", "water": "dry"}}]

    for w in range(16):
        ops.append({
            "op": "create", "id": f"wall_{w:02d}",
            "at": [-12.0 + (w % 4) * 8.0, 1.5, -12.0 + (w // 4) * 8.0],
            "components": {"Body": {"kind": "static", "shape": {"type": "box", "halfExtents": [1.4, 1.5, 0.35]}}},
        })
    for sp in range(24):
        ops.append({
            "op": "create", "id": f"cover_{sp:02d}",
            "at": [-14.0 + (sp % 6) * 5.6, 0.0, -10.5 + (sp // 6) * 7.0],
            "components": {
                "Spot": {
                    "tags": ["cover", "flank"] if sp % 2 == 0 else ["cover"],
                    "capacity": 1, "leaseTicks": 90, "snapToNav": True,
                }
            },
        })
    target_ids: List[str] = []
    for t in range(n_targets):
        tid = f"target_{t:02d}"
        target_ids.append(tid)
        targets_cfg[tid] = {"offset": [0, 0.4, 0]}
        ops.append({
            "op": "create", "id": tid,
            "at": [-11.0 + (t % 4) * 7.2, 0.9, -9.0 + (t // 4) * 6.0],
            "tags": ["hostile"],
            "components": {
                "Driver": {},
                "Body": {"kind": "kinematic", "shape": {"type": "capsule", "radius": 0.3, "halfHeight": 0.6}},
            },
        })
    half = n_guards // 2
    for n in range(n_guards):
        aid = f"guard_{n:02d}"
        agents_cfg[aid] = {"profile": "sentry", "team": "alpha" if n < half else "beta"}
        ops.append({
            "op": "create", "id": aid,
            "at": [-15.0 + (n % 8) * 4.2, 0.9, -13.0 + (n // 8) * 4.8],
            "tags": ["guard"],
            "components": {
                "Driver": {},
                "Body": {"kind": "kinematic", "shape": {"type": "capsule", "radius": 0.3, "halfHeight": 0.6}},
                "Policy": {"policy": "sentry_ai"},
            },
        })

    play_cfg = {
        "sdk": {"version": 1},
        "navigation": {"bounds": [-20, -20, 20, 20], "cell": 0.5},
        "npc": {
            "profiles": {
                "sentry": {
                    "range": 18.0, "fov": 120.0, "proximity": 3.5, "hearing": 22.0,
                    "senseEvery": 1, "decideEvery": 2,
                }
            },
            "agents": agents_cfg,
            "targets": targets_cfg,
            "facts": {"alert": {"type": "boolean", "ttl": 180, "share": "team"}},
            "ambient": 0.2,
            "lights": {
                "lamp_nw": {"origin": [-8, 4, -8], "radius": 12, "intensity": 6, "shadows": True},
                "lamp_se": {"origin": [8, 4, 8], "radius": 12, "intensity": 6, "shadows": True},
            },
            "traceDepth": 16,
            "policies": {
                "sentry_ai": {
                    "entry": "patrol",
                    "modes": {
                        "patrol": {"score": [{"sensor": "visibleCount", "weight": -0.5}]},
                        "engage": {"minTicks": 20, "cooldown": 30, "score": [{"sensor": "visibleCount", "weight": 2.0}]},
                        "search": {"timeout": 60, "score": [{"sensor": "heardCount", "weight": 1.5}]},
                    },
                    "transitions": [
                        {"from": "patrol", "to": "engage", "when": [{"sensor": "hasVisible"}], "reason": "spotted"},
                        {"from": "patrol", "to": "search", "when": [{"sensor": "hasHeard"}], "reason": "heard"},
                        {"from": "engage", "to": "search", "when": [{"sensor": "hasVisible", "value": False}], "reason": "lost"},
                        {"from": "search", "to": "patrol", "onTimeout": True, "reason": "clear"},
                    ],
                }
            },
        },
    }
    ops.insert(0, {"op": "game.set", "field": "play", "value": play_cfg})
    ops.append({"op": "game.set", "field": "rules", "value": "game"})
    ops.append({
        "op": "game.set",
        "field": "pluginConfigs",
        "value": {"npc": {"enabled": True, "probeEvery": 1}, "navigation": True},
    })

    sample_guards = [f"guard_{idx:02d}" for idx in (0, 1, min(10, n_guards - 1), half, n_guards - 1)]
    sample_guards_js = json.dumps(sample_guards)
    sample_guards_vn = ", ".join(f'"{g}"' for g in sample_guards)
    target_ids_vn = ", ".join(f'"{t}"' for t in target_ids)
    share_list = [f"guard_{idx:02d}" for idx in (1, 2, min(10, n_guards - 1))]
    share_list_js = json.dumps(share_list)
    share_list_vn = json.dumps(share_list).replace('"', r'\"')

    if is_rust:
        src = f'''return {{step(f){{
  const actors = {{}}
  for (let i = 0; i < {n_targets}; i++) {{
    const id = "target_" + String(i).padStart(2, "0")
    const dir = ((f.tick + i * 7) % 60 < 30) ? 1.5 : -1.5
    actors[id] = {{ velocity: [dir, 0, ((i % 2) ? 0.6 : -0.6)] }}
  }}
  const npc = {{}}
  if (f.tick === 1) {{
    npc.sounds = [{{ source: "target_00", category: "footstep", intensity: 1.0 }}]
    npc.claims = [
      {{ agent: "guard_00", spot: "cover_00" }},
      {{ agent: "guard_01", spot: "cover_01" }},
      {{ agent: "guard_02", spot: "cover_02" }},
    ]
    npc.write = [{{ agent: "guard_00", key: "alert", value: true }}]
  }} else if (f.tick % 10 === 1) {{
    npc.sounds = [{{ source: "target_00", category: "footstep", intensity: 1.0 }}]
  }}
  if (f.tick === 5) {{
    npc.share = [{{ agent: "guard_00", key: "alert", to: {share_list_js} }}]
  }}
  if (f.tick === 10 || f.tick === 45 || f.tick === 80) {{
    f.request("tactical", {{
      type: "spots", actor: "guard_00",
      from: {{ kind: "spots", tags: ["cover"], unclaimed: true }},
      criteria: [
        {{ kind: "reachable", filter: true }},
        {{ kind: "coverFrom", from: "target_00", weight: 2.0 }},
        {{ kind: "exposure", max: 8.0, weight: 1.0 }},
        {{ kind: "distance", to: "target_00", prefer: 10.0, weight: 1.0 }},
      ],
      navBudget: 8192,
      limit: 4,
    }})
  }}
  const st = f.state ? Object.assign({{}}, f.state) : {{ bestSpot: null }}
  if (f.results && f.results.tactical && f.results.tactical.candidates && f.results.tactical.candidates.length > 0) {{
    st.bestSpot = f.results.tactical.candidates[0].id
  }}
  if (f.tick === {ticks} && f.npc && f.npc.agents) {{
    const summary = {{}}
    for (const k of {sample_guards_js}) {{
      const a = f.npc.agents[k]
      summary[k] = {{
        mode: a.policy ? a.policy.mode : null,
        vis: a.visible ? a.visible.length : 0,
        heard: a.heard ? a.heard.length : 0,
        alert: a.facts && a.facts.alert ? a.facts.alert.value : null,
      }}
    }}
    st.summary = summary
  }}
  return {{ actors, npc, state: st }}
}}}}'''
    else:
        guard_blocks: List[str] = []
        for idx, g in enumerate(sample_guards):
            sep = '        sb.push_str(",")\n' if idx > 0 else ""
            guard_blocks.append(
                f"{sep}"
                f'        let ac{idx} = agents_c.field("{g}") catch {{ _ => std.json.Cursor.new("{{}}") }}\n'
                f'        let pc{idx} = ac{idx}.field("policy") catch {{ _ => std.json.Cursor.new("{{}}") }}\n'
                f'        let m{idx} = pc{idx}.str_or("mode", "") catch {{ _ => "" }}\n'
                f'        let vc{idx} = ac{idx}.field("visible") catch {{ _ => std.json.Cursor.new("[]") }}\n'
                f"        let vn{idx} = 0i64\n"
                f"        while (vc{idx}.next_elem() catch {{ _ => .None }}) is .Some(_) {{ vn{idx} += 1i64 }}\n"
                f'        let hc{idx} = ac{idx}.field("heard") catch {{ _ => std.json.Cursor.new("[]") }}\n'
                f"        let hn{idx} = 0i64\n"
                f"        while (hc{idx}.next_elem() catch {{ _ => .None }}) is .Some(_) {{ hn{idx} += 1i64 }}\n"
                f'        let fc{idx} = ac{idx}.field("facts") catch {{ _ => std.json.Cursor.new("{{}}") }}\n'
                f'        let alc{idx} = fc{idx}.field("alert") catch {{ _ => std.json.Cursor.new("{{}}") }}\n'
                f'        let alv{idx} = alc{idx}.field("value") catch {{ _ => std.json.Cursor.new("null") }}\n'
                f'        let alr{idx} = std.text.from_utf8_lossy(alv{idx}.raw() catch {{ _ => "null" }})\n'
                f'        if alr{idx}.is_empty() {{ alr{idx} = "null" }}\n'
                f'        sb.push_str("\\"{g}\\":{{\\"mode\\":\\"${{m{idx}}}\\",\\"vis\\":${{vn{idx}}},\\"heard\\":${{hn{idx}}},\\"alert\\":${{alr{idx}}}}}")\n'
            )
        inlined_guards = "".join(guard_blocks)
        src = (
            "@deterministic\n"
            "pub fn step(state: str, input: str) -> Result<str, str> {\n"
            "    let cs = std.json.Cursor.new(state)\n"
            "    let ci = std.json.Cursor.new(input)\n"
            '    let tick = ci.i64_or("tick", 0i64) catch { _ => 0i64 }\n'
            "    let ab = std.bytes.Bytes.with_capacity(1024u64)\n"
            '    ab.push_str("{")\n'
            f"    for i in 0u64..{n_targets}u64 {{\n"
            '        if i > 0u64 { ab.push_str(",") }\n'
            '        let dir = if ((tick + (i.to_i64() * 7i64)) % 60i64) < 30i64 { "1.5" } else { "-1.5" }\n'
            '        let vz = if (i % 2u64) == 1u64 { "0.6" } else { "-0.6" }\n'
            '        let tid = if i < 10u64 { "target_0${i}" } else { "target_${i}" }\n'
            r'        ab.push_str("\"${tid}\":{\"velocity\":[${dir},0,${vz}]}")' + "\n"
            "    }\n"
            '    ab.push_str("}")\n'
            "    let actors_json = ab.into_str_lossy()\n"
            '    let npc_json = "{}"\n'
            "    if tick == 1i64 {\n"
            r'        npc_json = "{\"sounds\":[{\"source\":\"target_00\",\"category\":\"footstep\",\"intensity\":1.0}],\"claims\":[{\"agent\":\"guard_00\",\"spot\":\"cover_00\"},{\"agent\":\"guard_01\",\"spot\":\"cover_01\"},{\"agent\":\"guard_02\",\"spot\":\"cover_02\"}],\"write\":[{\"agent\":\"guard_00\",\"key\":\"alert\",\"value\":true}]}"' + "\n"
            "    } else if (tick % 10i64) == 1i64 {\n"
            r'        npc_json = "{\"sounds\":[{\"source\":\"target_00\",\"category\":\"footstep\",\"intensity\":1.0}]}"' + "\n"
            "    } else if tick == 5i64 {\n"
            f'        npc_json = "{{\\"share\\":[{{\\"agent\\":\\"guard_00\\",\\"key\\":\\"alert\\",\\"to\\":{share_list_vn}}}]}}"\n'
            "    }\n"
            '    let req_json = "null"\n'
            "    if tick == 10i64 || tick == 45i64 || tick == 80i64 {\n"
            r'        req_json = "{\"tactical\":{\"type\":\"spots\",\"actor\":\"guard_00\",\"from\":{\"kind\":\"spots\",\"tags\":[\"cover\"],\"unclaimed\":true},\"criteria\":[{\"kind\":\"reachable\",\"filter\":true},{\"kind\":\"coverFrom\",\"from\":\"target_00\",\"weight\":2.0},{\"kind\":\"exposure\",\"max\":8.0,\"weight\":1.0},{\"kind\":\"distance\",\"to\":\"target_00\",\"prefer\":10.0,\"weight\":1.0}],\"navBudget\":8192,\"limit\":4}}"' + "\n"
            "    }\n"
            '    let prev_best = cs.str_or("bestSpot", "") catch { _ => "" }\n'
            '    let res_c = ci.field("results") catch { _ => std.json.Cursor.new("{}") }\n'
            '    let tac_c = res_c.field("tactical") catch { _ => std.json.Cursor.new("{}") }\n'
            '    let cands_c = tac_c.field("candidates") catch { _ => std.json.Cursor.new("[]") }\n'
            '    let c0_c = cands_c.index(0u64) catch { _ => std.json.Cursor.new("{}") }\n'
            '    let best = c0_c.str_or("id", "") catch { _ => "" }\n'
            "    if best.is_empty() { best = prev_best }\n"
            r'    let best_json = if best.is_empty() { "null" } else { "\"${best}\"" }' + "\n"
            '    let summary_part = ""\n'
            f"    if tick == {ticks}i64 {{\n"
            '        let npc_in = ci.field("npc") catch { _ => std.json.Cursor.new("{}") }\n'
            '        let agents_c = npc_in.field("agents") catch { _ => std.json.Cursor.new("{}") }\n'
            "        let sb = std.bytes.Bytes.with_capacity(512u64)\n"
            r'        sb.push_str(",\"summary\":{")' + "\n"
            f"{inlined_guards}"
            '        sb.push_str("}")\n'
            "        summary_part = sb.into_str_lossy()\n"
            "    }\n"
            r'    .Ok("{\"actors\":${actors_json},\"npc\":${npc_json},\"requests\":${req_json},\"state\":{\"bestSpot\":${best_json}${summary_part}}}")' + "\n"
            "}\n"
        )
    ops.append({"op": "script.set", "id": "game", "source": src})
    return ops, sample_guards


def _canon_spots_report(rep: Dict[str, Any]) -> Dict[str, Any]:
    return {
        "evaluated": rep.get("evaluated"),
        "passed": rep.get("passed"),
        "returned": rep.get("returned"),
        "budgetExhausted": rep.get("budgetExhausted"),
        "candidates": [
            {
                "rank": c.get("rank"),
                "id": c.get("id"),
                "pos": canon_f32_vec(c["position"]),
                "score": f32_hex(c["score"]),
                "breakdown": [
                    {
                        "name": b.get("name"),
                        "passed": b.get("passed"),
                        "score": f32_hex(b["score"]),
                        "blocker": b.get("blocker"),
                        "nearest": b.get("nearest"),
                    }
                    for b in c.get("breakdown", [])
                ],
            }
            for c in rep.get("candidates", [])
        ],
    }


# ---------------------------------------------------------------------------
# Plugin 2: `npc` — Workload 2A (48-NPC squad perception + policy + live spots)
# ---------------------------------------------------------------------------

def run_npc_squad_sim(
    ctx: common.BenchContext, cfg: common.EngineConfig, sample_idx: int
) -> common.SampleResult:
    n_guards = 24 if ctx.quick else 48
    n_targets = 8 if ctx.quick else 16
    ticks = 90 if ctx.quick else 180

    ops, _ = _build_npc_scene_ops(n_guards, n_targets, ticks, cfg.is_rust)

    with common.safe_tempdir(prefix=f"pe-npc-squad-{cfg.label}-") as td:
        root = Path(td)
        client = common.EngineClient(cfg, root / "state")
        r0 = client("project.create", path=str(root / "proj"), template="blank", requestKey="c1")
        client.session = client("session.open", project=str(root / "proj"), requestKey="o1")["session"]
        try:
            rev = client("scene.patch", base=r0["revision"], ops=ops, requestKey="sp1")["revision"]
            run_id = client("run.start", revision=rev, requestKey="rs1")["run"]
            step_res, step_meta = client.call_timed(
                "run.step", run=run_id, expectedTick=0, ticks=ticks, requestKey="st1"
            )
            if step_res.get("error"):
                raise RuntimeError(f"npc step error: {step_res['error']}")
            if step_res.get("tick") != ticks:
                raise RuntimeError(f"npc expected tick {ticks}, got {step_res.get('tick')}")
            ri = client("run.inspect", run=run_id)
            if ri.get("error"):
                raise RuntimeError(f"npc run error: {ri['error']}")
            insp = client("play.inspect", run=run_id)

            live_query = {
                "type": "spots",
                "actor": "guard_00",
                "from": {"kind": "spots", "tags": ["cover"], "unclaimed": True},
                "criteria": [
                    {"kind": "reachable", "filter": True},
                    {"kind": "coverFrom", "from": "target_00", "weight": 2.0},
                    {"kind": "exposure", "max": 8.0, "weight": 1.0},
                    {"kind": "distance", "to": "target_00", "prefer": 10.0, "weight": 1.0},
                    {"kind": "spacing", "team": "alpha", "min": 2.0, "weight": 1.0},
                ],
                "navBudget": 8192,
                "limit": 8,
            }
            live_spots, live_meta = client.call_timed("npc.spots", run=run_id, query=live_query)
            targets = _fetch_all_actors(client, run_id, ["translation"], prefix="target_")

            canon_targets = {
                tid: canon_f32_vec(targets[tid]["translation"]) for tid in sorted(targets.keys())
            }
            raw_state = dict(insp.get("state") or {})
            for vec_key in ("g1Center", "g2Center"):
                if isinstance(raw_state.get(vec_key), list):
                    raw_state[vec_key] = canon_f32_vec(raw_state[vec_key])
            canon_state = canon_f32_json(raw_state)
            canon_live_spots = _canon_spots_report(live_spots)

            return common.SampleResult(
                engine=cfg.label,
                sample_index=sample_idx,
                primary_value=float(step_meta["wall_ms"]),
                primary_unit="ms",
                metrics={
                    "step_wall_ms": float(step_meta["wall_ms"]),
                    "step_user_ms": float(step_meta["user_ms"]),
                    "step_sys_ms": float(step_meta["sys_ms"]),
                    "ms_per_tick": float(step_meta["wall_ms"]) / float(ticks),
                    "live_spots_ms": float(live_meta["wall_ms"]),
                    "guards": float(n_guards),
                    "targets": float(n_targets),
                    "ticks": float(ticks),
                },
                digests={
                    "targets_f32_sha256": common.sha256_json(canon_targets),
                    "npc_squad_state_sha256": common.sha256_json(canon_state),
                    "live_spots_sha256": common.sha256_json(canon_live_spots),
                },
                engine_specific_digests={
                    "run_digest": str(step_res.get("digest", "")),
                },
                memory_bytes={
                    "native_rss_max": int(max(step_meta["max_rss_bytes"], live_meta["max_rss_bytes"])),
                    "client_rss_max": int(client.max_rss_bytes),
                },
                notes={
                    "state": insp.get("state"),
                    "live_top3": [(c.get("id"), round(c["score"], 4)) for c in live_spots.get("candidates", [])[:3]],
                },
            )
        finally:
            try:
                client("session.close", requestKey="cl1")
            except Exception:
                pass


# ---------------------------------------------------------------------------
# Plugin 2: `npc` — Workload 2B (Offline `npc.spots` multi-generator batch)
# ---------------------------------------------------------------------------

def run_npc_spots_offline(
    ctx: common.BenchContext, cfg: common.EngineConfig, sample_idx: int
) -> common.SampleResult:
    n_guards = 24 if ctx.quick else 48
    n_targets = 8 if ctx.quick else 16
    ops, _ = _build_npc_scene_ops(n_guards, n_targets, 10, cfg.is_rust)

    queries = [
        (
            "authored_spots",
            {
                "type": "spots",
                "actor": "guard_00",
                "from": {"kind": "spots", "tags": ["cover"], "unclaimed": True},
                "criteria": [
                    {"kind": "reachable", "filter": True},
                    {"kind": "coverFrom", "from": "target_00", "weight": 2.0},
                    {"kind": "exposure", "max": 8.0, "weight": 1.0},
                    {"kind": "distance", "to": "target_00", "prefer": 10.0, "weight": 1.0},
                    {"kind": "spacing", "team": "alpha", "min": 2.0, "weight": 1.0},
                ],
                "limit": 8,
            },
        ),
        (
            "nav_ring",
            {
                "type": "spots",
                "actor": "guard_00",
                "from": {
                    "kind": "navRing",
                    "center": "target_00",
                    "minRadius": 4.0,
                    "maxRadius": 12.0,
                    "rings": 3,
                    "spokes": 12,
                    "snapToNav": True,
                },
                "criteria": [
                    {"kind": "reachable", "filter": True},
                    {"kind": "coverFrom", "from": "target_00", "weight": 2.0},
                    {"kind": "facing", "of": "target_00", "prefer": -1.0, "weight": 1.0},
                ],
                "navBudget": 4096,
                "maxCandidates": 36,
                "limit": 8,
            },
        ),
        (
            "nav_grid",
            {
                "type": "spots",
                "actor": "guard_00",
                "from": {"kind": "navGrid", "center": "guard_00", "halfExtent": 6.0, "spacing": 2.0, "snapToNav": True},
                "criteria": [
                    {"kind": "pathCost", "max": 20.0, "weight": 1.0},
                    {"kind": "lineOfSight", "to": "target_00", "want": True, "weight": 2.0},
                ],
                "navBudget": 4096,
                "maxCandidates": 49,
                "limit": 8,
            },
        ),
    ]

    with common.safe_tempdir(prefix=f"pe-npc-off-{cfg.label}-") as td:
        root = Path(td)
        client = common.EngineClient(cfg, root / "state")
        r0 = client("project.create", path=str(root / "proj"), template="blank", requestKey="c1")
        client.session = client("session.open", project=str(root / "proj"), requestKey="o1")["session"]
        try:
            client("scene.patch", base=r0["revision"], ops=ops, requestKey="sp1")
            total_ms = 0.0
            max_rss = 0
            digests: Dict[str, str] = {}
            metrics: Dict[str, float] = {}
            notes: Dict[str, Any] = {}
            for qname, qbody in queries:
                rep, meta = client.call_timed("npc.spots", query=qbody)
                total_ms += float(meta["wall_ms"])
                max_rss = max(max_rss, int(meta["max_rss_bytes"]))
                metrics[f"{qname}_ms"] = float(meta["wall_ms"])
                digests[f"{qname}_sha256"] = common.sha256_json(_canon_spots_report(rep))
                notes[qname] = {
                    "passed": rep.get("passed"),
                    "expansions": rep.get("expansions"),
                    "top3": [(c.get("id"), round(c["score"], 4)) for c in rep.get("candidates", [])[:3]],
                }

            return common.SampleResult(
                engine=cfg.label,
                sample_index=sample_idx,
                primary_value=total_ms,
                primary_unit="ms",
                metrics={"total_offline_spots_ms": total_ms, **metrics},
                digests=digests,
                memory_bytes={
                    "native_rss_max": max_rss,
                    "client_rss_max": int(client.max_rss_bytes),
                },
                notes=notes,
            )
        finally:
            try:
                client("session.close", requestKey="cl1")
            except Exception:
                pass


# ---------------------------------------------------------------------------
# Plugin 3: `ui` — Workload 3A (Dense 110-node flex/wrap HUD+Menu ui.test)
# ---------------------------------------------------------------------------

DENSE_HUD_CSS = """
screen { width: 100%; height: 100%; display: flex; flex-direction: column; background: #12161f; color: #e8eef7; padding: 12px; gap: 8px; }
.topbar { display: flex; flex-direction: row; justify-content: space-between; align-items: center; height: 44px; padding: 6px 12px; background: #1d2533; border-radius: 6px; }
.body { display: flex; flex-direction: row; flex-grow: 1; gap: 10px; }
.sidebar { width: 220px; display: flex; flex-direction: column; gap: 6px; background: #181f2b; padding: 8px; border-radius: 6px; }
.main { flex-grow: 1; display: flex; flex-direction: column; gap: 8px; background: #181f2b; padding: 10px; border-radius: 6px; }
.grid { display: flex; flex-direction: row; flex-wrap: wrap; gap: 6px; }
.card { width: 140px; height: 64px; display: flex; flex-direction: column; justify-content: space-between; padding: 6px 8px; background: #232d40; border-radius: 4px; }
.card.sel { background: #365985; }
.bar { height: 6px; background: #0d1117; border-radius: 3px; }
.fill { height: 6px; background: #4ea8de; border-radius: 3px; }
.tab { height: 34px; padding: 6px 10px; background: #253045; border-radius: 4px; }
.tab.active { background: #3b6ea5; }
"""

DENSE_HUD_JSX = """
const ITEMS = [
  "Blade","Shield","Lantern","Compass","Rations","Rope","Potion","Scroll",
  "Amulet","Cloak","Boots","Helm","Bow","Quiver","Torch","Key",
  "Map","Gem","Ring","Staff","Book","Herb","Flint","Bell"
]
function view(u) {
  const s = u.state
  const tab = s.tab
  const cards = ITEMS.map((_, i) => {
    const idx = (i + s.offset) % 24
    const qty = ((idx * 3 + s.step + (tab === "craft" ? 5 : 1)) % 99) + 1
    const pct = ((qty * 7) % 100)
    const cls = (i === s.selected) ? "card sel" : "card"
    return (
      <button id={"item-" + i} class={cls} onPress={"pick:" + i}>
        <text>{ITEMS[idx]} #{qty}</text>
        <box class="bar"><box class="fill" style={{width: pct + "%"}} /></box>
      </button>
    )
  })
  return (
    <screen id="hud">
      <box class="topbar">
        <text id="title">Squad HUD - Tab {tab} - Step {s.step}</text>
        <text id="stats">HP {s.hp}/100 - Gold {s.gold} - Sel {s.selected}</text>
      </box>
      <box class="body">
        <box class="sidebar">
          <button id="tab-gear" class={tab==="gear" ? "tab active" : "tab"} onPress="tab:gear">Gear</button>
          <button id="tab-craft" class={tab==="craft" ? "tab active" : "tab"} onPress="tab:craft">Craft</button>
          <button id="tab-squad" class={tab==="squad" ? "tab active" : "tab"} onPress="tab:squad">Squad</button>
          <button id="btn-shift" class="tab" onPress="shift">Shift Grid</button>
          <button id="btn-heal" class="tab" onPress="heal">Heal +5</button>
          <text id="log">Last: {s.last}</text>
        </box>
        <box class="main">
          <box class="grid">{cards}</box>
        </box>
      </box>
    </screen>
  )
}
function handle(e, s, u) {
  if (!e.action) return
  s.step++
  if (e.action === "tab:gear") { s.tab = "gear"; s.last = "gear"; command("route", {tab: "gear"}) }
  else if (e.action === "tab:craft") { s.tab = "craft"; s.last = "craft"; command("route", {tab: "craft"}) }
  else if (e.action === "tab:squad") { s.tab = "squad"; s.last = "squad"; command("route", {tab: "squad"}) }
  else if (e.action === "shift") { s.offset = (s.offset + 1) % 24; s.gold += 3; s.last = "shift:" + s.offset }
  else if (e.action === "heal") { s.hp = Math.min(100, s.hp + 5); s.last = "heal:" + s.hp }
  else if (e.action.startsWith("pick:")) {
    const k = Number(e.action.slice(5))
    s.selected = k
    s.gold += 1
    s.last = "pick:" + k
    command("select", {index: k, step: s.step})
  }
}
"""


def run_ui_dense_hud_trial(
    ctx: common.BenchContext, cfg: common.EngineConfig, sample_idx: int
) -> common.SampleResult:
    rounds = 10 if ctx.quick else 20  # 60 or 120 events
    source = {
        "version": 1,
        "initial": {"tab": "gear", "step": 0, "offset": 0, "selected": 0, "hp": 70, "gold": 100, "last": "init"},
        "css": DENSE_HUD_CSS,
        "jsx": DENSE_HUD_JSX,
    }
    inputs: List[Dict[str, Any]] = []
    for k in range(rounds):
        inputs.extend([
            {"type": "activate", "node": f"item-{k % 24}"},
            {"type": "activate", "node": "btn-shift"},
            {"type": "activate", "node": "tab-craft" if k % 3 == 0 else ("tab-squad" if k % 3 == 1 else "tab-gear")},
            {"type": "activate", "node": "btn-heal"},
            {"type": "key", "key": "Tab"},
            {"type": "wait", "atMs": (k + 1) * 200},
        ])

    with common.safe_tempdir(prefix=f"pe-ui-hud-{cfg.label}-") as td:
        root = Path(td)
        client = common.EngineClient(cfg, root / "state")
        client("project.create", path=str(root / "proj"), template="blank", requestKey="c1")
        client.session = client("session.open", project=str(root / "proj"), requestKey="o1")["session"]
        try:
            rep, meta = client.call_timed(
                "ui.test", source=source, viewport={"size": [1280, 720]}, inputs=inputs, limit=256
            )
            timeline_digests = [t.get("digest", "") for t in rep.get("timeline", [])]
            return common.SampleResult(
                engine=cfg.label,
                sample_index=sample_idx,
                primary_value=float(meta["wall_ms"]),
                primary_unit="ms",
                metrics={
                    "trial_wall_ms": float(meta["wall_ms"]),
                    "trial_user_ms": float(meta["user_ms"]),
                    "ms_per_event": float(meta["wall_ms"]) / float(len(inputs)),
                    "events": float(len(inputs)),
                    "rows": float(len(rep.get("ui", {}).get("rows", []))),
                    "draw_instances": float(rep.get("draw", {}).get("instances", 0)),
                    "draw_glyphs": float(rep.get("draw", {}).get("glyphs", 0)),
                },
                digests={
                    "draw_blake3": str(rep.get("ui", {}).get("digest", "")),
                    "timeline_sha256": common.sha256_json(timeline_digests),
                    "commands_sha256": common.sha256_json(rep.get("commands", [])),
                    "state_sha256": common.sha256_json(rep.get("snapshot", {}).get("state")),
                },
                memory_bytes={
                    "native_rss_max": int(meta["max_rss_bytes"]),
                    "client_rss_max": int(client.max_rss_bytes),
                },
                notes={
                    "rows": len(rep.get("ui", {}).get("rows", [])),
                    "commands": len(rep.get("commands", [])),
                    "draw": rep.get("draw"),
                },
            )
        finally:
            try:
                client("session.close", requestKey="cl1")
            except Exception:
                pass


# ---------------------------------------------------------------------------
# Plugin 3: `ui` — Workload 3B (Real `toolkit.ui` multi-modal interaction)
# ---------------------------------------------------------------------------

def run_ui_toolkit_interaction(
    ctx: common.BenchContext, cfg: common.EngineConfig, sample_idx: int
) -> common.SampleResult:
    toolkit_dir = ROOT / "tests/fixtures/toolkit.ui"
    source = dict(
        json.loads((toolkit_dir / "config.json").read_text(encoding="utf-8")),
        jsx=with_libraries(toolkit_dir / "game.jsx"),
        css=with_libraries(toolkit_dir / "game.css"),
    )
    loops = 1 if ctx.quick else 2

    with common.safe_tempdir(prefix=f"pe-ui-toolkit-{cfg.label}-") as td:
        root = Path(td)
        proj = root / "proj"
        client = common.EngineClient(cfg, root / "state")
        client("project.create", path=str(proj), template="blank", requestKey="c1")
        client.session = client("session.open", project=str(proj), requestKey="o1")["session"]
        try:
            for asset in json.loads((toolkit_dir / "assets.json").read_text(encoding="utf-8")):
                asset_copy = dict(asset)
                src_f = toolkit_dir / asset_copy.pop("file")
                dst = proj / "assets/ui" / src_f.name
                dst.parent.mkdir(parents=True, exist_ok=True)
                dst.write_bytes(src_f.read_bytes())
                client(
                    "asset.import",
                    path=str(dst),
                    base=client("session.attach")["revision"],
                    settings={"interface": True},
                    requestKey=f"asset-{asset_copy['id']}",
                    **asset_copy,
                )
            client("ui.set", base=client("session.attach")["revision"], source=source, requestKey="u1")

            total_ms = 0.0
            max_rss = 0
            all_commands: List[Any] = []
            final_digest = ""
            final_state: Any = None
            all_timeline: List[str] = []
            total_events = 0

            for _ in range(loops):
                report, m0 = client.call_timed("ui.test", viewport={"size": [960, 600]}, limit=128)
                total_ms += float(m0["wall_ms"])
                max_rss = max(max_rss, int(m0["max_rss_bytes"]))

                def node(identifier: str) -> Dict[str, Any]:
                    return next(n for n in report["semantics"] if n["id"] == identifier)

                def center(identifier: str) -> Tuple[float, float]:
                    box = node(identifier)["bounds"]
                    return box["x"] + box["width"] / 2.0, box["y"] + box["height"] / 2.0

                def tap(identifier: str, dy: float = 0.0) -> List[Dict[str, Any]]:
                    x, y = center(identifier)
                    return [
                        {"type": "pointerdown", "x": x, "y": y + dy},
                        {"type": "pointerup", "x": x, "y": y + dy},
                    ]

                def pull(a: str, b: str, touch: bool = False) -> List[Dict[str, Any]]:
                    x, y = center(a)
                    u, v = center(b)
                    kinds = ("touchstart", "touchmove", "touchend") if touch else ("pointerdown", "pointermove", "pointerup")
                    return [
                        {"type": kinds[0], "x": x, "y": y, "id": 3},
                        {"type": kinds[1], "x": (x + u) / 2.0, "y": (y + v) / 2.0, "id": 3},
                        {"type": kinds[1], "x": u, "y": v, "id": 3},
                        {"type": kinds[2], "x": u, "y": v, "id": 3},
                    ]

                def play(*ev_list: Dict[str, Any]) -> None:
                    nonlocal report, total_ms, max_rss, total_events
                    report, m = client.call_timed(
                        "ui.test", snapshot=report["snapshot"], inputs=list(ev_list), limit=128
                    )
                    total_ms += float(m["wall_ms"])
                    max_rss = max(max_rss, int(m["max_rss_bytes"]))
                    total_events += len(ev_list)
                    all_commands.extend(report.get("commands", []))
                    all_timeline.extend(t.get("digest", "") for t in report.get("timeline", []))

                play(*pull("bag-0", "belt-1"))
                play(*pull("bag-1", "bag-3", touch=True))
                play(
                    {"type": "focus", "node": "tab-pack"},
                    *[{"type": "gamepad", "key": k} for k in ("DPadDown", "DPadRight", "Grab", "DPadDown", "Accept")],
                )
                play(*[{"type": "key", "key": k} for k in ("Enter", "ArrowRight", "ArrowRight", "ArrowRight", "ArrowUp", "Enter")])
                play(*tap("reset"))
                play({"type": "key", "key": "Escape"})
                play({"type": "key", "key": "Enter"}, {"type": "gamepad", "key": "Back"})
                play({"type": "key", "key": "Enter"}, {"type": "key", "key": "Tab"}, {"type": "key", "key": "Enter"})
                play({"type": "gamepad", "key": "TabNext"})
                play(
                    {"type": "key", "key": "Tab"},
                    {"type": "key", "key": "End", "control": True},
                    {"type": "key", "key": "Enter"},
                    {"type": "composition", "text": "ming"},
                    {"type": "compositionend", "text": "明"},
                    {"type": "paste", "text": " שלום"},
                    {"type": "key", "key": "ArrowUp"},
                    {"type": "text", "text": "!"},
                )
                play(*tap("tab-options"), *[{"type": "key", "key": k} for k in ("Tab", "Enter", "ArrowDown", "Enter")])
                play(*tap("theme"))
                play(*tap("theme/option1"))
                final_digest = str(report["ui"]["digest"])
                final_state = report["snapshot"]["state"]

            return common.SampleResult(
                engine=cfg.label,
                sample_index=sample_idx,
                primary_value=total_ms,
                primary_unit="ms",
                metrics={
                    "total_wall_ms": total_ms,
                    "events": float(total_events),
                    "loops": float(loops),
                },
                digests={
                    "draw_blake3": final_digest,
                    "timeline_sha256": common.sha256_json(all_timeline),
                    "commands_sha256": common.sha256_json(all_commands),
                    "state_sha256": common.sha256_json(final_state),
                },
                memory_bytes={
                    "native_rss_max": max_rss,
                    "client_rss_max": int(client.max_rss_bytes),
                },
                notes={"events": total_events, "commands": len(all_commands)},
            )
        finally:
            try:
                client("session.close", requestKey="cl1")
            except Exception:
                pass


# ---------------------------------------------------------------------------
# Plugin 3: `ui` — Workload 3C (Active `UiPlugin` SimPlugin tick loop)
# ---------------------------------------------------------------------------

def run_ui_simplugin_ticks(
    ctx: common.BenchContext, cfg: common.EngineConfig, sample_idx: int
) -> common.SampleResult:
    n_buttons = 80 if ctx.quick else 120
    ticks = 240 if ctx.quick else 600
    items_jsx = "\n".join(
        f'    <button id="b{i}" class="card" onPress="p{i}">Item {i}</button>' for i in range(n_buttons)
    )
    static_ui = {
        "version": 1,
        "initial": {},
        "css": (
            "screen { width:100%; height:100%; display:flex; flex-direction:row; "
            "flex-wrap:wrap; gap:4px; padding:8px; background:#111; } "
            ".card { width:120px; height:40px; background:#234; color:#eee; border-radius:4px; }"
        ),
        "jsx": f'function view(u) {{\n  return (<screen id="menu">\n{items_jsx}\n  </screen>)\n}}',
    }

    with common.safe_tempdir(prefix=f"pe-ui-sim-{cfg.label}-") as td:
        root = Path(td)
        client = common.EngineClient(cfg, root / "state")
        r0 = client("project.create", path=str(root / "proj"), template="blank", requestKey="c1")
        client.session = client("session.open", project=str(root / "proj"), requestKey="o1")["session"]
        try:
            rev = client("ui.set", base=r0["revision"], source=static_ui, requestKey="u1")["revision"]
            rev = client(
                "scene.patch",
                base=rev,
                ops=[{"op": "game.set", "field": "pluginConfigs", "value": {"ui": True}}],
                requestKey="p1",
            )["revision"]
            ui_read = client("ui.read")
            run_id = client("run.start", revision=rev, requestKey="rs1")["run"]
            step_res, step_meta = client.call_timed(
                "run.step", run=run_id, expectedTick=0, ticks=ticks, requestKey="st1"
            )
            ri = client("run.inspect", run=run_id)
            if ri.get("error"):
                raise RuntimeError(f"ui sim run error: {ri['error']}")
            return common.SampleResult(
                engine=cfg.label,
                sample_index=sample_idx,
                primary_value=float(step_meta["wall_ms"]),
                primary_unit="ms",
                metrics={
                    "step_wall_ms": float(step_meta["wall_ms"]),
                    "step_user_ms": float(step_meta["user_ms"]),
                    "ms_per_tick": float(step_meta["wall_ms"]) / float(ticks),
                    "buttons": float(n_buttons),
                    "ticks": float(ticks),
                },
                digests={
                    "tick_and_ui_sha256": common.sha256_json({
                        "tick": step_res.get("tick"),
                        "hasSource": bool(ui_read.get("source")),
                    }),
                },
                engine_specific_digests={
                    "run_digest": str(step_res.get("digest", "")),
                },
                memory_bytes={
                    "native_rss_max": int(step_meta["max_rss_bytes"]),
                    "client_rss_max": int(client.max_rss_bytes),
                },
                notes={"buttons": n_buttons, "ticks": ticks},
            )
        finally:
            try:
                client("session.close", requestKey="cl1")
            except Exception:
                pass


# ---------------------------------------------------------------------------
# Workload Registry & Scorecard Rendering
# ---------------------------------------------------------------------------

WORKLOADS: List[Tuple[str, common.SubsystemSpec]] = [
    (
        "crowds",
        common.SubsystemSpec(
            index=1,
            key="crowds_crossing_sim",
            name="crowds: 300-Agent Crossing + Obstacles + 400 Streams (240t)",
            primary_metric="step_wall_ms",
            primary_unit="ms",
            lower_is_better=True,
            surfaces=["native-cli"],
            reuses=["plugins/crowds/examples/use.venom"],
            description="Two opposing 150-agent dynamic formations crossing around 2 obstacles plus 400 logical district stream pedestrians over 240 ticks.",
            check_prereqs=_check_cli_engine,
            run_sample=run_crowds_crossing,
            root_cause_hint=(
                "Venom per-tick SimState::without_tables -> CrowdsState.clone_state() "
                "(plugins/crowds/src/world_plugin.blood:995-1001, sim.blood:1356-1377) runs full PECR "
                "binary serialize + JSON config encode/parse + restore + steer_rebuild_derived every tick"
            ),
        ),
    ),
    (
        "crowds",
        common.SubsystemSpec(
            index=2,
            key="crowds_nav_and_query",
            name="crowds: Cooker + Navmesh Coupling (60a/120t) + crowds.query",
            primary_metric="step_wall_ms",
            primary_unit="ms",
            lower_is_better=True,
            surfaces=["native-cli"],
            reuses=["plugins/crowds/src/author.blood"],
            description="Crowds cooker (crowds.create + crowds.plan), 60-agent navmesh-coupled run, and live crowds.query verification.",
            check_prereqs=_check_cli_engine,
            run_sample=run_crowds_nav_and_query,
            root_cause_hint=(
                "PARITY_FAIL: (1) crowds.query is a static stub in Venom (plugins/crowds/src/author.blood:1636-1667; "
                "packages/engine/src/run_reads.blood:505 omits crowds.query); (2) nav coupling diverges 4.29m because "
                "plugins/navigation/src/sim.blood:42 WalkabilityGrid.from_mesh ignores live physics bodies vs Rust sim.rs:225"
            ),
        ),
    ),
    (
        "npc",
        common.SubsystemSpec(
            index=3,
            key="npc_squad_sim",
            name="npc: 48-NPC Squad Perception + Policy + Facts/Claims + Live Spots (180t)",
            primary_metric="step_wall_ms",
            primary_unit="ms",
            lower_is_better=True,
            surfaces=["native-cli"],
            reuses=["tests/e2e/npc_ai.py"],
            description="48 NPCs (2 teams, declarative state/utility Policy), 16 moving targets, 16 walls, 24 spots, 2 shadow lights, navmesh, sounds/claims/facts, in-script spots requests, and live npc.spots.",
            check_prereqs=_check_cli_engine,
            run_sample=run_npc_squad_sim,
            root_cause_hint=(
                "Venom per-tick 2x NpcStorage clones + 4x NpcScene copies (walk_mesh + physics + poses) + "
                "2x NpcPlan clones (plugins/npc/src/world_plugin.blood:264-348,1208-1220,1567,1641; runtime.blood:504,517-518) "
                "+ O(B) linear raycasts in NpcQueryIndex (world_adapter.blood:566-726)"
            ),
        ),
    ),
    (
        "npc",
        common.SubsystemSpec(
            index=4,
            key="npc_spots_offline",
            name="npc: Offline npc.spots Tactical Queries (Spots + NavRing + NavGrid)",
            primary_metric="total_offline_spots_ms",
            primary_unit="ms",
            lower_is_better=True,
            surfaces=["native-cli"],
            reuses=["tests/e2e/npc_ai.py"],
            description="Offline npc.spots scoring across authored Spot entities, navRing, and navGrid with reachability, cover, exposure, distance, facing, and spacing criteria.",
            check_prereqs=_check_cli_engine,
            run_sample=run_npc_spots_offline,
            root_cause_hint=(
                "PARITY_FAIL: Venom offline npc.spots (plugins/npc/src/author.blood:521-522,752,772) collapses "
                "pe_walk.NavMesh to NpcWalkMesh and runs octile grid A* (world_adapter.blood:1083-1157) with different "
                "path costs & expansion budgets vs Rust/live pe_walk::NavProbe"
            ),
        ),
    ),
    (
        "ui",
        common.SubsystemSpec(
            index=5,
            key="ui_dense_hud_trial",
            name="ui: Dense 110-Node Reactive Flex/Wrap HUD+Menu (ui.test, 120 events)",
            primary_metric="trial_wall_ms",
            primary_unit="ms",
            lower_is_better=True,
            surfaces=["native-cli"],
            reuses=["tests/e2e/ui_trial.py"],
            description="110-node nested flex/wrap HUD + 24-card inventory/craft/squad grid with reactive data bindings, tab routing, keyboard Tab focus, commands, and draw-list generation.",
            check_prereqs=_check_cli_engine,
            run_sample=run_ui_dense_hud_trial,
            root_cause_hint=(
                "Venom pure-Venom tree-walking JS/JSX interpreter (packages/pe-menu/src/runtime.blood) cloning UiVal/UiScope "
                "per event vs Rust Psychoscript bytecode VM, plus packages/interface/src/{layout,tree,draw}.blood recomputation"
            ),
        ),
    ),
    (
        "ui",
        common.SubsystemSpec(
            index=6,
            key="ui_toolkit_interaction",
            name="ui: toolkit.ui Multi-Modal Interaction (Pointer/Touch/Pad/Key/IME/Dialog)",
            primary_metric="total_wall_ms",
            primary_unit="ms",
            lower_is_better=True,
            surfaces=["native-cli"],
            reuses=["tests/e2e/ui_trial.py", "tests/fixtures/toolkit.ui"],
            description="Full tests/fixtures/toolkit.ui interaction tape (drag-drop, touch, gamepad, keyboard, modal dialog focus trap, Unicode IME, combobox scroll) via ui.test.",
            check_prereqs=_check_cli_engine,
            run_sample=run_ui_toolkit_interaction,
            root_cause_hint=(
                "Venom pe-menu tree-walking JS/JSX interpreter + pure-Blood text shaping/layout across multi-step ui.test snapshots"
            ),
        ),
    ),
    (
        "ui",
        common.SubsystemSpec(
            index=7,
            key="ui_simplugin_ticks",
            name="ui: Active UiPlugin Runtime Tick Loop (120-node UI, 600 ticks)",
            primary_metric="step_wall_ms",
            primary_unit="ms",
            lower_is_better=True,
            surfaces=["native-cli"],
            reuses=["plugins/ui/src/world_plugin.blood"],
            description="Active pluginConfigs.ui=true simulation with 120-node authored UI across 600 run.step ticks.",
            check_prereqs=_check_cli_engine,
            run_sample=run_ui_simplugin_ticks,
            root_cause_hint=(
                "Prebuilt Venom binary (17:29) predates W6-1 (SimState.duplicate rebuild_session_for); PLUS unfixed in source: "
                "packages/pe-stock/src/plugins.blood:191,634-657 still calls dp_clone_ui & omits ui from move_tables, AND "
                "plugins/ui/src/world_plugin.blood:515-521 runs full live.update() layout+atlas+BLAKE3 every sim tick vs Rust sim.rs:267-275 O(1) counter"
            ),
        ),
    ),
]


def _render_plugin_scorecard(
    report: Dict[str, Any], plugin_map: Dict[str, str]
) -> str:
    lines: List[str] = [
        "# W7-P3 Plugin Differential Parity & Performance Scorecard (`crowds`, `npc`, `ui`)",
        "",
        f"Generated: `{report['generated_utc']}`  ",
        f"Host: `{report['host']['platform']}` ({report['host']['cpu_count']} CPUs, Python `{report['host']['python']}`)  ",
        f"Config: `repeats={report['config']['repeats']}`, `quick={report['config']['quick']}`, `schedule=ABBA`",
        "",
        "## 3-Plugin Parity & Perf Scorecard",
        "",
        "| Plugin | Workload | Rust ms | Venom ms | Diff % | Speedup (R/V) | Mem R vs V (MiB) | Digest Parity | Root Cause |",
        "| --- | --- | ---: | ---: | ---: | ---: | ---: | --- | --- |",
    ]
    for row in report["subsystems"]:
        key = row["key"]
        plugin = plugin_map.get(key, "?")
        engs = row.get("engines") or {}
        r_p50 = (engs.get("rust") or {}).get("primary", {}).get("p50")
        v_p50 = (engs.get("venom") or {}).get("primary", {}).get("p50")
        r_mem = common._best_memory(engs.get("rust") or {})
        v_mem = common._best_memory(engs.get("venom") or {})
        r_ms = f"{r_p50:.1f}" if r_p50 is not None else "—"
        v_ms = f"{v_p50:.1f}" if v_p50 is not None else "—"
        if r_p50 is not None and v_p50 is not None and r_p50 > 0 and v_p50 > 0:
            diff_pct = ((v_p50 - r_p50) / r_p50) * 100.0
            diff_s = f"{diff_pct:+.1f}%"
            spd_s = f"{r_p50 / v_p50:.2f}x"
        else:
            diff_s = "—"
            spd_s = "—"
        r_mib = f"{r_mem / 1048576.0:.1f}" if r_mem else "—"
        v_mib = f"{v_mem / 1048576.0:.1f}" if v_mem else "—"
        parity_ok = bool((row.get("parity") or {}).get("ok"))
        parity_s = "`PASS`" if parity_ok else "`FAIL`"
        rc = (row.get("root_cause") or "—").replace("|", "/").replace("\n", " ")
        lines.append(
            f"| `{plugin}` | {row['name']} | {r_ms} | {v_ms} | {diff_s} | {spd_s} | "
            f"{r_mib} vs {v_mib} | {parity_s} | {rc} |"
        )

    lines.extend(["", "---", "", common.render_markdown(report)])
    return "\n".join(lines)


def main() -> None:
    parser = argparse.ArgumentParser(
        description="W7-P3 Differential Parity & Performance Suite for crowds, npc, and ui plugins."
    )
    parser.add_argument("--rust-home", type=Path, default=_default_rust_home())
    parser.add_argument("--rust-engine", type=Path)
    parser.add_argument("--venom-engine", type=Path, default=_default_venom_engine())
    parser.add_argument("--rust-client", type=Path)
    parser.add_argument("--venom-client", type=Path, default=_default_venom_client())
    parser.add_argument("--repeats", type=int, default=2)
    parser.add_argument("--quick", action="store_true")
    parser.add_argument(
        "--only",
        type=str,
        default="",
        help="Comma-separated filter by plugin name (crowds,npc,ui) or workload key.",
    )
    parser.add_argument("--out", type=Path, default=Path("/tmp/bench-plugins-p3"))
    parser.add_argument(
        "--strict",
        action="store_true",
        help="Exit non-zero if any workload reports PARITY_FAIL.",
    )
    args = parser.parse_args()

    engines = common.make_default_engines(
        rust_home=args.rust_home,
        rust_engine=args.rust_engine,
        venom_engine=args.venom_engine,
        rust_client=args.rust_client,
        venom_client=args.venom_client,
    )
    out_dir = args.out.resolve()
    ctx = common.BenchContext(
        out_dir=out_dir,
        cache_dir=out_dir / "_cache",
        engines=engines,
        only="both",
        repeats=max(1, args.repeats),
        quick=args.quick,
        dry_run=False,
        browser=False,
        node_bin=common.discover_node(),
        browser_env=common.discover_browser_env(),
    )

    filters = {f.strip().lower() for f in args.only.split(",") if f.strip()}
    selected = [
        (plug, spec)
        for plug, spec in WORKLOADS
        if not filters or plug.lower() in filters or spec.key.lower() in filters
    ]
    if not selected:
        parser.error(f"No workloads match --only={args.only!r}")

    plugin_map = {spec.key: plug for plug, spec in selected}
    results: List[Dict[str, Any]] = []
    for plug, spec in selected:
        print(f"[W7-P3] Running [{plug}] {spec.key} (repeats={ctx.repeats}, quick={ctx.quick})...", flush=True)
        res = common.execute_subsystem(ctx, spec)
        # Attach plugin tag, speedup (R/V), and explicit root-cause annotation even on PARITY_FAIL
        res["plugin"] = plug
        engs = res.get("engines") or {}
        r_p50 = (engs.get("rust") or {}).get("primary", {}).get("p50")
        v_p50 = (engs.get("venom") or {}).get("primary", {}).get("p50")
        if r_p50 and v_p50 and r_p50 > 0 and v_p50 > 0:
            res["speedup_r_over_v"] = round(r_p50 / v_p50, 4)
            res["raw_diff_pct"] = round(((v_p50 - r_p50) / r_p50) * 100.0, 2)
        else:
            res["speedup_r_over_v"] = None
            res["raw_diff_pct"] = None
        if res["status"] == "PARITY_FAIL" and spec.root_cause_hint:
            res["root_cause"] = f"{spec.root_cause_hint} | Mismatches: {res.get('root_cause', '')}"
        results.append(res)
        print(
            f"        -> status={res['status']} rust={r_p50 and round(r_p50, 1)}ms "
            f"venom={v_p50 and round(v_p50, 1)}ms diff={res['raw_diff_pct']}% "
            f"parity={'PASS' if (res.get('parity') or {}).get('ok') else 'FAIL'}",
            flush=True,
        )

    report = common.build_report(ctx, results)
    report["suite"] = "w7-p3-plugins-crowds-npc-ui"
    out_dir.mkdir(parents=True, exist_ok=True)
    json_path = out_dir / "report.json"
    md_path = out_dir / "report.md"
    md_text = _render_plugin_scorecard(report, plugin_map)
    json_path.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    md_path.write_text(md_text, encoding="utf-8")

    print("\n" + md_text)
    print(f"Wrote {json_path} and {md_path}")

    errors = [r for r in results if r["status"] == "ERROR"]
    parity_fails = [r for r in results if r["status"] == "PARITY_FAIL"]
    if errors:
        sys.exit(1)
    if args.strict and parity_fails:
        sys.exit(2)


if __name__ == "__main__":
    main()
