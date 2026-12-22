"""Construct a predecessor CLI in an isolated source tree for offline upgrade tests."""
from pathlib import Path
import argparse, os, re, shutil, subprocess
from product import ROOT, require

def prepare(folder, version="0.1.0-rc.1"):
    require(not folder.exists(),"Use a new folder")
    folder.mkdir(parents=True)
    # Only the native API carrier differs. Both test versions use the same
    # engine crate dependencies, compiled web player and public game schema.
    for rel in ("Cargo.toml","Cargo.lock","LICENSE","crates","sdk","web","tools/live","tools/preview.mjs",
                "scripts","licenses","kits","examples/native","examples/programs","examples/four-banners/game.json",
                "examples/four-banners/scenes","examples/four-banners/scripts","examples/four-banners/kits",
                "examples/four-banners/routes","package.json"):
        src,dest=ROOT/rel,folder/rel
        dest.parent.mkdir(parents=True,exist_ok=True)
        if src.is_dir():
            shutil.copytree(src,dest,ignore=shutil.ignore_patterns(".engine","__pycache__","node_modules","target","*.pyc"))
        else:shutil.copy2(src,dest)
    for rel in ("docs","tests"):
        (folder/rel).mkdir()
        for f in (ROOT/rel).iterdir():
            if f.is_file() and f.suffix in {".md",".mjs"}:
                shutil.copy2(f,folder/rel/f.name)
    # The library and the program that carries it report the same version.
    lock=folder/"Cargo.lock"
    for name in ("engine","pe"):
        manifest=folder/f"crates/{name}/Cargo.toml"
        content,n=re.subn(r"(?m)^version\.workspace\s*=\s*true$",f'version = "{version}"',manifest.read_text())
        require(n==1,f"Did the {name} package change?")
        manifest.write_text(content)
        content,n=re.subn(rf'(?m)^name = "{name}"\nversion = "[^"]+"',f'name = "{name}"\nversion = "{version}"',lock.read_text())
        require(n==1,f"Expected one native {name} package in lockfile")
        lock.write_text(content)

def run(out):
    out=out.absolute()
    prepare(out)
    env={**os.environ,"CARGO_TARGET_DIR":str(out/"target"),"CARGO_NET_OFFLINE":"true","CARGO_BUILD_JOBS":"2"}
    for args in [["cargo","build","--locked","--release","-p","pe"],["host","target/release/engine"]]:
        subprocess.run(["python3","-B","scripts/release_env.py",*args],check=True,env=env,cwd=out)
    subprocess.run([out/"target/release/engine","version"],check=True,cwd=out,env=dict(env,ENGINE_HOME=str(out)))

if __name__=="__main__":
    cli=argparse.ArgumentParser(description=__doc__)
    cli.add_argument("folder",type=Path)
    run(cli.parse_args().folder)
