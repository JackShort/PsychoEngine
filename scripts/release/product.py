"""Build a relocatable PsychoEngine product from an allowlist.

Ordinary installs never run this module or need Python/Cargo. The development
SDK remains a different, explicitly selected product of plugin-sdk.py.
"""
import hashlib
import json
import os
from pathlib import Path, PurePath, PurePosixPath
import re
import shutil
import stat
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT/"scripts"))
import release_env
import private_documents as privacy

TRIPLES = {
    "macos-arm64":"aarch64-apple-darwin",
    "macos-x64":"x86_64-apple-darwin",
    "linux-x64":"x86_64-unknown-linux-musl",
    "windows-x64":"x86_64-pc-windows-gnu"
}
SCHEMA = "psychoengine.distribution.v1"
RUNTIME = "harness cinema-worker cinema-encode cinema-runtime cinema-mix measure shots profile gi-cost diagnostics-view diagnostics geometry-residency gi".split()
DOCUMENTS = """
animation-bindings atmosphere audio-loops audio authoring-tools blender-lightmaps browser-runtime camera-arm camera-collision
cell-collision cells characters cinema-actors cinema-clipping cinema-focus
cinema-levels cinema-lighting cinema-motion cinema-plugin-history cinema cloth clustered-geometry near-support
compound continuous-audio controller-extensions convex deformation delivery
dependencies district embed environment extension-gpu fab foliage forward-lighting gameplay-recording
geometry gpu-order gpu-signals grading graphics install instrumentation kits
levels libraries live-audio live local-shadows locomotion mass-frames
mass-properties material-detail materials model-lod-advice model-mesh models
motion-sweep native-extensions navigation network-services network npc
physics-planar physics planar plugin-budgets plugin-lights
plugin-packages plugin-reload plugin-sdk plugins portable-ui presentation profiling
providers scene-queries sdk simulation-extensions sound-cursors startup
visual-diagnostics visual-samples water
""".split()

def require(ok, msg):
    if not ok:
        raise ValueError(msg)

def encode(obj):
    return (json.dumps(obj, sort_keys=True, indent=2, ensure_ascii=False) + "\n").encode()

def sha(path):
    h=hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda:stream.read(1<<20),b""):
            h.update(block)
    return h.hexdigest()

def path_key(rel):
    if isinstance(rel,PurePath):
        rel=rel.as_posix()
    s=PurePosixPath(rel).as_posix()
    require(str(rel)==s, "Noncanonical release path")
    require(re.fullmatch(r"[A-Za-z0-9_.+/@-]+",s) and not s.startswith("/") and len(s)<220,
            "Unsafe release path "+s)
    for item in s.split("/"):
        require(item and not item.startswith(".") and not item.endswith(".")
            and item.lower() not in {"target-cache","node_modules","work","dist","__pycache__","credentials","secrets","private","assets","projects","sessions","state"}
            and item.lower().split(".")[0] not in {"con","aux","prn","nul","com1","lpt1"},
            "Unexpected release path "+s)
    return s

def entries(root):
    require(root.is_dir() and not root.is_symlink(),"Expected a real folder "+str(root))
    unique=set()
    for file in sorted(root.rglob("*")):
        k=path_key(file.relative_to(root))
        require(k.casefold() not in unique,"Case collision "+k)
        unique.add(k.casefold())
        require(not file.is_symlink() and (file.is_dir() or file.is_file()),"Unexpected release entry "+k)
        if file.is_file():
            yield k,file

def inventory(root):
    return {key:dict(bytes=p.stat().st_size,sha256=hashlib.sha256(privacy.payload(key,p)).hexdigest(),exec=bool(p.stat().st_mode&0o111))
            for key,p in entries(root) if key!="distribution.json"}

def write(dst,data,execute=False):
    dst.parent.mkdir(parents=True,exist_ok=True)
    with dst.open("xb") as out:
        out.write(data)
    dst.chmod(0o755 if execute else 0o644)

def safe_source(root,name):
    p=root
    for part in path_key(name).split("/"):
        p=p/part
        require(not p.is_symlink(),"Refusing symbolic link in "+str(name))
    require(p.is_file(),"Missing file "+str(name))
    return p

def prepare_player(home,host,wire):
    """Prepare a relocatable record from these exact stripped WebAssembly bytes.

    Old packagers and engines without a cache capability still work. Use an
    isolated state directory even if the machine already has a warm cache.
    """
    if wire is None:
        return
    home=home.resolve()
    raw=safe_source(home,"target/client/player_bg.wasm")
    module=sha(raw)
    with tempfile.TemporaryDirectory() as tmp:
        state=Path(tmp).resolve()/"state"
        env=dict(os.environ,ENGINE_HOME=str(home),ENGINE_STATE=str(state))
        env.pop("ENGINE_SOCKET",None)
        def report():
            data=subprocess.check_output([str(host.resolve()),"cache","warm"],cwd=home,env=env,timeout=300)
            result=json.loads(data)
            require(result["wire"]==wire and result["playerSha256"]==module
                    and result["playerBytes"]==raw.stat().st_size,"Different player or encoder")
            return result
        first=report()
        require(first["origin"]=="encoder","Unexpected pre-existing transfer in packaging")
        stream=safe_source(state,"transfer-cache/player.bin").read_bytes()
        header=(wire+"\n"+module+"\n"+first["streamSha256"]).encode()
        require(stream.startswith(header) and len(stream)==len(header)+first["streamBytes"]
                and hashlib.sha256(stream[len(header):]).hexdigest()==first["streamSha256"],
                "Prepared player changed during transfer")
        write(home/"target/client/player.transfer",stream)
        require(report()==dict(first,origin="installation") and sha(raw)==module,
                "Staged player transfer failed the native decoder check")


def common(out,source,host,player,installers,public_key,version,fixture):
    """Run the native host only. All four archives use identical starter data."""
    out.mkdir(parents=True)
    env={**os.environ,"ENGINE_HOME":str(source)}
    env.pop("ENGINE_SOCKET",None)
    with tempfile.TemporaryDirectory(dir=out.parent) as t:
        tmp=Path(t).resolve()
        env["ENGINE_STATE"]=str(tmp/"state")
        def pe(*args):
            return json.loads(subprocess.check_output([str(host.resolve()),*args],cwd=tmp,env=env))
        api=pe("api")
        identity=pe("version")
        require(identity.get("dispatcherProtocol")==1,"Native CLI lacks release dispatcher v1")
        require(api["engine"]==version==identity["version"] and api["schema"]==identity["schema"],
                "CLI version or schema mismatch")
        write(out/"docs/api.json",encode(api))
        write(out/"docs/psychoscript.d.ts",api["declarations"].encode())
        for name in ["blank"]:
            project=tmp/name
            pe("project.create",json.dumps(dict(path=str(project),template=name,requestKey="starter-"+name)))
            require(not (project/"assets/data").exists(),"Starter contains cooked assets")
            for p in sorted(project.rglob("*")):
                rel=p.relative_to(project)
                if rel.parts[0]==".engine" or p.is_dir():
                    continue
                k=path_key(rel)
                require(rel.parts[0] in {"game.json","game.lock","scenes","scripts","ui","routes","kits"} and
                        p.suffix in {".json",".lock",".psy",".jsx",".css"},"Unexpected template input "+k)
                write(out/"templates"/name/k,safe_source(project,k).read_bytes())
    for f in ("player.js","player_bg.wasm"):
        src=safe_source(player,f)
        release_env.verify(src)
        write(out/"target/client"/f,src.read_bytes())
    prepare_player(out,host,api.get("playerCache"))
    for f in ("install.sh","install.ps1"):
        write(out/"scripts"/f,safe_source(installers,f).read_bytes(),f.endswith(".sh"))
    write(out/"signing-public.pem",public_key.read_bytes())
    write(out/"VERSION",(version+"\n").encode())
    write(out/"package.json",encode(dict(name="psychoengine",type="module",private=True,version=version,license="MIT")))
    write(out/"build.json",encode(dict(fixture=fixture,engine=version,api=api["schema"],
        sources=sha(source/"Cargo.lock"),signingKey=sha(public_key))))
    return dict(operations=len(api["commands"]),schema=api["schema"],version=api["engine"])

def dispatcher(version, binary):
    return f"psychoengine.dispatch.v1\n{version}\n{sha(binary)}\n".encode("ascii")

def verify(root, expected=None):
    path=safe_source(root,"distribution.json")
    raw=privacy.payload("distribution.json",path)
    digest=hashlib.sha256(raw).hexdigest()
    if expected:
        require(digest==expected,"Distribution pin mismatch")
    meta=json.loads(raw)
    require(meta["schema"]==SCHEMA and meta["target"] in TRIPLES,"Unknown distribution format")
    require(meta["files"]==inventory(root),"Distribution inventory changed")
    target=meta["target"]
    binary=root/"bin"/("pe.exe" if target=="windows-x64" else "pe")
    require(safe_source(root,"DISPATCHER").read_bytes()==dispatcher(meta["version"],binary),
            "Mismatch between release and dispatcher")
    require((root/"VERSION").read_text().strip()==meta["version"] and
        (root/"PLATFORM").read_text().strip()==target,"Target or version mismatch")
    require(sha(root/"signing-public.pem")==meta["signingKey"],"Trust anchor mismatch")
    return dict(version=meta["version"],target=target,entries=len(meta["files"]),
                sha256=digest,licenseStatus=meta["licenseStatus"],
                bytes=sum(r["bytes"] for r in meta["files"].values()),api=meta["api"])

def product_paths(root):
    yield "LICENSE", safe_source(root,"LICENSE")
    safe_source(root,"web/THIRD-PARTY-NOTICES.txt")
    for part in ("web","sdk","tools/live","crates/engine/skills/psychoengine"):
        for key,p in entries(root/part):
            dest=part if part!="crates/engine/skills/psychoengine" else "skills/psychoengine"
            if part=="web":
                allowed={".html",".mjs",".css",".svg"}
                if key=="THIRD-PARTY-NOTICES.txt":
                    allowed.add(".txt")
                require(p.suffix!=".html" or key in privacy.WEB_PAGES, "Unexpected public page "+key)
            elif part=="sdk":
                allowed={".rs",".h"}
            elif part=="tools/live":
                allowed={".mjs"}
            else:
                allowed={".md"}
                require(key in privacy.SKILL_PAGES, "Unexpected skill document "+key)
            require(p.suffix in allowed,"Unreviewed product input "+str(p))
            yield dest+"/"+key,p
    for lib in ("scene.psy","characters.psy","diagnostics.psy","district.psy","walk.psy","play.css","play.jsx"):
        name = "examples/programs/lib/" + lib
        yield name, safe_source(root,name)
    for name in (["tools/preview.mjs"]+["tests/runtime/"+x+".mjs" for x in RUNTIME]+["docs/"+x+".md" for x in DOCUMENTS]):
        yield name,safe_source(root,name)

def allow_common(key):
    if key in {"VERSION","signing-public.pem","build.json","docs/api.json","docs/psychoscript.d.ts",
        "scripts/install.ps1","scripts/install.sh","package.json","target/client/player_bg.wasm","target/client/player.js","target/client/player.transfer"}:
        return True
    return bool(re.fullmatch(r"templates/blank/(?:game\.(?:json|lock)|(?:scenes|routes|kits|ui|scripts)/[^/]+\.(?:json|psy|jsx|css))",key))

def inspect_payload(path):
    privacy.payload(path.name,path)

def package(out,source,binary,resources,licenses,target,version):
    source=source.resolve()
    require(target in TRIPLES and not out.exists() and not out.is_symlink(),"Choose a new distribution destination and target")
    build=json.loads(safe_source(resources,"build.json").read_bytes())
    lock=sha(source/"Cargo.lock")
    require(build["engine"]==version and build["sources"]==lock,"Resources from a different build")
    license_data=json.loads(safe_source(licenses,"manifest.json").read_bytes())
    require(license_data["target"]==TRIPLES[target] and license_data["lockSha256"]==lock,
        "License target or lock changed")
    require(build["fixture"] or not license_data["blockers"],"License review required before release")
    subprocess.run([sys.executable,"-B",source/"scripts/release_licenses.py","--verify","--check-browser",
        "--target",TRIPLES[target],"--binary",binary.resolve(),licenses],
        stdout=subprocess.DEVNULL,check=True)
    require(binary.is_file() and not binary.is_symlink(),"Missing CLI or unexpected link")
    release_env.verify(binary)
    out.parent.mkdir(parents=True,exist_ok=True)
    # Write nothing under the final name until after complete verification.
    with tempfile.TemporaryDirectory(dir=out.parent) as t:
        home=Path(t)/"payload"
        write(home/"PLATFORM",(target+"\n").encode())
        write(home/"bin"/("pe.exe" if target=="windows-x64" else "pe"),binary.read_bytes(),True)
        write(home/"DISPATCHER",dispatcher(version,binary))
        for key,p in entries(resources):
            require(allow_common(key),"Unexpected shared resource "+key)
            write(home/key,p.read_bytes(),key=="scripts/install.sh")
        for key,p in product_paths(source):
            write(home/key,p.read_bytes())
        for key,p in entries(licenses):
            write(home/"licenses"/key,p.read_bytes())
        manifest=dict(schema=SCHEMA,version=version,target=target,api=build["api"],signingKey=build["signingKey"],
            licenseStatus=license_data["status"],fixture=build["fixture"],files=inventory(home))
        write(home/"distribution.json",encode(manifest))
        result=verify(home)
        home.rename(out)
    return result
