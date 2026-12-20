"""Switch the display output while a game runs, in Chromium and the desktop player.

    python3 tests/output_switch.py [--out target/output-switch] [--desktop]

Authors tests/fixtures/output-switch.psy, whose game screen has three
buttons that send the platform's `output` command. tests/output-switch.mjs
drives the shipped page. With --desktop the exported player presses the
same buttons through --script: a scripted run starts in SDR, then HDR,
SDR and auto, each with the game still playing, and the last choice is
stored for the next start. Writes switch.json and, with --desktop,
desktop.json into the output folder.
"""
from pathlib import Path
import argparse, json, subprocess, sys
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
from author import Client, root

FIXTURE = root / "tests/fixtures/output-switch.psy"


def authored(out, engine):
    receipt = out / "author.json"
    if not receipt.exists() or not json.loads(receipt.read_text()).get("complete"):
        subprocess.run([sys.executable, "-B", str(root / "scripts/author.py"), str(FIXTURE), "--out", str(out),
                        "--engine", str(engine)], check=True, cwd=root, timeout=900)
    return json.loads(receipt.read_text())


def desktop(c, receipt, out):
    exported = c("export.native", build=receipt["build"], path="dist/desktop", requestKey="output-switch-native")
    work = out / "desktop"
    work.mkdir(exist_ok=True)
    for stale in work.glob("*.json"):
        stale.unlink()
    settle = {"wait": {"frames": 45}}
    steps = [{"wait": {"phase": "menu"}}, {"wait": {"frames": 10}}, {"tap": "Enter"}, {"wait": {"phase": "playing"}},
             {"wait": {"frames": 40}}, {"inspect": "start.json"}, {"capture": "start.png"},
             {"press": "out-hdr"}, settle, {"inspect": "hdr.json"}, {"capture": "hdr.png"},
             {"wait": {"frames": 150}}, {"inspect": "hdr-later.json"},
             {"press": "out-sdr"}, settle, {"inspect": "sdr.json"}, {"capture": "sdr.png"},
             {"press": "out-auto"}, settle, {"inspect": "auto.json"}, {"capture": "auto.png"}, {"exit": True}]
    (work / "script.json").write_text(json.dumps(steps))
    data = work / "data"
    proc = subprocess.run([exported["executable"], "--size", "960x540", "--audio", "null", "--data", str(data),
                           "--script", str(work / "script.json")], capture_output=True, text=True, timeout=600, cwd=work)
    assert not proc.returncode, proc.stderr[-4000:]
    read = lambda name: json.loads((work / name).read_text())
    rows = {}
    for name, requested in (("start", "sdr"), ("hdr", "hdr"), ("sdr", "sdr"), ("auto", "auto")):
        state = read(name + ".json")
        assert not state["errors"], state["errors"]
        assert state["phase"] == "playing", (name, state["phase"])
        o = state["metrics"]["graphics"]["output"]
        assert o["requested"] == requested, (name, o)
        rows[name] = dict(tick=state["tick"], output={k: o.get(k) for k in (
            "requested", "mode", "reason", "displayRange", "format", "colorSpace", "headroom", "targetHeadroom",
            "headroomSource", "surfaceBytes")}, sidecar=(work / (name + ".hdr.json")).exists())
        # An extended frame keeps its highlights beside the PNG; an SDR frame has none.
        assert rows[name]["sidecar"] == (o["mode"] == "hdr"), (name, o["mode"])
    ticks = [rows[n]["tick"] for n in ("start", "hdr", "sdr", "auto")]
    assert ticks == sorted(ticks) and len(set(ticks)) == 4, ticks
    assert rows["start"]["output"]["mode"] == "sdr" and rows["hdr"]["output"]["mode"] == "hdr"
    assert rows["hdr"]["output"]["format"] == "Rgba16Float" and rows["sdr"]["output"] == rows["start"]["output"]
    # Auto follows the display; on this Mac's XDR panel that is HDR.
    high = rows["auto"]["output"]["displayRange"] == "high"
    assert rows["auto"]["output"]["mode"] == ("hdr" if high else "sdr"), rows["auto"]
    # macOS reports the current EDR headroom, which climbs once a window
    # presents extended values; the player re-reads it and follows.
    later = read("hdr-later.json")["metrics"]["graphics"]["output"]
    rows["hdr"]["later"] = {k: later[k] for k in ("mode", "headroom", "targetHeadroom", "headroomSource")}
    assert later["mode"] == "hdr" and later["targetHeadroom"] >= rows["hdr"]["output"]["targetHeadroom"], later
    if (work / "hdr.hdr.json").exists():
        rows["hdr"]["highlights"] = {k: v for k, v in read("hdr.hdr.json").items() if k != "output"}
    # The last choice opens the next start (the player's store keeps one file a key).
    stored = (data / "storage/game.renderer.output.json").read_text()
    assert stored == "auto", stored
    result = dict(build=receipt["build"], stored=stored, device=read("auto.json")["metrics"]["graphics"]["device"], steps=rows)
    (out / "desktop.json").write_text(json.dumps(result, indent=2))
    print("desktop switch", json.dumps({n: (r["tick"], r["output"]["mode"], r["output"]["headroom"]) for n, r in rows.items()}))
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--out", type=Path, default=root / "target/output-switch")
    parser.add_argument("--desktop", action="store_true")
    args = parser.parse_args()
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=True)
    receipt = authored(out, args.engine.resolve())
    subprocess.run(["node", "tests/output-switch.mjs", receipt["export"], str(out / "switch.json")],
                   cwd=root, check=True, timeout=900)
    if args.desktop:
        c = Client(args.engine.resolve(), out / "state")
        c.session = receipt["session"]
        desktop(c, receipt, out)


if __name__ == "__main__":
    main()
