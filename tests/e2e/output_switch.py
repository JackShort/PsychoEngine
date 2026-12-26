"""Switch the display output while a game runs, in Chromium and the desktop player.

    python3 tests/e2e/output_switch.py [--out target/output-switch] [--desktop]

Authors tests/fixtures/output-switch.venom, whose game screen has three
buttons that send the platform's `output` command. tests/e2e/output-switch.mjs
drives the shipped page. With --desktop the exported player presses the
same buttons through --script: a scripted run starts in SDR, then HDR,
SDR and auto, each with the game still playing, and the last choice is
stored for the next start. Then the same HDR picture through linear scRGB,
the color space Direct3D 12 and most Vulkan drivers offer, which
PSYCHOENGINE_HDR_ENCODING=linear selects where Metal offers both. Writes
switch.json and, with --desktop, desktop.json into the output folder.
"""
from pathlib import Path
import argparse, json, os, struct, subprocess, sys, zlib
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from author import Client, root

FIXTURE = root / "tests/fixtures/output-switch.venom"


def authored(out, engine):
    receipt = out / "author.json"
    if not receipt.exists() or not json.loads(receipt.read_text()).get("complete"):
        subprocess.run([sys.executable, "-B", str(root / "scripts/author.py"), str(FIXTURE), "--out", str(out),
                        "--engine", str(engine)], check=True, cwd=root, timeout=900)
    return json.loads(receipt.read_text())


def png(path):
    """8-bit RGB or RGBA rows of a PNG, as one flat bytes object a pixel at a time."""
    data = path.read_bytes()
    pos, idat, head = 8, b"", None
    while pos < len(data):
        size, kind = struct.unpack(">I4s", data[pos:pos + 8])
        body = data[pos + 8:pos + 8 + size]
        if kind == b"IHDR":
            head = struct.unpack(">IIBBBBB", body)
        elif kind == b"IDAT":
            idat += body
        pos += 12 + size
    width, height, depth, color = head[:4]
    assert depth == 8 and color in (2, 6), head
    n = 3 if color == 2 else 4
    raw, stride, rows, prev = zlib.decompress(idat), width * n, [], bytearray(width * n)
    for y in range(height):
        kind, line = raw[y * (stride + 1)], bytearray(raw[y * (stride + 1) + 1:(y + 1) * (stride + 1)])
        for i in range(stride):
            a = line[i - n] if i >= n else 0
            b, c = prev[i], prev[i - n] if i >= n else 0
            p = a + b - c
            pred = (0, a, b, (a + b) // 2, a if abs(p - a) <= abs(p - b) and abs(p - a) <= abs(p - c) else b if abs(p - b) <= abs(p - c) else c)[kind]
            line[i] = (line[i] + pred) & 255
        rows.append(bytes(line))
        prev = line
    return width, height, n, rows


def cells(path, across=8, down=10):
    """Mean color of each cell of a grid over the frame."""
    width, height, n, rows = png(path)
    out = []
    for gy in range(down):
        for gx in range(across):
            x0, x1, y0, y1 = gx * width // across, (gx + 1) * width // across, gy * height // down, (gy + 1) * height // down
            sums = [0, 0, 0]
            for y in range(y0, y1):
                line = rows[y]
                for ch in range(3):
                    sums[ch] += sum(line[x0 * n + ch:x1 * n:n])
            out.append([s / ((x1 - x0) * (y1 - y0)) for s in sums])
    return out


def linear(exported, out):
    """The HDR picture through encoded extended sRGB and through linear scRGB."""
    work = out / "linear"
    rows = {}
    for name, env in (("encoded", {}), ("linear", {"PSYCHOENGINE_HDR_ENCODING": "linear"})):
        run = work / name
        run.mkdir(parents=True, exist_ok=True)
        for stale in run.glob("*.*"):
            stale.unlink()
        steps = [{"wait": {"phase": "menu"}}, {"wait": {"frames": 10}}, {"tap": "Enter"}, {"wait": {"phase": "playing"}},
                 {"wait": {"frames": 200}}, {"capture": "frame.png"}, {"inspect": "state.json"}, {"exit": True}]
        (run / "script.json").write_text(json.dumps(steps))
        proc = subprocess.run([exported["executable"], "--size", "960x540", "--audio", "null", "--output", "hdr",
                               "--data", str(run / "data"), "--script", str(run / "script.json")],
                              capture_output=True, text=True, timeout=600, cwd=run, env={**os.environ, **env})
        assert not proc.returncode, proc.stderr[-4000:]
        state = json.loads((run / "state.json").read_text())
        assert not state["errors"], state["errors"]
        o = state["metrics"]["graphics"]["output"]
        rows[name] = dict(output={k: o.get(k) for k in ("mode", "format", "colorSpace", "surfaceWhite", "headroom")},
                          highlights={k: v for k, v in json.loads((run / "frame.hdr.json").read_text()).items() if k != "output"},
                          cells=cells(run / "frame.png"))
    encoded, scrgb = rows["encoded"], rows["linear"]
    assert encoded["output"]["colorSpace"] == "extended-srgb" and encoded["output"]["mode"] == "hdr", encoded["output"]
    if scrgb["output"]["colorSpace"] != "extended-srgb-linear":
        print("linear scRGB: this surface does not offer it", json.dumps(scrgb["output"]))
        return dict(offered=False, encoded=encoded["output"], linear=scrgb["output"])
    # macOS scRGB is relative: SDR white is 1, as on the encoded surface.
    assert scrgb["output"]["surfaceWhite"] == 1, scrgb["output"]
    # Lit boxes wander by about a code between two runs of one encoding;
    # the interface's antialiased edges blend in linear light on scRGB.
    worst = max(abs(a - b) for p, q in zip(encoded["cells"], scrgb["cells"]) for a, b in zip(p, q))
    assert worst <= 3, worst
    peaks = encoded["highlights"]["peak"], scrgb["highlights"]["peak"]
    assert abs(peaks[0] - peaks[1]) <= .03 * peaks[0], peaks
    above = encoded["highlights"]["aboveWhite"], scrgb["highlights"]["aboveWhite"]
    assert abs(above[0] - above[1]) <= .002, above
    result = dict(offered=True, worstCell=round(worst, 2), encoded={**encoded["output"], **encoded["highlights"]},
                  linear={**scrgb["output"], **scrgb["highlights"]})
    print("linear scRGB", json.dumps(dict(worstCell=result["worstCell"], peaks=peaks, aboveWhite=above)))
    return result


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
    # A display in its standard range can offer no extended format, as on
    # Windows with HDR off. The player must then stay in SDR and say why.
    flat = "the surface has no extended-range format"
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
    assert rows["start"]["output"]["mode"] == "sdr" and rows["sdr"]["output"] == rows["start"]["output"]
    extended = rows["hdr"]["output"]["reason"] != flat
    assert rows["hdr"]["output"]["mode"] == ("hdr" if extended else "sdr"), rows["hdr"]
    assert rows["hdr"]["output"]["format"] == ("Rgba16Float" if extended else rows["start"]["output"]["format"])
    # Auto follows the display; on this Mac's XDR panel that is HDR.
    high = rows["auto"]["output"]["displayRange"] == "high"
    assert rows["auto"]["output"]["mode"] == ("hdr" if high else "sdr"), rows["auto"]
    # macOS reports the current EDR headroom, which climbs once a window
    # presents extended values; the player re-reads it and follows.
    later = read("hdr-later.json")["metrics"]["graphics"]["output"]
    rows["hdr"]["later"] = {k: later[k] for k in ("mode", "headroom", "targetHeadroom", "headroomSource")}
    assert later["mode"] == rows["hdr"]["output"]["mode"] and later["targetHeadroom"] >= rows["hdr"]["output"]["targetHeadroom"], later
    if (work / "hdr.hdr.json").exists():
        rows["hdr"]["highlights"] = {k: v for k, v in read("hdr.hdr.json").items() if k != "output"}
    # The last choice opens the next start (the player's store keeps one file a key).
    stored = (data / "storage/game.renderer.output.json").read_text()
    assert stored == "auto", stored
    result = dict(build=receipt["build"], stored=stored, device=read("auto.json")["metrics"]["graphics"]["device"], steps=rows,
                  linear=linear(exported, out) if extended else dict(offered=False, reason=flat))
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
    subprocess.run(["node", "tests/e2e/output-switch.mjs", receipt["export"], str(out / "switch.json")],
                   cwd=root, check=True, timeout=900)
    if args.desktop:
        c = Client(args.engine.resolve(), out / "state")
        c.session = receipt["session"]
        desktop(c, receipt, out)


if __name__ == "__main__":
    main()
