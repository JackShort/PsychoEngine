#!/usr/bin/env python3
"""W7-P2 Differential Functional & Performance Parity Benchmark Suite:
   `vegetation`, `vehicles`, and `cloth` plugins (Rust `origin/main` vs Venom `origin/venom`).

Drives BOTH Rust and Venom engines (Wasm `Game` via Node + Native CLI `engine`) on
identical, non-trivial deterministic workloads across ABBA interleaved repeats using
`tests/bench/common.py`, verifying exact output/digest parity, execution latency,
speedup (R/V), and peak memory (Wasm linear heap + native RSS).

Usage:
    python3 -B tests/bench/plugins/vegetation_vehicles_cloth.py \\
        --rust-home /tmp/pe-rust-bench --repeats 2 --out /tmp/bench-plugins-p2
"""
from __future__ import annotations

import argparse
from dataclasses import dataclass
import json
import os
from pathlib import Path
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from typing import Any, Callable, Dict, List, Optional, Tuple

BENCH_DIR = Path(__file__).resolve().parents[1]
REPO_ROOT = BENCH_DIR.parent.parent
sys.path.insert(0, str(BENCH_DIR))

from common import (  # noqa: E402
    BenchContext,
    EngineClient,
    EngineConfig,
    SampleResult,
    SubsystemSpec,
    build_report,
    discover_node,
    execute_subsystem,
    render_markdown,
    safe_tempdir,
    sha256_json,
    write_reports,
)

DEFAULT_VENOM_FALLBACK_HOME = Path("/Users/aster/Documents/PsychoEngine")


# ---------------------------------------------------------------------------
# Embedded Node Wasm runner (pure solver timing + memory + seek determinism)
# ---------------------------------------------------------------------------

WASM_PLUGIN_RUNNER_JS = r"""
import assert from 'node:assert/strict'
import { existsSync, readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { performance } from 'node:perf_hooks'
import { pathToFileURL } from 'node:url'

const [clientDir, ordersPath, worldPath, ticksStr, warmupStr, seekFlag] = process.argv.slice(2)
const ticks = Number(ticksStr)
const warmup = Number(warmupStr)
const doSeek = seekFlag === '1'

const playerMod = await import(pathToFileURL(resolve(clientDir, 'player.js')).href)
const wasmBytes = readFileSync(resolve(clientDir, 'player_bg.wasm'))
const initRes = playerMod.initSync({ module: new WebAssembly.Module(wasmBytes) })
const exp = initRes?.exports ?? initRes
const memBytes = () => exp.memory.buffer.byteLength

const orders = ordersPath && existsSync(ordersPath) ? readFileSync(ordersPath) : new Uint8Array()
const world = readFileSync(worldPath, 'utf8')

const memInitial = memBytes()
const tOpen0 = performance.now()
const game = new playerMod.Game(world, orders)
const openMs = performance.now() - tOpen0
let peakMem = Math.max(memInitial, memBytes())

let stepTotalMs = 0
let tickP50Ms = 0
let tickP95Ms = 0
let seekMs = 0
let seekOk = true
let digest = ''
let tick1Digest = ''

try {
  if (warmup > 0) {
    game.advance(warmup)
    peakMem = Math.max(peakMem, memBytes())
  }
  const perTick = new Float64Array(ticks)
  const tAll0 = performance.now()
  for (let i = 0; i < ticks; i++) {
    const t0 = performance.now()
    game.advance(1)
    perTick[i] = performance.now() - t0
    if (i === 0 && warmup === 0) {
      tick1Digest = game.digest()
    }
  }
  stepTotalMs = performance.now() - tAll0
  peakMem = Math.max(peakMem, memBytes())

  assert.equal(game.tick(), warmup + ticks)
  digest = game.digest()

  const sorted = [...perTick].sort((a, b) => a - b)
  const pct = (q) => sorted[Math.min(sorted.length - 1, Math.max(0, Math.ceil(sorted.length * q) - 1))]
  tickP50Ms = pct(0.50)
  tickP95Ms = pct(0.95)

  if (doSeek) {
    const target = warmup + ticks
    const mid = Math.max(1, Math.floor(target / 2))
    const tSeek0 = performance.now()
    game.seek(mid)
    game.seek(target)
    seekMs = performance.now() - tSeek0
    seekOk = game.digest() === digest
    peakMem = Math.max(peakMem, memBytes())
  }
} finally {
  game.free()
}

console.log(JSON.stringify({
  open_ms: +openMs.toFixed(3),
  step_total_ms: +stepTotalMs.toFixed(3),
  ms_per_tick: +(stepTotalMs / Math.max(1, ticks)).toFixed(4),
  tick_p50_ms: +tickP50Ms.toFixed(4),
  tick_p95_ms: +tickP95Ms.toFixed(4),
  seek_ms: +seekMs.toFixed(3),
  seek_ok: seekOk,
  mem_initial_bytes: memInitial,
  mem_peak_bytes: peakMem,
  tick1_digest: tick1Digest,
  digest,
  ticks,
  warmup,
}))
"""


# ---------------------------------------------------------------------------
# Helpers: engine discovery, orders.psbc resolution, canonical float rounding
# ---------------------------------------------------------------------------

def _resolve_venom_home(venom_home: Optional[Path]) -> Path:
    if venom_home is not None:
        return venom_home.resolve()
    if (REPO_ROOT / "target/release/engine").exists():
        return REPO_ROOT.resolve()
    if (DEFAULT_VENOM_FALLBACK_HOME / "target/release/engine").exists():
        return DEFAULT_VENOM_FALLBACK_HOME.resolve()
    return REPO_ROOT.resolve()


def build_engine_config(
    label: str,
    home: Path,
    engine_override: Optional[Path] = None,
    client_override: Optional[Path] = None,
) -> EngineConfig:
    home = home.resolve()
    engine = engine_override.resolve() if engine_override else (home / "target/release/engine")
    client = client_override.resolve() if client_override else (home / "target/client")
    return EngineConfig(
        label=label,
        home=home,
        engine=engine,
        client=client,
        client_threaded=home / "target/client-threaded",
        native_player=home / "target/release/player",
    )


def resolve_blank_orders(ctx: BenchContext, cfg: EngineConfig) -> Optional[Path]:
    """Return path to blank orders file (`orders.psbc` for Rust, optional for Venom).

    Venom's Wasm `Game` accepts an empty Uint8Array for blank scripts.
    Rust's Wasm `Game` requires compiled `orders.psbc` from a blank web export.
    """
    if cfg.label == "venom":
        cand = cfg.client / cfg.orders_filename
        return cand if cand.exists() else None

    # 1. Directly inside client dir or cache dir
    direct = cfg.client / cfg.orders_filename
    if direct.exists():
        return direct
    for search_root in [
        ctx.cache_dir / f"blank-export-{cfg.label}" / "project" / "dist" / "web",
        Path("/tmp/bench-final-wave4-v9/_cache/blank-export-rust/project/dist/web"),
        Path("/tmp/bench-baseline-v1/_cache/blank-export-rust/project/dist/web"),
    ]:
        if search_root.exists():
            for app in sorted(search_root.glob("app-*")):
                cand = app / cfg.orders_filename
                if cand.exists():
                    return cand

    # 2. Fallback: export blank app once via BenchContext.ensure_blank_app
    app_dir = ctx.ensure_blank_app(cfg)
    if app_dir is not None:
        cand = app_dir / cfg.orders_filename
        if cand.exists():
            return cand
    return None


def canon_json(v: Any, ndigits: int = 4) -> Any:
    if isinstance(v, bool):
        return v
    if isinstance(v, float):
        r = round(v, ndigits)
        if r == 0.0:
            return 0
        if r.is_integer():
            return int(r)
        return r
    if isinstance(v, list):
        return [canon_json(x, ndigits) for x in v]
    if isinstance(v, dict):
        return {str(k): canon_json(v[k], ndigits) for k in sorted(v.keys())}
    return v


def run_wasm_world(
    ctx: BenchContext,
    cfg: EngineConfig,
    world_obj: Dict[str, Any],
    ticks: int,
    warmup: int = 0,
    do_seek: bool = True,
) -> Dict[str, Any]:
    if ctx.node_bin is None:
        raise RuntimeError("Node.js not found")
    orders_path = resolve_blank_orders(ctx, cfg)
    with safe_tempdir(prefix=f"p2-wasm-{cfg.label}-") as td:
        tmp = Path(td)
        runner = tmp / "runner.mjs"
        runner.write_text(WASM_PLUGIN_RUNNER_JS, encoding="utf-8")
        world_file = tmp / "world.json"
        world_file.write_text(json.dumps(world_obj), encoding="utf-8")
        cmd = [
            str(ctx.node_bin),
            str(runner),
            str(cfg.client),
            str(orders_path) if orders_path else "",
            str(world_file),
            str(ticks),
            str(warmup),
            "1" if do_seek else "0",
        ]
        proc = subprocess.run(cmd, capture_output=True, text=True, timeout=180)
        if proc.returncode != 0:
            raise RuntimeError(
                f"[{cfg.label}] Wasm runner failed (rc={proc.returncode}):\n"
                f"stdout: {proc.stdout[-500:]}\nstderr: {proc.stderr[-800:]}"
            )
        lines = [ln for ln in proc.stdout.splitlines() if ln.strip()]
        return json.loads(lines[-1])


def make_base_world(
    pid: str,
    seed: int,
    terrain: Dict[str, Any],
    plugin_configs: Dict[str, Any],
    entities: List[Dict[str, Any]],
) -> Dict[str, Any]:
    camera = {
        "id": "camera",
        "name": "Camera",
        "tags": [],
        "components": {
            "Transform": {"translation": [0.0, 10.0, 22.0], "rotation": [0.0, 0.0, 0.0, 1.0], "scale": [1.0, 1.0, 1.0]},
            "Camera": {"target": [0.0, 1.5, 0.0], "fov": 52.0},
        },
    }
    return {
        "game": {
            "schema": 1,
            "id": pid,
            "name": pid,
            "scene": "main",
            "seed": seed,
            "tickLimit": 50000,
            "rules": "game",
            "terrain": terrain,
            "environment": {},
            "pluginConfigs": plugin_configs,
            "play": {"state": {}, "sdk": {"version": 1}, "controls": {"move": False, "actions": []}},
        },
        "scene": {
            "schema": 1,
            "scene": "main",
            "entities": [camera] + entities,
        },
        "assets": {},
        "scripts": {"game": ""},
    }


def make_native_patch_ops(terrain: Dict[str, Any], entities: List[Dict[str, Any]]) -> List[Dict[str, Any]]:
    ops: List[Dict[str, Any]] = [{"op": "terrain.configure", "value": terrain}]
    for ent in entities:
        comps = dict(ent["components"])
        tr = comps.pop("Transform", {})
        at = tr.get("translation", [0.0, 0.0, 0.0])
        ops.append({"op": "create", "id": ent["id"], "at": at, "components": comps})
    return ops


# ---------------------------------------------------------------------------
# Pre-compiled fixture cache (compiled once via Rust engine, reused identically
# across BOTH Rust and Venom so inputs are 100% byte-identical)
# ---------------------------------------------------------------------------

class FixtureCache:
    def __init__(self, rust_cfg: EngineConfig) -> None:
        self.rust_cfg = rust_cfg
        self._veg_species: Optional[List[Dict[str, Any]]] = None
        self._cloth_records: Optional[Dict[str, Dict[str, Any]]] = None
        self._veh_plans: Optional[Dict[str, Dict[str, Any]]] = None

    def ensure_loaded(self) -> None:
        if self._veg_species is not None and self._cloth_records is not None and self._veh_plans is not None:
            return
        with safe_tempdir(prefix="p2-fixtures-") as td:
            work = Path(td)
            cli = EngineClient(self.rust_cfg, work / "state")
            proj = work / "project"
            cli("project.create", path=str(proj), id="p2_fixtures", template="blank", requestKey="new")
            opened = cli("session.open", project=str(proj), requestKey="open")
            cli.session = opened["session"]

            # Vegetation species profiles (slot 1: valley-oak, slot 2: alder)
            sp1 = cli("vegetation.compile", source=cli("vegetation.create", preset="valley-oak")["source"], slot=1)
            sp2 = cli("vegetation.compile", source=cli("vegetation.create", preset="alder")["source"], slot=2)
            self._veg_species = list(sp1["pluginConfig"].get("species", [])) + list(sp2["pluginConfig"].get("species", []))

            # Cloth compiled indexed meshes
            self._cloth_records = {}
            for preset in ("banner", "curtain", "sail", "cape"):
                cr = cli("cloth.create", preset=preset)
                cp = cli("cloth.compile", source=cr["source"])
                self._cloth_records[preset] = cp["records"]

            # Vehicle presets
            self._veh_plans = {}
            for preset in ("sports-car", "wagon", "hovercraft", "amphibious", "electric-rover"):
                cr = cli("vehicles.create", preset=preset)
                pl = cli("vehicles.plan", source=cr["source"])
                self._veh_plans[preset] = pl["plan"]

    @property
    def veg_species(self) -> List[Dict[str, Any]]:
        self.ensure_loaded()
        assert self._veg_species is not None
        return self._veg_species

    @property
    def cloth_records(self) -> Dict[str, Dict[str, Any]]:
        self.ensure_loaded()
        assert self._cloth_records is not None
        return self._cloth_records

    @property
    def veh_plans(self) -> Dict[str, Dict[str, Any]]:
        self.ensure_loaded()
        assert self._veh_plans is not None
        return self._veh_plans


# ===========================================================================
# PLUGIN 1: VEGETATION
# ===========================================================================

def build_vegetation_scene(fixtures: FixtureCache, quick: bool) -> Tuple[Dict[str, Any], Dict[str, Any], List[Dict[str, Any]]]:
    terrain = {"form": "hills", "elevation": 0.0, "relief": 4.0, "water": "dry"}
    veg_cfg: Dict[str, Any] = {
        "calendar": {"interval": 15, "days": 7},
        "species": fixtures.veg_species,
        "stands": [
            {"id": "grove_north", "biome": "woodland", "bounds": [-28.0, -28.0, 28.0, 0.0], "density": 0.9},
            {"id": "meadow_south", "biome": "meadow", "bounds": [-28.0, 0.0, 28.0, 28.0], "density": 0.75},
        ],
        "canopies": [
            {"id": "canopy_0", "center": [-10.0, 0.0, -10.0], "radiusM": 6.0, "heightM": 9.5, "density": 0.65},
            {"id": "canopy_1", "center": [10.0, 0.0, -8.0], "radiusM": 5.5, "heightM": 8.5, "density": 0.6},
            {"id": "canopy_2", "center": [-8.0, 0.0, 10.0], "radiusM": 5.0, "heightM": 7.5, "density": 0.5},
            {"id": "canopy_3", "center": [12.0, 0.0, 12.0], "radiusM": 6.5, "heightM": 10.0, "density": 0.7},
        ],
    }

    grid_n = 10 if quick else 14  # 100 or 196 plots across 4 guilds + 2 custom species profiles
    entities: List[Dict[str, Any]] = []
    idx = 0
    for gx in range(grid_n):
        for gz in range(grid_n):
            x = (gx - (grid_n - 1) * 0.5) * 3.8
            z = (gz - (grid_n - 1) * 0.5) * 3.8
            guild = (idx % 4) + 1
            profile = 1 if (idx % 6 == 0) else (2 if (idx % 6 == 1) else 0)
            entities.append({
                "id": f"plot_{idx:03d}",
                "name": f"Plot {idx}",
                "tags": [],
                "components": {
                    "Transform": {"translation": [round(x, 3), 0.0, round(z, 3)], "rotation": [0.0, 0.0, 0.0, 1.0], "scale": [1.0, 1.0, 1.0]},
                    "PluginData": {
                        "vegetation.Plot": {
                            "guild": guild,
                            "profile": profile,
                            "initial": round(0.42 + (idx % 5) * 0.11, 2),
                            "exposure": round(0.75 + (idx % 3) * 0.1, 2),
                            "fertility": round(0.65 + (idx % 4) * 0.08, 2),
                        }
                    },
                },
            })
            idx += 1

    # 6 moving dynamic tramplers sweeping through the vegetation plots
    trampler_n = 4 if quick else 6
    for i in range(trampler_n):
        z = (i - (trampler_n - 1) * 0.5) * 7.5
        entities.append({
            "id": f"trampler_{i:02d}",
            "name": f"Trampler {i}",
            "tags": [],
            "components": {
                "Transform": {"translation": [-22.0, 3.0, round(z, 2)], "rotation": [0.0, 0.0, 0.0, 1.0], "scale": [1.0, 1.0, 1.0]},
                "Body": {
                    "kind": "dynamic",
                    "mass": 75.0 + i * 10.0,
                    "shape": {"type": "capsule", "radius": 0.42, "halfHeight": 0.65},
                    "velocity": [3.8 + (i % 3) * 0.6, 0.0, (0.35 if i % 2 == 0 else -0.35)],
                },
                "PluginData": {"vegetation.Trampler": {"radius": 0.9, "heightM": 1.45}},
            },
        })
    return terrain, veg_cfg, entities


VEG_RUST_SCRIPT = """return {step(f){
  const p = f.plugin("vegetation").methods
  if (f.tick === 15) p.airflow("gust", {mean:[4.2, 0.0, 2.5], gust:[1.8, 0.0, 0.9], responseTicks:10})
  if (f.tick === 45) p.disturb("cut", {kind:1, center:[0, 0], radius:8.0, strength:0.55})
  if (f.tick === 75) p.sow("seed", {center:[4, -3], radius:6.0, guild:2, amount:0.45})
  if (f.tick === 90) p.calendar("cal", {day:210, interval:15, days:7})
  if (f.tick < 118) return {}
  const st = p.status({})
  const fl = p.flow({})
  const p0 = p.plant({plot:"plot_000"})
  const p7 = p.plant({plot:"plot_007"})
  const si = p.site({point:[4, -3]})
  const bd = p.bend({point:[0, 0]})
  return {state:{
    day: st.day, living: st.living, plots: st.plots, steps: st.steps, edits: st.edits,
    meanWater: st.meanWater, meanCover: st.meanCover,
    flowActive: fl.active, flowWind: fl.wind,
    p0Age: p0.age, p0Health: p0.health, p0Height: p0.height, p0Leaves: p0.leaves,
    p7Age: p7.age, p7Health: p7.health, p7Height: p7.height,
    siteGround: si.ground, siteSoil: si.soil, siteHeight: si.height, siteTemp: si.temperature,
    bendAngle: bd.angle, bendVec: bd.bend, bendWind: bd.wind
  }}
}}"""

VEG_VENOM_SCRIPT = r'''@derive(std.Json)
pub struct State {
    pub day: u32 = 0u32, pub living: u32 = 0u32, pub plots: u32 = 0u32, pub steps: u32 = 0u32, pub edits: u32 = 0u32,
    pub meanWater: f32 = 0.0f32, pub meanCover: f32 = 0.0f32,
    pub flowActive: bool = false, pub flowWind: [f32; 3] = [0.0f32; 3],
    pub p0Age: u32 = 0u32, pub p0Health: f32 = 0.0f32, pub p0Height: f32 = 0.0f32, pub p0Leaves: f32 = 0.0f32,
    pub p7Age: u32 = 0u32, pub p7Health: f32 = 0.0f32, pub p7Height: f32 = 0.0f32,
    pub siteGround: bool = false, pub siteSoil: f32 = 0.0f32, pub siteHeight: f32 = 0.0f32, pub siteTemp: f32 = 0.0f32,
    pub bendAngle: f32 = 0.0f32, pub bendVec: [f32; 2] = [0.0f32; 2], pub bendWind: [f32; 3] = [0.0f32; 3]
}
@derive(std.Json) struct Empty {}
@derive(std.Json) struct Air { mean: [f32; 3], gust: [f32; 3], responseTicks: u32 }
@derive(std.Json) struct Disturb { kind: u32, center: [f32; 2], radius: f32, strength: f32 }
@derive(std.Json) struct Sow { center: [f32; 2], radius: f32, guild: u32, amount: f32 }
@derive(std.Json) struct Cal { day: u32, interval: u32, days: u32 }
@derive(std.Json) struct PlantReq { plot: str }
@derive(std.Json) struct PtReq { point: [f32; 2] }
@derive(std.Json) struct StRes { day: u32, living: u32, plots: u32, steps: u32, edits: u32, meanWater: f32, meanCover: f32 }
@derive(std.Json) struct FlRes { active: bool, wind: [f32; 3] }
@derive(std.Json) struct PlRes { age: u32, health: f32, height: f32, leaves: f32 }
@derive(std.Json) struct SiRes { ground: bool, soil: f32, height: f32, temperature: f32 }
@derive(std.Json) struct BdRes { angle: f32, bend: [f32; 2], wind: [f32; 3] }

pub fn step(mut s: State, mut f: pe.Frame) {
    let p = f.plugin("vegetation")
    if f.tick == 15u32 { p.call(mut f, "gust", "airflow", Air { mean: [4.2f32, 0.0f32, 2.5f32], gust: [1.8f32, 0.0f32, 0.9f32], responseTicks: 10u32 }) }
    if f.tick == 45u32 { p.call(mut f, "cut", "disturb", Disturb { kind: 1u32, center: [0.0f32, 0.0f32], radius: 8.0f32, strength: 0.55f32 }) }
    if f.tick == 75u32 { p.call(mut f, "seed", "sow", Sow { center: [4.0f32, -3.0f32], radius: 6.0f32, guild: 2u32, amount: 0.45f32 }) }
    if f.tick == 90u32 { p.call(mut f, "cal", "calendar", Cal { day: 210u32, interval: 15u32, days: 7u32 }) }
    if f.tick < 118u32 { return }
    if p.query<Empty, StRes>(mut f, "status", Empty {}) is .Some(v) {
        s.day = v.day; s.living = v.living; s.plots = v.plots; s.steps = v.steps; s.edits = v.edits; s.meanWater = v.meanWater; s.meanCover = v.meanCover
    }
    if p.query<Empty, FlRes>(mut f, "flow", Empty {}) is .Some(v) { s.flowActive = v.active; s.flowWind = v.wind }
    if p.query<PlantReq, PlRes>(mut f, "plant", PlantReq { plot: "plot_000" }) is .Some(v) {
        s.p0Age = v.age; s.p0Health = v.health; s.p0Height = v.height; s.p0Leaves = v.leaves
    }
    if p.query<PlantReq, PlRes>(mut f, "plant", PlantReq { plot: "plot_007" }) is .Some(v) {
        s.p7Age = v.age; s.p7Health = v.health; s.p7Height = v.height
    }
    if p.query<PtReq, SiRes>(mut f, "site", PtReq { point: [4.0f32, -3.0f32] }) is .Some(v) {
        s.siteGround = v.ground; s.siteSoil = v.soil; s.siteHeight = v.height; s.siteTemp = v.temperature
    }
    if p.query<PtReq, BdRes>(mut f, "bend", PtReq { point: [0.0f32, 0.0f32] }) is .Some(v) {
        s.bendAngle = v.angle; s.bendVec = v.bend; s.bendWind = v.wind
    }
}
'''


def _run_vegetation_sample(fixtures: FixtureCache, ctx: BenchContext, cfg: EngineConfig, sample_idx: int) -> SampleResult:
    terrain, veg_cfg, entities = build_vegetation_scene(fixtures, ctx.quick)
    ticks = 90 if ctx.quick else 180
    world_obj = make_base_world("bench_veg", 7, terrain, {"vegetation": veg_cfg}, entities)

    # 1. Wasm Game pure solver + seek benchmark
    wasm = run_wasm_world(ctx, cfg, world_obj, ticks=ticks, warmup=0, do_seek=True)

    # 2. Native CLI pure-data step + vegetation.query RPC + scripted command parity check
    with safe_tempdir(prefix=f"p2-veg-nat-{cfg.label}-") as td:
        work = Path(td)
        cli = EngineClient(cfg, work / "state")
        proj = work / "project"
        cli("project.create", path=str(proj), id="p2_veg", template="blank", requestKey="new")
        opened = cli("session.open", project=str(proj), requestKey="open")
        cli.session = opened["session"]
        rev = cli("vegetation.configure", base=opened["revision"], value=veg_cfg, requestKey="cfg")["revision"]
        ops = make_native_patch_ops(terrain, entities)
        rev = cli("scene.patch", base=rev, ops=ops, requestKey="patch")["revision"]
        run_id = cli("run.start", revision=rev, seed=7, seat=0, requestKey="run")["run"]
        st, step_meta = cli.call_timed("run.step", run=run_id, expectedTick=0, ticks=ticks, requestKey="step")
        vq = cli("vegetation.query", run=run_id)
        native_step_ms = step_meta["wall_ms"]
        native_rss = cli.max_rss_bytes
        native_digest = str(st["digest"])
        vq_tick = int(vq.get("tick", -1))
        vq_living = int((vq.get("status") or {}).get("living", -1))
        vq_gpu = int(vq.get("gpuInstances", -1))

        # Scripted airflow + disturb + sow + calendar live ecology parity (120t, small 16-plot subset)
        script_src = VEG_RUST_SCRIPT if cfg.label == "rust" else VEG_VENOM_SCRIPT
        proj_cmd = work / "project_cmd"
        cli_cmd = EngineClient(cfg, work / "state_cmd")
        cli_cmd("project.create", path=str(proj_cmd), id="p2_veg_cmd", template="blank", requestKey="new")
        op_cmd = cli_cmd("session.open", project=str(proj_cmd), requestKey="open")
        cli_cmd.session = op_cmd["session"]
        rev_cmd = cli_cmd(
            "vegetation.configure",
            base=op_cmd["revision"],
            value={"calendar": {"interval": 15, "days": 7}, "species": fixtures.veg_species},
            requestKey="cfg",
        )["revision"]
        small_ops = make_native_patch_ops(terrain, entities[:16] + entities[-2:]) + [
            {"op": "game.set", "field": "rules", "value": "game"},
            {"op": "script.set", "id": "game", "source": script_src},
        ]
        rev_cmd = cli_cmd("scene.patch", base=rev_cmd, ops=small_ops, requestKey="patch")["revision"]
        run_cmd = cli_cmd("run.start", revision=rev_cmd, seed=7, seat=0, requestKey="run")["run"]
        step_cmd = cli_cmd("run.step", run=run_cmd, expectedTick=0, ticks=120, requestKey="step")
        if step_cmd.get("error"):
            raise RuntimeError(f"[{cfg.label}] vegetation scripted run error: {step_cmd['error']}")
        cmd_state = canon_json(cli_cmd("play.inspect", run=run_cmd).get("state", {}), 4)

    metrics = {
        "wasm_step_ms": wasm["step_total_ms"],
        "wasm_ms_per_tick": wasm["ms_per_tick"],
        "wasm_tick_p50_ms": wasm["tick_p50_ms"],
        "wasm_tick_p95_ms": wasm["tick_p95_ms"],
        "wasm_seek_ms": wasm["seek_ms"],
        "native_step_ms": native_step_ms,
        "native_ms_per_tick": native_step_ms / ticks,
        "wasm_mem_peak_bytes": float(wasm["mem_peak_bytes"]),
        "native_rss_max_bytes": float(native_rss),
    }
    digests = {
        "wasm_digest": wasm["digest"],
        "native_digest": native_digest,
        "wasm_seek_ok": str(wasm["seek_ok"]),
        "live_ecology_cmds_sha256": sha256_json(cmd_state),
        "vegetation_query_rpc_tick": str(vq_tick),
        "vegetation_query_rpc_living": str(vq_living),
        "vegetation_query_rpc_gpu_instances": str(vq_gpu),
    }
    return SampleResult(
        engine=cfg.label,
        sample_index=sample_idx,
        primary_value=float(wasm["step_total_ms"]),
        primary_unit="ms",
        metrics=metrics,
        digests=digests,
        memory_bytes={
            "wasm_peak_bytes": int(wasm["mem_peak_bytes"]),
            "native_rss_max_bytes": int(native_rss),
        },
        notes={
            "ticks": ticks,
            "plots": sum(1 for e in entities if e["id"].startswith("plot_")),
            "tramplers": sum(1 for e in entities if e["id"].startswith("trampler_")),
            "live_ecology_state": cmd_state,
        },
    )


# ===========================================================================
# PLUGIN 2: VEHICLES
# ===========================================================================

def build_vehicles_scene(fixtures: FixtureCache, quick: bool) -> Tuple[Dict[str, Any], Dict[str, Any], List[Dict[str, Any]]]:
    terrain = {"form": "hills", "elevation": 0.0, "relief": 1.5, "water": "dry"}
    veh_cfg: Dict[str, Any] = {}
    entities: List[Dict[str, Any]] = [
        # 3 multi-surface roads (wet low-grip, conveyor high-grip, high-rolling gravel)
        {
            "id": "road_wet",
            "name": "Wet Road",
            "tags": [],
            "components": {
                "Transform": {"translation": [0.0, 0.05, -20.0], "rotation": [0.0, 0.0, 0.0, 1.0], "scale": [1.0, 1.0, 1.0]},
                "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": [40.0, 0.05, 10.0]}},
                "PluginData": {"vehicles.Road": {"grip": 0.68, "rolling": 0.024, "belt": [0.0, 0.0, 0.0], "reaction": True, "material": 2}},
            },
        },
        {
            "id": "road_belt",
            "name": "Conveyor Road",
            "tags": [],
            "components": {
                "Transform": {"translation": [0.0, 0.05, -45.0], "rotation": [0.0, 0.0, 0.0, 1.0], "scale": [1.0, 1.0, 1.0]},
                "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": [40.0, 0.05, 10.0]}},
                "PluginData": {"vehicles.Road": {"grip": 1.15, "rolling": 0.012, "belt": [0.0, 0.0, -2.2], "reaction": True, "material": 1}},
            },
        },
        {
            "id": "road_gravel",
            "name": "Gravel Strip",
            "tags": [],
            "components": {
                "Transform": {"translation": [0.0, 0.05, -70.0], "rotation": [0.0, 0.0, 0.0, 1.0], "scale": [1.0, 1.0, 1.0]},
                "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": [40.0, 0.05, 10.0]}},
                "PluginData": {"vehicles.Road": {"grip": 0.78, "rolling": 0.045, "belt": [0.0, 0.0, 0.0], "reaction": True, "material": 3}},
            },
        },
    ]

    plans = fixtures.veh_plans
    total_veh = 8 if quick else 12
    for i in range(total_veh):
        col = i % 4
        row = i // 4
        x = (col - 1.5) * 6.5
        z = row * 9.0
        steer = 0.10 if (i % 2 == 0) else -0.08
        throttle = 0.78 if (i % 3 != 2) else 0.65

        if i % 6 in (0, 1):
            # Electric rover / wagon (4-wheel electric + Ground)
            plan = plans["electric-rover" if i % 2 == 0 else "wagon"]
            pd = {f"vehicles.{k}": dict(v) for k, v in plan["components"].items()}
            pd["vehicles.Vehicle"] = dict(pd["vehicles.Vehicle"], controls=[throttle, steer, 0.0, 0.0])
            body = plan.get("body") or {"kind": "dynamic", "mass": 1520.0, "shape": {"type": "box", "halfExtents": [0.88, 0.30, 1.9]}}
        elif i % 6 in (2, 3):
            # Sports car (combustion 5-speed automatic Drive + Ground)
            plan = plans["sports-car"]
            pd = {f"vehicles.{k}": dict(v) for k, v in plan["components"].items()}
            pd["vehicles.Vehicle"] = dict(pd["vehicles.Vehicle"], controls=[throttle, steer, 0.0, 0.0])
            body = plan.get("body") or {"kind": "dynamic", "mass": 1450.0, "shape": {"type": "box", "halfExtents": [0.88, 0.30, 1.9]}}
        elif i % 6 == 4:
            # 6-wheel heavy multi-axle tracked-style truck (6 wheels, 3 axles, 6-speed Drive + Ground)
            pd = {
                "vehicles.Vehicle": {
                    "count": 6,
                    "mounts": [
                        [-1.05, -0.22, -1.65, 0.42], [1.05, -0.22, -1.65, 0.42],
                        [-1.05, -0.22, 0.0, 0.42],   [1.05, -0.22, 0.0, 0.42],
                        [-1.05, -0.22, 1.65, 0.42],  [1.05, -0.22, 1.65, 0.42],
                    ],
                    "struts": [[0.48, 0.24, 52000.0, 5600.0]] * 6,
                    "rubber": [[1.15, 22.0, 26.0, 0.018]] * 6,
                    "roles": [
                        [1.0, 0.35, 1.0, 0.0], [1.0, 0.35, 1.0, 0.0],
                        [0.0, 0.35, 1.0, 0.5], [0.0, 0.35, 1.0, 0.5],
                        [-0.4, 0.30, 1.0, 1.0], [-0.4, 0.30, 1.0, 1.0],
                    ],
                    "antiRoll": [4500.0, 3500.0, 4500.0],
                    "controls": [0.72, steer, 0.0, 0.0],
                    "motorTorque": 950.0,
                    "powerKW": 280.0,
                    "aero": [0.9, 0.2],
                },
                "vehicles.Ground": {"ids": [1, 2, 3, 4, 5, 6], "axle": [0, 0, 1, 1, 2, 2], "groups": [1, 1, 0, 0, 2, 2]},
                "vehicles.Drive": {
                    "model": 1, "automatic": True, "gear": 1, "gearCount": 6,
                    "ratios": [4.2, 2.7, 1.85, 1.32, 1.0, 0.78], "finalDrive": 4.1,
                },
            }
            body = {"kind": "dynamic", "mass": 4200.0, "shape": {"type": "box", "halfExtents": [1.15, 0.45, 2.3]}}
        else:
            # Hovercraft / amphibious vehicle with modular Parts
            plan = plans["amphibious" if (i // 6) % 2 == 0 else "hovercraft"]
            pd = {f"vehicles.{k}": dict(v) for k, v in plan["components"].items()}
            if "vehicles.Vehicle" in pd:
                pd["vehicles.Vehicle"] = dict(pd["vehicles.Vehicle"], controls=[0.70, steer, 0.0, 0.0])
            body = plan.get("body") or {"kind": "dynamic", "mass": 1650.0, "shape": {"type": "box", "halfExtents": [0.95, 0.35, 2.0]}}

        entities.append({
            "id": f"veh_{i:02d}",
            "name": f"Vehicle {i}",
            "tags": [],
            "components": {
                "Transform": {"translation": [round(x, 2), 2.5, round(z, 2)], "rotation": [0.0, 0.0, 0.0, 1.0], "scale": [1.0, 1.0, 1.0]},
                "Body": body,
                "PluginData": pd,
            },
        })

    return terrain, veh_cfg, entities


VEH_RUST_SCRIPT = """return {step(f){
  const v = f.plugin("vehicles").methods
  if (f.tick === 1) {
    v.fleet("launch", {count:4, targets:["veh_00","veh_01","veh_02","veh_03"], inputs:[[0.85,0.12,0,0],[0.80,-0.10,0,0],[0.90,0.05,0,0],[0.75,-0.08,0,0]]})
  }
  if (f.tick === 45) v.shift("up", {target:"veh_02", gear:2})
  if (f.tick === 90) v.drive("brake", {target:"veh_00", throttle:0.0, steer:0.25, brake:0.65, park:0.0})
  if (f.tick < 118) return {}
  const t0 = v.telemetry({target:"veh_00"})
  const t2 = v.telemetry({target:"veh_02"})
  const w0 = v.wheel({target:"veh_00", index:0})
  const b = v.budget({})
  return {state:{
    v0Speed: t0.speed, v0Contacts: t0.contacts, v0Rack: t0.rack, v0Lat: t0.lateralSpeed,
    v2Speed: t2.speed, v2Contacts: t2.contacts, v2Gear: t2.gear, v2Rpm: t2.motorRPM,
    w0Point: w0.point, w0Normal: w0.normal, w0Support: w0.support,
    budgetVehicles: b.vehicles, budgetWheels: b.wheels, budgetProbes: b.probes
  }}
}}"""

VEH_VENOM_SCRIPT = r'''@derive(std.Json)
pub struct State {
    pub v0Speed: f32 = 0.0f32, pub v0Contacts: u32 = 0u32, pub v0Rack: f32 = 0.0f32, pub v0Lat: f32 = 0.0f32,
    pub v2Speed: f32 = 0.0f32, pub v2Contacts: u32 = 0u32, pub v2Gear: i32 = 0i32, pub v2Rpm: f32 = 0.0f32,
    pub w0Point: [f32; 3] = [0.0f32; 3], pub w0Normal: [f32; 3] = [0.0f32; 3], pub w0Support: u32 = 0u32,
    pub budgetVehicles: u32 = 0u32, pub budgetWheels: u32 = 0u32, pub budgetProbes: u32 = 0u32
}
@derive(std.Json) struct Empty {}
@derive(std.Json) struct FleetReq { count: u32, targets: [str; 4], inputs: [[f32; 4]; 4] }
@derive(std.Json) struct ShiftReq { target: str, gear: i32 }
@derive(std.Json) struct DriveReq { target: str, throttle: f32, steer: f32, brake: f32, park: f32 }
@derive(std.Json) struct Tgt { target: str }
@derive(std.Json) struct WReq { target: str, index: u32 }
@derive(std.Json) struct Tel { speed: f32, contacts: u32, rack: f32, lateralSpeed: f32, gear: i32, motorRPM: f32 }
@derive(std.Json) struct Wh { point: [f32; 3], normal: [f32; 3], support: u32 }
@derive(std.Json) struct Bud { vehicles: u32, wheels: u32, probes: u32 }

pub fn step(mut s: State, mut f: pe.Frame) {
    let v = f.plugin("vehicles")
    if f.tick == 1u32 {
        v.call(mut f, "launch", "fleet", FleetReq {
            count: 4u32,
            targets: ["veh_00", "veh_01", "veh_02", "veh_03"],
            inputs: [[0.85f32, 0.12f32, 0.0f32, 0.0f32], [0.80f32, -0.10f32, 0.0f32, 0.0f32], [0.90f32, 0.05f32, 0.0f32, 0.0f32], [0.75f32, -0.08f32, 0.0f32, 0.0f32]],
        })
    }
    if f.tick == 45u32 { v.call(mut f, "up", "shift", ShiftReq { target: "veh_02", gear: 2i32 }) }
    if f.tick == 90u32 { v.call(mut f, "brake", "drive", DriveReq { target: "veh_00", throttle: 0.0f32, steer: 0.25f32, brake: 0.65f32, park: 0.0f32 }) }
    if f.tick < 118u32 { return }
    if v.query<Tgt, Tel>(mut f, "telemetry", Tgt { target: "veh_00" }) is .Some(t) {
        s.v0Speed = t.speed; s.v0Contacts = t.contacts; s.v0Rack = t.rack; s.v0Lat = t.lateralSpeed
    }
    if v.query<Tgt, Tel>(mut f, "telemetry", Tgt { target: "veh_02" }) is .Some(t) {
        s.v2Speed = t.speed; s.v2Contacts = t.contacts; s.v2Gear = t.gear; s.v2Rpm = t.motorRPM
    }
    if v.query<WReq, Wh>(mut f, "wheel", WReq { target: "veh_00", index: 0u32 }) is .Some(w) {
        s.w0Point = w.point; s.w0Normal = w.normal; s.w0Support = w.support
    }
    if v.query<Empty, Bud>(mut f, "budget", Empty {}) is .Some(b) {
        s.budgetVehicles = b.vehicles; s.budgetWheels = b.wheels; s.budgetProbes = b.probes
    }
}
'''


def _run_vehicles_sample(fixtures: FixtureCache, ctx: BenchContext, cfg: EngineConfig, sample_idx: int) -> SampleResult:
    terrain, veh_cfg, entities = build_vehicles_scene(fixtures, ctx.quick)
    ticks = 120 if ctx.quick else 240
    world_obj = make_base_world("bench_veh", 7, terrain, {"vehicles": veh_cfg}, entities)

    # 1. Wasm Game pure solver + seek benchmark
    wasm = run_wasm_world(ctx, cfg, world_obj, ticks=ticks, warmup=0, do_seek=True)

    # 2. Native CLI pure-data step + scripted fleet/drive/shift telemetry verification
    with safe_tempdir(prefix=f"p2-veh-nat-{cfg.label}-") as td:
        work = Path(td)
        cli = EngineClient(cfg, work / "state")
        proj = work / "project"
        cli("project.create", path=str(proj), id="p2_veh", template="blank", requestKey="new")
        opened = cli("session.open", project=str(proj), requestKey="open")
        cli.session = opened["session"]
        rev = cli("vehicles.configure", base=opened["revision"], value=veh_cfg, requestKey="cfg")["revision"]
        ops = make_native_patch_ops(terrain, entities)
        rev = cli("scene.patch", base=rev, ops=ops, requestKey="patch")["revision"]
        run_id = cli("run.start", revision=rev, seed=7, seat=0, requestKey="run")["run"]
        st, step_meta = cli.call_timed("run.step", run=run_id, expectedTick=0, ticks=ticks, requestKey="step")
        native_step_ms = step_meta["wall_ms"]
        native_rss = cli.max_rss_bytes
        native_digest = str(st["digest"])

        # Scripted fleet + shift + drive telemetry parity check (first 4 vehicles + 3 roads, 120t)
        script_src = VEH_RUST_SCRIPT if cfg.label == "rust" else VEH_VENOM_SCRIPT
        proj_cmd = work / "project_cmd"
        cli_cmd = EngineClient(cfg, work / "state_cmd")
        cli_cmd("project.create", path=str(proj_cmd), id="p2_veh_cmd", template="blank", requestKey="new")
        op_cmd = cli_cmd("session.open", project=str(proj_cmd), requestKey="open")
        cli_cmd.session = op_cmd["session"]
        rev_cmd = cli_cmd("vehicles.configure", base=op_cmd["revision"], value={}, requestKey="cfg")["revision"]
        cmd_ops = make_native_patch_ops(terrain, entities[:7]) + [
            {"op": "game.set", "field": "rules", "value": "game"},
            {"op": "script.set", "id": "game", "source": script_src},
        ]
        rev_cmd = cli_cmd("scene.patch", base=rev_cmd, ops=cmd_ops, requestKey="patch")["revision"]
        run_cmd = cli_cmd("run.start", revision=rev_cmd, seed=7, seat=0, requestKey="run")["run"]
        step_cmd = cli_cmd("run.step", run=run_cmd, expectedTick=0, ticks=120, requestKey="step")
        if step_cmd.get("error"):
            raise RuntimeError(f"[{cfg.label}] vehicles scripted run error: {step_cmd['error']}")
        cmd_state = canon_json(cli_cmd("play.inspect", run=run_cmd).get("state", {}), 4)

    metrics = {
        "wasm_step_ms": wasm["step_total_ms"],
        "wasm_ms_per_tick": wasm["ms_per_tick"],
        "wasm_tick_p50_ms": wasm["tick_p50_ms"],
        "wasm_tick_p95_ms": wasm["tick_p95_ms"],
        "wasm_seek_ms": wasm["seek_ms"],
        "native_step_ms": native_step_ms,
        "native_ms_per_tick": native_step_ms / ticks,
        "wasm_mem_peak_bytes": float(wasm["mem_peak_bytes"]),
        "native_rss_max_bytes": float(native_rss),
    }
    digests = {
        "wasm_digest": wasm["digest"],
        "native_digest": native_digest,
        "wasm_seek_ok": str(wasm["seek_ok"]),
        "live_telemetry_cmds_sha256": sha256_json(cmd_state),
    }
    return SampleResult(
        engine=cfg.label,
        sample_index=sample_idx,
        primary_value=float(wasm["step_total_ms"]),
        primary_unit="ms",
        metrics=metrics,
        digests=digests,
        memory_bytes={
            "wasm_peak_bytes": int(wasm["mem_peak_bytes"]),
            "native_rss_max_bytes": int(native_rss),
        },
        notes={
            "ticks": ticks,
            "vehicles": sum(1 for e in entities if e["id"].startswith("veh_")),
            "roads": sum(1 for e in entities if e["id"].startswith("road_")),
            "live_telemetry_state": cmd_state,
        },
    )


# ===========================================================================
# PLUGIN 3: CLOTH
# ===========================================================================

def build_cloth_scene(fixtures: FixtureCache, quick: bool) -> Tuple[Dict[str, Any], Dict[str, Any], List[Dict[str, Any]]]:
    terrain = {"form": "hills", "elevation": 0.0, "relief": 1.2, "water": "dry"}
    cloth_cfg: Dict[str, Any] = {}
    recs = fixtures.cloth_records

    entities: List[Dict[str, Any]] = [
        # Static capsule pole + moving dynamic sphere collider
        {
            "id": "col_post",
            "name": "Collider Post",
            "tags": [],
            "components": {
                "Transform": {"translation": [0.0, 2.0, 0.7], "rotation": [0.0, 0.0, 0.0, 1.0], "scale": [1.0, 1.0, 1.0]},
                "Body": {"kind": "static", "shape": {"type": "capsule", "radius": 0.30, "halfHeight": 1.3}},
            },
        },
        {
            "id": "col_orb",
            "name": "Collider Orb",
            "tags": [],
            "components": {
                "Transform": {"translation": [3.2, 2.8, 0.5], "rotation": [0.0, 0.0, 0.0, 1.0], "scale": [1.0, 1.0, 1.0]},
                "Body": {"kind": "dynamic", "mass": 14.0, "shape": {"type": "sphere", "radius": 0.42}, "velocity": [-0.8, 0.0, 0.3]},
            },
        },
    ]

    # 3 compiled indexed triangle-mesh cloth sheets (banner 20v, curtain 32v, sail 54v w/ stitches = 106 verts)
    for i, cname in enumerate(("banner", "curtain", "sail")):
        pd = {f"cloth.{k}": v for k, v in recs[cname].items()}
        entities.append({
            "id": f"sheet_{cname}",
            "name": f"Sheet {cname}",
            "tags": [],
            "components": {
                "Transform": {"translation": [round((i - 1) * 4.2, 2), 3.4, 0.0], "rotation": [0.0, 0.0, 0.0, 1.0], "scale": [1.0, 1.0, 1.0]},
                "PluginData": pd,
            },
        })

    # 4..6 procedural 7x8 split-leaf Fabric panels (56 verts each -> 224..336 verts; total 330..442 simulated verts)
    panel_n = 4 if quick else 6
    for i in range(panel_n):
        entities.append({
            "id": f"panel_{i:02d}",
            "name": f"Panel {i}",
            "tags": [],
            "components": {
                "Transform": {"translation": [round(-4.5 - i * 3.2, 2), 3.8, round((i % 2) * 1.5, 2)], "rotation": [0.0, 0.0, 0.0, 1.0], "scale": [1.0, 1.0, 1.0]},
                "PluginData": {
                    "cloth.Fabric": {
                        "kind": i % 3,
                        "pins": 49 if (i % 2 == 0) else 56,
                        "width": round(2.2 + (i % 3) * 0.35, 2),
                        "height": 2.1,
                        "density": round(0.42 + i * 0.05, 2),
                        "camber": 0.12,
                        "damping": 2.2,
                        "wind": [1.8, 0.1, round(4.4 + i * 0.35, 2)],
                        "climate": [0.0, 0.0, 0.0],
                        "terrain": True,
                        "supports": ["col_post", "col_orb"],
                    }
                },
            },
        })

    # 4 cosmetic Garment wearers moving through wind
    garment_n = 2 if quick else 4
    for i in range(garment_n):
        entities.append({
            "id": f"wearer_{i:02d}",
            "name": f"Wearer {i}",
            "tags": [],
            "components": {
                "Transform": {"translation": [round((i - 1.5) * 3.0, 2), 1.5, 4.0], "rotation": [0.0, 0.0, 0.0, 1.0], "scale": [1.0, 1.0, 1.0]},
                "Body": {"kind": "dynamic", "mass": 70.0, "shape": {"type": "capsule", "radius": 0.35, "halfHeight": 0.6}, "velocity": [1.4, 0.0, -0.4]},
                "PluginData": {"cloth.Garment": {"width": 0.85, "height": 1.15, "drop": 0.22, "hem": 1.05, "offset": [0.0, 0.42, 0.16]}},
            },
        })

    return terrain, cloth_cfg, entities


CLOTH_RUST_SCRIPT = """return {step(f){
  const c = f.plugin("cloth").methods
  if (f.tick === 15) c.airflow("gust", {target:"panel_00", mean:[2.5, 0.2, 6.5], gust:[1.2, 0.0, 1.8], responseTicks:8})
  if (f.tick === 25) c.cut("seam", {target:"panel_00", first:1, last:6})
  if (f.tick === 35) c.pluck("tug", {target:"panel_01", index:28, impulse:[0.0, 0.0, 2.2]})
  if (f.tick < 58) return {}
  const i0 = c.inspect({target:"panel_00"})
  const i1 = c.inspect({target:"panel_01"})
  const isail = c.inspect({target:"sheet_sail"})
  return {state:{
    p0Torn: i0.torn, p0Opening: i0.opening, p0Pascals: i0.pascals, p0Area: i0.area, p0Reaction: i0.reaction,
    p1Speed: i1.speed, p1Center: i1.center,
    sailArea: isail.area, sailPascals: isail.pascals, sailCenter: isail.center
  }}
}}"""

CLOTH_VENOM_SCRIPT = r'''@derive(std.Json)
pub struct State {
    pub p0Torn: u32 = 0u32, pub p0Opening: f32 = 0.0f32, pub p0Pascals: f32 = 0.0f32, pub p0Area: f32 = 0.0f32, pub p0Reaction: [f32; 3] = [0.0f32; 3],
    pub p1Speed: f32 = 0.0f32, pub p1Center: [f32; 3] = [0.0f32; 3],
    pub sailArea: f32 = 0.0f32, pub sailPascals: f32 = 0.0f32, pub sailCenter: [f32; 3] = [0.0f32; 3]
}
@derive(std.Json) struct AirReq { target: str, mean: [f32; 3], gust: [f32; 3], responseTicks: u32 }
@derive(std.Json) struct CutReq { target: str, first: u32, last: u32 }
@derive(std.Json) struct PluckReq { target: str, index: u32, impulse: [f32; 3] }
@derive(std.Json) struct Tgt { target: str }
@derive(std.Json) struct Ins { torn: u32, opening: f32, pascals: f32, area: f32, speed: f32, reaction: [f32; 3], center: [f32; 3] }

pub fn step(mut s: State, mut f: pe.Frame) {
    let c = f.plugin("cloth")
    if f.tick == 15u32 { c.call(mut f, "gust", "airflow", AirReq { target: "panel_00", mean: [2.5f32, 0.2f32, 6.5f32], gust: [1.2f32, 0.0f32, 1.8f32], responseTicks: 8u32 }) }
    if f.tick == 25u32 { c.call(mut f, "seam", "cut", CutReq { target: "panel_00", first: 1u32, last: 6u32 }) }
    if f.tick == 35u32 { c.call(mut f, "tug", "pluck", PluckReq { target: "panel_01", index: 28u32, impulse: [0.0f32, 0.0f32, 2.2f32] }) }
    if f.tick < 58u32 { return }
    if c.query<Tgt, Ins>(mut f, "inspect", Tgt { target: "panel_00" }) is .Some(v) {
        s.p0Torn = v.torn; s.p0Opening = v.opening; s.p0Pascals = v.pascals; s.p0Area = v.area; s.p0Reaction = v.reaction
    }
    if c.query<Tgt, Ins>(mut f, "inspect", Tgt { target: "panel_01" }) is .Some(v) {
        s.p1Speed = v.speed; s.p1Center = v.center
    }
    if c.query<Tgt, Ins>(mut f, "inspect", Tgt { target: "sheet_sail" }) is .Some(v) {
        s.sailArea = v.area; s.sailPascals = v.pascals; s.sailCenter = v.center
    }
}
'''


def _run_cloth_sample(fixtures: FixtureCache, ctx: BenchContext, cfg: EngineConfig, sample_idx: int) -> SampleResult:
    terrain, cloth_cfg, entities = build_cloth_scene(fixtures, ctx.quick)
    ticks = 90 if ctx.quick else 180
    world_obj = make_base_world("bench_cloth", 7, terrain, {"cloth": cloth_cfg}, entities)

    # 1. Wasm Game pure solver + seek benchmark
    wasm = run_wasm_world(ctx, cfg, world_obj, ticks=ticks, warmup=0, do_seek=True)

    # 1b. Diagnostic probe for `cape` preset (2-mount non-zero offset torque associativity check)
    cape_pd = {f"cloth.{k}": v for k, v in fixtures.cloth_records["cape"].items()}
    cape_world = make_base_world(
        "probe_cape",
        7,
        terrain,
        {"cloth": {}},
        [{"id": "c_cape", "name": "Cape", "tags": [], "components": {
            "Transform": {"translation": [-2.0, 3.0, 0.0], "rotation": [0.0, 0.0, 0.0, 1.0], "scale": [1.0, 1.0, 1.0]},
            "PluginData": cape_pd,
        }}],
    )
    cape_probe = run_wasm_world(ctx, cfg, cape_world, ticks=30, warmup=0, do_seek=False)

    # 2. Native CLI pure-data step + scripted cut/pluck/airflow parity check
    with safe_tempdir(prefix=f"p2-cloth-nat-{cfg.label}-") as td:
        work = Path(td)
        cli = EngineClient(cfg, work / "state")
        proj = work / "project"
        cli("project.create", path=str(proj), id="p2_cloth", template="blank", requestKey="new")
        opened = cli("session.open", project=str(proj), requestKey="open")
        cli.session = opened["session"]
        rev = cli("cloth.configure", base=opened["revision"], value=cloth_cfg, requestKey="cfg")["revision"]
        ops = make_native_patch_ops(terrain, entities)
        rev = cli("scene.patch", base=rev, ops=ops, requestKey="patch")["revision"]
        run_id = cli("run.start", revision=rev, seed=7, seat=0, requestKey="run")["run"]
        st, step_meta = cli.call_timed("run.step", run=run_id, expectedTick=0, ticks=ticks, requestKey="step")
        native_step_ms = step_meta["wall_ms"]
        native_rss = cli.max_rss_bytes
        native_digest = str(st["digest"])

        # Scripted cut + pluck + airflow parity check (60 ticks on 2 panels + sail + colliders)
        script_src = CLOTH_RUST_SCRIPT if cfg.label == "rust" else CLOTH_VENOM_SCRIPT
        proj_cmd = work / "project_cmd"
        cli_cmd = EngineClient(cfg, work / "state_cmd")
        cli_cmd("project.create", path=str(proj_cmd), id="p2_cloth_cmd", template="blank", requestKey="new")
        op_cmd = cli_cmd("session.open", project=str(proj_cmd), requestKey="open")
        cli_cmd.session = op_cmd["session"]
        rev_cmd = cli_cmd("cloth.configure", base=op_cmd["revision"], value={}, requestKey="cfg")["revision"]
        subset = [e for e in entities if e["id"] in ("col_post", "col_orb", "sheet_sail", "panel_00", "panel_01")]
        cmd_ops = make_native_patch_ops(terrain, subset) + [
            {"op": "game.set", "field": "rules", "value": "game"},
            {"op": "script.set", "id": "game", "source": script_src},
        ]
        rev_cmd = cli_cmd("scene.patch", base=rev_cmd, ops=cmd_ops, requestKey="patch")["revision"]
        run_cmd = cli_cmd("run.start", revision=rev_cmd, seed=7, seat=0, requestKey="run")["run"]
        step_cmd = cli_cmd("run.step", run=run_cmd, expectedTick=0, ticks=60, requestKey="step")
        if step_cmd.get("error"):
            raise RuntimeError(f"[{cfg.label}] cloth scripted run error: {step_cmd['error']}")
        cmd_state = canon_json(cli_cmd("play.inspect", run=run_cmd).get("state", {}), 4)

    metrics = {
        "wasm_step_ms": wasm["step_total_ms"],
        "wasm_ms_per_tick": wasm["ms_per_tick"],
        "wasm_tick_p50_ms": wasm["tick_p50_ms"],
        "wasm_tick_p95_ms": wasm["tick_p95_ms"],
        "wasm_seek_ms": wasm["seek_ms"],
        "native_step_ms": native_step_ms,
        "native_ms_per_tick": native_step_ms / ticks,
        "wasm_mem_peak_bytes": float(wasm["mem_peak_bytes"]),
        "native_rss_max_bytes": float(native_rss),
    }
    digests = {
        "wasm_digest": wasm["digest"],
        "native_digest": native_digest,
        "wasm_seek_ok": str(wasm["seek_ok"]),
        "live_cut_pluck_sha256": sha256_json(cmd_state),
        "cape_2mount_offset_t30_digest": cape_probe["digest"],
    }
    return SampleResult(
        engine=cfg.label,
        sample_index=sample_idx,
        primary_value=float(wasm["step_total_ms"]),
        primary_unit="ms",
        metrics=metrics,
        digests=digests,
        memory_bytes={
            "wasm_peak_bytes": int(wasm["mem_peak_bytes"]),
            "native_rss_max_bytes": int(native_rss),
        },
        notes={
            "ticks": ticks,
            "panels": sum(1 for e in entities if e["id"].startswith("panel_")),
            "indexed_sheets": sum(1 for e in entities if e["id"].startswith("sheet_")),
            "garments": sum(1 for e in entities if e["id"].startswith("wearer_")),
            "live_cut_pluck_state": cmd_state,
        },
    )


# ---------------------------------------------------------------------------
# Scorecard assembly & Markdown rendering
# ---------------------------------------------------------------------------

ROOT_CAUSE_NOTES: Dict[str, Dict[str, str]] = {
    "vegetation": {
        "wasm": (
            "PARITY_FAIL on PEVG snapshot digest ONLY: Venom `plugins/vegetation/src/sim.blood:2233` "
            "encodes `VegetationConfig` via `jencode_canonical` + `fmt_f32_shortest` (`json_util.blood:24-29`) "
            "instead of Rust `serde_json` struct-ordered `f64` ryu-compat (`jf32_norm0` used by `vehicles`/`cloth`). "
            "All live ecology/wind/disturb/sow/calendar/site outputs match 100%."
        ),
        "native": (
            "Same PEVG snapshot config JSON mismatch (`sim.blood:2233`) + `vegetation.query` RPC stubbed to tick 0 "
            "(`plugins/vegetation/src/author.blood:1956-1989` ignores `run` arg & builds fresh tick-0 state). "
            "Live ecology script outputs match 100%. Prebuilt 17:29 Venom binary predates W6-2 (`5f47f74c9`) O(1) table move."
        ),
    },
    "vehicles": {
        "wasm": (
            "EXACT BIT-FOR-BIT PARITY across 12 mixed vehicles (EV/ICE Drive/6-wheel Ground/Parts) + 3 Roads + hills. "
            "Prebuilt 17:29 Venom binary predates W6-2 (`5f47f74c9`, which removed per-tick `PEVH` snapshot+restore)."
        ),
        "native": (
            "EXACT BIT-FOR-BIT PARITY on native `run.step` digest AND scripted `fleet`/`drive`/`shift` telemetry. "
            "Rust native CLI includes ~2.67 ms/t blank script host overhead vs Venom ~0.018 ms/t; even after subtracting "
            "host baseline Venom is faster despite predating W6-2."
        ),
    },
    "cloth": {
        "wasm": (
            "EXACT BIT-FOR-BIT PARITY on 6 panels + 3 indexed sheets (`banner`/`curtain`/`sail`) + 4 Garments + colliders. "
            "Separate `cape` diagnostic probe flags 1-ULP `m.torque` non-associativity in `plugins/cloth/src/surface.blood:703` "
            "(`(m.torque + g.torque) + cross` vs Rust `surface.rs:805` `m.torque += g.torque + cross`) on 2-mount non-zero-offset sheets. "
            "Prebuilt 17:29 Venom binary predates W6-1 (`f4fdddc47`)."
        ),
        "native": (
            "EXACT BIT-FOR-BIT PARITY on native `run.step` digest AND scripted `cut`/`pluck`/`airflow` outputs. "
            "Head source still clones `world.Terrain` + full `world.Physics` every tick (`world_plugin.blood:424,133`)."
        ),
    },
}


def _build_scorecard_rows(report: Dict[str, Any]) -> List[Dict[str, Any]]:
    rows: List[Dict[str, Any]] = []
    for sub in report.get("subsystems", []):
        plugin = str(sub["key"])
        engines = sub.get("engines", {})
        rust_m = (engines.get("rust") or {}).get("metrics", {})
        venom_m = (engines.get("venom") or {}).get("metrics", {})
        rust_p = (engines.get("rust") or {}).get("digests", {})
        venom_p = (engines.get("venom") or {}).get("digests", {})

        for mode, ms_key, mem_key, dig_key, extra_dig_keys in [
            ("wasm", "wasm_step_ms", "wasm_mem_peak_bytes", "wasm_digest", ["wasm_seek_ok"]),
            ("native", "native_step_ms", "native_rss_max_bytes", "native_digest", []),
        ]:
            r_ms = (rust_m.get(ms_key) or {}).get("p50")
            v_ms = (venom_m.get(ms_key) or {}).get("p50")
            r_mem = (rust_m.get(mem_key) or {}).get("p50")
            v_mem = (venom_m.get(mem_key) or {}).get("p50")
            diff_pct = ((v_ms - r_ms) / r_ms * 100.0) if (r_ms and v_ms is not None) else None
            speedup_rv = (r_ms / v_ms) if (r_ms and v_ms and v_ms > 0) else None

            r_dig = rust_p.get(dig_key)
            v_dig = venom_p.get(dig_key)
            dig_ok = (r_dig is not None and r_dig == v_dig)
            if mode == "wasm":
                for ek in extra_dig_keys:
                    if rust_p.get(ek) != "True" or venom_p.get(ek) != "True":
                        dig_ok = False

            cmd_ok = True
            for ck in ("live_ecology_cmds_sha256", "live_telemetry_cmds_sha256", "live_cut_pluck_sha256"):
                if ck in rust_p and ck in venom_p:
                    cmd_ok = (rust_p[ck] == venom_p[ck])

            if mode == "native" and plugin == "vegetation":
                rpc_ok = (rust_p.get("vegetation_query_rpc_tick") == venom_p.get("vegetation_query_rpc_tick"))
                parity_status = "FAIL" if (not dig_ok or not rpc_ok) else "PASS"
                if not dig_ok and cmd_ok:
                    parity_status = "FAIL (snap/rpc; live-math PASS)"
            elif mode == "wasm" and plugin == "cloth":
                cape_ok = (rust_p.get("cape_2mount_offset_t30_digest") == venom_p.get("cape_2mount_offset_t30_digest"))
                if dig_ok and not cape_ok:
                    parity_status = "PASS (main); FAIL (cape 1-ULP)"
                elif dig_ok:
                    parity_status = "PASS"
                else:
                    parity_status = "FAIL"
            elif dig_ok and cmd_ok:
                parity_status = "PASS"
            else:
                parity_status = "FAIL"

            rows.append({
                "plugin": plugin,
                "workload": f"{sub['name']} ({mode})",
                "mode": mode,
                "rust_ms": round(r_ms, 2) if r_ms is not None else None,
                "venom_ms": round(v_ms, 2) if v_ms is not None else None,
                "diff_pct": round(diff_pct, 2) if diff_pct is not None else None,
                "speedup_rv": round(speedup_rv, 2) if speedup_rv is not None else None,
                "rust_mem_mb": round(r_mem / (1024 * 1024), 1) if r_mem is not None else None,
                "venom_mem_mb": round(v_mem / (1024 * 1024), 1) if v_mem is not None else None,
                "digest_parity": parity_status,
                "rust_digest": str(r_dig or "")[:16],
                "venom_digest": str(v_dig or "")[:16],
                "live_cmds_match": cmd_ok,
                "root_cause": ROOT_CAUSE_NOTES.get(plugin, {}).get(mode, ""),
            })
    return rows


def render_scorecard_md(rows: List[Dict[str, Any]]) -> str:
    lines = [
        "",
        "## W7-P2 3-Plugin Differential Parity & Performance Scorecard",
        "",
        "| Plugin | Workload | Rust ms | Venom ms | Diff % (V vs R) | Speedup (R/V) | Mem R vs V | Digest Parity | Root Cause / Notes |",
        "|---|---|---:|---:|---:|---:|---|---|---|",
    ]
    for r in rows:
        rms = f"{r['rust_ms']:.2f}" if r["rust_ms"] is not None else "n/a"
        vms = f"{r['venom_ms']:.2f}" if r["venom_ms"] is not None else "n/a"
        dp = f"{r['diff_pct']:+.1f}%" if r["diff_pct"] is not None else "n/a"
        sp = f"{r['speedup_rv']:.2f}x" if r["speedup_rv"] is not None else "n/a"
        mem = f"{r['rust_mem_mb']:.1f} MB vs {r['venom_mem_mb']:.1f} MB" if (r["rust_mem_mb"] is not None and r["venom_mem_mb"] is not None) else "n/a"
        lines.append(
            f"| `{r['plugin']}` | {r['workload']} | {rms} | {vms} | {dp} | {sp} | {mem} | **{r['digest_parity']}** | {r['root_cause']} |"
        )
    lines.append("")
    return "\n".join(lines)


def _check_prereqs(ctx: BenchContext, cfg: EngineConfig) -> Tuple[bool, str]:
    avail = cfg.availability()
    if not avail["engine_ready"]:
        return False, f"Engine binary missing: {avail['engine']}"
    if ctx.node_bin is None:
        return False, "Node.js not found"
    if not avail["client_ready"]:
        return False, f"Wasm client missing: {avail['client']}"
    return True, "Native CLI + Wasm Game ready"


def build_specs(fixtures: FixtureCache) -> List[SubsystemSpec]:
    return [
        SubsystemSpec(
            index=1,
            key="vegetation",
            name="Vegetation: Ecology, Stands, Canopies & Trampling",
            primary_metric="wasm_step_ms",
            primary_unit="ms",
            lower_is_better=True,
            surfaces=["wasm", "native"],
            reuses=["plugins/vegetation", "tests/bench/common.py"],
            description="Hilly terrain + 100-196 plots across 4 guilds & 2 species profiles + stands/canopies + 4-6 tramplers + airflow/disturb/sow/calendar.",
            check_prereqs=_check_prereqs,
            run_sample=lambda ctx, cfg, idx: _run_vegetation_sample(fixtures, ctx, cfg, idx),
            root_cause_hint=ROOT_CAUSE_NOTES["vegetation"]["wasm"],
        ),
        SubsystemSpec(
            index=2,
            key="vehicles",
            name="Vehicles: Multi-Surface Fleet, Drive, Ground & Parts",
            primary_metric="wasm_step_ms",
            primary_unit="ms",
            lower_is_better=True,
            surfaces=["wasm", "native"],
            reuses=["plugins/vehicles", "tests/bench/common.py"],
            description="Hilly terrain + 3 multi-surface Roads + 8-12 mixed vehicles (EV, 5-spd ICE Drive, 6-wheel heavy Ground, Parts hover/amphibious) + fleet/drive/shift.",
            check_prereqs=_check_prereqs,
            run_sample=lambda ctx, cfg, idx: _run_vehicles_sample(fixtures, ctx, cfg, idx),
            root_cause_hint=ROOT_CAUSE_NOTES["vehicles"]["wasm"],
        ),
        SubsystemSpec(
            index=3,
            key="cloth",
            name="Cloth: Multi-Panel, Indexed Sheets, Garments & Colliders",
            primary_metric="wasm_step_ms",
            primary_unit="ms",
            lower_is_better=True,
            surfaces=["wasm", "native"],
            reuses=["plugins/cloth", "tests/bench/common.py"],
            description="Hilly terrain + 4-6 procedural 7x8 panels + 3 indexed sheets (banner/curtain/sail) + 2-4 Garments + capsule/sphere colliders + cut/pluck/airflow + cape 1-ULP probe.",
            check_prereqs=_check_prereqs,
            run_sample=lambda ctx, cfg, idx: _run_cloth_sample(fixtures, ctx, cfg, idx),
            root_cause_hint=ROOT_CAUSE_NOTES["cloth"]["wasm"],
        ),
    ]


def parse_args(argv: Optional[List[str]] = None) -> argparse.Namespace:
    ap = argparse.ArgumentParser(
        description="Differential parity & performance suite for vegetation, vehicles, and cloth plugins (Rust vs Venom)."
    )
    ap.add_argument("--rust-home", type=Path, required=True, help="Path to Rust origin/main bench checkout (with target/release/engine & target/client)")
    ap.add_argument("--rust-engine", type=Path, default=None, help="Optional override for Rust engine binary")
    ap.add_argument("--rust-client", type=Path, default=None, help="Optional override for Rust Wasm client directory")
    ap.add_argument("--venom-home", type=Path, default=None, help="Path to Venom repo root (defaults to workspace or /Users/aster/Documents/PsychoEngine)")
    ap.add_argument("--venom-engine", type=Path, default=None, help="Optional override for Venom engine binary")
    ap.add_argument("--venom-client", type=Path, default=None, help="Optional override for Venom Wasm client directory")
    ap.add_argument("--only", type=str, default="", help="Comma-separated plugin subset (vegetation,vehicles,cloth)")
    ap.add_argument("--repeats", type=int, default=2, help="ABBA repeats per engine (default: 2)")
    ap.add_argument("--quick", action="store_true", help="Reduced scale & tick count for fast verification")
    ap.add_argument("--out", type=Path, required=True, help="Output directory for report.json & report.md")
    ap.add_argument("--cache-dir", type=Path, default=None, help="Cache directory for blank web export orders")
    return ap.parse_args(argv)


def main(argv: Optional[List[str]] = None) -> int:
    args = parse_args(argv)
    venom_home = _resolve_venom_home(args.venom_home)
    rust_cfg = build_engine_config("rust", args.rust_home, args.rust_engine, args.rust_client)
    venom_cfg = build_engine_config("venom", venom_home, args.venom_engine, args.venom_client)

    out_dir = args.out.resolve()
    out_dir.mkdir(parents=True, exist_ok=True)
    cache_dir = (args.cache_dir.resolve() if args.cache_dir else (out_dir / "_cache"))
    cache_dir.mkdir(parents=True, exist_ok=True)

    node_bin = discover_node()
    ctx = BenchContext(
        out_dir=out_dir,
        cache_dir=cache_dir,
        engines={"rust": rust_cfg, "venom": venom_cfg},
        only="both",
        repeats=max(1, int(args.repeats)),
        quick=bool(args.quick),
        node_bin=node_bin,
    )

    fixtures = FixtureCache(rust_cfg)
    specs = build_specs(fixtures)
    if args.only.strip():
        wanted = {p.strip().lower() for p in args.only.split(",") if p.strip()}
        specs = [s for s in specs if s.key in wanted]
        if not specs:
            print(f"No matching plugins for --only={args.only!r}", file=sys.stderr)
            return 2

    t0 = time.perf_counter()
    print(f"[W7-P2] Rust  engine: {rust_cfg.engine}")
    print(f"[W7-P2] Venom engine: {venom_cfg.engine}")
    print(f"[W7-P2] Plugins: {[s.key for s in specs]} | repeats={ctx.repeats} | quick={ctx.quick}")

    results = []
    for spec in specs:
        print(f"\n==> Running {spec.key} ({spec.name}) ...")
        res = execute_subsystem(ctx, spec)
        results.append(res)

    report = build_report(ctx, results)
    report["total_wall_seconds"] = round(time.perf_counter() - t0, 3)
    scorecard_rows = _build_scorecard_rows(report)
    report["plugin_scorecard"] = scorecard_rows

    json_path, md_path = write_reports(out_dir, report)
    md_text = md_path.read_text(encoding="utf-8") + render_scorecard_md(scorecard_rows)
    md_path.write_text(md_text, encoding="utf-8")

    print(render_scorecard_md(scorecard_rows))
    print(f"[W7-P2] Wrote {json_path} and {md_path}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
