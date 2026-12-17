"""Author a fixed-bank study for paired illumination, edits and cuts."""
import argparse
from pathlib import Path
from browser import PRESETS, ROOT, Project, digest, observe, read, source, stage, write


def authored():
    # The same ordinary preset used by the harbour flight. Freeze its shape
    # clock and advection. Each subsequent comparison changes one control.
    data = read(PRESETS / "harbour.json")
    data["cloud"].update(deformation=0, drift=[0, 0, 0])
    data["configure"]["layers"] = 1
    edits = [(4, dict(center=[89, 36, 0])), (6, dict(erosion=.83)),
             (8, dict(erosion=.42)), (10, dict(deformation=.34)),
             (12, dict(deformation=0)), (14, dict(center=[0, 36, 0]))]
    for tick, fields in edits:
        data["tracks"].append(dict(section="cloud", start=tick, ticks=0,
                                   ease="cut", switchTick=tick, fields=fields))
    data["tracks"].sort(key=lambda track: track["start"])
    return data


def export(folder, package):
    folder.mkdir(parents=True)
    p = Project(folder)
    data = authored()
    manifest = read(package / "plugin.json")
    assert digest(package / "plugin.json") == digest(ROOT / "plugin.json")
    rev = p.call("plugin.package.install", base=stage(p, data), path=str(package),
                 allow={"atmosphere": manifest["permissions"]}, requestKey="add")["revision"]
    rev = source(p, rev, data, True)
    run, rows = observe(p, rev, "bank", [2, 4, 6, 8, 10, 11, 12, 14])
    dist = p.export(rev, "bank")
    write(folder / "bank.json", dict(preset=data, root=str(dist), build=p.build, revision=rev,
          manifest=digest(package / "plugin.json"), guest=digest(package / "lib/atmosphere.wasm"),
          observations=rows, recording=p.call("run.recording", run=run)["recording"]))


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("out", type=Path)
    parser.add_argument("--package", type=Path, default=ROOT)
    args = parser.parse_args()
    export(args.out.resolve(), args.package.resolve())
