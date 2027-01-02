#!/usr/bin/env python3
"""Differential Functional & Performance Parity Benchmark for 3 PsychoEngine Plugins:
  1. destruction (all 12 cooker RPCs, all 6 solid & 6 breakable fracture patterns + ops + rubble,
                  status/configure/clear/query, multi-command sim + cache record/play/seek + snapshot rollback)
  2. terrain     (full 15-modifier volumetric + PBR surface stack: landforms, erosion, pad, road, river, lake,
                  cave, arch, overhang, boolean, noise3d, paint, weights, sample3d, inspect+topo, remove)
  3. light-baker (3-reflection-probe GPU bake, multi-mirror incremental reuse, unchanged short-circuit,
                  scene.bakes empty/fresh/stale, validation)

Drives BOTH Rust (`origin/rust`) and Venom (`origin/main`) engines on identical
deterministic inputs using ABBA alternating execution, peak RSS telemetry, and
cryptographic output parity verification via `tests/bench/common.py`.

Example:
  python3 -B tests/bench/plugins/destruction_terrain_lightbaker.py \\
    --rust-home /tmp/pe-rust-bench --repeats 2 --out /tmp/bench-plugins-d1
"""
from __future__ import annotations

import argparse
from datetime import datetime, timezone
import json
import math
import os
from pathlib import Path
import struct
import subprocess
import sys
import time
from typing import Any, Dict, List, Optional, Sequence, Tuple
import zipfile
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
    SampleResult,
    SubsystemSpec,
    build_report,
    discover_browser_env,
    discover_node,
    execute_subsystem,
    ground_code,
    make_default_engines,
    program_file,
    safe_tempdir,
    sha256_json,
)

# ---------------------------------------------------------------------------
# Helpers & Authoring Player Discovery
# ---------------------------------------------------------------------------

AUTHORING_PLAYERS: Dict[str, Optional[Path]] = {"rust": None, "venom": None}


def _binary_has_path_tracer(path: Path) -> bool:
    """Matches Rust `crates/engine/src/desktop.rs:184` (`const TRACER = b"fn path_trace("`)."""
    try:
        data = path.read_bytes()
        return b"fn path_trace(" in data
    except OSError:
        return False


def _resolve_authoring_player(cfg: EngineConfig, override: Optional[Path], *, require_tracer: bool = True) -> Optional[Path]:
    if override is not None:
        p = program_file(override.resolve())
        if not p.is_file():
            return None
        if require_tracer and not _binary_has_path_tracer(p):
            return None
        return p
    candidates: List[Path] = [
        cfg.home / "target/native/authoring/psychoengine-player",
        cfg.engine.resolve().parents[1] / "native/authoring/psychoengine-player",
    ]
    if cfg.is_rust:
        candidates.append(Path("/tmp/pe-rust-main/target/native/authoring/psychoengine-player"))
        candidates.append(Path("/tmp/pe-rust-fluid-authoring/release/psychoengine-player"))
    else:
        candidates.append(Path("/Users/aster/Documents/PsychoEngine/target/native/authoring/psychoengine-player"))
    for cand in candidates:
        p = program_file(cand)
        if p.is_file() and os.access(p, os.X_OK):
            if not require_tracer or _binary_has_path_tracer(p):
                return p.resolve()
    return None


def _check_engine(ctx: BenchContext, cfg: EngineConfig) -> Tuple[bool, str]:
    av = cfg.availability()
    if not av["engine_ready"]:
        return False, f"engine binary missing: {avail_path(av)}"
    return True, "native CLI engine ready"


def avail_path(av: Dict[str, Any]) -> str:
    return str(av.get("engine") or "<unknown>")


def _check_light_baker(ctx: BenchContext, cfg: EngineConfig) -> Tuple[bool, str]:
    av = cfg.availability()
    if not av["engine_ready"]:
        return False, f"engine binary missing: {avail_path(av)}"
    ap = _resolve_authoring_player(cfg, AUTHORING_PLAYERS.get(cfg.label))
    if ap is None:
        return (
            False,
            f"authoring player with path tracer missing for {cfg.label} "
            f"(pass --{cfg.label}-authoring-player or build target/native/authoring/psychoengine-player)",
        )
    return True, f"native CLI + GPU authoring player ready ({ap})"


def _raw_call(
    cfg: EngineConfig,
    state_dir: Path,
    session: Optional[str],
    op: str,
    extra_env: Optional[Dict[str, str]] = None,
    timeout: float = 180.0,
    **args: Any,
) -> Tuple[int, Any, str]:
    if session and "session" not in args and op != "doctor":
        args["session"] = session
    data = json.dumps(args, separators=(",", ":"))
    binary = program_file(cfg.engine.resolve())
    cmd = [str(binary), op, "--args", "-"] if len(data) > 12000 else [str(binary), op, data]
    env = os.environ.copy()
    env["ENGINE_STATE"] = str(state_dir)
    env["ENGINE_HOME"] = str(cfg.home.resolve())
    env["ENGINE_RESIDENT"] = "0"
    env.pop("ENGINE_SOCKET", None)
    if extra_env:
        env.update(extra_env)
    p = subprocess.run(
        cmd,
        cwd=str(cfg.home.resolve() if cfg.home.is_dir() else REPO_ROOT),
        env=env,
        input=data if len(data) > 12000 else None,
        capture_output=True,
        text=True,
        timeout=timeout,
    )
    try:
        parsed = json.loads(p.stdout) if p.stdout.strip() else None
    except Exception:
        parsed = p.stdout
    return p.returncode, parsed, p.stderr


def _quantize(obj: Any, digits: int = 4) -> Any:
    if isinstance(obj, bool) or obj is None or isinstance(obj, str):
        return obj
    if isinstance(obj, (int, float)):
        f = float(obj)
        if math.isnan(f) or math.isinf(f):
            return str(obj)
        v = round(f, digits)
        if v == 0.0:
            return 0
        if v.is_integer() and abs(v) < 1e15:
            return int(v)
        return v
    if isinstance(obj, list):
        return [_quantize(x, digits) for x in obj]
    if isinstance(obj, dict):
        return {k: _quantize(v, digits) for k, v in sorted(obj.items())}
    return obj


def _strip_keys(obj: Any, ignore: Sequence[str]) -> Any:
    if isinstance(obj, dict):
        return {k: _strip_keys(v, ignore) for k, v in sorted(obj.items()) if k not in ignore}
    if isinstance(obj, list):
        return [_strip_keys(x, ignore) for x in obj]
    return obj


def _diff_json(a: Any, b: Any, path: str = "$", tol: float = 1e-4, ignore: Sequence[str] = ()) -> List[str]:
    diffs: List[str] = []
    if type(a) is bool or type(b) is bool:
        if a != b:
            diffs.append(f"{path}: {a!r} vs {b!r}")
        return diffs
    if isinstance(a, (int, float)) and isinstance(b, (int, float)):
        if math.isnan(a) and math.isnan(b):
            return diffs
        if abs(float(a) - float(b)) > tol * max(1.0, abs(float(a)), abs(float(b))):
            diffs.append(f"{path}: {a!r} vs {b!r}")
        return diffs
    if type(a) is not type(b):
        diffs.append(f"{path}: type {type(a).__name__}({a!r}) vs {type(b).__name__}({b!r})")
        return diffs
    if isinstance(a, dict):
        ka = {k for k in a if k not in ignore}
        kb = {k for k in b if k not in ignore}
        for k in sorted(ka - kb):
            diffs.append(f"{path}.{k}: only in rust")
        for k in sorted(kb - ka):
            diffs.append(f"{path}.{k}: only in venom")
        for k in sorted(ka & kb):
            diffs.extend(_diff_json(a[k], b[k], f"{path}.{k}", tol=tol, ignore=ignore))
        return diffs
    if isinstance(a, list):
        if len(a) != len(b):
            diffs.append(f"{path}: len {len(a)} vs {len(b)}")
        for i in range(min(len(a), len(b))):
            diffs.extend(_diff_json(a[i], b[i], f"{path}[{i}]", tol=tol, ignore=ignore))
        return diffs
    if a != b:
        diffs.append(f"{path}: {repr(a)[:100]} vs {repr(b)[:100]}")
    return diffs


def _make_box_obj(sx: float = 8.0, sy: float = 12.0, sz: float = 8.0) -> str:
    hx, hz = sx / 2.0, sz / 2.0
    mesh = [f"v {sx * (i & 1) - hx} {sy * ((i >> 1) & 1)} {sz * ((i >> 2) & 1) - hz}\n" for i in range(8)]
    for a, b, c, d in [(0, 4, 6, 2), (1, 3, 7, 5), (0, 1, 5, 4), (2, 6, 7, 3), (0, 2, 3, 1), (4, 5, 7, 6)]:
        mesh.extend((f"f {a + 1} {b + 1} {c + 1}\n", f"f {a + 1} {c + 1} {d + 1}\n"))
    return "".join(mesh)


def _make_png_bytes(rgb: Tuple[int, int, int]) -> bytes:
    w, h = 16, 16
    row = b"\x00" + bytes(rgb) * w
    raw = row * h

    def chunk(kind: bytes, data: bytes) -> bytes:
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)

    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(raw))
        + chunk(b"IEND", b"")
    )


def _make_surface_zip(path: Path, rgb: Tuple[int, int, int]) -> None:
    with zipfile.ZipFile(path, "w", compression=zipfile.ZIP_STORED) as zf:
        zf.writestr("color.png", _make_png_bytes(rgb))
        zf.writestr("normal.png", _make_png_bytes((128, 128, 255)))
        zf.writestr("roughness.png", _make_png_bytes((220, 220, 220)))


# ---------------------------------------------------------------------------
# Workload 1: Destruction — All 12 Cooker RPCs + All 6 Breakable Patterns + Ops + Status
# ---------------------------------------------------------------------------

BREAKABLE_RECIPES: List[Tuple[str, Dict[str, Any]]] = [
    ("voronoi", {"size": [4, 4, 4], "seed": 7, "rubble": 0.25, "pattern": {"type": "voronoi"}}),
    ("masonry", {"size": [4, 4, 4], "seed": 7, "rubble": 0.25, "pattern": {"type": "masonry"}}),
    ("directional", {"size": [4, 4, 4], "seed": 7, "rubble": 0.0, "pattern": {"type": "directional"}}),
    (
        "clustered",
        {"size": [4, 4, 4], "seed": 7, "rubble": 0.0, "pattern": {"type": "clustered", "centers": [[-2, 4, 0], [2, 8, 0]], "spread": 2.0}},
    ),
    (
        "radial",
        {"size": [4, 4, 4], "seed": 7, "rubble": 0.0, "pattern": {"type": "radial", "center": [0, 6, 0], "axis": [0, 1, 0], "spokes": 4, "rings": 2}},
    ),
    (
        "planar",
        {
            "size": [4, 4, 4],
            "seed": 7,
            "rubble": 0.0,
            "pattern": {
                "type": "planar",
                "planes": [{"normal": [0, 1, 0], "point": [0, 4, 0]}, {"normal": [1, 0, 0], "point": [0, 6, 0]}],
            },
        },
    ),
    (
        "voronoi_ops",
        {
            "size": [4, 4, 4],
            "seed": 13,
            "rubble": 0.0,
            "pattern": {"type": "voronoi"},
            "ops": [
                {"op": "anchor", "region": {"shape": "box", "center": [0, 1, 0], "half_extents": [5, 2, 5]}},
                {"op": "material", "region": {"shape": "sphere", "center": [0, 10, 0], "radius": 4}, "material": "glass"},
                {"op": "joinStrength", "region": {"shape": "box", "center": [0, 6, 0], "half_extents": [5, 2, 5]}, "multiplier": 0.5},
                {"op": "weakPlane", "point": [0, 6, 0], "normal": [0, 1, 0], "thickness": 1.0, "multiplier": 0.25},
            ],
        },
    ),
]


def _run_destruction_cooker_and_patterns(ctx: BenchContext, cfg: EngineConfig, sample_idx: int) -> SampleResult:
    recipes = BREAKABLE_RECIPES[:4] if ctx.quick else BREAKABLE_RECIPES
    with safe_tempdir(prefix=f"bench-dest-cook-{cfg.label}-") as tmp:
        work = Path(tmp)
        client = EngineClient(cfg, work / "state")
        project = work / "project"
        client("project.create", path=str(project), id="bdestcook", template="blank", requestKey="new")
        opened = client("session.open", project=str(project), requestKey="open")
        client.session = opened["session"]

        obj = project / "assets/in/block.obj"
        obj.parent.mkdir(parents=True, exist_ok=True)
        obj.write_text(_make_box_obj(8.0, 12.0, 8.0), encoding="utf-8")
        rev = client(
            "asset.import",
            base=opened["revision"],
            id="block",
            path="assets/in/block.obj",
            license="CC0-1.0",
            author="bench",
            distribute=True,
            requestKey="imp",
        )["revision"]
        rev = client(
            "scene.patch",
            base=rev,
            requestKey="scene",
            ops=[
                {
                    "op": "create",
                    "id": "block",
                    "at": [0, 0, 0],
                    "components": {
                        "Visual": {"kind": "model", "asset": "block", "size": [1, 1, 1]},
                        "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": [4, 6, 4]}},
                    },
                },
                {"op": "terrain.configure", "value": {"form": "flat", "elevation": 0, "water": "dry"}},
            ],
        )["revision"]

        digests: Dict[str, str] = {}
        cooker_ms = 0.0
        breakable_ms = 0.0

        # 1. All 12 cooker RPCs + presets + solid patterns
        cooker_calls: List[Tuple[str, str, Dict[str, Any]]] = [
            ("describe", "destruction.describe", {}),
            ("mat_brick", "destruction.material", {"name": "brick", "properties": {"retention": 0.35}}),
            ("mat_glass", "destruction.material", {"name": "glass"}),
            ("mat_wood", "destruction.material", {"name": "wood"}),
            ("create_lintel", "destruction.create", {"preset": "lintel"}),
            ("create_wall", "destruction.create", {"preset": "wall"}),
            ("create_rail", "destruction.create", {"preset": "rail"}),
            ("create_free", "destruction.create", {"preset": "free"}),
            ("edit", "destruction.edit", {"preset": "lintel", "ops": [{"op": "replace", "path": "/material", "value": "concrete"}]}),
            ("fracture", "destruction.fracture", {"preset": "lintel", "region": "middle", "axis": 0, "weights": [1, 2, 1]}),
            ("connections", "destruction.connections", {"preset": "lintel", "failed": ["seam.foot.middle"]}),
            ("inspect", "destruction.inspect", {"preset": "lintel", "part": "tip"}),
            ("validate", "destruction.validate", {"preset": "wall"}),
            ("prepare", "destruction.prepare", {"preset": "wall"}),
            ("compile", "destruction.compile", {"preset": "rail"}),
            ("inspectSolid_default", "destruction.inspectSolid", {}),
            ("compileSolid_default", "destruction.compileSolid", {}),
            (
                "compileSolid_masonry",
                "destruction.compileSolid",
                {"ops": [{"op": "replace", "path": "/pattern", "value": {"type": "masonry", "courses": 3, "blocks": 2, "seed": 11}}]},
            ),
            (
                "compileSolid_radial",
                "destruction.compileSolid",
                {"ops": [{"op": "replace", "path": "/pattern", "value": {"type": "radial", "centre": [0.0, 0.5, 0.0], "normal": [0.0, 1.0, 0.0], "divisions": 4, "seed": 11}}]},
            ),
            (
                "compileSolid_voronoi",
                "destruction.compileSolid",
                {"ops": [{"op": "replace", "path": "/pattern", "value": {"type": "voronoi", "count": 6, "seed": 11}}]},
            ),
            (
                "compileSolid_directional",
                "destruction.compileSolid",
                {"ops": [{"op": "replace", "path": "/pattern", "value": {"type": "directional", "count": 6, "grain": [0, 1, 0], "elongation": 2.5, "seed": 11}}]},
            ),
        ]
        cooker_out: Dict[str, Any] = {}
        for tag, op_name, kwargs in cooker_calls:
            ans, meta = client.call_timed(op_name, **kwargs)
            cooker_ms += meta["wall_ms"]
            cooker_out[tag] = _quantize(ans, 5)
        digests["cooker_all_12_rpcs"] = sha256_json(cooker_out)

        # 2. status (initial) -> configure -> status (configured)
        st0 = client("destruction.status", revision=rev)
        digests["status_initial"] = sha256_json(_strip_keys(st0, ("revision",)))
        cfg_ans = client(
            "destruction.configure",
            base=rev,
            value={"enabled": True, "maxDebrisFragments": 64},
            requestKey="cfg",
        )
        rev = cfg_ans["revision"]
        st1 = client("destruction.status", revision=rev)
        digests["status_configured"] = sha256_json(_strip_keys(st1, ("revision",)))

        # 3. All 6 breakable fracture patterns + ops modifiers + VMD1 bit-exact SHA-256
        for bname, recipe in recipes:
            ans, meta = client.call_timed(
                "destruction.breakable",
                base=rev,
                asset="block",
                into=f"block.{bname}",
                recipe=recipe,
                health=500,
                requestKey=f"brk-{bname}",
            )
            breakable_ms += meta["wall_ms"]
            rev = ans["revision"]
            asset_rec = client("asset.inspect", id=f"block.{bname}", revision=rev)["asset"]
            digests[f"vmd1_{bname}"] = str(asset_rec["digest"])
            digests[f"table_{bname}"] = sha256_json(_quantize(asset_rec["settings"].get("breakable"), 4))

        # 4. status (with Breakable) -> clear -> status (after clear: active stays true!)
        st2 = client("destruction.status", revision=rev)
        digests["status_with_breakable"] = sha256_json(_strip_keys(st2, ("revision",)))
        clr = client("destruction.clear", base=rev, requestKey="clr")
        rev = clr["revision"]
        st3 = client("destruction.status", revision=rev)
        digests["status_after_clear"] = sha256_json(_strip_keys(st3, ("revision",)))

        total_ms = cooker_ms + breakable_ms
        return SampleResult(
            engine=cfg.label,
            sample_index=sample_idx,
            primary_value=breakable_ms,
            primary_unit="ms",
            metrics={
                "breakable_cook_ms": breakable_ms,
                "cooker_12_rpcs_ms": cooker_ms,
                "total_ms": total_ms,
                "patterns_cooked": float(len(recipes)),
            },
            digests=digests,
            memory_bytes={"peak_rss_bytes": client.max_rss_bytes},
        )


# ---------------------------------------------------------------------------
# Workload 2: Destruction — Multi-Command Sim + Cache Record/Play/Seek + Snapshot Rollback
# ---------------------------------------------------------------------------

RUST_DEST_SIM_SCRIPT = r"""return {step(f){
  const d = f.plugin("destruction").methods
  if (f.tick === 1) {
    d.union("u1", {name: "twin", targets: ["block_a", "block_b"]})
    d.cacheRecord("rec", {target: "block_a", name: "clip_a"})
    d.strike("s1", {target: "block_a", point: [0, 8, 3], radius: 5, damage: 450})
  }
  if (f.tick === 5) {
    d.applyField("f1", {target: "block_b", mode: "damage", shape: "sphere", point: [12, 6, 0], radius: 5, amount: 400})
  }
  if (f.tick === 10) {
    d.applyField("f2", {target: "block_a", mode: "radialVelocity", shape: "sphere", point: [0, 4, 0], radius: 8, amount: 6})
    d.holdWrecks("h1", {held: true})
  }
  if (f.tick === 14) {
    d.holdWrecks("h2", {held: false})
    d.unweld("uw", {target: "block_b", point: [12, 2, 0], radius: 6})
  }
  if (f.tick === 20) {
    d.cacheStop("cstop", {target: "block_a"})
    d.repair("rep", {target: "block_a"})
  }
  if (f.tick === 24) {
    d.cachePlay("cplay", {target: "block_a", name: "clip_a", rate: 1.0, looping: false, emitEvents: true})
  }
  if (f.tick === 32) {
    d.cacheSeek("cseek", {target: "block_a", tick: 4})
  }
  const br = d.breaks({after: f.state.seen || 0})
  const ca = d.condition({target: "block_a"})
  const cb = d.condition({target: "block_b"})
  return {state: {
    seen: br.through,
    standingA: ca.standing,
    movingA: ca.moving,
    standingB: cb.standing,
    movingB: cb.moving
  }}
}}
"""

VENOM_DEST_SIM_SCRIPT = r"""@derive(std.Json)
pub struct State {
    pub seen: u32 = 0u32
    pub standingA: u32 = 0u32
    pub movingA: u32 = 0u32
    pub standingB: u32 = 0u32
    pub movingB: u32 = 0u32
}
@derive(std.Json) struct UnionReq { name: str, targets: Vec<str> }
@derive(std.Json) struct RecReq { target: str, name: str }
@derive(std.Json) struct StrikeReq { target: str, point: [f32; 3], radius: f32, damage: f32 }
@derive(std.Json) struct FieldReq { target: str, mode: str, shape: str, point: [f32; 3], radius: f32, amount: f32 }
@derive(std.Json) struct HoldReq { held: bool }
@derive(std.Json) struct UnweldReq { target: str, point: [f32; 3], radius: f32 }
@derive(std.Json) struct TargetReq { target: str }
@derive(std.Json) struct PlayReq { target: str, name: str, rate: f32, looping: bool, emitEvents: bool }
@derive(std.Json) struct SeekReq { target: str, tick: u32 }
@derive(std.Json) struct PageReq { after: u32 }
@derive(std.Json) struct BreaksRes { through: u32 }
@derive(std.Json) struct CondRes { standing: u32, moving: u32 }

pub fn step(mut s: State, mut f: pe.Frame) {
    let d = f.plugin("destruction")
    if f.tick == 1u32 {
        d.call(mut f, "u1", "union", UnionReq { name: "twin", targets: ["block_a", "block_b"] })
        d.call(mut f, "rec", "cacheRecord", RecReq { target: "block_a", name: "clip_a" })
        d.call(mut f, "s1", "strike", StrikeReq { target: "block_a", point: [0.0f32, 8.0f32, 3.0f32], radius: 5.0f32, damage: 450.0f32 })
    }
    if f.tick == 5u32 {
        d.call(mut f, "f1", "applyField", FieldReq { target: "block_b", mode: "damage", shape: "sphere", point: [12.0f32, 6.0f32, 0.0f32], radius: 5.0f32, amount: 400.0f32 })
    }
    if f.tick == 10u32 {
        d.call(mut f, "f2", "applyField", FieldReq { target: "block_a", mode: "radialVelocity", shape: "sphere", point: [0.0f32, 4.0f32, 0.0f32], radius: 8.0f32, amount: 6.0f32 })
        d.call(mut f, "h1", "holdWrecks", HoldReq { held: true })
    }
    if f.tick == 14u32 {
        d.call(mut f, "h2", "holdWrecks", HoldReq { held: false })
        d.call(mut f, "uw", "unweld", UnweldReq { target: "block_b", point: [12.0f32, 2.0f32, 0.0f32], radius: 6.0f32 })
    }
    if f.tick == 20u32 {
        d.call(mut f, "cstop", "cacheStop", TargetReq { target: "block_a" })
        d.call(mut f, "rep", "repair", TargetReq { target: "block_a" })
    }
    if f.tick == 24u32 {
        d.call(mut f, "cplay", "cachePlay", PlayReq { target: "block_a", name: "clip_a", rate: 1.0f32, looping: false, emitEvents: true })
    }
    if f.tick == 32u32 {
        d.call(mut f, "cseek", "cacheSeek", SeekReq { target: "block_a", tick: 4u32 })
    }
    if d.query<PageReq, BreaksRes>(mut f, "breaks", PageReq { after: s.seen }) is .Some(br) {
        s.seen = br.through
    }
    if d.query<TargetReq, CondRes>(mut f, "condition", TargetReq { target: "block_a" }) is .Some(ca) {
        s.standingA = ca.standing
        s.movingA = ca.moving
    }
    if d.query<TargetReq, CondRes>(mut f, "condition", TargetReq { target: "block_b" }) is .Some(cb) {
        s.standingB = cb.standing
        s.movingB = cb.moving
    }
}
"""


def _run_destruction_sim_and_rollback(ctx: BenchContext, cfg: EngineConfig, sample_idx: int) -> SampleResult:
    mid_tick = 22
    end_tick = 45 if ctx.quick else 90
    with safe_tempdir(prefix=f"bench-dest-sim-{cfg.label}-") as tmp:
        work = Path(tmp)
        client = EngineClient(cfg, work / "state")
        project = work / "project"
        client("project.create", path=str(project), id="bdestsim", template="blank", requestKey="new")
        opened = client("session.open", project=str(project), requestKey="open")
        client.session = opened["session"]

        obj = project / "assets/in/block.obj"
        obj.parent.mkdir(parents=True, exist_ok=True)
        obj.write_text(_make_box_obj(8.0, 12.0, 8.0), encoding="utf-8")
        rev = client(
            "asset.import",
            base=opened["revision"],
            id="block_a",
            path="assets/in/block.obj",
            license="CC0-1.0",
            author="bench",
            distribute=True,
            requestKey="impa",
        )["revision"]
        rev = client(
            "asset.import",
            base=rev,
            id="block_b",
            path="assets/in/block.obj",
            license="CC0-1.0",
            author="bench",
            distribute=True,
            requestKey="impb",
        )["revision"]
        rev = client(
            "scene.patch",
            base=rev,
            requestKey="scene",
            ops=[
                {"op": "terrain.configure", "value": {"form": "flat", "elevation": 0, "water": "dry"}},
                {
                    "op": "create",
                    "id": "block_a",
                    "at": [0, 0, 0],
                    "components": {
                        "Visual": {"kind": "model", "asset": "block_a", "size": [1, 1, 1]},
                        "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": [4, 6, 4]}},
                    },
                },
                {
                    "op": "create",
                    "id": "block_b",
                    "at": [12, 0, 0],
                    "components": {
                        "Visual": {"kind": "model", "asset": "block_b", "size": [1, 1, 1]},
                        "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": [4, 6, 4]}},
                    },
                },
            ],
        )["revision"]
        rev = client(
            "destruction.breakable",
            base=rev,
            asset="block_a",
            into="block_a.broken",
            recipe={"size": [4, 4, 4], "seed": 7, "rubble": 0.25, "pattern": {"type": "masonry"}},
            health=500,
            requestKey="brka",
        )["revision"]
        rev = client(
            "destruction.breakable",
            base=rev,
            asset="block_b",
            into="block_b.broken",
            recipe={"size": [4, 4, 4], "seed": 11, "rubble": 0.25, "pattern": {"type": "voronoi"}},
            health=500,
            requestKey="brkb",
        )["revision"]

        script_src = RUST_DEST_SIM_SCRIPT if cfg.is_rust else VENOM_DEST_SIM_SCRIPT
        rev = client(
            "scene.patch",
            base=rev,
            requestKey="rules",
            ops=[
                {"op": "script.set", "id": "game", "source": script_src},
                {"op": "game.set", "field": "rules", "value": "game"},
            ],
        )["revision"]

        run_id = client("run.start", revision=rev, seed=7, seat=0, requestKey="run")["run"]
        step1, m1 = client.call_timed("run.step", run=run_id, expectedTick=0, ticks=mid_tick, requestKey="s1")
        snap = client("run.snapshot", run=run_id, expectedTick=mid_tick, requestKey="snap")
        step2, m2 = client.call_timed("run.step", run=run_id, expectedTick=mid_tick, ticks=end_tick - mid_tick, requestKey="s2")
        state_end = step2.get("state") or client("run.inspect", run=run_id).get("state")

        # Seek back to mid_tick and replay to end_tick to verify rollback determinism
        client("run.seek", run=run_id, expectedTick=end_tick, tick=mid_tick, requestKey="seek")
        step2_replay, m_rep = client.call_timed("run.step", run=run_id, expectedTick=mid_tick, ticks=end_tick - mid_tick, requestKey="s2r")
        state_replay = step2_replay.get("state") or client("run.inspect", run=run_id).get("state")
        replay_ok = state_end == state_replay

        sim_ms = m1["wall_ms"] + m2["wall_ms"]
        ms_per_tick = sim_ms / max(1, end_tick)
        return SampleResult(
            engine=cfg.label,
            sample_index=sample_idx,
            primary_value=sim_ms,
            primary_unit="ms",
            metrics={
                "sim_wall_ms": sim_ms,
                "ms_per_tick": ms_per_tick,
                "replay_ms": m_rep["wall_ms"],
                "ticks": float(end_tick),
                "replay_exact": 1.0 if replay_ok else 0.0,
                "seen_breaks": float((state_end or {}).get("seen", 0)),
            },
            digests={
                "mid_state": sha256_json(step1.get("state")),
                "end_state": sha256_json(state_end),
                "replay_exact": "true" if replay_ok else "false",
            },
            engine_specific_digests={
                "snapshot_digest": str(snap.get("digest") or ""),
            },
            memory_bytes={"peak_rss_bytes": client.max_rss_bytes},
        )


# ---------------------------------------------------------------------------
# Workload 3: Terrain — Full 15-Modifier Volumetric + PBR Surface Stack
# ---------------------------------------------------------------------------


def _terrain_spec(quick: bool) -> Dict[str, Any]:
    iters = 6 if quick else 12
    return {
        "id": "valley_d1",
        "seed": 42,
        "bounds": {"min": [-64, -64], "max": [64, 64], "minY": -20, "maxY": 60},
        "partitionSize": 64,
        "resolution": "draft",
        "materials": [
            {"id": "grass", "surface": "surf_grass", "color": "#4f7a3d", "roughness": 0.9, "triplanarMeters": 4.0, "walkable": True},
            {"id": "rock", "color": "#6d6860", "roughness": 0.84, "triplanarMeters": 6.0, "walkable": False},
            {"id": "sand", "color": "#c9b37e", "roughness": 0.88, "triplanarMeters": 3.0, "walkable": True},
            {"id": "snow", "color": "#dde4ec", "roughness": 0.65, "triplanarMeters": 5.0, "walkable": True},
        ],
        "regions": [
            {"id": "pad_zone", "shape": {"type": "circle", "center": [-16, 16], "radius": 10}, "falloff": 5},
            {"id": "paint_zone", "shape": {"type": "rect", "min": [8, 8], "max": [28, 28]}, "falloff": 4},
        ],
        "modifiers": [
            {"kind": "landform", "primitive": "fbm", "amplitude": 14, "wavelength": 64, "octaves": 4, "offsetY": 8},
            {"kind": "landform", "primitive": "ridged", "blend": "add", "amplitude": 10, "wavelength": 48, "octaves": 3},
            {"kind": "erosion", "iterations": iters, "hydraulic": {"rainRate": 0.02}, "thermal": {"talusAngleDeg": 38}},
            {"kind": "pad", "id": "camp", "region": "pad_zone"},
            {"kind": "road", "id": "main_road", "from": [-40, -20], "to": [30, 30], "waypoints": [[-16, 16]], "width": 4.0, "material": "sand"},
            {"kind": "river", "id": "creek", "source": {"mode": "spline", "points": [[40, -40], [10, -10], [-30, -30]]}, "width": 5.0, "depth": 2.5},
            {"kind": "river", "id": "auto_stream", "source": {"mode": "autoFlow", "min_accumulation": 0.35}, "width": 3.5, "depth": 1.8},
            {"kind": "lake", "id": "pond", "shape": {"type": "circle", "center": [24, -24], "radius": 12.0}, "waterY": 4.0, "depth": 3.0},
            {"kind": "cave", "id": "grotto", "points": [[-10, 4, -10], [10, 4, -10]], "radius": 4.0},
            {"kind": "arch", "id": "stone_arch", "start": [20, 6, -20], "end": [36, 6, -20], "rise": 8.0, "thickness": 2.5, "width": 4.0},
            {"kind": "overhang", "id": "ledge", "points": [[-35, -35], [-20, -35]], "baseY": 2.0, "crestY": 12.0, "depth": 5.0, "direction": [0, 1]},
            {"kind": "boolean", "id": "crater_cut", "op": "subtract", "shape": "sphere", "center": [24, 10, 24], "size": [5, 5, 5]},
            {"kind": "noise3d", "amplitude": 0.35, "wavelength": 6.0, "octaves": 2},
            {"kind": "paint", "material": "sand", "points": [[12, 12], [22, 22]], "radius": 8.0, "weight": 0.8},
            {
                "kind": "weights",
                "rules": [
                    {"material": "grass", "strength": 1.0, "maxSlopeDeg": 30},
                    {"material": "rock", "strength": 1.0, "minSlopeDeg": 32},
                    {"material": "snow", "strength": 0.9, "minElevation": 18},
                ],
            },
        ],
    }


def _run_terrain_volumetric_stack(ctx: BenchContext, cfg: EngineConfig, sample_idx: int) -> SampleResult:
    spec = _terrain_spec(ctx.quick)
    # Use canonical CPU erosion on both engines so pre-c2e8557a8 Rust benches compare CPU-to-CPU cleanly
    extra_env = {"PSYCHOENGINE_TERRAIN_CPU_EROSION": "1"}
    with safe_tempdir(prefix=f"bench-terr-d1-{cfg.label}-") as tmp:
        work = Path(tmp)
        client = EngineClient(cfg, work / "state", extra_env=extra_env)
        project = work / "project"
        client("project.create", path=str(project), id="bterr", template="blank", requestKey="new")
        opened = client("session.open", project=str(project), requestKey="open")
        client.session = opened["session"]

        rev = opened["revision"]
        if cfg.is_rust:
            rev = client(
                "scene.patch",
                base=rev,
                requestKey="void",
                ops=[{"op": "terrain.configure", "value": {"form": "void", "water": "dry"}}],
            )["revision"]

        surf_zip = project / "assets/in/grass.zip"
        surf_zip.parent.mkdir(parents=True, exist_ok=True)
        _make_surface_zip(surf_zip, (100, 180, 60))
        surf = client(
            "asset.import",
            base=rev,
            id="surf_grass",
            path="assets/in/grass.zip",
            author="bench",
            license="CC0-1.0",
            distribute=True,
            settings={"kind": "surface", "maps": {"color": "color.png", "normal": "normal.png", "roughness": "roughness.png"}},
            requestKey="surf",
        )
        rev = surf["revision"]

        plan, m_plan = client.call_timed("terrain.plan", spec=spec)
        wanted = {"spec": spec}
        if not cfg.is_rust:
            # The code of the scene has the ground. This cooks it a first time, and also compiles the code
            rev = client("scene.build", base=rev, source=ground_code(spec), requestKey="code")["revision"]
            wanted = {"id": spec["id"]}
        built, m_build = client.call_timed("terrain.build", base=rev, requestKey="tb", **wanted)
        rev = built["revision"]

        pts = [[-40, -40], [-16, 16], [0, -10], [15, 15], [30, 30], [0, 0], [28, -20], [-28, -35]]
        s3d, m_s3d = client.call_timed("terrain.sample3d", revision=rev, id="valley_d1", points=pts)
        insp_list = client("terrain.inspect", revision=rev)
        insp_one, m_insp = client.call_timed(
            "terrain.inspect",
            revision=rev,
            id="valley_d1",
            profiles=[{"from": [-30, 0], "to": [30, 0], "samples": 8}],
            sightlines=[{"from": "camp", "to": [20, 20], "eyeHeight": 1.7}],
            topo=True,
            topoMode="composite",
            topoSize=64,
        )

        # Check cooked scene entities carry Body.terrain == false via revision-accurate scene.query
        sq = client("scene.query", revision=rev, component="Body", fields=["components"])
        terr_rows = [r for r in (sq.get("rows") or []) if str(r.get("id", "")).startswith("terrain_")]
        all_body_terrain_false = bool(terr_rows) and all(
            ((r.get("components") or {}).get("Body") or {}).get("terrain") is False for r in terr_rows
        )

        rm = client("terrain.remove", base=rev, id="valley_d1", requestKey="rm")

        details = built.get("details") or {}
        # Partition-level digests (note: pre-a0dd840c8 Rust uses C++ meshopt so visual/collision tri counts can differ by 2-6 tris;
        # raw volumetric geometry, constraints, sample3d, and inspect audit/profiles/sightlines match identically)
        part_digests = {}
        for p in details.get("partitions") or []:
            part_digests[p["assetId"]] = str(p.get("digest") or "")

        audit_raw = insp_one.get("audit") or {}
        audit_norm = _strip_keys(audit_raw, ("message",))
        insp_norm = {
            "id": insp_one.get("id"),
            "partitionCount": insp_one.get("partitionCount"),
            "partitionEntities": insp_one.get("partitionEntities"),
            "partitionAssets": insp_one.get("partitionAssets"),
            "hasTopo": bool(insp_one.get("topoPath") or insp_one.get("topoDigest")),
            "constraints": _quantize(insp_one.get("constraints"), 3),
            "audit": _quantize(audit_norm, 3),
            "profiles": _quantize(insp_one.get("profiles"), 3),
            "sightlines": _quantize(insp_one.get("sightlines"), 3),
        }

        return SampleResult(
            engine=cfg.label,
            sample_index=sample_idx,
            primary_value=m_build["wall_ms"],
            primary_unit="ms",
            metrics={
                "build_ms": m_build["wall_ms"],
                "plan_ms": m_plan["wall_ms"],
                "sample3d_ms": m_s3d["wall_ms"],
                "inspect_topo_ms": m_insp["wall_ms"],
                "partitions": float(len(details.get("partitions") or [])),
                "body_terrain_false": 1.0 if all_body_terrain_false else 0.0,
            },
            digests={
                "plan_structure": sha256_json(_quantize(_strip_keys(plan, ("revision", "digests")), 4)),
                "body_terrain_false": "true" if all_body_terrain_false else "false",
                "sample3d": sha256_json(_quantize(_strip_keys(s3d, ("revision",)), 3)),
                "inspect_list_ids": sha256_json([t.get("id") for t in (insp_list.get("terrains") or [])]),
                "inspect_core": sha256_json(insp_norm),
                "remove_counts": sha256_json(_strip_keys(rm.get("details"), ("revision", "base"))),
            },
            engine_specific_digests={
                "stage_digests": sha256_json((plan.get("plan") or {}).get("digests")),
                "partition_digests": sha256_json(part_digests),
                "build_totals": sha256_json({
                    "totalVisualTriangles": details.get("totalVisualTriangles"),
                    "totalCollisionTriangles": details.get("totalCollisionTriangles"),
                }),
            },
            memory_bytes={"peak_rss_bytes": client.max_rss_bytes},
        )


# ---------------------------------------------------------------------------
# Workload 4: Light-Baker — 3 Reflection Probes + Unchanged + Incremental Reuse
# ---------------------------------------------------------------------------


def _light_room_ops() -> List[Dict[str, Any]]:
    return [
        {"op": "terrain.configure", "value": {"form": "flat", "elevation": 0, "water": "dry"}},
        {
            "op": "game.set",
            "field": "environment",
            "value": {
                "sun": [0.4, 0.7, 0.6],
                "sunStrength": 4.0,
                # 3 reflection probe volumes exercise the vi >= 2 u32 overflow fix & multi-mirror incremental reuse
                "reflectionProbes": [
                    {"id": "refl_0", "center": [-1.2, 1.5, 0], "halfExtents": [1.0, 1.3, 1.0], "capture": [-1.2, 1.5, 0], "fade": 0.1},
                    {"id": "refl_1", "center": [0.0, 1.5, 0], "halfExtents": [1.0, 1.3, 1.0], "capture": [0.0, 1.5, 0], "fade": 0.1},
                    {"id": "refl_2", "center": [1.2, 1.5, 0], "halfExtents": [1.0, 1.3, 1.0], "capture": [1.2, 1.5, 0], "fade": 0.1},
                ],
            },
        },
        {"op": "create", "id": "floor", "at": [0, -0.1, 0], "components": {"Visual": {"kind": "box", "size": [6, 0.2, 6], "color": "#b8b0a4", "roughness": 0.85}}},
        {"op": "create", "id": "ceiling", "at": [0, 3.1, 0], "components": {"Visual": {"kind": "box", "size": [6, 0.2, 6], "color": "#d8d4cc", "roughness": 0.88}}},
        {"op": "create", "id": "wall_n", "at": [0, 1.5, -3.0], "components": {"Visual": {"kind": "box", "size": [6, 3.0, 0.2], "color": "#c85a44", "roughness": 0.82}}},
        {"op": "create", "id": "wall_w", "at": [-3.0, 1.5, 0], "components": {"Visual": {"kind": "box", "size": [0.2, 3.0, 6], "color": "#4472a8", "roughness": 0.82}}},
        {"op": "create", "id": "stool", "at": [0.5, 0.3, -0.5], "components": {"Visual": {"kind": "box", "size": [0.8, 0.6, 0.8], "color": "#907250", "roughness": 0.75}}},
        {"op": "create", "id": "lamp", "at": [0, 2.5, 0], "components": {"Light": {"color": "#ffe4b8", "lumens": 1200, "radius": 5.0}}},
        {
            "op": "create",
            "id": "ball",
            "at": [1.0, 1.0, 1.0],
            "components": {
                "Visual": {"kind": "sphere", "size": [0.4, 0.4, 0.4], "color": "#cccccc", "roughness": 0.5},
                "Body": {"kind": "dynamic", "shape": {"type": "sphere", "radius": 0.2}},
            },
        },
    ]


def _await_bake(client: EngineClient, answer: Dict[str, Any], meta: Dict[str, Any]) -> Tuple[Dict[str, Any], float]:
    wall = meta["wall_ms"]
    if answer.get("state") in {"queued", "running", "interrupted"} and answer.get("id"):
        job, wait_ms = client.await_build(answer, timeout=300.0)
        wall += wait_ms
        return (job.get("result") or job), wall
    return answer, wall


def _run_light_baker_three_mirrors(ctx: BenchContext, cfg: EngineConfig, sample_idx: int) -> SampleResult:
    ap = _resolve_authoring_player(cfg, AUTHORING_PLAYERS.get(cfg.label))
    extra_env = {"PSYCHOENGINE_PLAYER_BIN": str(ap)} if ap else {}
    samples = 8 if ctx.quick else 16
    with safe_tempdir(prefix=f"bench-light-d1-{cfg.label}-") as tmp:
        work = Path(tmp)
        client = EngineClient(cfg, work / "state", extra_env=extra_env)
        project = work / "project"
        client("project.create", path=str(project), id="blight", template="blank", requestKey="new")
        opened = client("session.open", project=str(project), requestKey="open")
        client.session = opened["session"]

        rev = client("scene.patch", base=opened["revision"], ops=_light_room_ops(), requestKey="room")["revision"]

        b0 = client("scene.bakes", revision=rev)
        bk1_raw, m_bk1 = client.call_timed(
            "scene.bake", base=rev, samples=samples, bounces=2, texelsPerMeter=2.0, requestKey="bk1"
        )
        bk1, bk1_ms = _await_bake(client, bk1_raw, m_bk1)
        rev = bk1["revision"]

        b1 = client("scene.bakes", revision=rev)
        bk_un_raw, m_un = client.call_timed("scene.bake", base=rev, samples=samples, bounces=2, texelsPerMeter=2.0, requestKey="bk2")
        bk_un, un_ms = _await_bake(client, bk_un_raw, m_un)
        rev = bk_un.get("revision", rev)

        # Move stool -> scene.bakes stale -> incremental rebake
        rev = client(
            "scene.patch",
            base=rev,
            requestKey="mv",
            ops=[{"op": "set", "entity": "stool", "component": "Transform", "field": "translation", "value": [-0.8, 0.3, 0.5]}],
        )["revision"]
        b2 = client("scene.bakes", revision=rev)
        bk_inc_raw, m_inc = client.call_timed(
            "scene.bake", base=rev, samples=samples, bounces=2, texelsPerMeter=2.0, requestKey="bk3"
        )
        bk_inc, inc_ms = _await_bake(client, bk_inc_raw, m_inc)

        d1 = bk1.get("details") or bk1
        du = bk_un.get("details") or bk_un
        di = bk_inc.get("details") or bk_inc

        def _refl_volumes(d: Dict[str, Any]) -> int:
            r = d.get("reflections")
            if isinstance(r, dict):
                return int(r.get("volumes") or 0)
            return int(r or 0)

        def _bake_shape(d: Dict[str, Any]) -> Dict[str, Any]:
            return {
                "parts": d.get("parts"),
                "probes": d.get("probes"),
                "reflections_volumes": _refl_volumes(d),
                "texels": d.get("texels"),
                "unchanged": d.get("state") == "unchanged",
            }

        return SampleResult(
            engine=cfg.label,
            sample_index=sample_idx,
            primary_value=bk1_ms,
            primary_unit="ms",
            metrics={
                "full_bake_ms": bk1_ms,
                "unchanged_ms": un_ms,
                "incremental_bake_ms": inc_ms,
                "parts": float(d1.get("parts") or 0),
                "reflections": float(_refl_volumes(d1)),
                "inc_kept_parts": float(di.get("kept") or 0),
            },
            digests={
                "bakes_empty": sha256_json({"count": len(b0.get("bakes") or [])}),
                "full_bake_shape": sha256_json(_bake_shape(d1)),
                "bakes_fresh_count": sha256_json({"count": len(b1.get("bakes") or []), "stale": [x.get("stale") for x in (b1.get("bakes") or [])]}),
                "unchanged_flag": "true" if du.get("state") == "unchanged" else "false",
                "bakes_stale_flag": sha256_json([x.get("stale") for x in (b2.get("bakes") or [])]),
                "inc_bake_shape": sha256_json(_bake_shape(di)),
                "inc_reused_some_parts": "true" if int(di.get("kept") or 0) > 0 else "false",
            },
            engine_specific_digests={
                "full_digest": str(d1.get("digest") or ""),
                "inc_digest": str(di.get("digest") or ""),
            },
            memory_bytes={"peak_rss_bytes": client.max_rss_bytes},
        )


# ---------------------------------------------------------------------------
# Direct API Parity & Validation Probes (Rust vs Venom)
# ---------------------------------------------------------------------------


def run_api_parity_probes(ctx: BenchContext) -> List[Dict[str, Any]]:
    if set(ctx.active_labels()) != {"rust", "venom"}:
        return []
    r_cfg, v_cfg = ctx.engines["rust"], ctx.engines["venom"]
    probes: List[Dict[str, Any]] = []

    with safe_tempdir(prefix="bench-d1-probes-") as tmp:
        root = Path(tmp)
        # 1. Destruction status (5 states) & destruction.query validation/live check
        d_clients: Dict[str, EngineClient] = {}
        d_revs: Dict[str, str] = {}
        for label, cfg in [("rust", r_cfg), ("venom", v_cfg)]:
            c = EngineClient(cfg, root / f"d-st-{label}")
            proj = root / f"d-proj-{label}"
            c("project.create", path=str(proj), id="pprobe", template="blank", requestKey="new")
            op = c("session.open", project=str(proj), requestKey="open")
            c.session = op["session"]
            obj = proj / "assets/in/box.obj"
            obj.parent.mkdir(parents=True, exist_ok=True)
            obj.write_text(_make_box_obj(4.0, 6.0, 4.0), encoding="utf-8")
            rev = c("asset.import", base=op["revision"], id="box", path="assets/in/box.obj", license="CC0-1.0", author="p", distribute=True, requestKey="imp")["revision"]
            rev = c("scene.patch", base=rev, requestKey="ent", ops=[
                {"op": "create", "id": "box", "at": [0, 0, 0], "components": {"Visual": {"kind": "model", "asset": "box", "size": [1, 1, 1]}}},
                {"op": "terrain.configure", "value": {"form": "flat", "elevation": 0, "water": "dry"}},
            ])["revision"]
            rev = c("destruction.breakable", base=rev, asset="box", into="box.broken",
                    recipe={"size": [2, 2, 2], "seed": 3, "rubble": 0.0, "pattern": {"type": "planar", "planes": [{"point": [0, 3, 0], "normal": [0, 1, 0]}]}},
                    requestKey="brk")["revision"]
            d_clients[label] = c
            d_revs[label] = rev

        # destruction.status with Breakable & after clear
        r_s1 = d_clients["rust"]("destruction.status", revision=d_revs["rust"])
        v_s1 = d_clients["venom"]("destruction.status", revision=d_revs["venom"])
        ds1 = _diff_json(r_s1, v_s1, ignore=("revision",))
        probes.append({"plugin": "destruction", "probe": "destruction.status (with Breakable)", "ok": len(ds1) == 0, "diffs": ds1[:8]})

        r_clr = d_clients["rust"]("destruction.clear", base=d_revs["rust"], requestKey="clr")["revision"]
        v_clr = d_clients["venom"]("destruction.clear", base=d_revs["venom"], requestKey="clr")["revision"]
        r_s2 = d_clients["rust"]("destruction.status", revision=r_clr)
        v_s2 = d_clients["venom"]("destruction.status", revision=v_clr)
        ds2 = _diff_json(r_s2, v_s2, ignore=("revision",))
        probes.append({"plugin": "destruction", "probe": "destruction.status (after clear, active=true)", "ok": len(ds2) == 0, "diffs": ds2[:8]})

        # destruction.query missing run rejection
        rc_rq, _, _ = _raw_call(r_cfg, root / "d-st-rust", d_clients["rust"].session, "destruction.query")
        rc_vq, _, _ = _raw_call(v_cfg, root / "d-st-venom", d_clients["venom"].session, "destruction.query")
        probes.append({
            "plugin": "destruction",
            "probe": "destruction.query rejects missing run",
            "ok": rc_rq != 0 and rc_vq != 0,
            "diffs": [] if (rc_rq != 0 and rc_vq != 0) else [f"rc rust={rc_rq} venom={rc_vq}"],
        })

        # destruction.query on stepped live run (tracks coordinator hook in run_reads.blood)
        r_run = d_clients["rust"]("run.start", revision=d_revs["rust"], seed=1, seat=0, requestKey="r1")["run"]
        v_run = d_clients["venom"]("run.start", revision=d_revs["venom"], seed=1, seat=0, requestKey="r1")["run"]
        d_clients["rust"]("run.step", run=r_run, expectedTick=0, ticks=5, requestKey="st5")
        d_clients["venom"]("run.step", run=v_run, expectedTick=0, ticks=5, requestKey="st5")
        _, r_ql, _ = _raw_call(r_cfg, root / "d-st-rust", d_clients["rust"].session, "destruction.query", run=r_run)
        _, v_ql, _ = _raw_call(v_cfg, root / "d-st-venom", d_clients["venom"].session, "destruction.query", run=v_run)
        ds_ql = _diff_json(r_ql, v_ql)
        probes.append({
            "plugin": "destruction",
            "probe": "destruction.query (live tick=5; awaits run_reads.blood 3-line hook if tick=0)",
            "ok": len(ds_ql) == 0,
            "advisory": True,
            "diffs": ds_ql[:8],
        })

        # 2. Terrain inspect validation + RiverSource min_accumulation vs minAccumulation
        t_clients: Dict[str, EngineClient] = {}
        t_revs: Dict[str, str] = {}
        tiny_spec = {
            "id": "tiny",
            "seed": 1,
            "bounds": {"min": [-16, -16], "max": [16, 16], "minY": -8, "maxY": 24},
            "partitionSize": 32,
            "resolution": "draft",
            "materials": [{"id": "grass", "color": "#4f7a3d", "roughness": 0.9, "triplanarMeters": 4.0, "walkable": True}],
            "modifiers": [{"kind": "landform", "primitive": "fbm", "amplitude": 4, "wavelength": 24, "octaves": 2}],
        }
        for label, cfg in [("rust", r_cfg), ("venom", v_cfg)]:
            c = EngineClient(cfg, root / f"t-st-{label}")
            proj = root / f"t-proj-{label}"
            c("project.create", path=str(proj), id="tprobe", template="blank", requestKey="new")
            op = c("session.open", project=str(proj), requestKey="open")
            c.session = op["session"]
            if cfg.is_rust:
                rev = c("scene.patch", base=op["revision"], requestKey="v", ops=[{"op": "terrain.configure", "value": {"form": "void", "water": "dry"}}])["revision"]
                rev = c("terrain.build", base=rev, spec=tiny_spec, requestKey="tb")["revision"]
            else:
                rev = c("scene.build", base=op["revision"], source=ground_code(tiny_spec), requestKey="tb")["revision"]
            t_clients[label] = c
            t_revs[label] = rev

        rc_rn, rn, _ = _raw_call(r_cfg, root / "t-st-rust", t_clients["rust"].session, "terrain.inspect", revision=t_revs["rust"], id="tiny", topoMode=None)
        rc_vn, vn, _ = _raw_call(v_cfg, root / "t-st-venom", t_clients["venom"].session, "terrain.inspect", revision=t_revs["venom"], id="tiny", topoMode=None)
        ok_null = (rc_rn == rc_vn) and ("topoPath" not in (rn or {})) and ("topoPath" not in (vn or {}))
        probes.append({
            "plugin": "terrain",
            "probe": "terrain.inspect(topoMode=null) CLI type parity",
            "ok": ok_null,
            "diffs": [] if ok_null else [f"rc=({rc_rn},{rc_vn}) hasTopo=({'topoPath' in (rn or {})},{'topoPath' in (vn or {})})"],
        })

        for label_case, bad_kwargs, expect_reject in [
            ("topoMode='bogus'", {"topoMode": "bogus"}, True),
            ("topoSize=0 (clamped to 64)", {"topo": True, "topoSize": 0}, False),
            ("contourInterval=-1 (contours off)", {"topo": True, "topoSize": 64, "contourInterval": -1}, False),
        ]:
            rc_r, _, _ = _raw_call(r_cfg, root / "t-st-rust", t_clients["rust"].session, "terrain.inspect", revision=t_revs["rust"], id="tiny", **bad_kwargs)
            rc_v, _, _ = _raw_call(v_cfg, root / "t-st-venom", t_clients["venom"].session, "terrain.inspect", revision=t_revs["venom"], id="tiny", **bad_kwargs)
            ok_case = (rc_r != 0 and rc_v != 0) if expect_reject else (rc_r == 0 and rc_v == 0)
            probes.append({
                "plugin": "terrain",
                "probe": f"terrain.inspect {label_case} parity",
                "ok": ok_case,
                "diffs": [] if ok_case else [f"rc rust={rc_r} venom={rc_v}"],
            })

        # RiverSource.autoFlow snake_case `min_accumulation` parity (both accept valid 0..=1)
        af_spec = json.loads(json.dumps(tiny_spec))
        af_spec["modifiers"].append({"kind": "river", "id": "r1", "source": {"mode": "autoFlow", "min_accumulation": 0.35}, "width": 3.0, "depth": 1.0})
        rc_raf, _, _ = _raw_call(r_cfg, root / "t-st-rust", t_clients["rust"].session, "terrain.plan", spec=af_spec)
        rc_vaf, _, _ = _raw_call(v_cfg, root / "t-st-venom", t_clients["venom"].session, "terrain.plan", spec=af_spec)
        probes.append({
            "plugin": "terrain",
            "probe": "terrain.plan RiverSource.autoFlow min_accumulation wire key",
            "ok": rc_raf == 0 and rc_vaf == 0,
            "diffs": [] if (rc_raf == 0 and rc_vaf == 0) else [f"rc rust={rc_raf} venom={rc_vaf}"],
        })

        # 3. Light-baker scene.bakes empty schema parity
        l_res = {}
        for label, cfg in [("rust", r_cfg), ("venom", v_cfg)]:
            c = EngineClient(cfg, root / f"l-st-{label}")
            proj = root / f"l-proj-{label}"
            c("project.create", path=str(proj), id="lprobe", template="blank", requestKey="new")
            op = c("session.open", project=str(proj), requestKey="open")
            c.session = op["session"]
            l_res[label] = c("scene.bakes", revision=op["revision"])
        dsl = _diff_json(l_res["rust"], l_res["venom"], ignore=("revision",))
        probes.append({"plugin": "light-baker", "probe": "scene.bakes (empty) schema parity", "ok": len(dsl) == 0, "diffs": dsl[:8]})

        # If Venom has a path-tracer authoring player and Rust lacks one, still verify Venom's live 3-mirror GPU bake + unchanged + incremental reuse!
        v_ap = _resolve_authoring_player(v_cfg, AUTHORING_PLAYERS.get("venom"), require_tracer=True)
        r_ap = _resolve_authoring_player(r_cfg, AUTHORING_PLAYERS.get("rust"), require_tracer=True)
        if v_ap is not None and r_ap is None:
            v_sample = _run_light_baker_three_mirrors(ctx, v_cfg, 0)
            ok_3m = (
                v_sample.metrics.get("reflections") == 3.0
                and v_sample.digests.get("unchanged_flag") == "true"
                and v_sample.digests.get("inc_reused_some_parts") == "true"
            )
            probes.append({
                "plugin": "light-baker",
                "probe": "scene.bake 3-mirror GPU bake + unchanged + incremental reuse (Venom GPU; Rust player lacks path-tracer)",
                "ok": ok_3m,
                "diffs": [] if ok_3m else [f"metrics={v_sample.metrics} digests={v_sample.digests}"],
                "metrics": v_sample.metrics,
            })

    return probes


# ---------------------------------------------------------------------------
# Spec Registry & Scorecard Rendering
# ---------------------------------------------------------------------------

PLUGIN_SPECS: List[Tuple[str, SubsystemSpec]] = [
    (
        "destruction",
        SubsystemSpec(
            index=1,
            key="destruction_cooker_patterns",
            name="Destruction: 12 Cooker RPCs + 6 Breakable Patterns + Ops + Status",
            primary_metric="breakable_cook_ms",
            primary_unit="ms",
            lower_is_better=True,
            surfaces=["cli"],
            reuses=["plugins/destruction/src/{author,cook,cook_wreck_*}.blood"],
            description="All 12 destruction cooker RPCs, all 6 breakable fracture patterns + ops + rubble VMD1 parity, and status/configure/clear.",
            check_prereqs=_check_engine,
            run_sample=_run_destruction_cooker_and_patterns,
        ),
    ),
    (
        "destruction",
        SubsystemSpec(
            index=2,
            key="destruction_sim_rollback",
            name="Destruction: Multi-Command Sim + Cache + Snapshot Rollback",
            primary_metric="sim_wall_ms",
            primary_unit="ms",
            lower_is_better=True,
            surfaces=["cli"],
            reuses=["plugins/destruction/src/{world_plugin,damage,debris,wreck_fall,wreck_cache}.blood"],
            description="Two breakable structures driven with union, cacheRecord/Play/Seek/Stop, strike, applyField, holdWrecks, unweld, repair, snapshot, and seek rollback.",
            check_prereqs=_check_engine,
            run_sample=_run_destruction_sim_and_rollback,
        ),
    ),
    (
        "terrain",
        SubsystemSpec(
            index=3,
            key="terrain_volumetric_stack",
            name="Terrain: 15-Modifier Volumetric + PBR Surface + Sample3D + Topo",
            primary_metric="build_ms",
            primary_unit="ms",
            lower_is_better=True,
            surfaces=["cli"],
            reuses=["plugins/terrain/src/{author,cook,volume_extract,constraints,partition}.blood"],
            description="Full 15-modifier volumetric terrain build (landforms, CPU erosion, pad, road, river spline+autoFlow, lake, cave, arch, overhang, boolean, noise3d, paint, weights, PBR surface), sample3d, inspect+topo, and remove.",
            check_prereqs=_check_engine,
            run_sample=_run_terrain_volumetric_stack,
        ),
    ),
    (
        "light-baker",
        SubsystemSpec(
            index=4,
            key="light_baker_three_mirrors",
            name="Light-Baker: 3-Reflection-Probe GPU Bake + Incremental Reuse",
            primary_metric="full_bake_ms",
            primary_unit="ms",
            lower_is_better=True,
            surfaces=["cli", "gpu"],
            reuses=["plugins/light-baker/src/{gpu_chunk,bake,radiance,room,finish,worst}.blood"],
            description="Closed room with 3 reflection probe volumes: full GPU bake, unchanged short-circuit, move stool -> stale -> incremental rebake.",
            check_prereqs=_check_light_baker,
            run_sample=_run_light_baker_three_mirrors,
        ),
    ),
]


def _fmt_ms(v: Optional[float]) -> str:
    return "—" if v is None else f"{v:.1f} ms"


def render_scorecard(report: Dict[str, Any], probes: List[Dict[str, Any]]) -> str:
    lines: List[str] = [
        "# Differential Plugin Audit Scorecard — `destruction`, `terrain`, `light-baker`",
        "",
        f"Generated: `{datetime.now(timezone.utc).strftime('%Y-%m-%d %H:%M:%SZ')}`",
        "",
        "## Workload Benchmarks (ABBA, Rust vs Venom)",
        "",
        "| # | Workload | Rust p50 | Venom p50 | Delta | Parity | Status |",
        "|---:|---|---:|---:|---:|---|---|",
    ]
    for row in report.get("subsystems", []):
        r_p50 = row.get("engines", {}).get("rust", {}).get("primary", {}).get("p50")
        v_p50 = row.get("engines", {}).get("venom", {}).get("primary", {}).get("p50")
        delta = row.get("delta_pct")
        d_str = "—" if delta is None else f"{delta:+.2f}%"
        parity_ok = row.get("parity", {}).get("ok", False)
        p_str = "EXACT" if parity_ok else f"MISMATCH ({len(row.get('parity', {}).get('mismatches', []))})"
        lines.append(f"| {row['index']} | `{row['key']}` | {_fmt_ms(r_p50)} | {_fmt_ms(v_p50)} | {d_str} | {p_str} | **{row['status']}** |")

    if probes:
        lines.extend([
            "",
            "## API & Validation Parity Probes",
            "",
            "| Plugin | Probe | Result | Details |",
            "|---|---|---|---|",
        ])
        for p in probes:
            tag = "PASS" if p["ok"] else ("ADVISORY" if p.get("advisory") else "FAIL")
            detail = "; ".join(p.get("diffs") or []) if not p["ok"] else "exact match"
            lines.append(f"| `{p['plugin']}` | {p['probe']} | **{tag}** | {detail} |")

    lines.append("")
    return "\n".join(lines)


def _default_venom_home() -> Path:
    if program_file(REPO_ROOT / "target/release/engine").is_file():
        return REPO_ROOT
    fallback = Path("/Users/aster/Documents/PsychoEngine")
    if program_file(fallback / "target/release/engine").is_file():
        return fallback
    return REPO_ROOT


def _default_rust_home() -> Path:
    bench = Path("/tmp/pe-rust-bench")
    if program_file(bench / "target/release/engine").is_file():
        return bench
    return DEFAULT_RUST_HOME


def main(argv: Optional[List[str]] = None) -> int:
    v_home_default = _default_venom_home()
    r_home_default = _default_rust_home()

    parser = argparse.ArgumentParser(
        description="Differential functional & performance parity benchmark for destruction, terrain, and light-baker."
    )
    parser.add_argument("--rust-home", type=Path, default=r_home_default)
    parser.add_argument("--rust-engine", type=Path)
    parser.add_argument("--rust-authoring-player", type=Path)
    parser.add_argument("--venom-home", type=Path, default=v_home_default)
    parser.add_argument("--venom-engine", type=Path, default=None)
    parser.add_argument("--venom-authoring-player", type=Path)
    parser.add_argument("--plugins", default="all", help="comma-separated subset of destruction,terrain,light-baker or 'all'")
    parser.add_argument("--only", choices=["both", "venom", "rust"], default="both")
    parser.add_argument("--repeats", type=int, default=2, help="ABBA blocks per workload (default: 2 -> 4 samples/engine)")
    parser.add_argument("--quick", action="store_true")
    parser.add_argument("--dry-run", action="store_true")
    parser.add_argument("--skip-probes", action="store_true")
    parser.add_argument("--out", type=Path, default=REPO_ROOT / "target/bench-report/plugins-d1")
    args = parser.parse_args(argv)

    AUTHORING_PLAYERS["rust"] = args.rust_authoring_player
    AUTHORING_PLAYERS["venom"] = args.venom_authoring_player

    engines = make_default_engines(
        rust_home=args.rust_home,
        rust_engine=args.rust_engine,
        venom_home=args.venom_home,
        venom_engine=args.venom_engine,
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
        f"[plugins-d1] Running {len(selected)} workload(s) | only={ctx.only} | repeats={ctx.repeats} | quick={ctx.quick}",
        flush=True,
    )
    for label in ctx.active_labels():
        av = engines[label].availability()
        ap = _resolve_authoring_player(engines[label], AUTHORING_PLAYERS.get(label))
        print(
            f"[plugins-d1]   {label:<5}: cli={'OK' if av['engine_ready'] else 'MISSING'} ({av['engine']}) "
            f"authoring_player={'OK' if ap else 'MISSING'} ({ap or '-'})",
            flush=True,
        )

    results: List[Dict[str, Any]] = []
    t_start = time.perf_counter()
    for spec in selected:
        if not ctx.dry_run and spec.key != "light_baker_three_mirrors":
            for label in ctx.active_labels():
                ok, _ = spec.check_prereqs(ctx, ctx.engines[label])
                if ok:
                    try:
                        spec.run_sample(ctx, ctx.engines[label], -1)
                    except Exception:
                        pass
        print(f"[plugins-d1] -> [{spec.index:02d}/{len(PLUGIN_SPECS):02d}] {spec.key} ...", flush=True)
        row = execute_subsystem(ctx, spec)
        results.append(row)
        r_p50 = row.get("engines", {}).get("rust", {}).get("primary", {}).get("p50")
        v_p50 = row.get("engines", {}).get("venom", {}).get("primary", {}).get("p50")
        delta = row.get("delta_pct")
        print(
            f"[plugins-d1] <- [{spec.index:02d}/{len(PLUGIN_SPECS):02d}] {spec.key:<28} "
            f"rust={_fmt_ms(r_p50):<11} venom={_fmt_ms(v_p50):<11} "
            f"diff={(f'{delta:+.2f}%' if delta is not None else '—'):<9} status={row['status']}",
            flush=True,
        )

    probes = [] if (args.skip_probes or args.dry_run) else run_api_parity_probes(ctx)
    report = build_report(ctx, results)
    report["charter"]["subsystems_total"] = len(selected)
    report["api_parity_probes"] = probes

    out_dir.mkdir(parents=True, exist_ok=True)
    json_path = out_dir / "report.json"
    md_path = out_dir / "report.md"
    md_text = render_scorecard(report, probes)
    json_path.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    md_path.write_text(md_text, encoding="utf-8")

    print("", flush=True)
    print(md_text, flush=True)
    print(f"[plugins-d1] Completed in {time.perf_counter() - t_start:.1f}s -> {json_path} & {md_path}", flush=True)

    has_error = any(r["status"] in ("ERROR", "PARITY_FAIL") for r in results)
    has_probe_fail = any((not p["ok"]) and (not p.get("advisory")) for p in probes)
    return 1 if (has_error or has_probe_fail) else 0


if __name__ == "__main__":
    raise SystemExit(main())
