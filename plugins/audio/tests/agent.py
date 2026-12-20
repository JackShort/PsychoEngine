"""Exercise the Audio package only through public engine calls."""
import base64
import hashlib
import io
import json
import math
import os
from pathlib import Path
import struct
import sys
import wave

PLUGIN = Path(__file__).resolve().parents[1]
ENGINE = PLUGIN.parents[1]
CACHE = ENGINE / "target" / "audio-cook"
# The launcher and authored scene always use the same runtime resources.
HOME = Path(os.environ.get("AUDIO_TEST_HOME", ENGINE)).resolve()

def fingerprint(binary):
    executable = Path(binary).resolve()
    for root in (executable.parent, executable.parent.parent.parent):
        if (root/"sdk.json").is_file() and executable in (root/"pe",root/"engine",root/"target/release/engine"):
            return digest((root/("bin/pe" if (root/"bin/pe").is_file() else "bin/outer-engine")).read_bytes())
    return digest(executable.read_bytes())

def home(p, client):
    if (HOME/"sdk.json").is_file():
        assert client.resolve() == (HOME/"target/client").resolve()
        root = HOME
    else:
        root = p.out/"home"
        (root/"target").mkdir(parents=True, exist_ok=True)
        (root/"target/client").symlink_to(client.resolve(), target_is_directory=True)
        for folder in ("web","tests","tools"):
            (root/folder).symlink_to(HOME/folder,target_is_directory=True)
    p.call.env["ENGINE_HOME"] = str(root)

sys.path.insert(0, str(HOME / "tests/plugins"))
from gpu_fixture import Client, key

def read(path):
    return json.loads(path.read_bytes())

def save(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value, indent=2) + "\n")

def digest(data):
    return hashlib.sha256(data).hexdigest()

def tone(frames=48000, rate=48000, hz=440, channels=2, rich=False):
    """Original deterministic signal. The two channels are never summed."""
    dest = io.BytesIO()
    data = bytearray()
    with wave.open(dest, "wb") as out:
        out.setnchannels(channels)
        out.setsampwidth(2)
        out.setframerate(rate)
        for i in range(frames):
            t = i / rate
            frame = []
            for c in range(channels):
                x = math.sin(math.tau * hz * t + c * 0.3)
                if rich:
                    ring = math.exp(-6 * (t * 3 % 1))
                    sweep = math.tau*(180*t + 900*t*t)
                    x = (0.5 * math.sin(sweep + 0.12*c) + ring * (0.2*x +
                         0.20*math.sin(2.12*sweep) + 0.06*math.sin(3.96*sweep)))
                    x *= min(1, i / 360, (frames-i-1) / 4800)
                frame.append(round(x * 18000))
            data.extend(struct.pack("<"+"h"*channels,*frame))
        out.writeframes(data)
    return dest.getvalue()

def artifact(c, item):
    data = bytearray()
    while len(data) < item["bytes"]:
        row = c("artifact.read", id=item["id"], offset=len(data), bytes=262144)
        assert row["encoding"] == "base64" and row["data"]
        data.extend(base64.b64decode(row["data"], validate=True))
    assert digest(data) == item["metadata"]["sha256"]
    return bytes(data)

def reject(error, c, op, **params):
    try:
        c(op, **params)
    except RuntimeError as exc:
        assert error in str(exc), (error, str(exc))
    else:
        raise AssertionError(f"expected {error} for {op}")

class Project:
    def __init__(self, out, package=None, binary=None, existing=False, resume=False):
        self.out = Path(out).resolve()
        self.root = self.out / "game"
        self.package = Path(package or CACHE / "package").resolve()
        self.out.mkdir(parents=True, exist_ok=True)
        c = self.call = Client(Path(binary or ENGINE / "target/release/engine").resolve(),
                               self.out/"state")
        c.env.pop("ENGINE_SOCKET", None)
        if not existing and not resume:
            assert not self.root.exists(), "use a fresh output directory"
            c("project.create", path=str(self.root), template="blank", id="soundlab", requestKey=key())
        c.session = c("session.open", project=str(self.root), branch="main",
                      capabilities=["read","stage","commit","execute","acquire"],
                      requestKey=key())["session"]
        self.base = c("session.attach")["revision"]
        release = c("plugin.package.inspect", path=str(self.package))["release"]
        assert release["permissions"] == ["audio.dsp"]
        self.sha = release["sha256"]
        if resume:
            self.rev = self.base
            return
        self.rev = c("plugin.package.install", id="audio", path=str(self.package),
                     sha256=self.sha, base=self.base, allow={"audio": ["audio.dsp"]},
                     requestKey=key())["revision"]

    def add(self, name, raw, cue=None):
        (self.root / "assets").mkdir(exist_ok=True)
        path = f"assets/{name}.wav"
        (self.root / path).write_bytes(raw)
        self.rev = self.call("asset.import", id=name, path=path, base=self.rev,
                             settings={"cue": cue or name}, distribute=True,
                             author="Audio package test", license="Original synthetic test signal",
                             requestKey=key())["revision"]
        return dict(id=name, asset=name, sha256=digest(raw))

    def cook(self, method, args, files):
        return self.call("plugin.cook", revision=self.rev, method=method, id="audio",
                         args=args, files=files, sha256=self.sha, requestKey=key())

    def apply(self, doc, result, expected=None):
        params = dict(document=doc, id="audio", base=self.rev, source=result["files"]["source"]["id"],
                      invocation=result["invocation"]["id"], requestKey=key())
        if expected:
            params["expected"] = expected
        self.rev = self.call("plugin.apply", **params)["revision"]
        row = self.call("plugin.documents", document=doc)["rows"][0]
        assert row["digest"] == result["report"]["recipeSha256"]
        return row

    def bake(self, name, result, cue=None, distribute=True, author="Audio package test",
             license="Original synthetic test signal"):
        self.rev = self.call("plugin.bake", id="audio", base=self.rev,
                             invocation=result["invocation"]["id"], product="result",
                             artifact=result["files"]["result"]["id"], asset=name, cue=cue or name,
                             author=author, license=license, distribute=distribute,
                             requestKey=key())["revision"]
        return self.rev

