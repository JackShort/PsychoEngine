#!/usr/bin/env python3
"""Tell whether the command line is up to date, and publish a freshly linked one.

scripts/build.sh asks for all of it at once: each start of Python costs a tenth of a second, and the
sources need to be read only once.

  cli_stamp.py plan PROGRAM STAMP PROFILE
      print "same" or "build", a digest of the program's inputs, and the digests of both players' sources
  cli_stamp.py publish LINKED PROGRAM STAMP PROFILE DIGEST SOURCES
      mark and sign LINKED, move it to PROGRAM, and write the STAMP that `plan` compares
"""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
import native_libraries
import player_sources
import release_env

ROOT = Path(__file__).resolve().parents[1]
FILES = ("workspace.blood", "scripts/venom.pin", "scripts/build.sh", "scripts/cli_stamp.py")


def sha(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def libraries(root):
    """The prebuilt libraries that the command line links."""
    vendor = root / "ffi/codecs/vendor" / native_libraries.here() / "lib"
    return (
        root / "ffi/wgpu/lib/libpe_wgpu.a",
        root / "ffi/wgpu/lib/pe_wgpu.lib",
        vendor / "libmeshoptimizer.a",
        vendor / "meshoptimizer.lib",
        vendor / "libufbx.a",
        vendor / "ufbx.lib",
        vendor / "libminiaudio.a",
        vendor / "miniaudio.lib",
    )


def input_digest(profile, sources, root=ROOT, env=None, seen=None):
    """SHA-256 over everything that decides the program: options, toolchain, libraries and sources."""
    env = os.environ if env is None else env
    state = hashlib.sha256()
    state.update(b"pe-cli-stamp-v2\n")
    state.update(f"profile:{profile}\n".encode())
    state.update(f"build_version:{env.get('PSYCHOENGINE_BUILD_VERSION', '').strip()}\n".encode())
    state.update(f"player_sources:{sources}\n".encode())
    state.update(f"std_store:{env.get('BLOOD_STD_STORE', '')}\n".encode())
    for rel in FILES:
        if (root / rel).is_file():
            state.update(f"file:{rel}:{sha(root / rel)}\n".encode())
    for path in libraries(root):
        if path.is_file():
            st = path.stat()
            state.update(f"lib:{path.relative_to(root).as_posix()}:{st.st_size}:{st.st_mtime_ns}\n".encode())
    for package in player_sources.linked(root, "pe", seen=seen):
        for name in player_sources.sources_below(package, root, seen):
            state.update(f"src:{name}:{player_sources.content(root, name, seen)}\n".encode())
    return state.hexdigest()


def up_to_date(program, stamp, digest, sources, root=ROOT):
    """Whether `program` is the one that `stamp` describes, built from inputs with this digest."""
    try:
        said = json.loads(Path(stamp).read_text(encoding="utf-8"))
        st = Path(program).stat()
    except (OSError, ValueError):
        return False
    return (
        isinstance(said, dict)
        and said.get("inputDigest") == digest
        and said.get("size") == st.st_size
        and said.get("mtimeNs") == st.st_mtime_ns
        and player_sources.compare(program, root, sources) == "same"
        and sha(program) == said.get("binarySha256")
    )


def publish(linked, program, stamp, profile, digest, sources):
    linked, program, stamp = Path(linked), Path(program), Path(stamp)
    player_sources.mark(linked, player_sources.from_text(sources))
    release_env.host(linked)
    os.replace(linked, program)
    os.chmod(program, 0o755)
    st = program.stat()
    text = json.dumps({
        "inputDigest": digest,
        "profile": profile,
        "size": st.st_size,
        "mtimeNs": st.st_mtime_ns,
        "binarySha256": sha(program),
    }, indent=2, sort_keys=True) + "\n"
    fresh = stamp.with_name(stamp.name + ".tmp")
    fresh.write_text(text, encoding="utf-8")
    os.replace(fresh, stamp)


def main(args):
    if len(args) == 4 and args[0] == "plan":
        program, stamp, profile = args[1:]
        seen = {}
        sources = player_sources.digests(seen=seen)
        said = player_sources.as_text(sources)
        digest = input_digest(profile, said, seen=seen)
        print("same" if up_to_date(program, stamp, digest, sources) else "build")
        print(digest)
        print(said)
    elif len(args) == 7 and args[0] == "publish":
        publish(*args[1:])
    else:
        sys.exit(__doc__)


if __name__ == "__main__":
    # A shell reads the answers, and keeps the other half of a Windows line end in every word
    sys.stdout.reconfigure(newline="\n")
    try:
        main(sys.argv[1:])
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        sys.exit("The command line was not published: " + str(error) if sys.argv[1:2] == ["publish"] else str(error))
