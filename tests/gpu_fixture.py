"""Shared public CLI and sealed static renderer proof helpers."""
import hashlib
import json
from pathlib import Path
import sys
import uuid

sys.path.insert(0, str(Path(__file__).resolve().parents[1]/"scripts"))
from author import Client, root, record, await_build


def key():
    return str(uuid.uuid4())


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def build(client, project, revision, report):
    client("workspace.sync",base=revision,requestKey=key())
    job = client("build.create",revision=revision,requestKey=key())
    item = await_build(client, job)
    assert item["state"]=="succeeded",item
    bid = item["build"]
    verified = client("build.verify",build=bid)
    assert verified["verified"]>8,verified
    folder = project/".engine/builds"/bid
    path = next(folder.rglob("world.json")).parent
    return dict(build=bid,revision=revision,verified=verified["verified"],
                client=path.relative_to(folder).as_posix(),playerSha256=digest(path/"player_bg.wasm"),
                manifests={p["id"]:hashlib.sha256(json.dumps(p["manifest"],sort_keys=True,
                              separators=(",",":")).encode()).hexdigest() for p in report["plugins"]},
                order=report["gpuOrder"])
