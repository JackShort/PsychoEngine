"""Open the authored and original arcade shells with the stock player and a real worker."""
from argparse import ArgumentParser
from pathlib import Path
import os
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
from author import Client, await_build, workplace


def export(client, folder):
    # Without an authored interface the player selects the original page.
    # Start a new project history, independent of the template's UI revision.
    template = folder / "blank"
    project = folder / "arcade"
    client("project.create", path=str(template), template="blank", requestKey="template")
    shutil.copytree(template, project, ignore=shutil.ignore_patterns(".engine", "ui"))
    return publish(client, project), publish(client, template)


def publish(client, project):
    opened = client("session.open", project=str(project), requestKey="open-" + project.name)
    client.session = opened["session"]
    try:
        started = client("build.create", revision=opened["revision"], requestKey="build-" + project.name)
        job = await_build(client, started)
        assert job["state"] == "succeeded", job
        client("export.web", build=job["build"], path="dist/web", requestKey="web-" + project.name)
        return project / "dist/web"
    finally:
        client("session.close", requestKey="close-" + project.name)


def main():
    parser = ArgumentParser()
    binary = "engine.exe" if os.name == "nt" else "engine"
    parser.add_argument("--engine", type=Path, default=ROOT / "target/release" / binary)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    with workplace(args.out, "arcade-page-") as work:
        client = Client(args.engine.resolve(), work / "sessions")
        client.env["ENGINE_RESIDENT"] = "0"
        original, authored = export(client, work)
        subprocess.run(
            ["node", Path(__file__).with_name("arcade-page.mjs"), original, authored], check=True, timeout=240
        )


if __name__ == "__main__":
    main()
