"""Build a local, self-contained Audio package with the public authoring SDK."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys

HERE = Path(__file__).resolve().parent
ENGINE = HERE.parents[1]
sys.path.insert(0, str(ENGINE / "scripts"))
import release_env
CACHE = ENGINE / "target" / "audio-cook"
WAV = "audio/wav"
JSON = "application/json"
PNG = "image/png"


def read(path):
    return json.loads((HERE / path).read_bytes())


def methods():
    shared = dict(entry="bin/cook.wasm", outputs=[WAV, JSON, PNG],
                  limits=dict(fuel=4_000_000_000, memoryPages=4096))
    return {
        "arrange": dict(**shared, inputs=[WAV, JSON],
                        description="Compile a beat-synchronous score and room acoustics with optional Doppler for sustained emitters into a gameplay library and play.audio graphs. Returns a pinned arrangement source for plugin.apply.",
                        example=read("examples/hall.json")),
        "describe": dict(**shared, inputs=[],
                         description="List recipe operators, DSP nodes, units, limits and runnable synthesis, editing and continuous voice examples.",
                         example={}),
        "validate": dict(**shared, inputs=[WAV, JSON],
                         description="Check hashes, headers, ranges, graph references, frame limits and active order without rendering PCM.",
                         example=read("examples/chord.json")),
        "edit": dict(**shared, inputs=[WAV, JSON],
                     description="Edit WAVs on a 48 kHz stereo frame clock. Use repairClicks for reviewed short ranges. Save the source with plugin.apply and bake with plugin.bake. Replay or branch with input recipe. The example expects a take WAV of at least 45600 frames.",
                     example=read("examples/loop.json")),
        "analyze": dict(**shared, inputs=[WAV],
                        description="Measure one WAV or compare two. Use output and compare for explicit source IDs. Set scanClicks:true to localize brief impulses. Returns PCM16, waveform and spectrogram PNGs and loudness, clipping, loop and spectrum data.",
                        example=dict(output="after", compare="before"))
    }


def run(out):
    out = Path(out).resolve()
    dest = out / "bin"
    dest.mkdir(parents=True, exist_ok=True)
    env = dict(os.environ, CARGO_TARGET_DIR=str(CACHE))
    env.setdefault("CARGO_BUILD_JOBS", "2")
    subprocess.run(["cargo", "build", "--offline", "--release", "--locked", "--lib",
                    "--target", "wasm32-unknown-unknown"], cwd=HERE / "cook", env=release_env.for_cargo(env, wasm=True), check=True)
    shutil.copyfile(CACHE / "wasm32-unknown-unknown/release/audio_edit.wasm", dest / "cook.wasm")
    release_env.verify(dest / "cook.wasm")
    examples = ["examples/glass.json", "examples/play.psy", "examples/loop.json", "examples/chord.json", "examples/hall.json", "examples/hall.psy", "examples/install.psy"]
    files = ["README.md", "editing.md", "synthesis.md", "arrangements.md", "dsp.json", "tests/cases.json", "examples/probe.psy", "examples/flyby.json", "examples/flyby.psy", *examples]
    files.extend(["examples/clicks.json", "examples/clicks.psy", "clicks.md", "LICENSE", "THIRD-PARTY-NOTICES.txt"])
    if out != HERE:
        for f in files:
            (out / f).parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(HERE / f, out / f)
    manifest = dict(abi=2, profile="simulation-v2", version="0.3.2",
                    targets=["headless", "web"], imports=[], capabilities=["audio.dsp"],
                    simulation=dict(stateBytes=0), dsp=read("dsp.json"),
                    limits=dict(fuel=0, memoryPages=0, hostCalls=0, outputs=0))
    meta = dict(schema=1, id="audio", version=manifest["version"], engine=">=0.1.0, <0.3.0",
                title="Audio", description="Edit WAVs, repair loops, analyze mixes, design instruments and compile adaptive scores and room acoustics.",
                targets=manifest["targets"], license="MIT", permissions=manifest["capabilities"],
                dependencies={}, capabilities=["audio.edit", "audio.analyze", "audio.synthesize", "audio.arrange", "audio.acoustics"],
                resources=manifest["limits"], docs="README.md", examples=["examples/probe.psy"], tests=["tests/cases.json"],
                files=sorted(set([*files, "bin/cook.wasm"])), wasm=dict(manifest=manifest),
                authoring=dict(version=1, tools=methods()))
    (out / "plugin.json").write_text(json.dumps(meta, indent=2) + "\n")
    return meta


if __name__ == "__main__":
    cli = argparse.ArgumentParser()
    cli.add_argument("--out", type=Path, default=CACHE / "package")
    run(cli.parse_args().out)

