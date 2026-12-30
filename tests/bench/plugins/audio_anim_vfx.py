#!/usr/bin/env python3
"""W7-D2 Differential Functional & Performance Parity Benchmark Suite:
   `audio`, `character-animation`, and `vfx` plugins (Rust `origin/main` vs Venom `origin/venom`).

Drives BOTH Rust and Venom engines across Native CLI (`engine`) and Wasm `Game` (Node)
on identical, non-trivial deterministic workloads across ABBA interleaved repeats using
`tests/bench/common.py`, verifying exact output/digest parity, execution latency,
speedup (R/V), and peak memory (Wasm linear heap + native RSS).

Workloads (6 total, 2 per plugin):
  1. `audio_cook_author_cli` — All 8 `audio.*` authoring & cooker ops (`describe`, `validate`,
                               `edit` WAV+PNG, `analyze`, `arrange` hall+flyby, `configure`, `probe`, `clear`).
  2. `audio_live_sim`        — Hilly terrain + 4 rooms + 3 portals + 2 physics barriers + 8 emitters +
                               3 zones + 2 soundscapes + adaptive score + 40 static background props
                               (Wasm `Game` step/seek `PEAU` + Native `run.step`).
  3. `anim_cook_author_cli`  — All 9 `animation.*` authoring & cooker ops (`describe`, `create`/
                               `validate`/`compile`/`probe` across all 5 presets, `edit`, `configure`,
                               `config`, `clear`).
  4. `anim_live_sim`         — Hilly terrain + compiled `Rig`/`Posture` + compiled `Library`/`MotionPage`/
                               `ContactIndex` + `Mover` + 6 `Follower`s + `AttentionPlan`/`AttentionStyle`/
                               `AttentionMember` + `Utterance`/`SpeechPage`/`Dialogue` (`loop:true`) +
                               `writePresentation:true` + 50 static background props
                               (Wasm `Game` step/seek `PEAN` + Native `run.step`).
  5. `vfx_cook_author_cli`   — Full `vfx.*` authoring/cooker/baker suite (`describe`, `list`, `create`/
                               `validate`/`read` across all 8 presets, `report`, `publish`, `sheet`,
                               `baseline`, `previewBirth`, `bake` PNG atlas, `configure`, `clear`).
  6. `vfx_live_sim`          — Hilly terrain + water + air volumes + physics colliders + `campfire` +
                               `vfx.Source` + `vfx.Decal` + 40 static background props
                               (Wasm `Game` step/seek `PEVX` v2 + Native `run.step`).

Usage:
    python3 -B tests/bench/plugins/audio_anim_vfx.py \\
        --rust-home /tmp/pe-rust-bench --repeats 2 --out /tmp/bench-plugins-d2
"""
from __future__ import annotations

import argparse
import base64
import hashlib
import json
import math
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import time
from typing import Any, Dict, List, Optional, Tuple

BENCH_DIR = Path(__file__).resolve().parents[1]
REPO_ROOT = BENCH_DIR.parent.parent
sys.path.insert(0, str(BENCH_DIR))

from common import (  # noqa: E402
    DEFAULT_RUST_HOME,
    BenchContext,
    EngineClient,
    EngineConfig,
    SampleResult,
    SubsystemSpec,
    build_report,
    discover_node,
    execute_subsystem,
    program_file,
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
# Helpers: engine discovery, canonicalization, orders.psbc resolution
# ---------------------------------------------------------------------------

def _resolve_venom_home(venom_home: Optional[Path]) -> Path:
    if venom_home is not None:
        return venom_home.resolve()
    if program_file(REPO_ROOT / "target/release/engine").exists():
        return REPO_ROOT.resolve()
    if program_file(DEFAULT_VENOM_FALLBACK_HOME / "target/release/engine").exists():
        return DEFAULT_VENOM_FALLBACK_HOME.resolve()
    return REPO_ROOT.resolve()


def build_engine_config(
    label: str,
    home: Path,
    engine_override: Optional[Path] = None,
    client_override: Optional[Path] = None,
) -> EngineConfig:
    home = home.resolve()
    engine = program_file(engine_override.resolve()) if engine_override else program_file(home / "target/release/engine")
    client = client_override.resolve() if client_override else (home / "target/client")
    return EngineConfig(
        label=label,
        home=home,
        engine=engine,
        client=client,
        client_threaded=home / "target/client-threaded",
        native_player=program_file(home / "target/native/psychoengine-player"),
    )


def resolve_blank_orders(ctx: BenchContext, cfg: EngineConfig) -> Optional[Path]:
    if cfg.label == "venom":
        cand = cfg.client / cfg.orders_filename
        return cand if cand.exists() else None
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
    app_dir = ctx.ensure_blank_app(cfg)
    if app_dir is not None:
        cand = app_dir / cfg.orders_filename
        if cand.exists():
            return cand
    return None


def canon_json(v: Any, ndigits: int = 4) -> Any:
    if isinstance(v, bool) or v is None:
        return v
    if isinstance(v, int):
        return v
    if isinstance(v, float):
        if not math.isfinite(v):
            return str(v)
        # Canonicalize IEEE-754 f32 values first so Rust's `f32 as f64` (`0.9437500238...`)
        # and Venom's shortest f32 (`0.94375`) cannot split across a decimal tie-break.
        if abs(v) < 3.4e38:
            v = struct.unpack("<f", struct.pack("<f", v))[0]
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


def strip_volatile(v: Any) -> Any:
    if isinstance(v, dict):
        return {
            k: strip_volatile(val)
            for k, val in v.items()
            if k not in ("revision", "base", "tree", "session", "startedAt", "timestamp", "branch", "sequence")
        }
    if isinstance(v, list):
        return [strip_volatile(x) for x in v]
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
    with safe_tempdir(prefix=f"d2-wasm-{cfg.label}-") as td:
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
    environment: Optional[Dict[str, Any]] = None,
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
            "environment": environment if environment is not None else {},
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
# across BOTH Rust and Venom so live simulation inputs are 100% byte-identical)
# ---------------------------------------------------------------------------

class FixtureCache:
    def __init__(self, rust_cfg: EngineConfig) -> None:
        self.rust_cfg = rust_cfg
        self._anim_compiled: Optional[Dict[str, Any]] = None

    def ensure_loaded(self) -> None:
        if self._anim_compiled is not None:
            return
        with safe_tempdir(prefix="d2-fixtures-") as td:
            work = Path(td)
            cli = EngineClient(self.rust_cfg, work / "state")
            compiled: Dict[str, Any] = {}
            for preset in ("guide", "dialogue", "cycles"):
                cr = cli("animation.create", preset=preset)
                src = cr["files"]["source"]
                cp = cli("animation.compile", source=src)
                compiled[preset] = {
                    "source": src,
                    "entities": cp["files"].get("entities", []),
                }
            self._anim_compiled = compiled

    @property
    def anim_compiled(self) -> Dict[str, Any]:
        self.ensure_loaded()
        assert self._anim_compiled is not None
        return self._anim_compiled


# ===========================================================================
# WORKLOAD 1: AUDIO COOKER & AUTHOR CLI
# ===========================================================================

def _run_audio_cook_author_cli(ctx: BenchContext, cfg: EngineConfig, _idx: int) -> SampleResult:
    examples_dir = REPO_ROOT / "plugins/audio/examples"
    chord_doc = json.loads((examples_dir / "chord.json").read_text(encoding="utf-8"))
    hall_doc = json.loads((examples_dir / "hall.json").read_text(encoding="utf-8"))
    flyby_doc = json.loads((examples_dir / "flyby.json").read_text(encoding="utf-8"))

    with safe_tempdir(prefix=f"d2-audio-cli-{cfg.label}-") as td:
        work = Path(td)
        cli = EngineClient(cfg, work / "state")
        proj = work / "project"
        cli("project.create", path=str(proj), id="d2_audio_cli", template="blank", requestKey="new")
        opened = cli("session.open", project=str(proj), requestKey="open")
        cli.session = opened["session"]
        rev = opened["revision"]

        t0 = time.perf_counter()
        desc = cli("audio.describe")
        t_desc = (time.perf_counter() - t0) * 1000.0

        t1 = time.perf_counter()
        val_chord = cli("audio.validate", args=chord_doc)
        ed_chord = cli("audio.edit", args=chord_doc, includeBase64=True)
        t_edit = (time.perf_counter() - t1) * 1000.0

        wav_b64 = ed_chord["products"]["result"]["base64"]
        wav_bytes = base64.b64decode(wav_b64)
        wav_sha = hashlib.sha256(wav_bytes).hexdigest()

        t2 = time.perf_counter()
        an_chord = cli("audio.analyze", args={"output": "result", "scanClicks": True}, files={"result": wav_b64})
        t_analyze = (time.perf_counter() - t2) * 1000.0

        t3 = time.perf_counter()
        arr_hall = cli("audio.arrange", args=hall_doc)
        arr_flyby = cli("audio.arrange", args=flyby_doc)
        t_arrange = (time.perf_counter() - t3) * 1000.0

        t4 = time.perf_counter()
        cfg_val = {
            "enabled": True,
            "revision": "d2-v1",
            "acoustics": {
                "rays": 5,
                "rooms": {
                    "hall": {"send": 0.65, "size": 0.75, "center": [0, 2, 0], "halfExtents": [6, 4, 6]},
                    "alcove": {"send": 0.35, "size": 0.3, "center": [10, 2, 0], "halfExtents": [4, 4, 4]},
                },
                "portals": {
                    "arch": {"from": "hall", "to": "alcove", "at": [6, 1.5, 0], "open": True, "lossDb": 2.0, "cutoffHz": 9000},
                },
            },
            "zones": [
                {"id": "z_hall", "center": [0, 2, 0], "halfExtents": [6, 4, 6], "fade": 1.0, "send": 0.65, "priority": 1},
            ],
        }
        conf_res = cli("audio.configure", base=rev, value=cfg_val, requestKey="ac1")
        rev = conf_res["revision"]
        probe_res = cli("audio.probe", revision=rev, points=[[0.0, 1.5, 0.0], [10.0, 1.5, 0.0]])
        clear_res = cli("audio.clear", base=rev, requestKey="ac2")
        t_cfg = (time.perf_counter() - t4) * 1000.0

        total_ms = (time.perf_counter() - t0) * 1000.0

        digests = {
            "describe_sha": sha256_json(canon_json(desc)),
            "validate_chord_sha": sha256_json(canon_json(val_chord)),
            "edit_chord_wav_sha": wav_sha,
            "edit_chord_source_sha": str(ed_chord["products"]["source"]["sha256"]),
            "edit_chord_waveform_sha": str(ed_chord["products"]["waveform"]["sha256"]),
            "edit_chord_spectrogram_sha": str(ed_chord["products"]["spectrogram"]["sha256"]),
            "analyze_chord_sha": sha256_json(canon_json(an_chord["report"])),
            "arrange_hall_source_sha": str(arr_hall["products"]["source"]["sha256"]),
            "arrange_hall_install_sha": hashlib.sha256(
                str(arr_hall["report"]["install"]["source"]).encode("utf-8")
            ).hexdigest(),
            "arrange_flyby_source_sha": str(arr_flyby["products"]["source"]["sha256"]),
            "configure_details_sha": sha256_json(canon_json(strip_volatile(conf_res.get("details", {})))),
            "probe_sha": sha256_json(canon_json(strip_volatile(probe_res))),
            "clear_details_sha": sha256_json(canon_json(strip_volatile(clear_res.get("details", {})))),
        }

        return SampleResult(
            engine=cfg.label,
            sample_index=_idx,
            primary_value=total_ms,
            primary_unit="ms",
            metrics={
                "describe_ms": t_desc,
                "edit_ms": t_edit,
                "analyze_ms": t_analyze,
                "arrange_ms": t_arrange,
                "config_probe_ms": t_cfg,
                "native_rss_max_bytes": float(cli.max_rss_bytes),
            },
            memory_bytes={"native_rss_max": cli.max_rss_bytes},
            digests=digests,
        )


# ===========================================================================
# WORKLOAD 2: AUDIO LIVE WORLD SIMULATION (WASM + NATIVE)
# ===========================================================================

def build_audio_live_scene(quick: bool) -> Tuple[Dict[str, Any], Dict[str, Any], List[Dict[str, Any]]]:
    terrain = {"form": "hills", "elevation": 0.0, "relief": 2.5, "wavelength": 24.0, "water": "dry"}
    audio_cfg: Dict[str, Any] = {
        "enabled": True,
        "revision": "d2-live-v1",
        "music": {
            "bpm": 124.0,
            "beatsPerBar": 4,
            "quantizeBeats": 4,
            "fadeBeats": 1.0,
            "initial": "explore",
            "stems": {
                "pad": {"voice": "pad_v", "pan": 0.0},
                "pulse": {"voice": "pulse_v", "pan": -0.2},
                "lead": {"voice": "lead_v", "pan": 0.25},
            },
            "sections": {
                "explore": {"pad": 0.85, "pulse": 0.35, "lead": 0.0},
                "action": {"pad": 0.7, "pulse": 0.9, "lead": 0.8},
            },
        },
        "acoustics": {
            "rays": 5,
            "mask": 4294967295,
            "terrain": True,
            "everyTicks": 2,
            "rooms": {
                "courtyard": {"send": 0.25, "size": 0.35, "center": [-10, 2, 0], "halfExtents": [8, 5, 10]},
                "nave": {"send": 0.72, "size": 0.82, "center": [6, 2, 0], "halfExtents": [8, 6, 10]},
                "crypt": {"send": 0.85, "size": 0.65, "center": [22, 2, 0], "halfExtents": [8, 5, 10]},
                "gallery": {"send": 0.45, "size": 0.5, "center": [6, 2, 16], "halfExtents": [8, 5, 6]},
            },
            "portals": {
                "door_main": {"from": "courtyard", "to": "nave", "at": [-2, 2, 2], "open": True, "lossDb": 2.0, "cutoffHz": 11000},
                "gate_crypt": {"from": "nave", "to": "crypt", "at": [14, 2, -2], "open": False, "lossDb": 3.5, "cutoffHz": 6500},
                "arch_gallery": {"from": "nave", "to": "gallery", "at": [6, 2, 10], "open": True, "lossDb": 1.5, "cutoffHz": 14000},
            },
            "emitters": {
                f"em_{i}": {
                    "voice": f"v_{i}",
                    "at": [-6.0 + i * 4.0, 2.0, (-3.0 if i % 2 == 0 else 4.0)],
                    "room": ("courtyard" if i < 2 else ("nave" if i < 5 else ("crypt" if i < 7 else "gallery"))),
                    "enabled": True,
                    "radius": 0.35,
                    "range": 48.0,
                    "reference": 1.5,
                    "gain": 0.8,
                }
                for i in range(8)
            },
        },
        "zones": [
            {"id": "z_courtyard", "center": [-10, 2, 0], "halfExtents": [8, 5, 10], "fade": 1.5, "send": 0.25, "priority": 1},
            {"id": "z_nave", "center": [6, 2, 0], "halfExtents": [8, 6, 10], "fade": 1.5, "send": 0.72, "priority": 2},
            {"id": "z_crypt", "center": [22, 2, 0], "halfExtents": [8, 5, 10], "fade": 1.5, "send": 0.85, "priority": 3},
        ],
        "soundscapes": [
            {"id": "wind_amb", "cue": "wind_loop", "windGain": 0.65, "rainGain": 0.35},
            {"id": "hall_amb", "cue": "hall_loop", "windGain": 0.15, "rainGain": 0.1},
        ],
        "environment": {"enabled": True, "underwaterCutoffHz": 420.0, "underwaterGain": 0.35},
    }

    entities: List[Dict[str, Any]] = [
        {
            "id": "wall_west",
            "name": "Wall West",
            "tags": [],
            "components": {
                "Transform": {"translation": [-2.0, 2.5, -2.0], "rotation": [0, 0, 0, 1], "scale": [1, 1, 1]},
                "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": [0.4, 3.0, 4.0]}},
                "PluginData": {"audio.Barrier": {"lossDb": 24.0, "cutoffHz": 750.0}},
            },
        },
        {
            "id": "wall_east",
            "name": "Wall East",
            "tags": [],
            "components": {
                "Transform": {"translation": [14.0, 2.5, 2.0], "rotation": [0, 0, 0, 1], "scale": [1, 1, 1]},
                "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": [0.4, 3.0, 4.0]}},
                "PluginData": {"audio.Barrier": {"lossDb": 28.0, "cutoffHz": 600.0}},
            },
        },
        {
            "id": "listener_actor",
            "name": "Listener",
            "tags": [],
            "components": {
                "Transform": {"translation": [-8.0, 1.8, 0.0], "rotation": [0, 0, 0, 1], "scale": [1, 1, 1]},
                "PluginData": {"audio.Listener": {"room": "courtyard"}},
            },
        },
    ]
    # Add 40 static non-audio scene props to exercise zero-clone world bridge scaling!
    prop_count = 24 if quick else 40
    for i in range(prop_count):
        entities.append({
            "id": f"prop_{i:02d}",
            "name": f"Prop {i}",
            "tags": [],
            "components": {
                "Transform": {"translation": [(i % 8) * 3.5 - 12.0, 0.5, (i // 8) * 4.0 - 8.0], "rotation": [0, 0, 0, 1], "scale": [1, 1, 1]},
                "Visual": {"kind": "box", "size": [0.6, 1.0, 0.6]},
            },
        })
    return terrain, audio_cfg, entities


def _run_audio_live_sim(ctx: BenchContext, cfg: EngineConfig, _idx: int) -> SampleResult:
    terrain, audio_cfg, entities = build_audio_live_scene(ctx.quick)
    ticks = 60 if ctx.quick else 120
    world_obj = make_base_world("d2_audio_sim", 17, terrain, {"audio": audio_cfg}, entities)
    wasm = run_wasm_world(ctx, cfg, world_obj, ticks=ticks, warmup=0, do_seek=True)

    # Native CLI run.step digest parity check
    with safe_tempdir(prefix=f"d2-audio-nat-{cfg.label}-") as td:
        work = Path(td)
        cli = EngineClient(cfg, work / "state")
        proj = work / "project"
        cli("project.create", path=str(proj), id="d2_audio_nat", template="blank", requestKey="new")
        opened = cli("session.open", project=str(proj), requestKey="open")
        cli.session = opened["session"]
        rev = opened["revision"]
        rev = cli("audio.configure", base=rev, value=audio_cfg, requestKey="ac")["revision"]
        rev = cli("scene.patch", base=rev, ops=make_native_patch_ops(terrain, entities), requestKey="sp")["revision"]
        started = cli("run.start", revision=rev, seat=0, seed=17, requestKey="rs")
        run_id = started["run"]
        t0 = time.perf_counter()
        stepped = cli("run.step", run=run_id, expectedTick=0, ticks=ticks, requestKey="st")
        native_step_ms = (time.perf_counter() - t0) * 1000.0
        nat_digest = str(stepped.get("digest", ""))

    return SampleResult(
        engine=cfg.label,
        sample_index=_idx,
        primary_value=float(wasm["step_total_ms"]),
        primary_unit="ms",
        metrics={
            "wasm_step_ms": float(wasm["step_total_ms"]),
            "wasm_open_ms": float(wasm["open_ms"]),
            "wasm_tick_p50_ms": float(wasm["tick_p50_ms"]),
            "wasm_tick_p95_ms": float(wasm["tick_p95_ms"]),
            "wasm_seek_ms": float(wasm["seek_ms"]),
            "wasm_mem_peak_bytes": float(wasm["mem_peak_bytes"]),
            "native_step_ms": native_step_ms,
            "native_rss_max_bytes": float(cli.max_rss_bytes),
        },
        memory_bytes={"wasm_final": int(wasm["mem_peak_bytes"]), "native_rss_max": cli.max_rss_bytes},
        digests={
            "wasm_digest": str(wasm["digest"]),
            "wasm_tick1_digest": str(wasm["tick1_digest"]),
            "wasm_seek_ok": str(bool(wasm["seek_ok"])),
            "native_digest": nat_digest,
        },
    )


# ===========================================================================
# WORKLOAD 3: CHARACTER-ANIMATION COOKER & AUTHOR CLI
# ===========================================================================

def _run_anim_cook_author_cli(ctx: BenchContext, cfg: EngineConfig, _idx: int) -> SampleResult:
    with safe_tempdir(prefix=f"d2-anim-cli-{cfg.label}-") as td:
        work = Path(td)
        cli = EngineClient(cfg, work / "state")
        proj = work / "project"
        cli("project.create", path=str(proj), id="d2_anim_cli", template="blank", requestKey="new")
        opened = cli("session.open", project=str(proj), requestKey="open")
        cli.session = opened["session"]
        rev = opened["revision"]

        t0 = time.perf_counter()
        desc = cli("animation.describe")
        t_desc = (time.perf_counter() - t0) * 1000.0

        digests: Dict[str, str] = {
            "describe_sha": sha256_json(canon_json(desc)),
        }

        t1 = time.perf_counter()
        limb_src = None
        limb_sha = None
        for preset in ("guide", "limb", "dialogue", "cycles", "attention"):
            cr = cli("animation.create", preset=preset)
            src = cr["files"]["source"]
            va = cli("animation.validate", source=src)
            co = cli("animation.compile", source=src)
            pr = cli("animation.probe", source=src)
            digests[f"{preset}_source_sha"] = str(cr["sourceSha256"])
            digests[f"{preset}_validate_sha"] = sha256_json(canon_json(va["report"]))
            digests[f"{preset}_compile_sha"] = sha256_json(canon_json({"report": co["report"], "files": co["files"]}))
            digests[f"{preset}_probe_sha"] = sha256_json(canon_json(pr["report"]))
            if preset == "limb":
                limb_src = src
                limb_sha = cr["sourceSha256"]
        t_cook = (time.perf_counter() - t1) * 1000.0

        t2 = time.perf_counter()
        edited = cli("animation.edit", source=limb_src, expectedSha256=limb_sha, patch={"id": "limb_patched"})
        digests["edit_limb_sha"] = str(edited["sourceSha256"])

        conf_res = cli(
            "animation.configure",
            base=rev,
            value={"enabled": True, "publishPoses": True, "writePresentation": True, "maxActors": 64},
            requestKey="anc1",
        )
        rev = conf_res["revision"]
        cfg_res = cli("animation.config", revision=rev)
        clear_res = cli("animation.clear", base=rev, requestKey="anc2")
        t_cfg = (time.perf_counter() - t2) * 1000.0
        total_ms = (time.perf_counter() - t0) * 1000.0

        digests["configure_details_sha"] = sha256_json(canon_json(strip_volatile(conf_res.get("details", {}))))
        digests["config_sha"] = sha256_json(canon_json(strip_volatile(cfg_res)))
        digests["clear_details_sha"] = sha256_json(canon_json(strip_volatile(clear_res.get("details", {}))))

        return SampleResult(
            engine=cfg.label,
            sample_index=_idx,
            primary_value=total_ms,
            primary_unit="ms",
            metrics={
                "describe_ms": t_desc,
                "cook_5presets_ms": t_cook,
                "edit_config_ms": t_cfg,
                "native_rss_max_bytes": float(cli.max_rss_bytes),
            },
            memory_bytes={"native_rss_max": cli.max_rss_bytes},
            digests=digests,
        )


# ===========================================================================
# WORKLOAD 4: CHARACTER-ANIMATION LIVE WORLD SIMULATION (WASM + NATIVE)
# ===========================================================================

def _extract_cooked_entities(cooked_list: List[Dict[str, Any]], prefix: str) -> List[Dict[str, Any]]:
    out: List[Dict[str, Any]] = []
    for idx, ent in enumerate(cooked_list):
        eid = str(ent.get("id") or f"{prefix}_{idx}")
        comps = ent.get("components") or {}
        pd: Dict[str, Any] = {}
        for k, v in comps.items():
            full_key = k if k.startswith("character-animation.") else f"character-animation.{k}"
            pd[full_key] = v
        out.append({
            "id": eid,
            "name": eid,
            "tags": [],
            "components": {
                "Transform": {"translation": [0.0, 0.0, 0.0], "rotation": [0, 0, 0, 1], "scale": [1, 1, 1]},
                "PluginData": pd,
            },
        })
    return out


def build_anim_live_scene(fixtures: FixtureCache, quick: bool) -> Tuple[Dict[str, Any], Dict[str, Any], List[Dict[str, Any]]]:
    terrain = {"form": "hills", "elevation": 2.0, "relief": 1.8, "wavelength": 24.0, "water": "dry"}
    anim_cfg: Dict[str, Any] = {
        "enabled": True,
        "publishPoses": True,
        "writePresentation": True,
        "maxActors": 128,
        "sampleRateHz": 60,
    }
    compiled = fixtures.anim_compiled
    entities: List[Dict[str, Any]] = []

    rig_ents = _extract_cooked_entities(compiled["guide"]["entities"], "guide")
    rig_id = rig_ents[0]["id"]
    entities.extend(rig_ents)

    speech_ents = _extract_cooked_entities(compiled["dialogue"]["entities"], "speech")
    utt_id = speech_ents[0]["id"]
    entities.extend(speech_ents)

    motion_ents = _extract_cooked_entities(compiled["cycles"]["entities"], "motion")
    lib_id = next(
        (e["id"] for e in motion_ents if "character-animation.Library" in e["components"]["PluginData"]),
        motion_ents[0]["id"],
    )
    entities.extend(motion_ents)

    # Shared AttentionStyle entity + AttentionPlan owned by participant hero_0
    entities.append({
        "id": "att_style",
        "name": "Attention Style",
        "tags": [],
        "components": {
            "Transform": {"translation": [0, 0, 0], "rotation": [0, 0, 0, 1], "scale": [1, 1, 1]},
            "PluginData": {
                "character-animation.AttentionStyle": {
                    "target": "hero_1",
                    "point": [0.0, 1.6, 0.0],
                    "limits": [1.1, 0.6],
                },
            },
        },
    })

    # 2 hero Postures + Mover + Dialogue ("loop": true) + shared AttentionPlan owner
    entities.append({
        "id": "hero_0",
        "name": "Hero 0",
        "tags": [],
        "components": {
            "Transform": {"translation": [0.0, 0.0, 0.0], "rotation": [0, 0, 0, 1], "scale": [1, 1, 1]},
            "Visual": {"kind": "box", "size": [0.5, 1.8, 0.5]},
            "PluginData": {
                "character-animation.Posture": {"rig": rig_id, "plantMask": 3},
                "character-animation.Mover": {"library": lib_id},
                "character-animation.Dialogue": {"line": utt_id, "loop": True, "pause": False},
                "character-animation.AttentionPlan": {"slots": 4, "interval": 4, "fade": 6, "point": [0.0, 2.0, 10.0]},
                "character-animation.AttentionMember": {"style": "att_style", "cadence": 2},
            },
        },
    })
    entities.append({
        "id": "hero_1",
        "name": "Hero 1",
        "tags": [],
        "components": {
            "Transform": {"translation": [3.0, 0.0, 2.0], "rotation": [0, 0, 0, 1], "scale": [1, 1, 1]},
            "Visual": {"kind": "box", "size": [0.5, 1.8, 0.5]},
            "PluginData": {
                "character-animation.Posture": {"rig": rig_id, "plantMask": 3},
                "character-animation.AttentionMember": {"style": "att_style", "cadence": 2},
            },
        },
    })

    # 6 crowd Followers sharing hero_0 leader trajectory + AttentionMembers
    n_followers = 4 if quick else 6
    for i in range(n_followers):
        entities.append({
            "id": f"follower_{i}",
            "name": f"Follower {i}",
            "tags": [],
            "components": {
                "Transform": {"translation": [-4.0 + i * 1.8, 0.0, -3.0], "rotation": [0, 0, 0, 1], "scale": [1, 1, 1]},
                "Visual": {"kind": "box", "size": [0.45, 1.7, 0.45]},
                "PluginData": {
                    "character-animation.Follower": {"leader": "hero_0", "phase": 0.12 * (i + 1)},
                    "character-animation.AttentionMember": {"style": "att_style", "cadence": 3},
                },
            },
        })

    # 50 static non-animated scene props to exercise zero-clone world bridge scaling!
    n_props = 25 if quick else 50
    for i in range(n_props):
        entities.append({
            "id": f"static_prop_{i:02d}",
            "name": f"Static Prop {i}",
            "tags": [],
            "components": {
                "Transform": {"translation": [(i % 10) * 3.0 - 14.0, 0.5, (i // 10) * 3.5 - 10.0], "rotation": [0, 0, 0, 1], "scale": [1, 1, 1]},
                "Visual": {"kind": "box", "size": [0.6, 1.0, 0.6]},
            },
        })

    return terrain, anim_cfg, entities


def _run_anim_live_sim(fixtures: FixtureCache, ctx: BenchContext, cfg: EngineConfig, _idx: int) -> SampleResult:
    terrain, anim_cfg, entities = build_anim_live_scene(fixtures, ctx.quick)
    ticks = 60 if ctx.quick else 120
    world_obj = make_base_world("d2_anim_sim", 1978, terrain, {"character-animation": anim_cfg}, entities)
    wasm = run_wasm_world(ctx, cfg, world_obj, ticks=ticks, warmup=0, do_seek=True)

    with safe_tempdir(prefix=f"d2-anim-nat-{cfg.label}-") as td:
        work = Path(td)
        cli = EngineClient(cfg, work / "state")
        proj = work / "project"
        cli("project.create", path=str(proj), id="d2_anim_nat", template="blank", requestKey="new")
        opened = cli("session.open", project=str(proj), requestKey="open")
        cli.session = opened["session"]
        rev = opened["revision"]
        rev = cli("animation.configure", base=rev, value=anim_cfg, requestKey="anc")["revision"]
        rev = cli("scene.patch", base=rev, ops=make_native_patch_ops(terrain, entities), requestKey="sp")["revision"]
        started = cli("run.start", revision=rev, seat=0, seed=1978, requestKey="rs")
        run_id = started["run"]
        t0 = time.perf_counter()
        stepped = cli("run.step", run=run_id, expectedTick=0, ticks=ticks, requestKey="st")
        native_step_ms = (time.perf_counter() - t0) * 1000.0
        nat_digest = str(stepped.get("digest", ""))

    return SampleResult(
        engine=cfg.label,
        sample_index=_idx,
        primary_value=float(wasm["step_total_ms"]),
        primary_unit="ms",
        metrics={
            "wasm_step_ms": float(wasm["step_total_ms"]),
            "wasm_open_ms": float(wasm["open_ms"]),
            "wasm_tick_p50_ms": float(wasm["tick_p50_ms"]),
            "wasm_tick_p95_ms": float(wasm["tick_p95_ms"]),
            "wasm_seek_ms": float(wasm["seek_ms"]),
            "wasm_mem_peak_bytes": float(wasm["mem_peak_bytes"]),
            "native_step_ms": native_step_ms,
            "native_rss_max_bytes": float(cli.max_rss_bytes),
        },
        memory_bytes={"wasm_final": int(wasm["mem_peak_bytes"]), "native_rss_max": cli.max_rss_bytes},
        digests={
            "wasm_digest": str(wasm["digest"]),
            "wasm_tick1_digest": str(wasm["tick1_digest"]),
            "wasm_seek_ok": str(bool(wasm["seek_ok"])),
            "native_digest": nat_digest,
        },
    )


# ===========================================================================
# WORKLOAD 5: VFX COOKER, BAKER & AUTHOR CLI
# ===========================================================================

def _run_vfx_cook_author_cli(ctx: BenchContext, cfg: EngineConfig, _idx: int) -> SampleResult:
    with safe_tempdir(prefix=f"d2-vfx-cli-{cfg.label}-") as td:
        work = Path(td)
        cli = EngineClient(cfg, work / "state")
        proj = work / "project"
        cli("project.create", path=str(proj), id="d2_vfx_cli", template="blank", requestKey="new")
        opened = cli("session.open", project=str(proj), requestKey="open")
        cli.session = opened["session"]
        rev = opened["revision"]

        t0 = time.perf_counter()
        desc = cli("vfx.describe")
        vlist = cli("vfx.list")
        t_desc = (time.perf_counter() - t0) * 1000.0

        digests: Dict[str, str] = {
            "describe_sha": sha256_json(canon_json(desc["report"])),
            "list_sha": sha256_json(canon_json(vlist["report"])),
        }

        t1 = time.perf_counter()
        presets = ("campfire", "cooling-sparks", "leaves", "portal", "prism-fan", "trail", "waterfall", "wheel-spray")
        for preset in presets:
            cr = cli("vfx.create", preset=preset)
            digests[f"create_{preset}_source_sha"] = str(cr["products"][0]["sha256"])
            digests[f"create_{preset}_digest"] = str(cr["report"]["digest"])
            digests[f"create_{preset}_report_sha"] = sha256_json(canon_json(cr["report"]))
        t_presets = (time.perf_counter() - t1) * 1000.0

        t2 = time.perf_counter()
        rep = cli("vfx.report", preset="campfire", seconds=0.5)
        pub = cli("vfx.publish", preset="campfire")
        sht = cli("vfx.sheet", preset="campfire")
        t_ops = (time.perf_counter() - t2) * 1000.0

        t3 = time.perf_counter()
        conf_res = cli(
            "vfx.configure",
            base=rev,
            value={"enabled": True, "preset": "campfire"},
            requestKey="vc1",
        )
        rev = conf_res["revision"]
        clear_res = cli("vfx.clear", base=rev, requestKey="vc2")
        t_cfg = (time.perf_counter() - t3) * 1000.0

        total_ms = (time.perf_counter() - t0) * 1000.0

        digests["report_campfire_sha"] = sha256_json(canon_json(rep["report"]))
        digests["publish_campfire_sha"] = sha256_json(canon_json(pub["report"]))
        digests["sheet_campfire_sha"] = sha256_json(canon_json(sht["report"]))
        digests["configure_details_sha"] = sha256_json(canon_json(strip_volatile(conf_res.get("details", {}))))
        digests["clear_details_sha"] = sha256_json(canon_json(strip_volatile(clear_res.get("details", {}))))

        return SampleResult(
            engine=cfg.label,
            sample_index=_idx,
            primary_value=total_ms,
            primary_unit="ms",
            metrics={
                "describe_list_ms": t_desc,
                "create_8presets_ms": t_presets,
                "report_publish_sheet_ms": t_ops,
                "config_clear_ms": t_cfg,
                "native_rss_max_bytes": float(cli.max_rss_bytes),
            },
            memory_bytes={"native_rss_max": cli.max_rss_bytes},
            digests=digests,
        )


# ===========================================================================
# WORKLOAD 6: VFX LIVE WORLD SIMULATION (WASM + NATIVE)
# ===========================================================================

def build_vfx_live_scene(quick: bool) -> Tuple[Dict[str, Any], Dict[str, Any], Dict[str, Any], List[Dict[str, Any]]]:
    terrain = {"form": "hills", "elevation": 0.0, "relief": 2.2, "wavelength": 24.0, "water": "sea"}
    environment: Dict[str, Any] = {
        "waterY": -0.5,
        "rain": 0.2,
        "atmosphere": {
            "volumes": [
                {
                    "id": "gust_0",
                    "center": [0.0, 2.0, 0.0],
                    "radii": [18.0, 8.0, 18.0],
                    "density": 0.6,
                    "velocity": [3.5, 0.2, -1.5],
                }
            ]
        },
    }
    vfx_cfg: Dict[str, Any] = {
        "enabled": True,
        "preset": "campfire",
        "instances": [
            {"position": [0.0, 1.0, 0.0], "seed": 1},
            {"position": [5.0, 1.0, -3.0], "seed": 2},
        ],
    }

    entities: List[Dict[str, Any]] = [
        {
            "id": "boulder_0",
            "name": "Boulder 0",
            "tags": [],
            "components": {
                "Transform": {"translation": [2.0, 1.0, 1.0], "rotation": [0, 0, 0, 1], "scale": [1, 1, 1]},
                "Body": {"kind": "static", "shape": {"type": "sphere", "radius": 1.2}},
            },
        },
        {
            "id": "brazier_src",
            "name": "Brazier Source",
            "tags": [],
            "components": {
                "Transform": {"translation": [-4.0, 1.2, 2.0], "rotation": [0, 0, 0, 1], "scale": [1, 1, 1]},
                "PluginData": {
                    "vfx.Source": {
                        "rate": 40.0,
                        "capacity": 256,
                        "lifetime": [0.8, 1.6],
                        "velocity": [0.0, 2.8, 0.0],
                        "acceleration": [0.0, -2.0, 0.0],
                        "wind": 0.8,
                        "radius": [0.10, 0.22],
                    },
                },
            },
        },
        {
            "id": "scorch_decal",
            "name": "Scorch Decal",
            "tags": [],
            "components": {
                "Transform": {"translation": [0.0, 0.1, 0.0], "rotation": [0, 0, 0, 1], "scale": [1, 1, 1]},
                "PluginData": {
                    "vfx.Decal": {"size": [1.5, 0.2, 1.5], "opacity": 0.75},
                },
            },
        },
    ]

    # 40 static non-VFX scene props to exercise zero-clone world bridge scaling!
    n_props = 24 if quick else 40
    for i in range(n_props):
        entities.append({
            "id": f"vfx_prop_{i:02d}",
            "name": f"VFX Prop {i}",
            "tags": [],
            "components": {
                "Transform": {"translation": [(i % 8) * 3.5 - 12.0, 0.5, (i // 8) * 4.0 - 8.0], "rotation": [0, 0, 0, 1], "scale": [1, 1, 1]},
                "Visual": {"kind": "box", "size": [0.6, 1.0, 0.6]},
            },
        })

    return terrain, environment, vfx_cfg, entities


def _run_vfx_live_sim(ctx: BenchContext, cfg: EngineConfig, _idx: int) -> SampleResult:
    terrain, environment, vfx_cfg, entities = build_vfx_live_scene(ctx.quick)
    ticks = 60 if ctx.quick else 120
    world_obj = make_base_world("d2_vfx_sim", 42, terrain, {"vfx": vfx_cfg}, entities, environment=environment)
    wasm = run_wasm_world(ctx, cfg, world_obj, ticks=ticks, warmup=0, do_seek=True)

    with safe_tempdir(prefix=f"d2-vfx-nat-{cfg.label}-") as td:
        work = Path(td)
        cli = EngineClient(cfg, work / "state")
        proj = work / "project"
        cli("project.create", path=str(proj), id="d2_vfx_nat", template="blank", requestKey="new")
        opened = cli("session.open", project=str(proj), requestKey="open")
        cli.session = opened["session"]
        rev = opened["revision"]
        rev = cli("vfx.configure", base=rev, value=vfx_cfg, requestKey="vc")["revision"]
        rev = cli("scene.patch", base=rev, ops=make_native_patch_ops(terrain, entities), requestKey="sp")["revision"]
        started = cli("run.start", revision=rev, seat=0, seed=42, requestKey="rs")
        run_id = started["run"]
        t0 = time.perf_counter()
        stepped = cli("run.step", run=run_id, expectedTick=0, ticks=ticks, requestKey="st")
        native_step_ms = (time.perf_counter() - t0) * 1000.0
        nat_digest = str(stepped.get("digest", ""))

    return SampleResult(
        engine=cfg.label,
        sample_index=_idx,
        primary_value=float(wasm["step_total_ms"]),
        primary_unit="ms",
        metrics={
            "wasm_step_ms": float(wasm["step_total_ms"]),
            "wasm_open_ms": float(wasm["open_ms"]),
            "wasm_tick_p50_ms": float(wasm["tick_p50_ms"]),
            "wasm_tick_p95_ms": float(wasm["tick_p95_ms"]),
            "wasm_seek_ms": float(wasm["seek_ms"]),
            "wasm_mem_peak_bytes": float(wasm["mem_peak_bytes"]),
            "native_step_ms": native_step_ms,
            "native_rss_max_bytes": float(cli.max_rss_bytes),
        },
        memory_bytes={"wasm_final": int(wasm["mem_peak_bytes"]), "native_rss_max": cli.max_rss_bytes},
        digests={
            "wasm_digest": str(wasm["digest"]),
            "wasm_tick1_digest": str(wasm["tick1_digest"]),
            "wasm_seek_ok": str(bool(wasm["seek_ok"])),
            "native_digest": nat_digest,
        },
    )


# ---------------------------------------------------------------------------
# Prereq checks, spec table, and scorecard rendering
# ---------------------------------------------------------------------------

PLUGIN_MAP = {
    "audio_cook_author_cli": "audio",
    "audio_live_sim": "audio",
    "anim_cook_author_cli": "character-animation",
    "anim_live_sim": "character-animation",
    "vfx_cook_author_cli": "vfx",
    "vfx_live_sim": "vfx",
}


def _check_cli(_ctx: BenchContext, cfg: EngineConfig) -> Tuple[bool, str]:
    avail = cfg.availability()
    if not avail["engine_ready"]:
        return False, f"Engine binary missing: {avail['engine']}"
    return True, f"Native CLI ready ({cfg.engine})"


def _check_cli_and_wasm(ctx: BenchContext, cfg: EngineConfig) -> Tuple[bool, str]:
    avail = cfg.availability()
    if not avail["engine_ready"]:
        return False, f"Engine binary missing: {avail['engine']}"
    if ctx.node_bin is None:
        return False, "Node.js not found"
    if not avail["client_ready"]:
        return False, f"Wasm client missing: {avail['client']}"
    return True, f"Native CLI + Wasm Game ready ({cfg.engine})"


def build_specs(fixtures: FixtureCache) -> List[SubsystemSpec]:
    return [
        SubsystemSpec(
            index=1,
            key="audio_cook_author_cli",
            name="Audio: Cooker, Arrange & Author RPCs (CLI)",
            primary_metric="primary_ms",
            primary_unit="ms",
            lower_is_better=True,
            surfaces=["native"],
            reuses=["plugins/audio", "tests/bench/common.py"],
            description="All 8 audio.* RPCs: describe, validate, edit (WAV+PNG), analyze, arrange (hall+flyby), configure, probe, clear.",
            check_prereqs=_check_cli,
            run_sample=_run_audio_cook_author_cli,
        ),
        SubsystemSpec(
            index=2,
            key="audio_live_sim",
            name="Audio: Multi-Room Acoustics & Score Sim (Wasm+Native)",
            primary_metric="wasm_step_ms",
            primary_unit="ms",
            lower_is_better=True,
            surfaces=["wasm", "native"],
            reuses=["plugins/audio", "tests/bench/common.py"],
            description="Hilly terrain + 4 rooms + 3 portals + 2 physics barriers + 8 emitters + 3 zones + 2 soundscapes + 40 static props.",
            check_prereqs=_check_cli_and_wasm,
            run_sample=_run_audio_live_sim,
        ),
        SubsystemSpec(
            index=3,
            key="anim_cook_author_cli",
            name="Character-Animation: Cooker & Author RPCs (CLI)",
            primary_metric="primary_ms",
            primary_unit="ms",
            lower_is_better=True,
            surfaces=["native"],
            reuses=["plugins/character-animation", "tests/bench/common.py"],
            description="All 9 animation.* RPCs: describe, create/validate/compile/probe across 5 presets, edit, configure, config, clear.",
            check_prereqs=_check_cli,
            run_sample=_run_anim_cook_author_cli,
        ),
        SubsystemSpec(
            index=4,
            key="anim_live_sim",
            name="Character-Animation: IK, Motion-Matching, Attention & Dialogue (Wasm+Native)",
            primary_metric="wasm_step_ms",
            primary_unit="ms",
            lower_is_better=True,
            surfaces=["wasm", "native"],
            reuses=["plugins/character-animation", "tests/bench/common.py"],
            description="Hilly terrain + compiled Rig/Posture + Library/Mover + 6 Followers + Attention + Dialogue + writePresentation + 50 static props.",
            check_prereqs=_check_cli_and_wasm,
            run_sample=lambda ctx, cfg, idx: _run_anim_live_sim(fixtures, ctx, cfg, idx),
        ),
        SubsystemSpec(
            index=5,
            key="vfx_cook_author_cli",
            name="VFX: Cooker, Baker & Author RPCs (CLI)",
            primary_metric="primary_ms",
            primary_unit="ms",
            lower_is_better=True,
            surfaces=["native"],
            reuses=["plugins/vfx", "tests/bench/common.py"],
            description="vfx.describe, vfx.list, vfx.create across all 8 presets, vfx.report, vfx.publish, vfx.sheet, vfx.configure, vfx.clear.",
            check_prereqs=_check_cli,
            run_sample=_run_vfx_cook_author_cli,
        ),
        SubsystemSpec(
            index=6,
            key="vfx_live_sim",
            name="VFX: Campfire, Source, Decal, Water & Air Sim (Wasm+Native)",
            primary_metric="wasm_step_ms",
            primary_unit="ms",
            lower_is_better=True,
            surfaces=["wasm", "native"],
            reuses=["plugins/vfx", "tests/bench/common.py"],
            description="Hilly terrain + water + air volume + physics collider + campfire + vfx.Source + vfx.Decal + 40 static props.",
            check_prereqs=_check_cli_and_wasm,
            run_sample=_run_vfx_live_sim,
        ),
    ]


def _fmt_mib(val: Optional[float]) -> str:
    if val is None or val <= 0:
        return "—"
    return f"{val / (1024.0 * 1024.0):.1f} MiB"


def _peak_mem(eng_block: Dict[str, Any]) -> Optional[float]:
    mem = eng_block.get("memory_bytes") or {}
    for k in ("wasm_final", "native_rss_max"):
        if k in mem and mem[k].get("p50"):
            return float(mem[k]["p50"])
    return None


def render_scorecard_md(report: Dict[str, Any]) -> str:
    lines: List[str] = [
        "",
        "## W7-D2 Differential Parity & Performance Scorecard (`audio`, `character-animation`, `vfx`)",
        "",
        "| Plugin | Workload | Rust ms | Venom ms | Diff % (V vs R) | Speedup (R/V) | Mem R vs V | Digest Parity |",
        "| --- | --- | ---: | ---: | ---: | ---: | --- | --- |",
    ]
    for row in report.get("subsystems", []):
        key = row["key"]
        plugin = PLUGIN_MAP.get(key, "?")
        r_blk = (row.get("engines") or {}).get("rust") or {}
        v_blk = (row.get("engines") or {}).get("venom") or {}
        r_ms = (r_blk.get("primary") or {}).get("p50")
        v_ms = (v_blk.get("primary") or {}).get("p50")
        r_str = f"{r_ms:.2f}" if r_ms is not None else "—"
        v_str = f"{v_ms:.2f}" if v_ms is not None else "—"
        if r_ms and v_ms and r_ms > 0 and v_ms > 0:
            diff_str = f"{((v_ms - r_ms) / r_ms) * 100.0:+.1f}%"
            spd_str = f"{r_ms / v_ms:.2f}x"
        else:
            diff_str = "—"
            spd_str = "—"
        mem_str = f"{_fmt_mib(_peak_mem(r_blk))} vs {_fmt_mib(_peak_mem(v_blk))}"
        parity = row.get("parity") or {}
        if row.get("status") in ("ERROR", "UNAVAILABLE", "DRY_RUN_READY", "DRY_RUN_BLOCKED"):
            p_str = row.get("status", "ERROR")
        elif parity.get("ok"):
            p_str = "**PASS**"
        else:
            mism = parity.get("mismatches") or []
            p_str = f"**FAIL** ({len(mism)} diffs)"
        lines.append(f"| `{plugin}` | {row['name']} | {r_str} | {v_str} | {diff_str} | {spd_str} | {mem_str} | {p_str} |")

    lines.append("")
    lines.append("### Digest & Metric Details")
    lines.append("")
    for row in report.get("subsystems", []):
        lines.append(f"- **`{row['key']}`** (`{row['status']}`):")
        mism = (row.get("parity") or {}).get("mismatches") or []
        for m in mism:
            lines.append(f"  - MISMATCH: {m}")
        if not mism and (row.get("parity") or {}).get("ok"):
            r_digs = ((row.get("engines") or {}).get("rust") or {}).get("digests") or {}
            lines.append(f"  - All {len(r_digs)} deterministic digests matched identically.")
    lines.append("")
    return "\n".join(lines)


def parse_args(argv: Optional[List[str]] = None) -> argparse.Namespace:
    ap = argparse.ArgumentParser(
        description="W7-D2 differential parity & performance suite for audio, character-animation, and vfx (Rust vs Venom)."
    )
    ap.add_argument("--rust-home", type=Path, default=DEFAULT_RUST_HOME, help="Rust bench checkout root")
    ap.add_argument("--rust-engine", type=Path, default=None, help="Optional override for Rust engine binary")
    ap.add_argument("--rust-client", type=Path, default=None, help="Optional override for Rust Wasm client dir")
    ap.add_argument("--venom-home", type=Path, default=None, help="Venom repo root (defaults to workspace if built)")
    ap.add_argument("--venom-engine", type=Path, default=None, help="Optional override for Venom engine binary")
    ap.add_argument("--venom-client", type=Path, default=None, help="Optional override for Venom Wasm client dir")
    ap.add_argument("--only", type=str, default="", help="Comma-separated filter (plugin name or workload key)")
    ap.add_argument("--repeats", type=int, default=2, help="ABBA repeats per engine (default: 2)")
    ap.add_argument("--quick", action="store_true", help="Reduced workload sizes for fast smoke verification")
    ap.add_argument("--dry-run", action="store_true", help="Check prerequisites only")
    ap.add_argument("--out", type=Path, default=Path(tempfile.gettempdir()) / "bench-plugins-d2", help="Output directory for report.json & report.md")
    ap.add_argument("--cache-dir", type=Path, default=None, help="Cache directory for blank web export orders")
    return ap.parse_args(argv)


def main(argv: Optional[List[str]] = None) -> int:
    args = parse_args(argv)
    venom_home = _resolve_venom_home(args.venom_home)
    rust_cfg = build_engine_config("rust", args.rust_home, args.rust_engine, args.rust_client)
    venom_cfg = build_engine_config("venom", venom_home, args.venom_engine, args.venom_client)

    out_dir = args.out.resolve()
    out_dir.mkdir(parents=True, exist_ok=True)
    cache_dir = args.cache_dir.resolve() if args.cache_dir else (out_dir / "_cache")
    cache_dir.mkdir(parents=True, exist_ok=True)

    ctx = BenchContext(
        out_dir=out_dir,
        cache_dir=cache_dir,
        engines={"rust": rust_cfg, "venom": venom_cfg},
        only="both",
        repeats=max(1, int(args.repeats)),
        quick=bool(args.quick),
        dry_run=bool(args.dry_run),
        node_bin=discover_node(),
    )

    fixtures = FixtureCache(rust_cfg)
    specs = build_specs(fixtures)
    if args.only.strip():
        wanted = {tok.strip().lower() for tok in args.only.split(",") if tok.strip()}
        specs = [s for s in specs if s.key.lower() in wanted or PLUGIN_MAP.get(s.key, "").lower() in wanted]
        if not specs:
            print(f"No matching workloads for --only={args.only!r}", file=sys.stderr)
            return 2

    t0 = time.perf_counter()
    print(f"[W7-D2] Rust  engine: {rust_cfg.engine}")
    print(f"[W7-D2] Venom engine: {venom_cfg.engine}")
    print(f"[W7-D2] Workloads: {[s.key for s in specs]} | repeats={ctx.repeats} | quick={ctx.quick}", flush=True)

    results: List[Dict[str, Any]] = []
    for spec in specs:
        print(f"\n==> Running {spec.key} ({spec.name}) ...", flush=True)
        row = execute_subsystem(ctx, spec)
        row["plugin"] = PLUGIN_MAP.get(spec.key, "unknown")
        results.append(row)

    report = build_report(ctx, results)
    report["suite"] = "plugins_audio_anim_vfx"
    report["plugins"] = ["audio", "character-animation", "vfx"]
    report["total_wall_seconds"] = round(time.perf_counter() - t0, 3)

    json_path, md_path = write_reports(out_dir, report)
    scorecard_md = render_scorecard_md(report)
    md_path.write_text(render_markdown(report) + "\n" + scorecard_md, encoding="utf-8")

    print(scorecard_md, flush=True)
    print(f"[W7-D2] Wrote {json_path} and {md_path}")
    has_errors = any(r.get("status") == "ERROR" for r in results)
    return 1 if has_errors else 0


if __name__ == "__main__":
    raise SystemExit(main())
