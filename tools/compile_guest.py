#!/usr/bin/env python3
"""Rebuild one C guest against a pinned public header and run its fixtures."""
import argparse
import json
from pathlib import Path
import shutil
import subprocess
import tempfile

from catalog import ROOT, call, sha


def output(command):
    return subprocess.check_output(command, text=True, timeout=45).strip()


def linker():
    installed = shutil.which("wasm-ld")
    if installed:
        return [installed]
    rust = output(["rustc", "-vV"])
    host = next(line.split(": ",1)[1] for line in rust.splitlines() if line.startswith("host: "))
    tool = Path(output(["rustc","--print","sysroot"])) / "lib/rustlib" / host / "bin/rust-lld"
    return [str(tool), "-flavor", "wasm"]


def compile_guest(engine, tmp, write, exact):
    host_sha = sha(engine)
    state = tmp / "state"
    game = tmp / "scratch"
    call(engine,state,"project.create",path=str(game),template="blank",requestKey="scratch")
    session = call(engine,state,"session.open",project=str(game),requestKey="header")["session"]
    interface = call(engine,state,"plugin.inspect",sdk="c",session=session)["host"]["simulation"]
    if interface["abi"] != 2:
        raise ValueError("expected the simulation-v2 ABI")
    header = tmp / "psy_v2.h"
    header.write_text(interface["files"]["psy_v2.h"], encoding="utf-8")
    source = ROOT / "plugins/capacitor"
    package = tmp / "capacitor"
    shutil.copytree(source, package, symlinks=True)
    obj = tmp / "capacitor.o"
    module = package / "lib/capacitor.wasm"
    module.parent.mkdir(exist_ok=True)
    if module.is_symlink() or module.parent.is_symlink():
        raise ValueError("expected ordinary guest output paths")
    cc = ["clang","-target","wasm32-unknown-unknown","-std=c11","-Werror","-Oz",
          "-ffreestanding","-fno-builtin","-fvisibility=hidden","-I",tmp,
          "-c",package / "src/capacitor.c","-o",obj]
    subprocess.run(cc, check=True, timeout=45)
    ld = linker()
    subprocess.run([*ld,"--no-entry","--export-memory","--initial-memory=65536","--max-memory=65536",
                    "--stack-first","-z","stack-size=8192","--strip-all",obj,"-o",module],check=True,timeout=45)
    allow = {"capacitor":json.loads((ROOT/"permissions.json").read_text())["capacitor"]}
    result = call(engine,state,"plugin","test",path=str(package),allow=allow)
    expected = source / "lib/capacitor.wasm"
    if write:
        expected.parent.mkdir(exist_ok=True)
        if expected.is_symlink() or expected.parent.is_symlink():
            raise ValueError("expected a regular file")
        expected.write_bytes(module.read_bytes())
    same = expected.is_file() and sha(expected) == sha(module)
    if exact and not same:
        raise ValueError("rebuilt guest differs from the pinned release. Check compiler and linker versions")
    if host_sha != sha(engine):
        raise ValueError("engine changed while compiling the guest")
    return {"language":"C11","abi":2,"engineSha256":host_sha,"guestSha256":sha(module),
            "headerSha256":sha(header),"sourceSha256":sha(package/"src/capacitor.c"),
            "clang":output(["clang","--version"]).splitlines()[0],"linker":output([*ld,"--version"]).splitlines()[0],
            "bytes":module.stat().st_size,"identical":same,"tests":result["tests"]}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", type=Path, required=True)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--write", action="store_true", help="replace source tree module after tests")
    mode.add_argument("--exact", action="store_true", help="require byte-identical build")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="capacitor-") as directory:
        print(json.dumps(compile_guest(args.engine.resolve(),Path(directory),args.write,args.exact),indent=2))
