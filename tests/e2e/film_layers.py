"""A sealed game's shutter samples carry the actor and fixture layers.

Use --backend native, browser or trace. Each layer must affect the actual
linear channels, and no layer may alter the recorded game or another shot.
"""
import argparse
import json
from pathlib import Path
import subprocess
import sys
import uuid

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from author import Client, root, record  # noqa: E402


def test(folder, engine, backend):
    if not (folder / "author.json").is_file():
        subprocess.run([sys.executable, "-B", root / "scripts/author.py",
                        root / "tests/fixtures/bench-courtyard.venom", "--out", folder,
                        "--engine", engine], check=True, cwd=root)
    receipt = json.loads((folder / "author.json").read_text())
    client = Client(engine, folder / "state")
    client.session = receipt["session"]

    def submit(cmd, **data):
        return client(cmd, requestKey=str(uuid.uuid4()), **data)

    def shoot(**changes):
        shot = dict(id="test", camera="camera", range=[0, 2], **changes)
        sequence = dict(version=1, title="Courtyard", sensorMm=36, aspect=[16, 9],
                        fps=[24, 1], shots=[shot])
        source = dict(build=receipt["build"], take="bench", sequence=sequence)
        sample = client("sequence.sample", **source, frames=[0, 1])
        trace = dict(pathTrace=dict(samples=2, bounces=1)) if backend == "trace" else {}
        planned = submit("film.plan", **source, **trace, width=320, height=180, temporal=1,
                         spatial=1, preset="review", warmup=2, outputs=["png", "exr"], passes=[])
        plan = planned["id"]
        selected = "native" if backend == "trace" else backend
        result = client("job.wait", job=submit("film.render", plan=plan, backend=selected)["id"], timeoutMs=180000)
        assert result["state"] == "succeeded", str(result)[:1300]
        report = result["result"]
        assert report["backend"] == selected, report
        assert report["profile"]["readbackBytes"] > 0, report
        if selected == "browser":
            assert report["profile"]["peakWasmBytes"] > 0, report
            assert report["profile"]["peakGpuBytesEstimate"] > 0, report
        if backend == "trace":
            assert "pathTrace" in report
        assert client("film.verify", plan=plan)["valid"]
        return dict(plan=plan, state=sample["stateHash"], profile=report["profile"])

    base = shoot()
    actor = shoot(actors={"runner": dict(tracks=dict(translation=[0, 1.3, 1.3], scale=[2, 2, 2],
                                                    tint=[.1, 1, .3]))})
    lamp = shoot(lights={"film_key": dict(tracks=dict(position=[0, 2, 2], linearRgb=[1, .1, .05],
                                                     lumens=18000, radius=12, scattering=.6))})
    assert actor["state"] == lamp["state"] == base["state"]
    comparisons = []
    for changed in (actor, lamp):
        diff = client("film.compare", left=base["plan"], right=changed["plan"], frames=[0, 1], decode=True)
        assert diff["sameTake"] and len(diff["rows"]) == 2, diff
        for row in diff["rows"]:
            for channel in ("png", "beauty"):
                assert not row["channels"][channel]["equalPixels"], row
        comparisons.append(diff)
    record(folder / f"layers-{backend}.json", dict(base=base, actor=actor, lamp=lamp, compare=comparisons))
    print(f"{backend} passed both linear and display layers, with unchanged gameplay")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--backend", choices=("native", "browser", "trace"), default="native")
    args = parser.parse_args()
    test(args.folder.resolve(), args.engine.resolve(), args.backend)
