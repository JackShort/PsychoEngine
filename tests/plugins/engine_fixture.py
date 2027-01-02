"""Isolated agent API checks. All authoring goes through public commands."""
from argparse import ArgumentParser
from contextlib import contextmanager
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]
# A complete small game, for the tests of exported games. It is a project folder of text files alone, so
# every checkout can export it. Its route `ring` rings the bell and `miss` does not.
BELL_YARD = ROOT / "tests/fixtures/bell-yard"


def bell_yard(project):
    """Copy that game to a new folder, without what an earlier export left in it."""
    shutil.copytree(BELL_YARD, project, ignore=shutil.ignore_patterns("dist", ".engine"))
    return project


def link_folder(link, target):
    """Link one folder to another. Windows asks for a privilege to make symlinks, but not junctions."""
    if os.name == "nt":
        import _winapi
        _winapi.CreateJunction(str(Path(target).resolve()), str(link))
    else:
        Path(link).symlink_to(target, target_is_directory=True)


def sample(doc, language):
    src = (ROOT / "docs" / (doc + ".md")).read_text()
    return src.split("```" + language + "\n")[1].split("```")[0]


class Project:
    def __init__(self, args, temp, template="blank", capabilities=None):
        self.binary = args.engine.resolve()
        self.client = args.client.resolve() if args.client else None
        self.trace = args.trace.resolve()
        self.temp = temp
        self.root = temp / "game"
        self.env = dict(os.environ, ENGINE_STATE=str(temp / "sessions"))
        self.env.pop("ENGINE_SOCKET", None)
        if self.client:
            home = temp / "engine"
            (home / "target").mkdir(parents=True)
            staged = home / "target" / "client"
            # A prepared transfer must be inside the installation. A directory
            # symlink would make the packer ignore it and recompress the module.
            if (self.client / "player.transfer").is_file():
                shutil.copytree(self.client, staged, symlinks=True)
            else:
                link_folder(staged, self.client)
            # Copies, as a film plan takes no links.
            for folder in ["web", "tests", "tools"]:
                shutil.copytree(ROOT / folder, home / folder, ignore=shutil.ignore_patterns("__pycache__", "node_modules"))
            self.env["ENGINE_HOME"] = str(home)
        self.session = None
        self.call("project.create", path=str(self.root), template=template, requestKey="new")
        grants = {"capabilities": capabilities} if capabilities is not None else {}
        self.session = self.call("session.open", project=str(self.root), requestKey="open", **grants)["session"]

    def call(self, op, reject=None, **args):
        # Tests change scenes beside the code, as the hand in Studio does
        args.setdefault("byHand", True)
        if self.session:
            args["session"] = self.session
        p = subprocess.run([self.binary, op, json.dumps(args)], capture_output=True, text=True,
                           env=self.env, cwd=ROOT, timeout=150)
        if reject is not None:
            assert p.returncode and reject in p.stdout + p.stderr, (op, p.stdout[:1000], p.stderr[:800])
            return None
        assert not p.returncode, (op, p.stdout[:1600], p.stderr[:800])
        return json.loads(p.stdout)

    def mcp(self, op, **params):
        group = op.split(".")[0]
        with subprocess.Popen([self.binary, "mcp", "--tools", group], env=self.env,
                              text=True, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as proc:
            def rpc(method, values, index=None):
                message = dict(jsonrpc="2.0", method=method, params=values)
                if index is not None:
                    message["id"] = index
                print(json.dumps(message), file=proc.stdin, flush=True)
                if index is not None:
                    return json.loads(proc.stdout.readline())["result"]
            rpc("initialize", {"protocolVersion":"2025-11-25","capabilities":{},
                               "clientInfo":{"name":group,"version":"1"}}, 1)
            rpc("notifications/initialized", {})
            result = rpc("tools/call", {"name":op.replace(".", "_"),
                         "arguments":dict(session=self.session, **params)}, 2)
            proc.stdin.close()
            assert proc.wait(15) == 0
            assert not result.get("isError"), result
            return result["structuredContent"]

    def wait_job(self, job_id):
        # A wait timeout leaves the build running. Keep the same job, and
        # bound each process below call()'s independent 150-second timeout.
        for _ in range(4):
            ready = self.call("job.wait", job=job_id, timeoutMs=90000)
            if ready["state"] not in ("queued", "running", "interrupted"):
                return ready
        raise TimeoutError(f"Job {job_id} is still {ready['state']} after four waits")

    def export(self, rev):
        job = self.call("build.create", revision=rev, requestKey="build")
        ready = self.wait_job(job["id"])
        assert ready["state"] == "succeeded", ready
        assert self.call("build.verify", build=ready["build"])["verified"] > 8
        self.call("export.web", build=ready["build"], path="dist/test", requestKey="export")
        self.build = ready["build"]
        self.dist = self.root / "dist/test"
        self.base = next(self.dist.rglob("world.json")).parent
        return self.base

    def node(self, script, *params, env=None):
        """Run a script beside this file, or module source given as text."""
        source = ["--input-type=module", "-e", script] if "\n" in script else [ROOT/"tests/plugins"/script]
        proc = subprocess.run(["node", *source, *params],
                              env=env or self.env, text=True, capture_output=True,
                              cwd=ROOT, timeout=180)
        assert not proc.returncode, (proc.stdout[-1200:], proc.stderr[-4000:])
        return proc.stdout.strip()

    def compare(self, run):
        ledger = self.call("run.recording", run=run)["recording"]
        record = self.temp/"recording.json"
        record.write_text(json.dumps(ledger))
        native = dict(self.env, TRACE=str(self.trace), CLIENT=str(self.base))
        result = self.node("trace.mjs", self.base, record, env=native)
        assert ledger["digest"] in result, result
        return result


@contextmanager
def fixture(name,template="blank",capabilities=None,client=None):
    """An engine and a new project. `client` is the web player for a test that cannot do without one."""
    parser = ArgumentParser()
    parser.add_argument("--engine", type=Path, default=ROOT/"target/release/engine")
    parser.add_argument("--trace", type=Path, default=ROOT/"target/release/engine")
    parser.add_argument("--client", type=Path, default=client)
    parser.add_argument("--browser", action="store_true")
    args = parser.parse_args()
    if args.browser and not args.client:
        parser.error("--browser needs --client")
    # Project work may contain temporary symlinks. Never put those
    # inside an immutable SDK whose inventory may be verified mid-test.
    parent=os.environ.get("ENGINE_TEST_ROOT")
    if not parent and not (ROOT/"sdk.json").is_file():
        parent=ROOT/"target"
    with tempfile.TemporaryDirectory(dir=parent, prefix=name+"-") as folder:
        yield Project(args, Path(folder), template, capabilities), args.browser
