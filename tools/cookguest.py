"""Build a trusted package's pure authoring guest using a reviewed ABI-v1 SDK."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import shlex
import subprocess
from tempfile import TemporaryDirectory

SKELETON=Path(__file__).resolve().with_suffix("")
ENTRY="bin/cook.wasm"
MIMES={"application/json","application/octet-stream","audio/wav","image/png"}


def manifest(root):
    document=json.loads((root/"cook/tools.json").read_text())
    if not isinstance(document,dict) or not 1<=len(document)<=32:
        raise ValueError("Declare 1..32 tools")
    tools={}
    for key,row in document.items():
        if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_.-]{0,95}",key):
            raise ValueError("Invalid tool name "+key)
        args=dict(entry=ENTRY,inputs=["application/json"],outputs=["application/json"],
                  limits=dict(fuel=1_000_000_000,memoryPages=1024))
        if set(row)-{"inputs","outputs","limits","example","description"}:
            raise ValueError("Unrecognized declaration in "+key)
        args.update(row)
        if not isinstance(args.get("description"),str) or not 1<=len(args["description"])<=2048:
            raise ValueError("Missing or excessive description for "+key)
        if not isinstance(args.get("example",{}),dict):
            raise ValueError("Expected example object for "+key)
        for role in ("inputs","outputs"):
            mime=args[role]
            if not isinstance(mime,list) or not set(mime)<=MIMES or len(set(mime))!=len(mime):
                raise ValueError("Invalid "+role+" for "+key)
        limits=args["limits"]
        if set(limits)!={"fuel","memoryPages"} or any(type(limits[k]) is not int or
               not 1<=limits[k]<=maximum for k,maximum in [("fuel",4_000_000_000),("memoryPages",4096)]):
            raise ValueError("Invalid budget for "+key)
        tools[key]=args
    return dict(version=1,tools=tools)


def compile_guest(folder,sdk,*,test=False):
    folder=Path(folder).resolve()
    description=manifest(folder)
    host=Path(sdk)/"sdk/authoring/mod.rs"
    if not host.is_file():raise ValueError("Supply an SDK with sdk/authoring/mod.rs")
    with TemporaryDirectory(prefix="outer-author-") as tmp:
        build=Path(tmp)
        # Stage source dependencies at their original package-relative paths.
        # Only our own fixed crate, lock, entry point and SDK are build inputs.
        for path in folder.rglob("*"):
            if not path.is_file() or path.is_symlink():continue
            name=path.relative_to(folder)
            if name.parts[0] not in {"cook","src","author","profiles","examples","shaders","sim","lib","data","presets","materials"}:continue
            if any(x in ("__pycache__","target",".git",".cargo","node_modules","dist") for x in name.parts):continue
            if path.suffix not in {".json",".psy",".wgsl",".rs",".txt",".csv",".md"}:continue
            (build/name).parent.mkdir(parents=True,exist_ok=True)
            shutil.copyfile(path,build/name)
        for name in ("Cargo.toml","Cargo.lock","lib.rs"):
            shutil.copyfile(SKELETON/name,build/name)
        shutil.copyfile(host,build/"host.rs")
        env=dict(os.environ,CARGO_TARGET_DIR=str(build/"target"))
        # Rust may embed an absolute crate path in panic locations even
        # with symbols stripped. Normalize both aliases and resolved roots.
        registry=Path(env.get("CARGO_HOME",Path.home()/".cargo")).absolute()/"registry/src"
        flags=[s for s in env.get("CARGO_ENCODED_RUSTFLAGS","").split("\x1f") if s]
        if not flags: flags=shlex.split(env.get("RUSTFLAGS",""))
        mappings=((registry,"/cargo/src"),(build,"/outer/cook"))
        for root,label in mappings:
            for source in dict.fromkeys([root,root.resolve()]):
                flags.append("--remap-path-prefix="+str(source)+"="+label)
        env["CARGO_ENCODED_RUSTFLAGS"]="\x1f".join(flags)
        if test:
            subprocess.run(["cargo","test","--lib","--locked","--offline","-q"],cwd=build,env=env,check=True)
        subprocess.run(["cargo","build","--locked","--offline","--release","-q",
               "--target","wasm32-unknown-unknown"],cwd=build,env=env,check=True)
        output=build/"target/wasm32-unknown-unknown/release/outer_author.wasm"
        subprocess.run(["node","-e",CHECK,str(output)],check=True,cwd=build)
        binary=output.read_bytes()
        for prefix in (registry,registry.resolve(),build,build.resolve(),Path.home()):
            if len(prefix.parts)>1 and os.fsencode(prefix) in binary:
                raise ValueError("Unexpected local path in authoring guest")
    if not 8<=len(binary)<=2*1024*1024:raise ValueError("Tool module exceeds package file cap")
    dest=folder/ENTRY
    dest.parent.mkdir(exist_ok=True)
    if not dest.exists() or dest.read_bytes()!=binary:
        with TemporaryDirectory(dir=dest.parent) as tmp:
            stage=Path(tmp)/"module"
            stage.write_bytes(binary)
            os.replace(stage,dest)
    return description


def attach(folder,description,release=None):
    """Merge a built guest into a trusted package staging directory."""
    folder=Path(folder).resolve()
    metadata=folder/"plugin.json"
    if release is None:release=json.loads(metadata.read_text())
    if release["id"]!=folder.name:raise ValueError("Directory and package id disagree")
    if not (folder/ENTRY).is_file():raise ValueError("Authoring guest absent")
    paths=set(release["files"])
    paths.add(ENTRY)
    for path in (folder/"cook").rglob("*"):
        if path.is_symlink():raise ValueError("Use regular editable cook sources")
        if path.is_file() and path.suffix in {".md",".json",".rs",".mjs",".py",".psy",".csv",".txt",".wgsl"}:
            paths.add(path.relative_to(folder).as_posix())
    if len(paths)>255:
        raise ValueError(f"{folder.name} has {len(paths)} payload files, the package format permits 255")
    release["authoring"]=description
    release["files"]=sorted(paths)
    encoded=json.dumps(release,indent=2,ensure_ascii=False,allow_nan=False)+"\n"
    if not metadata.exists() or metadata.read_text()!=encoded:
        with TemporaryDirectory(dir=folder) as tmp:
            proposal=Path(tmp)/"metadata"
            proposal.write_text(encoded)
            os.replace(proposal,metadata)
    return release


CHECK="""
const data=require("node:fs").readFileSync(process.argv[1])
const m=new WebAssembly.Module(data)
if(WebAssembly.Module.imports(m).length)throw Error('Authoring tools cannot import from the host')
const shape=WebAssembly.Module.exports(m)
for(const key of ["memory","alloc","cook"]){
 const expected=key==="memory"?"memory":"function"
 if(shape.find(x=>x.name===key)?.kind!==expected)throw Error('Missing export '+key)
}
"""


if __name__=="__main__":
    cli=argparse.ArgumentParser(description=__doc__)
    cli.add_argument("folder",type=Path)
    cli.add_argument("--sdk",type=Path,default=os.environ.get("ENGINE_HOME"))
    cli.add_argument("--test",action="store_true")
    cli.add_argument("--attach",action="store_true",help="Update the staging package's declared files and tools")
    args=cli.parse_args()
    if not args.sdk:cli.error("Set ENGINE_HOME or --sdk")
    declarations=compile_guest(args.folder,args.sdk,test=args.test)
    if args.attach:attach(args.folder,declarations)
    binary=(args.folder/ENTRY).read_bytes()
    print(json.dumps(dict(bytes=len(binary),sha256=hashlib.sha256(binary).hexdigest(),
                          tools=list(declarations["tools"]))))
