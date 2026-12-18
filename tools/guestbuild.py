"""Build and exercise independent Rust/WGSL guests with an installed SDK.

These maintainer tools never execute an installer hook. Runtime load only
requires the declared guest, linked shaders and package data files.
"""
import base64
from contextlib import contextmanager
import hashlib
import json
import math
import os
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory


def write(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(data, indent=2, ensure_ascii=False, allow_nan=False) + "\n")


def sha(data):
    return hashlib.sha256(data).hexdigest()


def launchers(home):
    for name in ("pe", "pe.exe", "engine", "bin/pe", "bin/pe.exe", "bin/outer-engine", "bin/outer-engine.exe"):
        p=home/name
        if p.is_file():
            yield p.resolve()

def cli():
    exe = os.environ.get("ENGINE")
    if exe:
        return Path(exe).resolve()
    if os.environ.get("ENGINE_HOME"):
        for path in launchers(Path(os.environ["ENGINE_HOME"]).resolve()):
            return path
    raise SystemExit("Set ENGINE_HOME to the reviewed SDK or ENGINE to its absolute launcher.")

def sdk_root(binary=None):
    binary=Path(binary or cli()).resolve()
    folder=binary.parent
    if folder.name!="bin":
        return folder
    base=folder.parent
    if (base/"sdk.json").is_file() or (base/"distribution.json").is_file():
        return base
    # The version selector itself lives in PREFIX/bin. Resolve its selected
    # distribution, including project pins, instead of guessing the active version.
    if binary.name in ("pe","pe.exe") and (base/"active").is_file():
        result=json.loads(subprocess.check_output([binary,"doctor"],text=True,timeout=60))
        selected=Path(result["home"]).resolve()
        if (result["mode"]!="distribution" or not result["inventory"]["verified"] or
                not (selected/"distribution.json").is_file() or selected.parent!=(base/"versions").resolve()):
            raise ValueError("The selected distribution was not verified")
        return selected
    return folder

def accepts_launcher(home,exe):
    home=home.resolve()
    path=Path(exe).resolve()
    return sdk_root(path)==home and path in launchers(home)


class Project:
    """Public, isolated client. Use stdin for large graphs. Script operations treat stdin as source."""
    def __init__(self, folder, name="blank"):
        self.binary, self.temp = cli(), folder
        self.env = {**os.environ, "ENGINE_STATE": str(folder / "state")}
        self.env.pop("ENGINE_SOCKET", None)
        self.session = None
        self.root = folder / name
        self.call("project.create", path=str(self.root), template="blank", requestKey="new")
        opened = self.call("session.open", project=str(self.root), branch="main",
                           capabilities=["read","execute","stage","commit","acquire"],
                           requestKey="open")
        self.session = opened["session"]
        self.base = opened["revision"]

    def call(self, operation, reject=None, **args):
        if self.session:
            args["session"] = self.session
        data = json.dumps(args, separators=(",",":"), allow_nan=False)
        literal = operation in ("script.run", "script.submit")
        p = subprocess.run([self.binary, operation, data if literal else "-"], env=self.env, cwd=self.temp,
                           input=None if literal else data, text=True,
                           capture_output=True, timeout=360)
        if reject is not None:
            if p.returncode and reject in p.stdout + p.stderr:
                return json.loads(p.stdout)
            raise AssertionError((operation, "expected refusal", reject, p.stdout[:500]))
        if p.returncode:
            raise RuntimeError((operation, p.stdout[:1850], p.stderr[:600]))
        return json.loads(p.stdout)

    def export(self, revision, tag="web"):
        # Optional per-SDK transfer cache. Only copy the SDK's generic player
        # record, never project assets. The SDK verifies and decodes every hit.
        cache = os.environ.get("OUTER_GUEST_PLAYER_CACHE")
        local = Path(self.env["ENGINE_STATE"]) / "transfer-cache/player.bin"
        remote = Path(cache) / "player.bin" if cache else None
        if remote and remote.is_file() and not local.exists():
            local.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(remote,local)
        job = self.call("build.create", revision=revision, requestKey="build/"+tag)
        # A wait timeout returns a running job. Resume the same job instead
        # of abandoning the cook, opening a new session or issuing a duplicate.
        while True:
            result = self.call("job.wait", job=job["id"], timeoutMs=270000)
            if result["state"] not in ("queued", "pending", "running"):
                break
        if result["state"] != "succeeded":
            raise RuntimeError(result)
        self.build = result["build"]
        self.call("build.verify", build=self.build)
        if remote and local.is_file():
            remote.parent.mkdir(parents=True, exist_ok=True)
            with TemporaryDirectory(dir=remote.parent) as temp:
                ready=Path(temp) / "player.bin"
                shutil.copyfile(local, ready)
                os.replace(ready, remote)
        self.call("export.web", build=self.build, path="dist/"+tag, requestKey="export/"+tag)
        self.dist = self.root / "dist" / tag
        return self.dist


@contextmanager
def sandbox():
    with TemporaryDirectory(prefix="outer-guest-") as tmp:
        yield Project(Path(tmp))
def rust_guest(p, folder, name, extra=()):
    """Link against the public simulation SDK; return bytes, imports and grants."""
    api = p.call("plugin.inspect", sdk="rust")["host"]["simulation"]
    assert api["abi"] == 2
    stage = p.temp / ("src-"+name)
    stage.mkdir()
    sdk = stage / "sdk"
    sdk.mkdir()
    for part in ("mod.rs", "types.rs"):
        (sdk/part).write_text(api["files"][part])
    for src in (folder/"src").glob("*.rs"):
        shutil.copyfile(src, stage/src.name)
    for src in extra:
        shutil.copyfile(src, stage/src.name)
    cmd = ["rustc","--target","wasm32-unknown-unknown","--edition","2024",
           "--crate-type=cdylib","-Cpanic=abort","-Copt-level=s","-Cstrip=symbols",
           "-Clink-arg=-zstack-size=65536","lib.rs","-o","guest.wasm"]
    subprocess.run(cmd, cwd=stage, check=True)
    data = (stage/"guest.wasm").read_bytes()
    js = """const wasm = new WebAssembly.Module(require('node:fs').readFileSync('guest.wasm'))
            const imports = WebAssembly.Module.imports(wasm).map(x => x.module+'.'+x.name)
            process.stdout.write(JSON.stringify(imports.sort()))"""
    imports = json.loads(subprocess.check_output(["node","-e",js], cwd=stage))
    available = {row["name"]:row["requires"] for row in api["imports"]}
    permissions = sorted({available[i] for i in imports})
    return data, imports, permissions


def resource_bytes(r):
    kind = r["kind"]
    if kind == "buffer":
        return r["bytes"]
    if kind == "texture":
        return math.prod(r["extent"]) * (8 if r["format"] == "rgba16float" else 4)
    if kind == "terrain":
        return math.prod(r["extent"]) * 4
    if kind == "particles":
        return r["capacity"] * 64
    raise ValueError(kind)
def graph(*sections, frame_bytes=400):
    """Link subgraphs by alias, with a worst-case rather than measured allocation."""
    resources, shaders, passes = {}, {}, []
    used = set()
    for s in sections:
        for name, group in (("resources",resources), ("shaders",shaders)):
            for k,v in s.get(name,{}).items():
                if k in group:
                    raise ValueError(f"duplicate {name} key {k}")
                group[k] = v
        for item in s.get("passes",[]):
            if item["id"] in used:
                raise ValueError(f"duplicate pass {item['id']}")
            used.add(item["id"])
            passes.append(item)
    priority = {"init":0,"update":1,"particle":1,"compute":2,"draw":3,"post":3}
    passes.sort(key=lambda x:priority[x["stage"]])
    # GPU ABI 1 shares a single lighting uniform across all opted-in passes.
    scene_bytes = 1200 if any(p.get("lighting") for p in passes) else 0
    budget = dict(
        bytes=frame_bytes+scene_bytes+sum(map(resource_bytes,resources.values())),
        invocations=sum(math.prod(p["workgroup"])*math.prod(p["groups"])
                        for p in passes if "groups" in p),
        vertices=sum(p.get("vertices",0)*p.get("instances",1) for p in passes))
    result = dict(abi=1,resources=resources,shaders=shaders,passes=passes,budget=budget)
    stream_sources = set()
    for section in sections:
        if "order" in section:
            order = section["order"]
            if order.get("version") != 1:
                raise ValueError("Unsupported cross-plugin pass order version")
            result.setdefault("order", dict(version=1,edges=[]))["edges"].extend(order["edges"])
        for alias, stream in section.get("deformations", {}).items():
            bindings = result.setdefault("deformations", {})
            if alias in bindings:
                raise ValueError(f"Repeated deformation stream {alias}")
            buffer = stream["buffer"]
            if buffer in stream_sources:
                raise ValueError(f"Shared deformation source {buffer}")
            if buffer not in resources or resources[buffer].get("format") != "vec4f":
                raise ValueError(f"Expected a vec4f buffer for deformation {alias}")
            stream_sources.add(buffer)
            # Each declared stream keeps two presentation histories in the host.
            budget["bytes"] += 2 * resource_bytes(resources[buffer])
            bindings[alias] = stream
    return result


def gpu_grants(g):
    grants = {"gpu.frame"}
    if g.get("deformations"):
        grants.add("gpu.deform")
    if g["resources"]:
        grants.add("gpu.storage")
    for r in g["resources"].values():
        if "channel" in r:
            grants.add("gpu.channels")
        if r["kind"] == "terrain":
            grants.add("gpu.terrain")
        if r["kind"] == "particles":
            grants.add("gpu.particles")
    for s in g["passes"]:
        grants.add("gpu.render" if "vertices" in s else "gpu.compute")
        if s.get("lighting"):
            grants.add("gpu.scene")
        for b in s.get("bindings",[]):
            r = b["resource"]
            if r in {"@scene","@sky","@depth","@normals","@ids"}:
                grants.add("gpu.scene")
            if r.startswith(("@albedo:","@response:")):
                grants.add("gpu.materials")
    return grants


def guest_payload(path):
    """Translate a linked source package to the public low-level install payload."""
    pkg = json.loads((path/"plugin.json").read_text())
    wasm = pkg["wasm"]
    m = wasm["manifest"]
    if "gpu" in m:
        g = m["gpu"]
        g["shaders"] = {name:(path/src).read_text()
                        for name,src in g.pop("shaderFiles",{}).items()}
    return dict(id=pkg["id"],manifest=m,grants=pkg["permissions"],
                wasm=base64.b64encode((path/wasm["entry"]).read_bytes()).decode("ascii"))
def package(p, folder, *, name, title, description, version, features, simulation,
            grants, limits, gpu=None, providers=(), files=(), extra=(), write_files=True,
            license_id="UNLICENSED"):
    """Compile in private scratch. Fail closed on changes to reviewed permissions."""
    module, imports, cpu = rust_guest(p, folder, name, extra)
    inferred = set(cpu) | set(providers)
    if gpu:
        inferred |= gpu_grants(gpu)
    if inferred != set(grants):
        raise ValueError(f"Permissions drift: extra {inferred - set(grants)}, "
                         f"unused {set(grants) - inferred}")
    targets = ["headless","web"]
    manifest = dict(abi=2,version=version,profile="simulation-v2",targets=targets,
                    imports=imports,capabilities=sorted(grants),limits=limits,simulation=simulation)
    if gpu:
        manifest["gpu"] = gpu
    blob = base64.b64encode(module).decode("ascii")
    direct = dict(id=name,manifest=manifest,grants=sorted(grants),wasm=blob)
    base = p.call("session.attach")["revision"]
    p.call("plugin.install",base=base,dryRun=True,**direct)
    if not write_files:
        return direct
    entry = "lib/"+name+".wasm"
    payloads = {
        entry:module, "README.md":None, "tests/cases.json":None, "examples/use.psy":None,
        **{f:None for f in files},
        **{"src/"+src.name:None for src in (folder/"src").glob("*.rs")}}
    if license_id != "UNLICENSED":
        payloads.update({"LICENSE": None, "THIRD-PARTY-NOTICES.txt": None})
    if gpu:
        linked = {}
        for alias, text in gpu.pop("shaders").items():
            resource = "lib/"+alias+".wgsl"
            linked[alias] = resource
            payloads[resource] = text.encode("utf8")
        gpu["shaderFiles"] = linked
    for f, data in payloads.items():
        path = folder/f
        if data is None:
            if not path.is_file():
                raise FileNotFoundError(path)
        else:
            path.parent.mkdir(parents=True,exist_ok=True)
            path.write_bytes(data)
    info = dict(schema=1,id=name,version=version,title=title,description=description,
                license=license_id,engine=">=0.1.0, <0.3.0",targets=targets,capabilities=features,
                permissions=sorted(grants),resources=limits,dependencies={},docs="README.md",
                examples=["examples/use.psy"],tests=["tests/cases.json"],files=sorted(payloads),
                wasm=dict(entry=entry,manifest=manifest))
    if (folder/"cook/tools.json").is_file():
        # Build the immutable authoring entry with the same reviewed SDK as
        # the simulation guest. Do not carry forward stale files or methods.
        import cookguest
        authoring = cookguest.compile_guest(folder, sdk_root(p.binary))
        cookguest.attach(folder, authoring, release=info)
    else:
        write(folder/"plugin.json", info)
    check = p.call("plugin.package.test",path=str(folder),allow={name:sorted(grants)})
    print(f"{name}@{version} wasm={len(module)}B sha256={sha(module)}")
    if gpu:
        print("declared GPU budget",gpu["budget"])
    return check
