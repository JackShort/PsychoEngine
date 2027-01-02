"""Export one build for Windows, and check the folder without running it.

On a Mac it exports the same build for the Mac too and compares the two. It needs both players there:
scripts/native.sh, and scripts/native.sh --target windows-x64. On Windows it checks the PC's own player.
desktop_windows.py runs the result.
WINDOWS_PROOF names a file for the report. WINDOWS_KEEP names a new folder for a
copy of the exported game, to take to a Windows PC.
"""
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import zipfile

sys.dont_write_bytecode = True
HERE = Path(__file__).resolve().parents[1]
sys.path[:0] = [str(HERE / "plugins"), str(HERE / "e2e"), str(HERE.parent / "scripts")]
from desktop_player import PLAYER as HOST, author, icon_png
from engine_fixture import ROOT, bell_yard, fixture, link_folder
import vc_runtime
if sys.platform == "win32":
    import win32



def unit(name):
    """A unit test has the name of the script it tests, so load it by path."""
    spec = importlib.util.spec_from_file_location(name + "_checks", HERE / "unit" / (name + ".py"))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


checks, compiler = unit("cross_build"), unit("shader_compiler").compiler

MAC = sys.platform == "darwin"
# Where an engine folder keeps its Windows player.
PLACE = "target/native/windows-x64" if MAC else "target/native"
CROSS = ROOT / PLACE
TRIPLE = "x86_64-pc-windows-" + ("gnu" if MAC else "msvc")
RECEIPT = "psychoengine-player.json"


def sha(data):
    return hashlib.sha256(data).hexdigest()


def tree(folder):
    return {f.relative_to(folder).as_posix(): f.read_bytes() for f in folder.rglob("*") if f.is_file()}


class Program:
    """The parts of a Windows program that Explorer and the loader read."""
    def __init__(self, data):
        self.data = data
        self.pe, = struct.unpack_from("<I", data, 60)
        self.optional = self.pe + 24
        count, size = self.u16(self.pe + 6), self.u16(self.pe + 20)
        table = self.optional + size
        self.sections = {}
        for at in range(table, table + 40 * count, 40):
            name = data[at:at + 8].rstrip(b"\0").decode()
            used, address, stored, start = struct.unpack_from("<4I", data, at + 8)
            assert name not in self.sections, name
            assert start + stored <= len(data) and address % 4096 == 0, name
            self.sections[name] = (address, used, start, stored)
        # Windows loads a program only when its sections follow each other without a gap.
        page = lambda size: -(-size // 4096) * 4096
        spans = [(a, page(a + (used or stored))) for a, used, _, stored in self.sections.values()]
        assert all(end == start for (_, end), (start, _) in zip(spans, spans[1:])), spans
        assert self.u32(self.optional + 56) == spans[-1][1], "SizeOfImage"

    def u16(self, at):
        return struct.unpack_from("<H", self.data, at)[0]

    def u32(self, at):
        return struct.unpack_from("<I", self.data, at)[0]

    def body(self, name):
        _, _, start, stored = self.sections[name]
        return self.data[start:start + stored]

    def resources(self):
        base, _, start, _ = self.sections[".rsrc"]
        assert self.u32(self.optional + 112 + 16) == base
        out = {}
        def walk(at, path):
            for i in range(self.u16(at + 12) + self.u16(at + 14)):
                key, to = self.u32(at + 16 + 8 * i), self.u32(at + 20 + 8 * i)
                if to >> 31:
                    walk(start + (to & 0x7fffffff), (*path, key))
                else:
                    address, size = self.u32(start + to), self.u32(start + to + 4)
                    out[(*path, key)] = self.data[start + address - base:start + address - base + size]
        walk(start, ())
        return out


def expected_runtime_dlls(player_dir=CROSS):
    """Return the exact non-shader-compiler DLLs expected beside an exported Windows game."""
    player_exe = player_dir / "psychoengine-player.exe"
    receipt = json.loads((player_dir / RECEIPT).read_text(encoding="utf-8"))
    assert receipt["triple"] == TRIPLE, (receipt["triple"], TRIPLE)
    imports = vc_runtime.pe_imports(player_exe)
    expected = {}
    if "sdl3.dll" in imports or (player_dir / "SDL3.dll").is_file() or (ROOT / "ffi/sdl3/vendor/windows-x64/lib/SDL3.dll").is_file():
        src = player_dir / "SDL3.dll"
        if not src.is_file():
            src = ROOT / "ffi/sdl3/vendor/windows-x64/lib/SDL3.dll"
        assert src.is_file(), "SDL3.dll must be staged beside the Windows player or in ffi/sdl3/vendor"
        expected["SDL3.dll"] = sha(src.read_bytes())
    for name in ("libcrypto-3.dll", "libssl-3.dll"):
        if name in imports:
            expected[name] = sha((player_dir / name).read_bytes())
    vc_needed = sorted(dll for dll in imports if dll in vc_runtime.ALLOWED_DLLS)
    receipt_vc = receipt.get("runtimeDlls") or {}
    if not MAC:
        assert set(vc_needed) <= set(receipt_vc), (vc_needed, receipt_vc)
    for dll in sorted(set(vc_needed) | set(receipt_vc)):
        src = player_dir / dll
        assert src.is_file(), f"Missing VC++ runtime DLL beside player: {src}"
        digest = sha(src.read_bytes())
        if dll in receipt_vc:
            assert receipt_vc[dll] == digest, (dll, receipt_vc[dll], digest)
        expected[dll] = digest
    return expected


def check_program(path, name):
    """The exported program against the player it was made from."""
    raw, player = path.read_bytes(), Program((CROSS / "psychoengine-player.exe").read_bytes())
    linkage = checks.inspect_binary(checks.WIN, path)
    # Every non-Windows-builtin imported DLL (direct, delay-load, and transitive) must sit beside the .exe.
    present = {f.name.lower(): f for f in path.parent.iterdir() if f.is_file()}
    checked, queue = set(), list(vc_runtime.pe_imports(path))
    while queue:
        dll = queue.pop(0)
        if dll in checked or vc_runtime.is_windows_builtin(dll):
            continue
        checked.add(dll)
        assert dll in present, f"Exported Windows executable imports '{dll}', which is missing beside {path.name}"
        queue.extend(vc_runtime.pe_imports(present[dll]))
    program = Program(raw)
    assert program.u16(program.optional + 68) == 2, "a windowed program, so no console opens"
    stack, = struct.unpack_from("<Q", raw, program.optional + 72)
    assert stack >= 8 << 20, stack
    # Nothing the player runs has changed.
    # The export copies the player's resources to a section of its own and renames the old one.
    named = {name: ".oldrsrc" if name == ".rsrc" else name for name in player.sections}
    for old, new in named.items():
        assert program.body(new) == player.body(old), old
    assert set(program.sections) - set(named.values()) == {".rsrc"}
    resources = program.resources()
    # The heap that many threads share faster. Without its manifest Windows takes the older one.
    manifests = [v for k, v in resources.items() if k[0] == 24]
    assert len(manifests) == 1 and b">SegmentHeap<" in manifests[0], manifests
    icons = {k[1]: v for k, v in resources.items() if k[0] == 3}
    group = resources[(14, 1, 0x409)]
    sides = []
    for at in range(6, len(group), 14):
        w, h, _, _, _, bits, size, index = struct.unpack_from("<BBBBHHIH", group, at)
        assert w == h and bits == 32 and len(icons[index]) == size
        sides.append(w or 256)
        if not w:
            assert icons[index].startswith(b"\x89PNG") and struct.unpack(">II", icons[index][16:24]) == (256, 256)
    assert sides == [16, 20, 24, 32, 40, 48, 64, 128, 256], sides
    text = resources[(16, 1, 0x409)].decode("utf-16-le", "ignore")
    for wanted in (name, path.name, "FileDescription", "ProductVersion"):
        assert wanted in text, wanted
    # No path of this machine, in either encoding.
    for private in (str(Path.home()), str(ROOT)):
        assert private.encode() not in raw and private.encode("utf-16-le") not in raw
    return dict(bytes=len(raw), sha256=sha(raw), stack=stack, libraries=linkage["libraries"],
                sections=list(program.sections), icon=sha(icons[9]))


def check_folder(folder, out, expected):
    """Every file is the one its manifest names, and there is no other."""
    names = set(expected) | {"content/" + n for n in tree(folder / "content")}
    assert set(tree(folder)) == names, set(tree(folder)) ^ names
    manifest = json.loads((folder / "content/manifest.json").read_text())
    assert sha((folder / "content/manifest.json").read_bytes()) == out["manifestSha256"]
    stored = {"manifest.json"}
    for name, item in manifest["files"].items():
        packed = item.get("brotli")
        data = (folder / "content" / (name + ".br" if packed else name)).read_bytes()
        stored.add(name + ".br" if packed else name)
        assert (len(data), sha(data)) == ((packed or item)["bytes"], (packed or item)["sha256"]), name
    assert stored == set(tree(folder / "content"))
    return len(stored)


def session(p):
    """export.native. On a Mac, beside the same build exported for the Mac."""
    rev = author(p)
    p.export(rev)
    (p.root / "assets/icon.png").write_bytes(icon_png(96, 64))
    export = lambda path, **a: p.call("export.native", build=p.build, path="dist/" + path, requestKey=path, **a)
    refuse = lambda reason, **a: p.call("export.native", build=p.build, path="dist/no", requestKey="no", reject=reason, **a)
    refuse("no windows-x64 player at", target="windows-x64")
    refuse("no desktop target", target="windows")
    # A player whose bytes, version or platform are not what its receipt says.
    home = Path(p.env["ENGINE_HOME"]) / PLACE
    shutil.copytree(CROSS, home)
    good = json.loads((home / RECEIPT).read_text())
    with (home / "psychoengine-player.exe").open("ab") as f:
        f.write(b"\0")
    refuse("differs from its build receipt", target="windows-x64")
    # The start of a Mac program, whose name says it is for Windows.
    (home / "psychoengine-player.exe").write_bytes(struct.pack("<4I", 0xfeedfacf, 0x0100000c, 0, 2) + bytes(112))
    refuse("program, not windows-x64", target="windows-x64")
    shutil.copy2(CROSS / "psychoengine-player.exe", home / "psychoengine-player.exe")
    (home / RECEIPT).write_text(json.dumps(dict(good, version="0.0.1")))
    refuse("is from PsychoEngine 0.0.1", target="windows-x64")
    (home / RECEIPT).unlink()
    refuse("has no build receipt", target="windows-x64")
    runtime_dlls = expected_runtime_dlls(CROSS)
    vc_dlls = sorted(n for n in runtime_dlls if n in vc_runtime.ALLOWED_DLLS)
    if vc_dlls:
        shutil.rmtree(home)
        shutil.copytree(CROSS, home)
        (home / vc_dlls[0]).unlink()
        refuse("Visual C++ runtime library", target="windows-x64")
    shutil.rmtree(home)
    link_folder(home, CROSS)
    refuse("application bundle is for macOS", target="windows-x64", app=True)
    assert not (p.root / "dist/no").exists()

    # The export for this machine. On Windows that is the same program.
    mac, win = export("mac"), export("win", target="windows-x64")
    assert (mac["target"], win["target"]) == (("macos-arm64" if os.uname().machine == "arm64" else "macos-x64") if MAC else "windows-x64", "windows-x64")
    assert win == export("win", target="windows-x64"), "a repeated export returns its first receipt"
    mac_dir, win_dir = Path(mac["path"]), Path(win["path"])
    assert mac["manifestSha256"] == win["manifestSha256"] and tree(mac_dir / "content") == tree(win_dir / "content")
    exe = Path(win["executable"])
    assert exe.parent == win_dir and exe.suffix == ".exe" and exe.stem == Path(mac["executable"]).name.removesuffix(".exe")
    assert win["playerSha256"] == sha(exe.read_bytes())
    assert set(win.get("shaderCompiler", {})).isdisjoint(runtime_dlls), (win.get("shaderCompiler"), runtime_dlls)
    files = check_folder(win_dir, win, {exe.name, "THIRD-PARTY-NOTICES.txt", *win.get("shaderCompiler", {}), *runtime_dlls})
    for dll_name, dll_sha in runtime_dlls.items():
        assert sha((win_dir / dll_name).read_bytes()) == dll_sha, dll_name
    notice = (win_dir / "THIRD-PARTY-NOTICES.txt").read_text(encoding="utf-8")
    assert notice.startswith("PsychoEngine desktop player for " + TRIPLE) and ("MinGW-w64" in notice) == MAC
    if vc_dlls:
        assert vc_runtime.HEADING in notice, "missing VC++ runtime notice section"
        for dll_name in vc_dlls:
            assert dll_name in notice, dll_name
    if MAC:
        assert (mac_dir / "THIRD-PARTY-NOTICES.txt").read_text() != notice
        # The same content for another platform is still a different export.
        p.call("export.native", build=p.build, path="dist/mac", target="windows-x64", requestKey="over", reject="different content")
    else:
        assert tree(mac_dir) == tree(win_dir), "the default target is windows-x64"
        refuse("a macos-arm64 machine", target="macos-arm64")
    again = export("win-again", target="windows-x64")
    assert tree(Path(again["path"])) == tree(win_dir), "two exports are the same bytes"

    name = json.loads((win_dir / "content/world.json").read_text())["game"]["name"]
    program = check_program(exe, name)
    first = p.call("export.zip", path="dist/win", requestKey="zip")
    assert first == p.call("export.zip", path="dist/win", requestKey="zip") and Path(first["path"]).parent == p.root / "dist"
    assert p.call("export.zip", path="dist/win-again", output="dist/other/game.zip", requestKey="zip-2")["sha256"] == first["sha256"]
    p.call("export.zip", path="dist/win", output="game.zip", requestKey="zip-3", reject="dist")
    branded = export("win-icon", target="windows-x64", icon="assets/icon.png")
    assert branded["icon"] == "game" and branded["manifestSha256"] == export("mac-icon", icon="assets/icon.png")["manifestSha256"]
    assert check_program(Path(branded["executable"]), name)["icon"] != program["icon"]
    assert not [w for w in win.get("warnings", []) if "source last changed" in w], win["warnings"]
    # Microsoft's shader compiler, staged by hand beside a finished player. The DLL is made up.
    home.unlink()
    shutil.copytree(CROSS, home)
    release = p.temp / "dxc"
    release.mkdir()
    (release / "dxcompiler.dll").write_bytes(compiler((1, 9, 2607, 13)))
    (release / "LICENSE-TEST.txt").write_text("made-up terms\n")
    subprocess.run([sys.executable, "-B", str(ROOT / "scripts/shader_compiler.py"), "--from", str(release), "--output", str(home),
                    "--notices", str(home / "NATIVE-THIRD-PARTY-NOTICES.txt")], check=True, capture_output=True)
    dxc = export("win-dxc", target="windows-x64")
    assert dxc["shaderCompiler"] == {"dxcompiler.dll": sha((release / "dxcompiler.dll").read_bytes())}, dxc
    assert any("not cleared for giving to others" in w for w in dxc["warnings"]), dxc["warnings"]
    folder = Path(dxc["path"])
    check_folder(folder, dxc, {exe.name, "THIRD-PARTY-NOTICES.txt", "dxcompiler.dll", *runtime_dlls})
    dxc_notice = (folder / "THIRD-PARTY-NOTICES.txt").read_text(encoding="utf-8")
    assert "made-up terms" in dxc_notice
    if vc_dlls:
        assert vc_runtime.HEADING in dxc_notice, "re-running shader_compiler.py dropped the VC++ notice section"
    shutil.rmtree(home)
    link_folder(home, CROSS)
    return dict(files=files, warnings=win.get("warnings", []), program=program)


def example(p):
    """The documented command, on a project folder whose game has details of its own."""
    project = bell_yard(p.temp / "bell-yard")
    game = json.loads((project / "game.json").read_text(encoding="utf-8"))
    game["release"] = dict(version="2.7.1-beta.3", company="Two Lamps", copyright="© 2026 Two Lamps", icon="own.png")
    (project / "game.json").write_text(json.dumps(game), encoding="utf-8")
    (project / "own.png").write_bytes(b"GIF89a")
    shipped = lambda *a: subprocess.run([str(p.binary), "zip", *map(str, a)], capture_output=True, text=True, encoding="utf-8", env=p.env, cwd=ROOT, timeout=600)
    refused = subprocess.run([str(p.binary), "export", str(project), "--target", "windows-x64", "--output", "dist/refused"],
                             capture_output=True, text=True, encoding="utf-8", env=p.env, cwd=ROOT, timeout=60)
    assert refused.returncode and "own.png from game.release.icon: the icon must be a PNG" in refused.stdout + refused.stderr, refused
    assert not list((project / "dist").glob("refused*"))
    (project / "own.png").write_bytes(icon_png(300, 200))
    proc = subprocess.run([str(p.binary), "export", str(project), "--target", "windows-x64", "--output", "dist/windows"],
                          capture_output=True, text=True, env=p.env, cwd=ROOT, timeout=600)
    assert not proc.returncode, proc.stdout + proc.stderr
    out = json.loads(proc.stdout)
    folder, exe = Path(out["path"]), Path(out["executable"])
    assert out["target"] == "windows-x64" and exe == folder / "bell-yard.exe", out
    runtime_dlls = expected_runtime_dlls(CROSS)
    files = check_folder(folder, out, {exe.name, "THIRD-PARTY-NOTICES.txt", *out.get("shaderCompiler", {}), *runtime_dlls})
    program = check_program(exe, "Bell Yard")
    assert (out["version"], out["icon"]) == ("2.7.1-beta.3", "game"), out
    if not MAC:
        # As Explorer reads them.
        said = win32.details(exe)
        assert said["CompanyName"] == "Two Lamps" and said["LegalCopyright"] == "© 2026 Two Lamps", said
        assert said["FileVersion"] == said["ProductVersion"] == "2.7.1-beta.3" and said["fixed"][2:4] == (2 << 16 | 7, 1 << 16), said
    archive = zipped(shipped, folder, p.temp, out.get("warnings", []))
    if "WINDOWS_KEEP" in os.environ:
        shutil.copytree(folder, os.environ["WINDOWS_KEEP"])
    return dict(files=files, program=program, archive=archive)


def zipped(command, folder, temp, warned):
    """One zip of the export, read by two programs that know nothing of the engine."""
    def made(*a):
        proc = command(folder, *a)
        assert not proc.returncode, proc.stdout + proc.stderr
        return json.loads(proc.stdout)
    out = made()
    # The compiler of the computer that runs this can be one or the other.
    assert ("warnings" in out) == any("not cleared" in w for w in warned), (out, warned)
    path = Path(out["path"])
    assert path == folder.parent / "bell-yard-2.7.1-beta.3-windows-x64.zip" and out["signed"] is False, out
    raw = path.read_bytes()
    assert (out["bytes"], out["sha256"], out["files"]) == (len(raw), sha(raw), len(tree(folder)))
    want = {"bell-yard/" + name: data for name, data in tree(folder).items()}
    with zipfile.ZipFile(path) as z:
        assert z.testzip() is None and [i.filename for i in z.infolist()] == sorted(want)
        assert all(z.read(i) == want[i.filename] and i.date_time == (1980, 1, 1, 0, 0, 0) for i in z.infolist())
    # Windows and macOS come with this one.
    tar = Path(os.environ["SystemRoot"], "System32/tar.exe") if os.name == "nt" else "tar"
    (temp / "unpacked").mkdir()
    subprocess.run([str(tar), "-xf", str(path), "-C", str(temp / "unpacked")], check=True, timeout=120)
    assert tree(temp / "unpacked") == want
    again = made("--output", temp / "again.zip")
    assert again["sha256"] == out["sha256"]
    # A damaged game is not shipped, and the zip that is there stays.
    orders_name = "orders.venom"
    orders = folder / "content" / orders_name
    data = orders.read_bytes()
    orders.write_bytes(data[:-1] + bytes([data[-1] ^ 1]))
    proc = command(folder)
    assert proc.returncode and f"content/{orders_name}' differs from the exported game" in proc.stdout + proc.stderr, proc
    orders.write_bytes(data)
    assert path.read_bytes() == raw and [f.name for f in folder.parent.iterdir() if f.is_file()] == [path.name]
    return dict(bytes=len(raw), of=sum(map(len, want.values())))


if __name__ == "__main__":
    assert sys.platform in ("darwin", "win32"), "only a Mac and a Windows PC build the Windows player"
    for path in (HOST, CROSS / "psychoengine-player.exe"):
        assert path.is_file(), "build both players: scripts/native.sh, then scripts/native.sh --target windows-x64"
    # With a web player the test has an engine folder of its own, without a Windows player.
    with fixture("windows-export", client=ROOT / "target/client") as (p, _):
        p.env.pop("ENGINE_NATIVE_PLAYER", None)
        if MAC:
            p.env["ENGINE_NATIVE_PLAYER"] = str(HOST)
        report = dict(session=session(p), example=example(p))
        if "WINDOWS_PROOF" in os.environ:
            Path(os.environ["WINDOWS_PROOF"]).write_text(json.dumps(report, indent=2) + "\n")
        print(json.dumps(report))
