"""Subsystem 09: Audio — Spatial HRTF mixing, FLAC/convolution reverb, worklet streaming, and offline WAV render.

Primary workload runs `suites/js/audio_wasm.mjs` against the byte-identical
`tests/fixtures/spatial-audio.json` fixture shared by Rust (`origin/main`) and
Venom (`origin/venom`), verifying all 5 pinned bit-exact audio digests
(`spatial_mix`, `effects_stem`, `stream_fnv1a`, `area6_mix`, `area6_stream_fnv1a`).
Also runs native CLI `audio.inspect` (graph bake) + `audio.render` (48 kHz WAV).
"""
from __future__ import annotations

from pathlib import Path
import sys
import tempfile
from typing import Any, Dict, List, Tuple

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
    safe_tempdir,
)

SPATIAL_FIXTURE = ROOT / "tests/fixtures/spatial-audio.json"


def _check_prereqs(ctx: BenchContext, cfg: EngineConfig) -> Tuple[bool, str]:
    avail = cfg.availability()
    if ctx.node_bin is None:
        return False, "Node.js not found"
    if not SPATIAL_FIXTURE.is_file():
        return False, f"spatial fixture missing: {SPATIAL_FIXTURE}"
    if not avail["client_ready"] and not avail["web_export_ready"]:
        return False, f"Wasm client missing: {avail['client']}"
    return True, "Wasm SoundBank ready" + (" + native CLI audio.render" if avail["engine_ready"] else "")


def _native_audio_render(ctx: BenchContext, cfg: EngineConfig) -> Dict[str, Any]:
    """Benchmark native CLI procedural graph bake + offline 48 kHz stereo spatial mix."""
    samples = 48000 if ctx.quick else 144000
    with safe_tempdir(prefix=f"bench-audio-{cfg.label}-") as tmp:
        work = Path(tmp)
        client = EngineClient(cfg, work / "state")
        project = work / "project"
        client("project.create", path=str(project), id="bench_audio", template="blank", requestKey="new")
        opened = client("session.open", project=str(project), requestKey="open")
        client.session = opened["session"]

        bell_graph = {
            "duration": 0.6,
            "nodes": [
                {"id": "mod", "type": "oscillator", "hz": 1256},
                {"id": "tone", "type": "oscillator", "hz": 660, "modulator": "mod", "depth": 330},
                {"id": "body", "type": "gain", "input": "tone", "gain": 0.28},
                {"id": "out", "type": "envelope", "input": "body", "attack": 0.004, "decay": 0.25, "sustain": 0.12, "release": 0.08},
            ],
        }
        pad_graph = {
            "duration": 1.0,
            "nodes": [
                {"id": "n", "type": "noise", "seed": 42},
                {"id": "f", "type": "filter", "input": "n", "mode": "lowpass", "hz": 640, "q": 1.2},
                {"id": "g", "type": "gain", "input": "f", "gain": 0.18},
            ],
        }
        ops = [
            {
                "op": "game.set",
                "field": "play.audio",
                "value": {
                    "cues": {
                        "bell": {"graph": "bell", "bus": "effects"},
                        "air": {"graph": "air", "bus": "ambient"},
                    },
                    "graphMix": {
                        "zones": [
                            {"id": "hall", "center": [0, 0, 0], "halfExtents": [40, 40, 40], "fade": 2, "send": 0.45}
                        ]
                    },
                },
            },
            {"op": "audio.set", "id": "bell", "value": bell_graph},
            {"op": "audio.set", "id": "air", "value": pad_graph},
        ]
        rev = client("scene.patch", base=opened["revision"], ops=ops, requestKey="audio-cfg")["revision"]
        _, bake_meta = client.call_timed("audio.inspect", revision=rev, bake=True)

        events = [
            {"id": f"e{i}", "cue": "bell", "sample": 1200 + i * 3600, "at": [(i % 5) - 2.0, 1.0, -3.0 + (i % 3)], "pitch": 0.9 + (i % 4) * 0.1}
            for i in range(8 if ctx.quick else 24)
        ]
        mix = {
            "samples": samples,
            "loops": False,
            "events": events,
            "listeners": [
                {"sample": 0, "eye": [0, 1.6, 4], "target": [0, 1.6, 0]},
                {"sample": samples // 2, "eye": [2.5, 1.6, 2], "target": [-1, 1.6, -2]},
            ],
        }
        rendered, render_meta = client.call_timed("audio.render", revision=rev, mix=mix, requestKey="render")
        rep = rendered["report"]
        return {
            "native_bake_ms": float(bake_meta["wall_ms"]),
            "native_render_ms": float(render_meta["wall_ms"]),
            "native_wav_bytes": int(rendered["artifact"]["bytes"]),
            "native_rss_max": client.max_rss_bytes,
            "native_mix_digest": str(rep["digest"]),
        }


def _run_sample(ctx: BenchContext, cfg: EngineConfig, sample_idx: int) -> SampleResult:
    app_dir = ctx.ensure_blank_app(cfg)
    if app_dir is None:
        raise RuntimeError(f"No Wasm client available for {cfg.label}")
    args: List[Any] = [app_dir, SPATIAL_FIXTURE]
    if ctx.quick:
        args.append("--quick")
    payload, proc = ctx.run_node(JS_DIR / "audio_wasm.mjs", args, timeout=240)

    metrics: Dict[str, float] = {
        "wasm_spatial_mix_p50_ms": float(payload["mixP50Ms"]),
        "wasm_spatial_mix_p95_ms": float(payload["mixP95Ms"]),
        "wasm_spatial_realtime_x": float(payload["mixRealtimeFactor"]),
        "wasm_stream_buses_p50_ms": float(payload["streamP50Ms"]),
        "wasm_stream_buses_p95_ms": float(payload["streamP95Ms"]),
        "wasm_area6_flac_conv_p50_ms": float(payload["area6MixP50Ms"]),
        "wasm_area6_stream_p50_ms": float(payload["area6StreamP50Ms"]),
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
        native = _native_audio_render(ctx, cfg)
        metrics["native_audio_bake_ms"] = native["native_bake_ms"]
        metrics["native_audio_render_ms"] = native["native_render_ms"]
        memory_bytes["native_rss_max"] = int(native["native_rss_max"])
        bytes_copied += int(native["native_wav_bytes"])
        digests["native_audio_mix"] = native["native_mix_digest"]

    return SampleResult(
        engine=cfg.label,
        sample_index=sample_idx,
        primary_value=float(payload["mixP50Ms"]),
        primary_unit="ms",
        metrics=metrics,
        digests=digests,
        engine_specific_digests={"wasm_sha256": str(payload["wasmSha256"])},
        memory_bytes=memory_bytes,
        bytes_copied=bytes_copied,
        notes={"fixture": str(SPATIAL_FIXTURE.name)},
    )


BENCHMARK = SubsystemSpec(
    index=9,
    key="audio",
    name="Audio",
    primary_metric="wasm_spatial_mix_p50_ms",
    primary_unit="ms",
    lower_is_better=True,
    surfaces=["WebAssembly (SoundBank HRTF/FLAC/convolution/streamBuses)", "Native CLI (audio.inspect + audio.render)"],
    reuses=["tests/e2e/spatial-audio-wasm.mjs", "tests/fixtures/spatial-audio.json", "tests/plugins/audio.py"],
    description="Spatial HRTF + Doppler + reverb mixing, FLAC + partitioned convolution, live 20-ch worklet buses, and native WAV render.",
    check_prereqs=_check_prereqs,
    run_sample=_run_sample,
    root_cause_hint="Inspect FFT convolution, HRTF filter loop, biquad/resampler SIMD, or PCM Float32Array Wasm copies",
)

if __name__ == "__main__":
    run_standalone_suite(BENCHMARK)
