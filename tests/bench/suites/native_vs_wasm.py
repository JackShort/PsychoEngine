"""Subsystem 15: Native & WebAssembly Execution — Cross-target 4-way parity & overhead ratio.

Runs identical deterministic workloads across BOTH Native CLI and WebAssembly
(Node) on each engine, building the 4-way matrix (Rust-Native, Rust-Wasm,
Venom-Native, Venom-Wasm):
1. `bell-yard` scripted `ring` route: asserts byte-identical `digest` between
   Native CLI (`route.play`) and exported Wasm (`Game` replay) on each engine
   AND across Rust vs Venom.
2. Wasm binary footprint (`player_bg.wasm` MiB), cold `WebAssembly.Module` +
   `initSync` latency, and native CLI cold `doctor` startup latency.
3. Computes exact `wasm_to_native_ratio` for steady-state simulation stepping.
"""
from __future__ import annotations

import json
from pathlib import Path
import shutil
import sys
import tempfile
from typing import Any, Dict, Tuple

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from common import (  # noqa: E402
    BenchContext,
    EngineClient,
    EngineConfig,
    JS_DIR,
    SampleResult,
    SubsystemSpec,
    run_standalone_suite,
    safe_rmtree,
    safe_tempdir,
)


BELL_REPLAY_JS = """
import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { readFileSync } from 'node:fs'
import { join, resolve } from 'node:path'
import { performance } from 'node:perf_hooks'
import { pathToFileURL } from 'node:url'

const [appDir, ordersName, routePath, repeatsStr] = process.argv.slice(2)
const repeats = Number(repeatsStr || '3')
const wasmBytes = readFileSync(join(appDir, 'player_bg.wasm'))
const tCompile = performance.now()
const mod = await import(pathToFileURL(resolve(appDir, 'player.js')).href)
const wasmModule = new WebAssembly.Module(wasmBytes)
const initRes = mod.initSync({ module: wasmModule })
const coldWasmMs = performance.now() - tCompile
const e = initRes?.exports ?? initRes

const world = readFileSync(join(appDir, 'world.json'), 'utf8')
const orders = readFileSync(join(appDir, ordersName))
const route = JSON.parse(readFileSync(routePath, 'utf8'))

const byTick = new Map()
for (const cmd of route.commands) {
  if (!byTick.has(cmd.tick)) byTick.set(cmd.tick, [])
  byTick.get(cmd.tick).push(JSON.stringify(cmd.input))
}

const runMs = []
let finalDigest = ''
let ledgerHash = ''
for (let r = 0; r < repeats; r++) {
  const t0 = performance.now()
  const g = new mod.Game(world, orders)
  try {
    for (let t = 1; t <= route.ticks; t++) {
      const inputs = byTick.get(t)
      if (inputs) {
        for (const inp of inputs) g.controls(inp)
      }
      g.advance(1)
    }
    const dt = performance.now() - t0
    runMs.push(dt)
    const d = g.digest()
    if (r === 0) {
      finalDigest = d
      ledgerHash = createHash('sha256').update(g.ledger()).digest('hex')
    } else {
      assert.equal(d, finalDigest)
    }
  } finally {
    g.free()
  }
}
runMs.sort((a, b) => a - b)
console.log(JSON.stringify({
  wasmBytes: wasmBytes.byteLength,
  coldWasmMs,
  replayP50Ms: runMs[runMs.length >> 1],
  replayP95Ms: runMs[Math.min(runMs.length - 1, Math.ceil(runMs.length * 0.95) - 1)],
  ticks: route.ticks,
  finalDigest,
  ledgerHash,
  wasmMemBytes: e.memory.buffer.byteLength,
}))
"""


def _check_prereqs(ctx: BenchContext, cfg: EngineConfig) -> Tuple[bool, str]:
    avail = cfg.availability()
    if ctx.node_bin is None:
        return False, "Node.js not found"
    if not avail["engine_ready"]:
        return False, f"engine binary missing: {avail['engine']}"
    if not avail["client_ready"]:
        return False, f"Wasm client missing: {avail['client']}"
    if not (cfg.home / "tests/fixtures/bell-yard").is_dir():
        return False, f"bell-yard fixture missing under {cfg.home}"
    return True, "native CLI + Wasm client + bell-yard ready for 4-way comparison"


def _ensure_bell_export(ctx: BenchContext, cfg: EngineConfig) -> Tuple[Path, Path, Dict[str, Any]]:
    """Export bell-yard once per engine and measure native route.play + doctor."""
    cache = ctx.cache_dir / f"bell-export-{cfg.label}"
    project = cache / "bell-yard"
    dist_web = project / "dist/web"
    apps = sorted(dist_web.glob("app-*")) if dist_web.is_dir() else []
    if not apps:
        if cache.exists():
            safe_rmtree(cache)
        cache.mkdir(parents=True, exist_ok=True)
        shutil.copytree(
            cfg.home / "tests/fixtures/bell-yard",
            project,
            ignore=shutil.ignore_patterns(".engine", "dist"),
        )
        client = EngineClient(cfg, cache / "state")
        opened = client("session.open", project=str(project), requestKey="open")
        client.session = opened["session"]
        job, _ = client.await_build(
            client("build.create", revision=opened["revision"], requestKey="build"), timeout=600
        )
        client("export.web", build=job["build"], path="dist/web", requestKey="web")
        apps = sorted(dist_web.glob("app-*"))
    return apps[0], project / "routes/ring.json", {"project": project}


def _run_sample(ctx: BenchContext, cfg: EngineConfig, sample_idx: int) -> SampleResult:
    app_dir, route_path, info = _ensure_bell_export(ctx, cfg)
    wasm_repeats = 3 if ctx.quick else 7

    with safe_tempdir(prefix=f"bench-nw-{cfg.label}-") as tmp:
        work = Path(tmp)
        client = EngineClient(cfg, work / "state")

        # 1. Native cold CLI startup (`doctor`)
        _, doctor_meta = client.call_timed("doctor")

        # 2. Native bell-yard `ring` route execution
        proj_copy = work / "bell-yard"
        shutil.copytree(info["project"], proj_copy, ignore=shutil.ignore_patterns(".engine", "dist"))
        opened = client("session.open", project=str(proj_copy), requestKey="open")
        client.session = opened["session"]
        native_ring, native_meta = client.call_timed("route.play", route="ring", requestKey="ring")
        if native_ring.get("verdict") != "pass":
            raise RuntimeError(f"native bell-yard ring failed: {native_ring}")
        native_digest = str(native_ring["status"]["digest"])
        native_ticks = int(native_ring["status"]["tick"])

        # 3. Wasm bell-yard `ring` route execution
        driver = work / "bell_replay.mjs"
        driver.write_text(BELL_REPLAY_JS, encoding="utf-8")
        wasm_res, wasm_proc = ctx.run_node(
            driver, [app_dir, cfg.orders_filename, route_path, wasm_repeats], timeout=180
        )
        wasm_digest = str(wasm_res["finalDigest"])

        # Strict Native == Wasm parity check within the same engine
        if wasm_digest != native_digest:
            raise RuntimeError(
                f"[{cfg.label}] Native vs Wasm digest mismatch on bell-yard ring: "
                f"native={native_digest} vs wasm={wasm_digest}"
            )

        native_ms = float(native_meta["wall_ms"])
        wasm_ms = float(wasm_res["replayP50Ms"])
        wasm_bytes = int(wasm_res["wasmBytes"])
        ratio = wasm_ms / native_ms if native_ms > 0 else 0.0

        return SampleResult(
            engine=cfg.label,
            sample_index=sample_idx,
            primary_value=wasm_ms,
            primary_unit="ms",
            metrics={
                "wasm_ring_p50_ms": wasm_ms,
                "wasm_ring_p95_ms": float(wasm_res["replayP95Ms"]),
                "native_ring_wall_ms": native_ms,
                "wasm_to_native_ratio": ratio,
                "wasm_cold_compile_init_ms": float(wasm_res["coldWasmMs"]),
                "native_cold_doctor_ms": float(doctor_meta["wall_ms"]),
                "wasm_binary_mib": wasm_bytes / (1024.0 * 1024.0),
                "ticks": float(native_ticks),
            },
            digests={
                "bell_ring_native_eq_wasm": native_digest,
                "bell_ring_ledger_sha256": str(wasm_res["ledgerHash"]),
            },
            memory_bytes={
                "wasm_final": int(wasm_res["wasmMemBytes"]),
                "wasm_binary_bytes": wasm_bytes,
                "native_rss_max": client.max_rss_bytes,
                "node_rss_max": int(wasm_proc["max_rss_bytes"]),
            },
            bytes_copied=wasm_bytes,
            notes={"native_ticks": native_ticks, "wasm_repeats": wasm_repeats},
        )


BENCHMARK = SubsystemSpec(
    index=15,
    key="native_vs_wasm",
    name="Native & WebAssembly execution",
    primary_metric="wasm_ring_p50_ms",
    primary_unit="ms",
    lower_is_better=True,
    surfaces=["Native CLI (route.play + doctor)", "WebAssembly Node (Game replay + compile/init + binary size)"],
    reuses=["tests/e2e/bell_parity.py", "tests/e2e/bell-parity.mjs", "tests/fixtures/bell-yard"],
    description="4-way Native vs Wasm parity and overhead ratio across bell-yard execution, cold start, and Wasm binary size.",
    check_prereqs=_check_prereqs,
    run_sample=_run_sample,
    root_cause_hint="Inspect wasm32 codegen/inlining, JS-Wasm boundary marshaling, binary bloat, or native vs Wasm float paths",
)

if __name__ == "__main__":
    run_standalone_suite(BENCHMARK)
