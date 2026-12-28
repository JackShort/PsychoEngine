"""ER-161. Verify that the frozen simulation controls raster and path-traced meshes."""
import sys

from engine_fixture import ROOT, fixture
from destruction_pause import prepare

sys.path.insert(0, str(ROOT / "tests/e2e"))
from output_switch import png


def verify(p, revision, trace):
    # Hold the lens fixed, independent of the game's moving inspection camera.
    # This distinguishes actual falling geometry from a change in viewpoint.
    mode = "trace" if trace else "raster"
    options = dict(pathTrace=dict(samples=2, bounces=0)) if trace else {}
    frames = []
    for tick in (0, 30, 143, 263, 341):
        result = p.call(
            "render.capture", revision=revision, requestKey=f"{mode}-{tick}",
            backend="native", tick=tick, resolution=[480, 270],
            camera=dict(eye=[0, 15, 36], target=[0, 10, 0], fov=52), **options,
        )
        assert result["tick"] == tick and result["backend"] == "native", result
        if trace:
            report, = result["pathTrace"]
            assert report["samples"] == 2 and report["models"] > 0, report
        width, height, channels, pixels = png(p.root / ".engine/evidence" / result["image"]["digest"])
        assert (width, height) == (480, 270) and channels in (3, 4)
        frames.append(bytes(v for row in pixels for v in row))

    # An exposure can differ by a few quantization levels with the same pose.
    # Compare the first fall, two independent holds, then the resumed collapse.
    changes = [sum(abs(a - b) > 8 for a, b in zip(left, right))
               for left, right in zip(frames, frames[1:])]
    assert changes[0] > 5000 and changes[-1] > 20000, (mode, changes)
    assert max(changes[1:3]) < 100, (mode, changes)
    if trace:
        assert frames[1] == frames[2] == frames[3], "paused path-traced geometry moved"
    print(mode, "changed channels", changes)


if __name__ == "__main__":
    with fixture("destruction-geometry") as (project, _):
        revision = prepare(project)
        for trace in (False, True):
            verify(project, revision, trace)
