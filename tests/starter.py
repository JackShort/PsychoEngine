"""No explicit template, project content, or test-only runtime."""
import argparse
import json
from pathlib import Path
import sys
import uuid

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
from author import Client, root


def main():
    args = argparse.ArgumentParser()
    args.add_argument("--out", type=Path, required=True)
    args.add_argument("--engine", type=Path, default=root / "target/release/engine")
    flags = args.parse_args()
    folder = flags.out.resolve()
    folder.mkdir(parents=True, exist_ok=True)
    path = folder / "game"
    client = Client(flags.engine.resolve(), folder / "controller")
    receipt = client("project.create", path=str(path), name="First Light", id="morning", requestKey="create")
    assert receipt["template"] == "blank", receipt
    client.session = client("session.open", project=str(path), requestKey="open")["session"]
    source = client("ui.read")["source"]
    assert "function view(" in source["jsx"] and "function handle(" in source["jsx"]
    tree = client("ui.test", timeMs=0, inputs=[dict(type="wait",atMs=800),dict(type="key", key="Enter", atMs=900)])
    assert any(c["name"] == "start" for c in tree["commands"]), tree["commands"]
    assert [n["id"] for n in client("scene.query",fields=["id"])["rows"]] == ["camera"]
    run = client("run.start", seat=0, requestKey="start")["run"]
    state = client("run.step",run=run,ticks=60,expectedTick=0,requestKey="step")
    assert state["tick"] == 60
    client("run.stop",run=run,expectedTick=60,requestKey="stop")
    job = client("build.create", revision=receipt["revision"], requestKey=str(uuid.uuid4()))
    build = client("job.wait", job=job["id"])
    assert build["state"] == "succeeded",build
    bid = build["build"]
    check = client("build.verify",build=bid)
    client("export.web", build=bid, path="dist/"+bid, requestKey=bid)
    export = path / "dist" / bid
    manifest = json.loads((export/"manifest.json").read_text())
    assert "interface.pui" in manifest["files"],list(manifest["files"])
    report = dict(project=str(path), build=bid, export=str(export), session=client.session,
                  verification=check, revision=receipt["revision"], controls=tree["commands"],
                  headless=state["digest"])
    (folder/"author.json").write_text(json.dumps(report,indent=2))
    print("Blank project verified",bid,report["headless"])


if __name__ == "__main__":
    main()
