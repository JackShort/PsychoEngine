"""Assemble a game through the public agent protocol, verify and export it."""
from pathlib import Path
import argparse
import contextlib
import hashlib
import json
import os
import re
import shutil
import subprocess
import tempfile
import time
import uuid

root = Path(__file__).resolve().parents[1]


def program_file(path):
    """The file a program path names. Windows starts it without .exe but does not read it so."""
    path = Path(path)
    full = path.with_name(path.name + ".exe")
    return full if os.name == "nt" and not path.is_file() and full.is_file() else path


def deep(path):
    """A folder in the spelling that has no limit of 260 characters on Windows, if files in it may pass it."""
    path = Path(path).resolve()
    if os.name != "nt" or len(str(path)) < 120 or str(path).startswith("\\\\"):
        return path
    return Path("\\\\?\\" + str(path))


@contextlib.contextmanager
def workplace(out, prefix, keep=False):
    """The folder a test writes to: `out`, or a new one in `target`, which goes when the test passes."""
    path = out.resolve() if out else Path(tempfile.mkdtemp(dir=root / "target", prefix=prefix))
    path.mkdir(parents=True, exist_ok=True)
    yield path
    if not out and not keep:
        shutil.rmtree(path)
        print("Passed and removed", path.name + ". --out keeps the results.")


class Client:
    """Runs commands for tests and test programs. They change scenes beside the code, as the hand in Studio does.
    A game's own scene is written in `recipes/<scene>.scene.venom`. `by_hand=False` asks as an agent does."""

    def __init__(self, binary, state=None, by_hand=True):
        self.by_hand = by_hand
        self.binary = program_file(binary)
        self.env = os.environ.copy()
        if state is not None:
            self.env["ENGINE_STATE"] = str(state)
        if os.name == "nt":
            # A slow command leaves no process behind that outlives this one.
            self.env.setdefault("ENGINE_RESIDENT", "0")
        self.session = None

    def __call__(self, operation, **arguments):
        if self.session:
            arguments["session"] = self.session
        if self.by_hand:
            arguments.setdefault("byHand", True)
        data = json.dumps(arguments, separators=(",", ":"))
        # Windows limits a command line to 32,767 characters. A bare "-" would name the source of
        # script.run, so long arguments go through --args.
        long = len(data) > 16000
        # A command that was asked to wait gets that long, and a minute to answer.
        wait = max(300, arguments.get("waitMs", 0) / 1000 + 60, arguments.get("timeoutMs", 0) / 1000 + 60)
        proc = subprocess.run(
            [self.binary, operation, *(["--args", "-"] if long else [data])], text=True, cwd=root,
            env=self.env, input=data if long else None, capture_output=True, timeout=wait,
        )
        if proc.returncode:
            try:
                error = json.loads(proc.stdout)
                error.pop("context", None)
                detail = str(error)
            except (ValueError, AttributeError):
                detail = proc.stdout
            raise RuntimeError(f"{operation} failed\n{detail[:1800]}\n{proc.stderr[:400]}")
        return json.loads(proc.stdout)


def await_build(client, job, timeout=300):
    """Resume a long build by ID, never create a second build after a wait timeout."""
    stop = time.monotonic() + timeout
    while job.get("state") in {"queued", "running", "interrupted"}:
        ms = int((stop - time.monotonic()) * 1000)
        if ms < 1:
            raise TimeoutError(f"Build still pending, resume with job.wait {job['id']}")
        job = client("job.wait", job=job["id"], timeoutMs=min(ms, 120000))
    return job


def engine_record(engine, destination, program, parameters, ui):
    """Identify both runtimes and exactly which files were submitted."""
    manifest = json.loads((destination/"manifest.json").read_text())
    entries = manifest["files"]
    engine = program_file(engine)
    # A sealed SDK launcher selects a private binary independent of the source tree.
    for sdk in (engine.parent,engine.parent.parent.parent):
        if (sdk/"sdk.json").is_file() and engine in (sdk/"pe",sdk/"engine",sdk/"target/release/engine"):
            engine=sdk/"bin/pe" if (sdk/"bin/pe").is_file() else sdk/"bin/outer-engine"
            break
    def digest(value):
        if not isinstance(value, str):
            value = json.dumps(value, sort_keys=True, separators=(",", ":"))
        return hashlib.sha256(value.encode()).hexdigest()
    return dict(
        target="wasm32-unknown-unknown", graphics="WebGPU",
        engine=manifest.get("version"), cliSha256=hashlib.sha256(engine.read_bytes()).hexdigest(),
        moduleSha256=entries["player_bg.wasm"]["sha256"],
        rulesSha256=entries["orders.venom"]["sha256"],
        bootSha256=entries["main.mjs"]["sha256"],
        authorSha256=digest(program), inputSha256=digest(parameters),
        behaviorSha256={name:digest(source) for name,source in parameters["modules"].items()},
        gameplaySha256=digest(parameters["gameplay"]) if parameters["gameplay"] else None,
        interfaceSha256=digest(ui) if ui is not None else None,
        playerInterfaceSha256=entries.get("interface.pui",{}).get("sha256"),
    )


def record(path, report):
    with tempfile.NamedTemporaryFile(dir=path.parent, mode="w", delete=False) as f:
        json.dump(report, f, indent=2, allow_nan=False)
        f.write("\n")
    Path(f.name).replace(path)


def with_libraries(path):
    """Include local authoring libraries once. The complete source is versioned."""
    parts=[]
    source=path.read_text()
    for line in source.splitlines():
        match=re.fullmatch(r"(?://|/\*) @use ([a-zA-Z0-9_.-]+)(?: \*/)?",line.strip())
        if not match:
            break
        name=match.group(1)+path.suffix
        local=path.parent/"lib"/name
        lib=local if local.exists() else root/"examples/programs/lib"/name
        if lib not in parts:
            parts.append(lib)
    return "\n".join([lib.read_text() for lib in parts]+[source])

def program_inputs(source):
    """Load companion programs in the same language as the authoring script."""
    gameplay = source.with_suffix(".game" + source.suffix)
    modules = source.with_suffix(".modules")
    parameters = {
        "gameplay": with_libraries(gameplay) if gameplay.is_file() else "",
        "modules": {
            path.stem: with_libraries(path)
            for path in sorted(modules.glob("*" + source.suffix)) if path.is_file()
        },
    }
    data = source.with_suffix(".data.json")
    if data.is_file():
        parameters["data"] = json.loads(data.read_text())
    return parameters


def author(args):
    source = args.program.resolve()
    base = deep(args.out) if args.out else Path(tempfile.mkdtemp(
        dir=root/"target", prefix=f"{source.stem}-"))
    base.mkdir(exist_ok=True, parents=True)
    key = args.key or str(uuid.uuid4())
    client = Client(args.engine.resolve(), None if args.session else base/"state")
    slug = args.id or source.stem
    if args.session:
        client.session = args.session
        opened = client("session.attach")
        project = deep(opened["project"])
    else:
        project = base/slug
        if source.is_dir():
            shutil.copytree(source, project, ignore=shutil.ignore_patterns(".engine", "dist"))
        else:
            client("project.create", template="blank", id=slug, path=str(project), requestKey="project")
        opened = client("session.open", project=str(project), branch="main", requestKey="author")
        client.session = opened["session"]
    print("Authoring", project, "key", key, flush=True)
    interface = source.with_suffix(".ui")
    ui = None
    if interface.is_dir():
        ui = json.loads((interface/"config.json").read_text())
        ui["jsx"] = with_libraries(interface/"game.jsx")
        ui["css"] = with_libraries(interface/"game.css")
        if (interface/"assets.json").is_file():
            resources = json.loads((interface/"assets.json").read_text())
            for asset in resources:
                name = asset.pop("file")
                if Path(name).name != name:
                    raise ValueError("UI asset names must be local")
                content = (interface/name).read_bytes()
                path = project/"assets"/"ui"/name
                if opened["branch"] != "main" and (not path.is_file() or path.read_bytes()!=content):
                    # The importer accepts only project-local sources. Stage separate versions
                    # by digest so a private experiment never replaces a shared UI source.
                    path = path.parent/"imports"/hashlib.sha256(content).hexdigest()/name
                path.parent.mkdir(parents=True, exist_ok=True)
                if path.exists() and path.read_bytes()!=content:
                    raise ValueError("Choose a new source name to replace " + name)
                if not path.exists():
                    path.write_bytes(content)
                client("asset.import", path=str(path), settings={"interface":True},
                       base=client("session.attach")["revision"], **asset,
                       requestKey=key+"/ui/"+asset["id"])
    stock = source.with_suffix(".assets")
    if (stock/"assets.json").is_file():
        # Scene assets: models and surfaces the program places by ID.
        for asset in json.loads((stock/"assets.json").read_text()):
            name = asset.pop("file")
            if Path(name).name != name:
                raise ValueError("Scene asset names must be local")
            content = (stock/name).read_bytes()
            path = project/"assets"/name
            if opened["branch"] != "main" and (not path.is_file() or path.read_bytes()!=content):
                path = path.parent/"imports"/hashlib.sha256(content).hexdigest()/name
            path.parent.mkdir(parents=True, exist_ok=True)
            if path.exists() and path.read_bytes()!=content:
                raise ValueError("Choose a new source name to replace " + name)
            if not path.exists():
                path.write_bytes(content)
            client("asset.import", path=str(path), base=client("session.attach")["revision"], **asset,
                   requestKey=key+"/asset/"+asset["id"])
    if source.is_dir():
        # A finished game. Its scene is code that the engine has run when it opened the project.
        told = client("scene.recipe")
        if not told["built"]:
            raise RuntimeError("The scene is not built, see workspace.status")
        scripts = {path.stem: path.read_text() for path in sorted((project/"scripts").glob("*.venom"))}
        program, parameters = told["source"], {"gameplay": scripts.pop("game", ""), "modules": scripts}
        edit = dict(revision=client("session.attach")["revision"])
    else:
        program, parameters = with_libraries(source), program_inputs(source)
        edit = client("script.run", source=program, input=parameters,
                      requestKey=key+"/assemble")["result"]
    rev = edit["revision"]
    if ui is not None:
        rev = client("ui.set", base=rev, source=ui, requestKey=key+"/ui")["revision"]
    # Fresh agent sessions default to a private branch. Build from its immutable
    # revision directly. Only main controls the project files on disk.
    if opened["branch"] == "main":
        client("workspace.sync", base=rev, requestKey=key+"/sync")
    if "build" not in edit:
        job = client("build.create", revision=rev, requestKey=key+"/build")
        edit = await_build(client, job)
    if edit.get("state") != "succeeded":
        raise RuntimeError(str(edit)[:1800])
    bid = edit["build"]
    verification = client("build.verify", build=bid)
    if verification["verified"] < 4:
        raise RuntimeError(verification)
    print("Sealed", bid, flush=True)
    destination = project/".engine/builds"/bid
    if not args.preview:
        relative = "dist/" + (bid if args.session else "web")
        # A repeated authoring pass may produce different code. Retain all
        # previous immutable exports, including an unrelated dist/web folder.
        if not args.session and (project/relative).exists():
            try:
                previous = json.loads((project/relative/"manifest.json").read_text()).get("build")
            except (OSError, ValueError, AttributeError):
                previous = None
            if previous != bid:
                relative = "dist/" + bid
        export = client("export.web", path=relative, build=bid, requestKey=key+"/export")
        destination = project/relative
        assert export["build"] == bid and (destination/"index.html").is_file()
    report = dict(revision=rev, build=bid, project=str(project), export=str(destination),
                  verification=verification, session=client.session, branch=opened["branch"], routes=[],
                  reuse=edit.get("result", {}).get("reuse"),
                  runtime=engine_record(args.engine.resolve(), destination, program, parameters, ui),
                  preview=args.preview, complete=False)
    path = base/"author.json"
    record(path, report)
    if args.probe:
        samples = client("terrain.sample", points=json.loads(args.probe))
        print(json.dumps(samples)[:1500])
        report["samples"] = samples
    routes = client("route.list")["routes"]
    for route in ([] if args.skip_routes else routes):
        for mode in (["native","browser"] if args.browser else ["native"]):
            name = route["id"]
            result = client("route.play", route=name, build=bid, runner=mode,
                            requestKey=f"{key}/play-{mode}-{name}")
            row = dict(name=name, runner=mode, verdict=result["verdict"],
                       checks=result.get("checks"), evidence=result.get("evidence"))
            report["routes"].append(row)
            record(path, report)
            if result["verdict"] != "pass":
                raise RuntimeError(str(result)[:1800])
            print(name, mode, result["verdict"], flush=True)
    report["complete"] = True
    record(path, report)
    print("Preview" if args.preview else "Exported", destination)


if __name__ == "__main__":
    flags = argparse.ArgumentParser(description=__doc__)
    flags.add_argument("program", type=Path, help="folder of a game, such as examples/periastron, or a program that makes one")
    flags.add_argument("--out", type=Path, help="output directory for the test report and new projects")
    flags.add_argument("--id", help="project id, defaults to program name")
    flags.add_argument("--engine", type=Path, default=root/"target/release/engine")
    flags.add_argument("--key", help="stable unique key for retrying an interrupted run")
    flags.add_argument("--session", help="use a live project session including existing assets")
    flags.add_argument("--preview", action="store_true", help="verify a preview without publishing files to dist")
    flags.add_argument("--skip-routes", action="store_true", help="skip route tests for a look development preview")
    flags.add_argument("--browser", action="store_true", help="also replay in the Wasm player")
    flags.add_argument("--probe", help="optional JSON array of [x,z] terrain probes")
    author(flags.parse_args())
