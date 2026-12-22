"""Package the local release for an independent plugin developer or verify a pin.

The archive deliberately excludes engine implementation, projects, caches,
private media, sessions, development tools and upstream source credentials.
"""
import argparse, hashlib, json, os, platform, re, shutil, subprocess, tempfile
from pathlib import Path
import private_documents as privacy

ROOT = Path(__file__).resolve().parents[1]
SCHEMA = "psychoengine.sdk.v1"
LEGACY = "outerengine.sdk.v1"
EXE = ".exe" if os.name=="nt" else ""

def sdk_document_names():
    # The standalone verification client has no release-builder dependency.
    import sys
    sys.path.insert(0,str(ROOT/"scripts/release"))
    import product
    return set(product.DOCUMENTS) | {
        "base-game","cross-build","distribution","engine-forks","physics-navigation-verification",
        "qualification","release-licenses","sample-reader"}

def sdk_input(folder, rel):
    if folder=="web" and rel.as_posix()=="THIRD-PARTY-NOTICES.txt":
        return True
    if folder=="licenses":
        return rel.as_posix() in {"hack-font.txt","ubuntu-font.txt"}
    if folder=="web" and rel.suffix==".html":
        return rel.as_posix() in privacy.WEB_PAGES
    if folder=="tests" and rel.suffix==".txt":
        return rel.as_posix()=="fixtures/folio.ui/Hack-Regular.txt"
    extensions={
        "web":".mjs .css .svg","tools/live":".mjs","sdk":".rs .h","examples/native":".wat .c",
        "examples/programs":".psy .jsx .css .json","kits":".json .py .psy",
        "tests":".mjs .py .psy .json .css .jsx .rs .c .wgsl .svg .wat .ts .ttf .png"}
    return rel.suffix in extensions[folder].split()

def sha(path):
    digest=hashlib.sha256()
    with open(path,"rb") as f:
        for chunk in iter(lambda:f.read(1048576),b""):
            digest.update(chunk)
    return digest.hexdigest()

def files(root):
    if root.is_symlink():
        raise ValueError("Invalid SDK source folder")
    for folder,dirs,names in os.walk(root,followlinks=False):
        for name in sorted(dirs+names):
            p=Path(folder)/name
            if p.is_symlink() or not (p.is_file() or p.is_dir()):
                raise ValueError("Invalid entry "+str(p))
            if p.is_file():
                yield p.relative_to(root)

def inventory(root):
    return {p.as_posix():{"sha256":hashlib.sha256(privacy.payload(p.as_posix(),root/p)).hexdigest(),"bytes":(root/p).stat().st_size,
                          "exec":bool((root/p).stat().st_mode&0o111)}
            for p in sorted(files(root)) if p.as_posix()!="sdk.json"}

def verify(root,expected=None):
    if not root.is_dir() or root.is_symlink():
        raise ValueError("Expected a release directory")
    manifest=root/"sdk.json"
    raw=privacy.payload("sdk.json",manifest)
    pin=hashlib.sha256(raw).hexdigest()
    if expected and pin!=expected:
        raise ValueError("SDK does not match the requested pin")
    spec=json.loads(raw)
    for note in spec.get("notes",[]):
        privacy.check("SDK note.txt",note.encode())
    if spec["schema"] not in (SCHEMA,LEGACY):
        raise ValueError("Unsupported SDK schema")
    witnessed=inventory(root)
    if witnessed!=spec["files"]:
        changes=sorted(p for p in set(witnessed)|set(spec["files"])
                       if witnessed.get(p)!=spec["files"].get(p))
        raise ValueError("SDK files changed: "+str(changes[:20]))
    if provenance:=spec.get("provenance"):
        if spec["engine"]!=provenance["engine"]:
            raise ValueError("Interface differs from the pinned revision")
        for path,expected in provenance["runtime"].items():
            actual=("bin/pe" if spec["schema"]==SCHEMA else "bin/outer-engine") if path=="release/engine" else "target/"+path
            if witnessed[actual]["sha256"]!=expected:
                raise ValueError("SDK runtime differs from the pinned revision")
    return dict(release=spec["release"],sha256=pin,entries=len(witnessed),provenance=provenance,
                bytes=sum(row["bytes"] for row in witnessed.values()),
                engine=spec["engine"],target=spec["target"])

LAUNCHER="""#!/bin/sh
set -eu
home=$(CDPATH='' cd -P -- "$(dirname -- "$0")" && pwd)
export ENGINE_HOME="$home"
export ENGINE_STATE="${ENGINE_STATE:-$home/../state/$(basename "$home")}"
unset ENGINE_SOCKET
exec "$home/scripts/with-env" "$home/bin/pe" "$@"
"""
STUB="""#!/bin/sh
set -eu
home=$(CDPATH='' cd -P -- "$(dirname -- "$0")/../.." && pwd)
exec "$home/engine" "$@"
"""

def launcher(home):
    """What starts the kit. Windows runs no shell script, so it takes the program itself."""
    return home/"bin/pe.exe" if EXE else home/"pe"

def command(home,state,*args):
    env=dict(os.environ,ENGINE_STATE=str(state),ENGINE_HOME=str(home))
    proc = subprocess.run([launcher(home),*args],env=env,cwd=home,stdout=subprocess.PIPE)
    if proc.returncode:
        raise RuntimeError(f"SDK {args[0]} failed ({proc.returncode}) "+proc.stdout.decode(errors="replace")[:1024])
    return json.loads(proc.stdout)

def headers(home):
    # Guest headers are part of the binary's public contract. Obtain them
    # through the public API so live edits cannot leak into a frozen build.
    with tempfile.TemporaryDirectory() as folder:
        project=Path(folder)/"blank"
        def api(op,**data):
            return command(home,Path(folder)/"state",op,json.dumps(data))
        api("project.create",path=str(project),template="blank",requestKey="new")
        token=api("session.open",project=str(project),requestKey="check")["session"]
        for sdk,names in [("rust",{"mod.rs","types.rs"}),("c",{"psy_v2.h"})]:
            spec=api("plugin.inspect",session=token,sdk=sdk)["host"]["simulation"]
            if set(spec["files"])!=names or spec["abi"]!=2:
                raise ValueError("Check simulation SDK layout")
            for name,text in spec["files"].items():
                (home/"sdk/simulation"/name).write_text(text,encoding="utf-8",newline="\n")
        native=api("native.inspect",session=token,sdk="c")["host"]
        if "files" in native:
            for name,rel in {"guest.h":"sdk/native","offset.c":"examples/native","offset.wat":"examples/native"}.items():
                (home/rel/name).write_text(native["files"][name],encoding="utf-8",newline="\n")
        return command(home,Path(folder)/"state","--version")

def content_id(obj,sort=False):
    encoded=json.dumps(obj,sort_keys=sort,ensure_ascii=False,separators=(",",":"))
    return hashlib.sha256(encoded.encode("utf8")).hexdigest()

def source_receipt(source,revision,test_base=None):
    """Verify the operator's trusted fork receipt before copying any runtime."""
    if not revision:
        return None
    receipt=json.loads((source.parent/"revision.json").read_text())
    if content_id(receipt)!=revision or receipt["schema"]!=1:
        raise ValueError("The engine revision receipt changed")
    original={}
    built={}
    for rel in files(source):
        values=built if rel.parts[0]=="target" else original
        name=rel.relative_to("target") if values is built else rel
        values[name.as_posix()]=sha(source/rel)
    if content_id(original,True)!=receipt["source"] or built!=receipt["runtime"]:
        raise ValueError("Source or runtime no longer matches its sealed revision")
    provenance={}
    if receipt["patch"] or receipt["source"]!=receipt["upstream"]:
        if not test_base or test_base!=receipt["upstream"]:
            raise ValueError("Expected unchanged engine source or an explicit test-only base pin")
        upstream=original.copy()
        for change in receipt["patch"]:
            name=change["file"]
            if (not name.startswith("tests/") or name not in original
                or change["after"]!=original[name] or not change.get("before")):
                raise ValueError("Only corrections to existing tests are permitted")
            upstream[name]=change["before"]
        if content_id(upstream,True)!=test_base:
            raise ValueError("The test corrections did not reproduce the upstream source")
        provenance=dict(testBase=test_base,tests=receipt["patch"])
    return dict(**provenance,revision=revision,source=receipt["source"],cargoLock=receipt["lock"],
                toolchain=receipt["toolchain"],runtime=built,engine=receipt["engine"])

def package(out,source,trace,notes,revision=None,test_base=None):
    import release_env
    import browser_notices
    import release_licenses
    receipt=source_receipt(source,revision,test_base)
    for artifact in [source/("target/release/engine"+EXE),source/"target/client/player_bg.wasm",trace]:
        if artifact:release_env.verify(artifact)
    if not re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9._-]{0,80}",out.name):
        raise ValueError("Use a versioned SDK directory name")
    if out.exists() or out.is_symlink():
        raise ValueError("Use a new release directory, existing pins are immutable")
    out.parent.mkdir(parents=True,exist_ok=True)
    with tempfile.TemporaryDirectory(dir=out.parent) as parent:
        home=Path(parent)/"sdk"
        def copy(a,b=None):
            src=source/a
            if src.resolve()!=src or not src.is_file():
                raise ValueError("Missing or unsafe SDK input "+str(src))
            dst=home/(b or a)
            privacy.validate_path(dst.relative_to(home).as_posix())
            dst.parent.mkdir(parents=True,exist_ok=True)
            shutil.copyfile(src,dst)
            dst.chmod(0o755 if src.stat().st_mode&0o111 else 0o644)
        for folder in ["web","tools/live","sdk","examples/native","examples/programs","licenses","kits","tests"]:
            for rel in files(source/folder):
                if folder=="tests" and (len(rel.parts)==1 or rel.parts[0] not in {"fixtures","runtime","plugins"}):
                    continue
                if not any(k.startswith(".") or k in {"node_modules","__pycache__","target","dist"} for k in rel.parts) and sdk_input(folder,rel):
                    copy(Path(folder)/rel)
        # Keep the historical font paths used by the host. The SDK also
        # carries the complete native and player inventory used by its tools.
        software = release_licenses.collect(root=source)
        browser_notices.check(source,software)
        folder,pin=os.environ.get(release_licenses.REVIEW),os.environ.get(release_licenses.PIN)
        if folder or pin:
            if not folder or not pin:
                raise ValueError("Supply both the review folder and its independent digest")
            software=release_licenses.Supplement(software,Path(folder),pin,source/("target/release/engine"+EXE)).apply()
        release_licenses.write(home/"licenses"/"software",software.files)
        release_licenses.verify(home/"licenses"/"software",software.files)
        if (source/"tools/preview.mjs").is_file():
            copy("tools/preview.mjs")
        for path in ["LICENSE","package.json","scripts/with-env","scripts/release_env.py","scripts/author.py","target/client/player.js","target/client/player_bg.wasm"]:
            copy(path)
        for name in sorted(sdk_document_names()):
            doc = source/"docs"/(name+".md")
            if doc.is_file():
                copy(doc.relative_to(source))
        registry=source/"examples/plugin-registry"
        if registry.exists():
            for rel in files(registry):
                if rel.parent==Path("archives") and rel.suffix==".zip" or rel.as_posix()=="index.json":
                    copy(registry.relative_to(source)/rel)
        copy("target/release/engine"+EXE,"bin/pe"+EXE)
        for rel in sorted(privacy.SKILL_PAGES):
            origin = Path("crates/engine/skills/psychoengine")/rel
            if (source/origin).is_file():
                copy(origin,Path("skills/psychoengine")/rel)
        if trace:
            copy(trace.resolve(),"target/debug/examples/trace"+EXE)
        for helper in ("plugin-sdk.py","private_documents.py","private-content.sha256"):
            shutil.copyfile(Path(__file__).with_name(helper),home/"scripts"/helper)
        for name,body in [("pe",LAUNCHER),("engine",LAUNCHER),("target/release/engine",STUB)]:
            (home/name).parent.mkdir(exist_ok=True,parents=True)
            (home/name).write_text(body,newline="\n")
            (home/name).chmod(0o755)
        if receipt:
            for path,expected in receipt["runtime"].items():
                actual="bin/"+Path("pe").with_suffix(EXE).name if Path(path).stem=="engine" and path.startswith("release/") else "target/"+path
                if sha(home/actual)!=expected:
                    raise ValueError("Runtime changed during copy")
        # bin/pe is also the installed version dispatcher. Identify the
        # private staging directory as an SDK while it emits its headers.
        # Only the final verified manifest can leave the temporary folder.
        (home/"sdk.json").write_text(json.dumps({"schema":"psychoengine.sdk.building"}))
        version=headers(home)
        # Load release helpers only while building the kit.
        import sys
        sys.path.insert(0,str(ROOT/"scripts/release"))
        from product import prepare_player
        with tempfile.TemporaryDirectory() as tmp:
            api=command(home,Path(tmp)/"state","api")
        prepare_player(home,launcher(home),api.get("playerCache"))
        if receipt and (version!=receipt["engine"] or source_receipt(source,revision,test_base)!=receipt):
            raise ValueError("The engine revision changed during packaging")
        if receipt:
            for folder in ["sdk","examples/native"]:
                for p in files(home/folder):
                    if sha(source/folder/p)!=sha(home/folder/p):
                        raise ValueError("SDK bindings disagree with the compiled interface")
        meta=dict(schema=SCHEMA,release=out.name,engine=version,target=platform.system()+"-"+platform.machine(),
                  provenance=receipt,notes=notes,files=inventory(home))
        (home/"sdk.json").write_text(json.dumps(meta,sort_keys=True,indent=2)+"\n")
        result=verify(home)
        home.rename(out)
        return result

if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("path",type=Path)
    p.add_argument("--verify",action="store_true")
    p.add_argument("--expect",help="Externally pinned SHA-256 of sdk.json")
    p.add_argument("--source",default=ROOT,type=Path)
    p.add_argument("--trace",type=Path)
    p.add_argument("--revision",help="Expected full SHA-256 from engine fork build")
    p.add_argument("--note",action="append",default=[])
    p.add_argument("--test-base",help="Trusted original source hash allowing corrections solely in existing tests")
    p.add_argument("--distribution",action="store_true",help="Package a signed-installer payload separate from development SDKs")
    p.add_argument("--target",choices=("macos-arm64","macos-x64","linux-x64","windows-x64"))
    p.add_argument("--version")
    p.add_argument("--binary",type=Path)
    p.add_argument("--resources",type=Path,help="Prepared API, player, templates and signed installer resources")
    p.add_argument("--licenses",type=Path)
    a=p.parse_args()
    if a.distribution:
        import sys
        sys.path.insert(0,str(ROOT/"scripts/release"))
        import product
        if a.verify:
            record=product.verify(a.path,a.expect)
        else:
            if not (a.target and a.binary and a.resources and a.licenses and a.version) or a.expect:
                p.error("distribution packaging requires --version, --target, --binary, --licenses and --resources")
            record=product.package(a.path,a.source,a.binary,a.resources,a.licenses,a.target,a.version)
        print(json.dumps(record,indent=2))
        raise SystemExit(0)
    if a.expect and not a.verify:p.error("--expect requires --verify")
    print(json.dumps(verify(a.path,a.expect) if a.verify else
        package(a.path.absolute(),a.source.resolve(),a.trace,a.note,a.revision,a.test_base),indent=2))
