#!/usr/bin/env python3
"""Build one native CLI binary, or the desktop player, in a private Mac cross-build cache.

No global rustup change, installation, signing identity, bundling or publishing.
Stdout is one JSON record. Tool progress goes to stderr.
"""
import argparse
from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import struct
import subprocess
import sys
import tarfile
import tempfile
import urllib.request

sys.dont_write_bytecode = True
import release_env
from release_licenses import PINNED, pinned_commit

ROOT = Path(__file__).resolve().parents[1]
LAB = ROOT / "target" / "cross-lab"
TARGETS = {
    "macos-arm64": ("aarch64-apple-darwin", None),
    "macos-x64": ("x86_64-apple-darwin", None),
    "linux-x64": ("x86_64-unknown-linux-musl", "x86_64-linux-musl"),
    "windows-x64": ("x86_64-pc-windows-gnu", "x86_64-windows-gnu"),
}
# Workspace package and executable for each --package.
PACKAGES = {"engine": ("pe", "engine"), "desktop": ("desktop", "psychoengine-player")}
# System libraries the desktop player's Linux dependencies look up through
# pkg-config at build time. A Mac has neither, so a type-check answers for them.
STUB_LIBRARIES = ("alsa", "libudev")
REGISTRY = "index.crates.io-1949cf8c6b5b557f"
SOURCE = "registry+https://github.com/rust-lang/crates.io-index"
HEX = re.compile(r"[0-9a-f]{64}")


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def sha(path):
    h = hashlib.sha256()
    with path.open("rb") as f:
        for block in iter(lambda: f.read(1024 * 1024), b""):
            h.update(block)
    return h.hexdigest()


def read(cmd):
    return subprocess.check_output(cmd, cwd=ROOT, text=True).strip()


def rust_std(sysroot, target, version):
    """Use the exact pinned component recorded at toolchain installation."""
    path = sysroot / "lib/rustlib/multirust-channel-manifest.toml"
    require(path.is_file(), "Missing rustup component manifest for this compiler")
    key = "[pkg.rust-std.target." + target + "]"
    raw = path.read_text(encoding="utf-8")
    prefix, sep, section = raw.partition(key)
    require(sep, "Target not in the rustup component manifest: " + target)
    fields = dict(re.findall(r'^([a-z_]+) = "([^"\r\n]+)"$', section.split("\n[", 1)[0], re.M))
    url, digest = fields.get("xz_url", ""), fields.get("xz_hash", "")
    stem = "rust-std-" + version + "-" + target
    require(re.fullmatch(r"https://static\.rust-lang\.org/dist/\d{4}-\d{2}-\d{2}/"
                         + re.escape(stem + ".tar.xz"), url) and HEX.fullmatch(digest),
            "Expected a rustup-pinned rust-std archive and SHA-256")
    return {"stem": stem, "url": url, "sha256": digest}


def has_std(sysroot, target):
    lib = sysroot / "lib/rustlib" / target / "lib"
    return all(any(lib.glob("lib" + name + "-*.rlib")) for name in ("core", "std"))


def component_archive(pin, directory):
    directory.mkdir(parents=True, exist_ok=True)
    path = directory / (pin["stem"] + ".tar.xz")
    if path.is_file():
        require(sha(path) == pin["sha256"], "Cached rust-std checksum mismatch")
        return path
    print("Fetching " + pin["url"], file=sys.stderr)
    with tempfile.TemporaryDirectory(dir=directory) as scratch:
        tmp = Path(scratch) / "component"
        with urllib.request.urlopen(pin["url"], timeout=90) as source, tmp.open("xb") as dest:
            size = 0
            while True:
                data = source.read(1024 * 1024)
                if not data:
                    break
                size += len(data)
                require(size <= 192 * 1024**2, "Oversized rust-std component")
                dest.write(data)
        require(sha(tmp) == pin["sha256"], "Downloaded rust-std checksum mismatch")
        os.replace(tmp, path)
    return path


def unpack_std(path, pin, target, sysroot):
    """Copy only regular target libraries. Never execute an archive installer."""
    require(sha(path) == pin["sha256"], "Refusing unverified rust-std content")
    prefix = pin["stem"] + "/rust-std-" + target + "/lib/rustlib/" + target + "/"
    parent = sysroot / "lib/rustlib"
    parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=sysroot) as work:
        stage = Path(work)
        base = stage / "lib/rustlib" / target
        total = 0
        with tarfile.open(path, "r|xz") as archive:
            for item in archive:
                if not item.name.startswith(prefix) or item.isdir():
                    continue
                suffix = item.name[len(prefix):]
                require(item.isfile() and suffix.startswith("lib/") and
                        all(s not in ("", ".", "..") for s in suffix.split("/")),
                        "Invalid file inside rust-std target directory")
                total += item.size
                require(total <= 768 * 1024**2, "Oversized rust-std tree")
                out = base / suffix
                out.parent.mkdir(parents=True, exist_ok=True)
                with archive.extractfile(item) as src, out.open("xb") as dst:
                    shutil.copyfileobj(src, dst, 1024 * 1024)
        require(has_std(stage, target), "Incomplete rust-std component")
        (base / ".component").write_text(pin["sha256"], encoding="ascii")
        require(not (parent / target).exists(), "Private sysroot already exists and is incomplete")
        os.replace(base, parent / target)


def locked_crates(lock):
    """Read generated Cargo.lock v3/v4 records for the local sparse cache."""
    for block in lock.read_text(encoding="utf-8").split("[[package]]")[1:]:
        fields = dict(re.findall(r'^([a-z_]+) = "([^"\r\n]+)"$', block, re.M))
        if "source" not in fields or pinned_commit(fields["name"], fields["source"]):
            continue
        name, version, checksum = fields["name"], fields["version"], fields.get("checksum", "")
        require(fields["source"] == SOURCE and re.fullmatch(r"[A-Za-z0-9_-]+", name) and
                re.fullmatch(r"[a-zA-Z0-9._+-]+", version) and HEX.fullmatch(checksum),
                "Expected a checksummed crates.io package in Cargo.lock")
        yield name, name + "-" + version + ".crate", checksum


def index_name(name):
    n = name.lower()
    if len(n) < 3:
        return Path(str(len(n))) / n
    if len(n) == 3:
        return Path("3") / n[0] / n
    return Path(n[:2]) / n[2:4] / n


def cache_roots():
    return [
        Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo")) / "registry",
        ROOT.parent / "work/cargo/registry",
    ]


def seed_cargo(home, roots, packages):
    """Copy sparse metadata and checksummed archives, never user configuration."""
    index = home / "registry/index" / REGISTRY
    cache = home / "registry/cache" / REGISTRY
    index.mkdir(parents=True, exist_ok=True)
    cache.mkdir(parents=True, exist_ok=True)
    config = index / "config.json"
    if not config.exists():
        config.write_text('{"dl":"https://static.crates.io/crates","api":"https://crates.io"}\n')
    missing = []
    for name, filename, digest in packages:
        dst = cache / filename
        metadata = Path(".cache") / index_name(name)
        entry = index / metadata
        if dst.is_file():
            require(sha(dst) == digest, "Corrupt local crate archive: " + filename)
        for root in roots:
            src = root / "cache" / REGISTRY / filename
            if not src.is_file():
                continue
            if not dst.exists():
                require(sha(src) == digest, "Cached crate checksum mismatch: " + filename)
                shutil.copyfile(src, dst)
            source_entry = root / "index" / REGISTRY / metadata
            if source_entry.is_file() and (not entry.is_file() or source_entry.stat().st_size > entry.stat().st_size):
                entry.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(source_entry, entry)
            if entry.exists():
                break
        if not entry.is_file() or not dst.is_file():
            missing.append(filename)
    return missing


def seed_pinned(home, roots, lock):
    """Copy Cargo's clones that have the pinned commit of a package from git."""
    missing = []
    for block in lock.read_text(encoding="utf-8").split("[[package]]")[1:]:
        fields = dict(re.findall(r'^([a-z_]+) = "([^"\r\n]+)"$', block, re.M))
        name = fields["name"]
        commit = pinned_commit(name, fields.get("source"))
        if not commit:
            continue
        # Cargo names a clone after the repository and a hash of its address.
        repository = PINNED[name][0].rpartition("/")[2]
        clones = [p for r in [home / "registry", *roots] for p in sorted((r.parent / "git/db").glob(repository + "-*"))]
        found = next((p for p in clones if subprocess.run(["git", "--git-dir", str(p), "cat-file", "-e", commit + "^{commit}"],
                                                         capture_output=True).returncode == 0), None)
        if not found:
            missing.append(name + "@" + commit)
            continue
        dst = home / "git/db" / found.name
        if found != dst:
            shutil.rmtree(dst, ignore_errors=True)
            shutil.copytree(found, dst)
    return missing


def binary_info(path, name):
    expected, _ = TARGETS[name]
    with path.open("rb") as f:
        data = f.read(128)
        require(len(data) >= 64, "Truncated executable")
        if name.startswith("macos-"):
            magic, cpu, _, kind = struct.unpack_from("<IIII", data)
            require(magic == 0xfeedfacf and kind == 2 and
                    cpu == (0x0100000c if name == "macos-arm64" else 0x01000007),
                    "Expected a single-architecture 64-bit Mach-O executable for " + expected)
            return "Mach-O"
        if name == "windows-x64":
            require(data[:2] == b"MZ", "Missing Windows executable header")
            f.seek(struct.unpack_from("<I", data, 60)[0])
            pe = f.read(26)
            require(len(pe) == 26 and pe[:6] == b"PE\x00\x00\x64\x86" and
                    pe[24:] == b"\x0b\x02" and struct.unpack_from("<H", pe, 22)[0] & 0x2002 == 2,
                    "Expected an x64 PE32+ executable")
            release_env.windows_stack(path)
            return "PE32+"
        require(data[:6] == b"\x7fELF\x02\x01" and
                struct.unpack_from("<HH", data, 16) in ((2, 62), (3, 62)),
                "Expected an x64 ELF executable")
        offset = struct.unpack_from("<Q", data, 32)[0]
        size, count = struct.unpack_from("<HH", data, 54)
        require(size >= 56 and 0 < count < 4096, "Bad ELF program headers")
        for k in range(count):
            f.seek(offset + k * size)
            header = f.read(56)
            require(len(header) == 56, "Truncated ELF program header")
            section, _, start, _, _, length = struct.unpack_from("<IIQQQQ", header)
            require(section != 3, "Expected Linux musl without an interpreter")
            if section == 2:  # PT_DYNAMIC is also valid on self-relocating static PIEs.
                require(length % 16 == 0 and length <= 65536, "Bad ELF dynamic table")
                f.seek(start)
                table = f.read(length)
                require(len(table) == length, "Truncated ELF dynamic table")
                for tag, _ in struct.iter_unpack("<QQ", table):
                    if tag == 0:
                        break
                    require(tag != 1, "Expected Linux musl with no DT_NEEDED entries")
        return "ELF64-static"


@contextmanager
def exclusive(lab):
    # Keep generated wrappers, Cargo and Zig caches exclusive to one run.
    import fcntl
    lab.mkdir(parents=True, exist_ok=True)
    with (lab / ".build.lock").open("a+") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError as e:
            raise ValueError("A cross-build is already using this lab") from e
        yield


def plan(args):
    target, zig_arch = TARGETS[args.target]
    require(sys.platform == "darwin", "This cross-build child requires a Mac host")
    require(shutil.which("cargo") and shutil.which("rustc"),
            "Rust and Cargo are required. Try scripts/with-env python3 -B scripts/cross_build.py")
    details = dict(line.split(": ", 1) for line in read(["rustc", "-vV"]).splitlines() if ": " in line)
    host = details["host"]
    require(host in ("aarch64-apple-darwin", "x86_64-apple-darwin"), "Use a native Mac Rust toolchain")
    version, commit = details["release"], details["commit-hash"]
    require(re.fullmatch(r"\d+\.\d+\.\d+", version) and re.fullmatch(r"[0-9a-f]{40}", commit),
            "A stable Rust toolchain with a known revision is required")
    global_root = Path(read(["rustc", "--print", "sysroot"]))
    root = global_root
    pin = None
    ready = has_std(root, target)
    if not ready:
        root = LAB / "std" / commit
        pin = rust_std(global_root, target, version)
        marker = root / "lib/rustlib" / target / ".component"
        ready = has_std(root, target) and marker.is_file() and marker.read_text() == pin["sha256"]
    tools = {"rust": version, "revision": commit, "cargo": read(["cargo", "--version"])}
    if zig_arch:
        require(shutil.which("zig"), "Zig is required on PATH for Linux and Windows targets")
        tools.update(zig=read(["zig", "version"]), zigTarget=zig_arch)
    else:
        tools.update(sdk=read(["xcrun", "--sdk", "macosx", "--show-sdk-path"]),
                     deployment=os.environ.get("MACOSX_DEPLOYMENT_TARGET", "11.0"))
    output = args.output.absolute()
    package, name = PACKAGES[args.package]
    binary = name + ".exe" if args.target == "windows-x64" else name
    # A check type-checks and runs build scripts but links nothing.
    command = ["cargo", "check" if args.check else "build", "--locked", "--offline", "--release",
               "--jobs", str(args.jobs), "--target", target, "-p", package, "--bin", name]
    return {
        "target": args.target, "triple": target, "host": host, "package": args.package,
        "mode": "dryRun" if args.dry_run else "prepare" if args.prepare_only else "check" if args.check else "build",
        "stubbed": list(STUB_LIBRARIES) if args.check and args.package == "desktop" and args.target == "linux-x64" else [],
        "tools": tools, "command": command, "jobs": args.jobs, "output": str(output),
        "lab": str(LAB), "artifact": str(LAB / "cargo-target" / target / "release" / binary),
        "std": {"ready": ready, "root": str(root), "component": pin},
        "lockSha256": sha(ROOT / "Cargo.lock"),
    }


def wrapper(bindir, name, command):
    script = bindir / name
    script.write_text("#!/bin/sh\nexec " + shlex.join(command) + ' "$@"\n', encoding="utf-8")
    script.chmod(0o755)
    return str(script)


def environment(p):
    triple = p["triple"]
    suffix = triple.replace("-", "_")
    bindir = LAB / "tools" / triple
    bindir.mkdir(parents=True, exist_ok=True)
    env = dict(os.environ)
    for key in ("RUSTC", "CARGO_BUILD_RUSTC", "RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS",
                "RUSTC_WRAPPER", "RUSTC_WORKSPACE_WRAPPER",
                "CARGO_BUILD_RUSTC_WRAPPER", "CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER"):
        env.pop(key, None)
    env.update(CARGO_HOME=str(LAB / "cargo-home"),
               CARGO_TARGET_DIR=str(LAB / "cargo-target"),
               CARGO_NET_OFFLINE="true", CARGO_BUILD_JOBS=str(p["jobs"]),
               RAYON_NUM_THREADS=str(p["jobs"]), CARGO_INCREMENTAL="0",
               ZIG_GLOBAL_CACHE_DIR=str(LAB / "zig-global"), ZIG_LOCAL_CACHE_DIR=str(LAB / "zig-local"))
    if p.get("package") != "desktop":
        # The player keeps the profile's count, so its bytes do not depend on --jobs.
        env["CARGO_PROFILE_RELEASE_CODEGEN_UNITS"] = str(p["jobs"])
    flags = []
    if p["std"]["component"]:
        flags.append("--sysroot=" + p["std"]["root"])
    remap = ["-ffile-prefix-map=" + a + "=" + b for a, b in release_env.mappings(env)]
    if "zigTarget" in p["tools"]:
        zig = str(Path(shutil.which("zig")).resolve())
        arch = p["tools"]["zigTarget"]
        common = [sys.executable, "-B", str(Path(__file__).resolve()), "_zig", zig, arch]
        cc = wrapper(bindir, "cc", [*common, "cc", *remap])
        cxx = wrapper(bindir, "c++", [*common, "c++", *remap])
        # Rust otherwise treats a program named "link" as a bare linker.
        # Zig expects the compiler-driver form including -Wl, prefixes.
        linker = wrapper(bindir, "zig-cc", [*common, "link"])
        # Zig supplies startup objects for both targets. The bundled Rust
        # musl CRT would otherwise introduce a second _start symbol.
        flags.extend(["-Clinker-flavor=gcc", "-Clink-self-contained=no"])
        env["AR_" + suffix] = wrapper(bindir, "ar", [zig, "ar"])
        env["RANLIB_" + suffix] = wrapper(bindir, "ranlib", [zig, "ranlib"])
        if p["target"] == "windows-x64":
            flags.append("-Cdlltool=" + wrapper(bindir, "dlltool", [zig, "dlltool"]))
            if p.get("package") == "desktop":
                # Date the player by its content, not the clock, so one
                # source gives one file.
                flags.append("-Clink-arg=-Wl,-Brepro")
    else:
        env["SDKROOT"] = p["tools"]["sdk"]
        env["MACOSX_DEPLOYMENT_TARGET"] = p["tools"]["deployment"]
        linker = read(["xcrun", "--find", "clang"])
        arch = "arm64" if p["target"] == "macos-arm64" else "x86_64"
        cc = wrapper(bindir, "cc", [linker, "-arch", arch, *remap])
        cxx = wrapper(bindir, "c++", [read(["xcrun", "--find", "clang++"]), "-arch", arch, *remap])
    if p.get("stubbed"):
        # Only for a check, which links nothing: report the libraries present
        # with no flags. A real build needs the target's development packages.
        env["PKG_CONFIG"] = wrapper(bindir, "pkg-config-stub", [sys.executable, "-B", str(Path(__file__).resolve()), "_pkgconfig"])
        env["PKG_CONFIG_ALLOW_CROSS"] = "1"
    env["CC_" + suffix] = cc
    env["CXX_" + suffix] = cxx
    env["CARGO_TARGET_" + suffix.upper() + "_LINKER"] = linker
    return release_env.for_cargo(env, extra=flags)


def record_link(path, arch, args, artifact, evidence):
    """Repeat Zig's final release link with a private map before rustc removes its inputs."""
    require(evidence.is_absolute(), "Use an absolute, private link evidence path")
    evidence.mkdir(parents=True, exist_ok=False, mode=0o700)
    link = subprocess.run([path, "cc", "-target", arch, *args, "-v"], stderr=subprocess.PIPE)
    (evidence / "driver.log").write_bytes(link.stderr)
    if link.returncode:
        sys.stderr.buffer.write(link.stderr)
        raise SystemExit(link.returncode)
    windows = arch.endswith("-windows-gnu")
    driver = "lld-link" if windows else "ld.lld"
    lines = [s for s in link.stderr.decode().splitlines() if s.startswith(driver + " ")]
    require(len(lines) == 1, "Could not identify a unique Zig release link")
    argv = shlex.split(lines[0])
    replica = evidence / ("repeat.exe" if windows else "repeat")
    link_map = evidence / "link.map"
    if windows:
        require(argv.count("-OUT:" + artifact) == 1 and "-DEBUG" not in argv,
                "Expected a stripped Windows release link")
        if "-BREPRO" not in argv and not any(a.lower().startswith("-timestamp:") for a in argv):
            # Only the repeat link uses the original PE/COFF timestamp.
            with Path(artifact).open("rb") as exe:
                exe.seek(60)
                exe.seek(struct.unpack("<I", exe.read(4))[0])
                require(exe.read(4) == b"PE\0\0", "Expected a PE/COFF header")
                exe.read(4)
                argv.append("-timestamp:" + str(struct.unpack("<I", exe.read(4))[0]))
        argv[argv.index("-OUT:" + artifact)] = "-OUT:" + str(replica)
        argv = ["-IMPLIB:" + str(evidence / "repeat.lib") if a.startswith("-IMPLIB:") else a for a in argv]
        argv.extend(["-lldmap:" + str(link_map), "-verbose"])
    else:
        require(argv.count("-o") == 1 and argv[argv.index("-o") + 1] == artifact, "Unexpected Zig link output")
        argv[argv.index("-o") + 1] = str(replica)
        argv.extend(["-Map=" + str(link_map), "--why-extract=" + str(evidence / "link.used")])
    with (evidence / "link.trace").open("xb") as stream:
        subprocess.run([path, *argv], stdout=stream, stderr=stream, check=True)
    original = sha(Path(artifact))
    require(sha(replica) == original and link_map.stat().st_size, "Link evidence does not reproduce the binary")
    report = {"target": arch, "binarySha256": original, "repeatSha256": sha(replica),
              "files": {f.name: sha(f) for f in sorted(evidence.iterdir()) if f.is_file() and f != replica}}
    (evidence / "match.json").write_text(json.dumps(report, indent=2) + "\n")


def run_zig(path, arch, tool, *args):
    require(arch in ("x86_64-linux-musl", "x86_64-windows-gnu"), "Unexpected Zig target")
    require(tool in ("cc", "c++", "link"), "Unknown compiler tool")
    require(shutil.which("zig") and Path(path) == Path(shutil.which("zig")).resolve(),
            "Zig executable changed since preparation")
    # cc-rs recognizes the Clang frontend and appends its own Rust triple.
    # Zig uses three fields and rejects Rust's vendor component.
    triple = next(t for t, z in TARGETS.values() if z == arch)
    args = [a for a in args if a not in ("--target=" + triple, "--target=" + arch)]
    if tool == "link":
        # meshopt requests libstdc++ on these targets. Use Zig's matching
        # C++ runtime instead of a host library.
        aliases = {"-lstdc++": "-lc++"}
        if arch == "x86_64-windows-gnu":
            # The Zig MinGW driver selects its own CRT and thread runtime.
            aliases.update({"-lmsvcrt": "-lc", "-l:libpthread.a": "-lpthread"})
        args = [aliases.get(a, a) for a in args]
        # rustc hands a DLL's export list over as -Wl,<file>.def. Zig refuses
        # that as a linker argument but takes the file itself as an input.
        args = [a[4:] if a.startswith("-Wl,") and a.endswith(".def") and "," not in a[4:] else a for a in args]
        if arch == "x86_64-windows-gnu":
            # The windows and winapi crates ship import libraries as
            # lib<name>.a in a -L folder; Zig looks only for <name>.dll there.
            # Name those archives by path.
            folders = [args[i + 1] for i, a in enumerate(args[:-1]) if a == "-L"] + \
                      [a[2:] for a in args if a.startswith("-L") and len(a) > 2]
            def archive(arg):
                name = arg[2:]
                if not arg.startswith("-l") or not re.fullmatch(r"(?:winapi_[\w.-]+|windows\.\d+\.\d+\.\d+)", name):
                    return arg
                found = [str(Path(f) / ("lib" + name + ".a")) for f in folders if (Path(f) / ("lib" + name + ".a")).is_file()]
                return found[0] if found else arg
            args = [archive(a) for a in args]
        evidence = os.environ.get("PSYCHOENGINE_LINK_EVIDENCE_DIR")
        if evidence and "-o" in args:
            output = args[args.index("-o") + 1]
            if re.fullmatch(r"engine(?:-[a-f0-9]+)?(?:\.exe)?", Path(output).name):
                record_link(path, arch, args, output, Path(evidence) / arch)
                raise SystemExit(0)
        tool = "cc"
    os.execv(path, [path, tool, "-target", arch, *args])


def stub_pkgconfig(*args):
    """Answer pkg-config for the stubbed libraries only, with empty flags."""
    names = [a for a in args if not a.startswith("-")]
    known = bool(names) and all(n in STUB_LIBRARIES for n in names)
    if "--modversion" in args and known:
        print("0.0.0-stub")
    raise SystemExit(0 if known or "--version" in args else 1)


def deliver(p, env, replace):
    path = Path(p["artifact"])
    binary_info(path, p["target"])
    output = Path(p["output"])
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output.parent) as stage:
        ready = Path(stage) / output.name
        shutil.copy2(path, ready)
        if p["target"].startswith("macos-"):
            release_env.host(ready)
        else:
            release_env.verify(ready)
        fmt = binary_info(ready, p["target"])
        raw = ready.read_bytes()
        for src, alias in release_env.mappings(env):
            require(os.fsencode(src + "/") not in raw, "A build path remains in the binary (" + alias + ")")
        ready.chmod(0o755)
        p.update(format=fmt, bytes=len(raw), sha256=hashlib.sha256(raw).hexdigest())
        if replace:
            os.replace(ready, output)
        else:
            # Atomic no-clobber publication, including interrupted retries.
            os.link(ready, output)


def build(args):
    p = plan(args)
    if args.dry_run:
        return p
    output = Path(p["output"])
    if not args.prepare_only and not args.check:
        require(not output.is_symlink() and (not output.exists() or args.replace and output.is_file()),
                "Output already exists. Use another path or --replace for a designated binary")
        require(output.resolve() != Path(p["artifact"]).resolve(), "Choose a destination outside the build cache")
    with exclusive(LAB):
        std = p["std"]
        if not std["ready"]:
            require(args.bootstrap, "Missing rust-std. Pass --bootstrap for the pinned project-local component")
            pin = std["component"]
            path = component_archive(pin, LAB / "downloads")
            unpack_std(path, pin, p["triple"], Path(std["root"]))
            std["ready"] = True
        env = environment(p)
        missing = seed_cargo(Path(env["CARGO_HOME"]), cache_roots(), locked_crates(ROOT / "Cargo.lock"))
        missing += seed_pinned(Path(env["CARGO_HOME"]), cache_roots(), ROOT / "Cargo.lock")
        require(not missing, "Missing locked dependencies in the existing Cargo registry: " + ", ".join(missing[:12]))
        if args.prepare_only:
            return p
        subprocess.run(p["command"], cwd=ROOT, env=env, stdout=sys.stderr, check=True)
        require(sha(ROOT / "Cargo.lock") == p["lockSha256"], "Cargo.lock changed during compilation")
        if args.check:
            return p
        deliver(p, env, args.replace)
    return p


def parse(argv):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", choices=TARGETS, required=True)
    parser.add_argument("--package", choices=PACKAGES, default="engine",
                        help="engine (the CLI, default) or desktop (the player)")
    parser.add_argument("--output", required=True, type=Path, help="Specific destination file, including .exe for Windows")
    parser.add_argument("--jobs", type=int, choices=range(1, 17), metavar="1-16", default=1)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--dry-run", action="store_true", help="Inspect toolchain and print JSON without writing files")
    mode.add_argument("--prepare-only", action="store_true", help="Populate local tools without compiling or delivering")
    mode.add_argument("--check", action="store_true",
                      help="Type-check for the target without linking or delivering; --output is still required")
    parser.add_argument("--bootstrap", action="store_true", help="Fetch missing rust-std using the rustup manifest SHA-256")
    parser.add_argument("--replace", action="store_true", help="Atomically replace an existing output file after validation")
    return parser.parse_args(argv)


if __name__ == "__main__":
    try:
        if sys.argv[1:2] == ["_zig"]:
            run_zig(*sys.argv[2:])
        if sys.argv[1:2] == ["_pkgconfig"]:
            stub_pkgconfig(*sys.argv[2:])
        print(json.dumps(build(parse(sys.argv[1:])), separators=(",", ":")))
    except (ValueError, RuntimeError, OSError, KeyError, subprocess.CalledProcessError, tarfile.TarError) as error:
        print("Cross-build failed: " + str(error), file=sys.stderr)
        raise SystemExit(1)
