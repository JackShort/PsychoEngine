"""Graphics backends of an exported desktop game: which one draws, what follows a failure, and how the player stops.

On Windows an export must play on Vulkan and on Direct3D 12 with nothing added by hand, and its second
start on Direct3D 12 must reuse the shaders of the first. A backend that fails gives way to the other, in
both orders. Without dxcompiler.dll a 3D game must leave Direct3D 12 at once. With no backend left, on any
system, the player must stop soon and name each reason.

Needs a player built by scripts/native.sh. DESKTOP_PLAYER names another one.
DESKTOP_PROOF names a file for the report. It opens windows.
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "plugins"))
from engine_fixture import fixture
from desktop_player import PLAYER, author, sha256

DXC = ("dxcompiler.dll", "dxil.dll")
MENU = [{"wait": {"phase": "menu"}}, {"wait": {"frames": 10}}, {"inspect": "menu.json", "capture": "menu.png"}]
PLAY = [{"tap": "Enter"}, {"wait": {"phase": "playing"}}, {"wait": {"tick": 60}}, {"inspect": "play.json", "capture": "play.png"}]


def start(work, binary, timeout, steps=MENU + PLAY, **env):
    """Run the exported game once. Returns its process, the time taken and the last state it wrote."""
    work.mkdir(parents=True)
    (work/"script.json").write_text(json.dumps([*steps, {"exit": True}]))
    clean = {k: v for k, v in os.environ.items() if not k.startswith(("WGPU_", "PSYCHOENGINE_BACKEND", "PSYCHOENGINE_SHADER"))}
    begun = time.monotonic()
    proc = subprocess.run([str(binary), "--size", "640x360", "--audio", "null", "--data", str(work/"data"), "--script", str(work/"script.json")],
                          capture_output=True, text=True, errors="replace", timeout=timeout, cwd=work, env={**clean, **env})
    seconds = round(time.monotonic()-begun, 1)
    state = next((json.loads((work/n).read_text()) for n in ("play.json", "menu.json") if (work/n).is_file()), None)
    return proc, seconds, state


def drew(run, backend, failed=()):
    """The run played to its end on `backend`, after the `failed` ones."""
    proc, seconds, state = run
    assert not proc.returncode, proc.stderr[-3000:]
    assert state["phase"] == "playing" and not state["errors"], state["errors"]
    device = state["metrics"]["graphics"]["device"]
    assert device["backend"] == backend, (device, proc.stderr[-2000:])
    assert [f["backend"] for f in device["failedBackends"]] == list(failed), device["failedBackends"]
    launch = state["startup"]["launch"]
    return dict(seconds=seconds, firstFrameMs=round(launch["firstFrameMs"]), pipelinesMs=round(launch["stagesMs"]["pipelines"]),
                compiler=device.get("shaderCompiler"), rayQueries=device["rayQueries"], half=device["f16Enabled"])


def stopped(run, *reasons):
    """The run ended by itself with an error that holds each reason."""
    proc, seconds, state = run
    assert proc.returncode and state is None, (proc.returncode, state and state["phase"])
    for reason in ("The graphics could not start.", *reasons):
        assert reason in proc.stderr, (reason, proc.stderr[-3000:])
    return dict(seconds=seconds, message=proc.stderr[proc.stderr.rindex("The graphics could not start."):].strip())


def windows(p, folder, binary, receipt):
    report = {}
    files = {n: folder/n for n in DXC if (folder/n).is_file()}
    assert DXC[0] in files, "the player has no dxcompiler.dll. scripts/native.sh takes it from the Windows SDK or PSYCHOENGINE_DXC_DIR"
    assert receipt["shaderCompiler"] == {n: sha256(f.read_bytes()) for n, f in files.items()}, receipt
    assert "shader compiler" in (folder/"THIRD-PARTY-NOTICES.txt").read_text(encoding="utf-8")
    cache = p.temp/"shaders"
    run = lambda name, program=binary, timeout=240, **env: start(p.temp/"runs"/name, program, timeout, PSYCHOENGINE_SHADER_CACHE=str(cache), **env)

    report["vulkan"] = drew(run("vulkan", WGPU_BACKEND="vulkan"), "Vulkan")
    assert not cache.exists() or not list(cache.rglob("*.dxil")), "Vulkan does not use DXC"
    first = report["dx12First"] = drew(run("dx12-first", WGPU_BACKEND="dx12"), "Dx12")
    kept = {f for f in cache.rglob("*") if f.is_file()}
    assert first["compiler"] == "DXC" and kept, first
    again = report["dx12Again"] = drew(run("dx12-again", WGPU_BACKEND="dx12"), "Dx12")
    assert again["pipelinesMs"] < first["pipelinesMs"]/2, (first, again)
    assert kept == {f for f in cache.rglob("*") if f.is_file()}, "a second start compiled other shaders"

    # Each order of failure. The shaders that reach the driver are broken on purpose.
    report["vulkanFails"] = drew(run("vulkan-fails", PSYCHOENGINE_BACKEND_FAIL="vulkan"), "Dx12", ["Vulkan"])
    report["dx12Fails"] = drew(run("dx12-fails", WGPU_BACKEND="dx12", PSYCHOENGINE_BACKEND_FAIL="dx12"), "Vulkan", ["Direct3D 12"])

    # A copy of the game without the compiler.
    bare = p.temp/"bare"
    shutil.copytree(folder, bare, ignore=shutil.ignore_patterns(*DXC))
    missing = "dxcompiler.dll is not beside the player"
    got = run("no-compiler", bare/binary.name, WGPU_BACKEND="dx12")
    report["noCompiler"] = drew(got, "Vulkan", ["Direct3D 12"])
    assert missing in got[0].stderr, got[0].stderr[-2000:]
    report["noCompilerNorVulkan"] = stopped(run("nothing-left", bare/binary.name, timeout=60, PSYCHOENGINE_BACKEND_FAIL="vulkan"),
                                            "Vulkan: ", "Direct3D 12: "+missing)
    return report


if __name__ == "__main__":
    assert PLAYER.is_file(), "build the desktop player with scripts/native.sh"
    with fixture("desktop-backends") as (p, _):
        p.env["ENGINE_NATIVE_PLAYER"] = str(PLAYER)
        p.export(author(p))
        receipt = p.call("export.native", build=p.build, path="dist/desktop", requestKey="native")
        folder, binary = Path(receipt["path"]), Path(receipt["executable"])
        report = windows(p, folder, binary, receipt) if os.name == "nt" else {}
        work = p.temp/"runs/none"
        # Every backend of every system, so none is left.
        report["none"] = stopped(start(work, binary, 60, PSYCHOENGINE_BACKEND_FAIL="vulkan,dx12,metal,gl"),
                                 *(["Vulkan: ", "Direct3D 12: "] if os.name == "nt" else []))
        assert report["none"]["seconds"] < 30, report["none"]
        saved = list((work/"data").rglob("last-error.txt"))
        assert len(saved) == 1 and "The graphics could not start." in saved[0].read_text(encoding="utf-8"), saved
        if "DESKTOP_PROOF" in os.environ:
            Path(os.environ["DESKTOP_PROOF"]).write_text(json.dumps(report, indent=2)+"\n")
        print(json.dumps(report))
