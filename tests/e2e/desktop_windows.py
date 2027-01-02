"""An exported game as Windows itself sees it: its console, messages, icon, details, window and paths.

It covers "A game exported on a Mac" in docs/platform-checks.md, with a game exported on this PC. Every
answer comes from the functions that Explorer, Task Manager and the shells use (tests/plugins/win32.py).
A game exported elsewhere takes the same checks: WINDOWS_GAME names its .exe, with content/ beside it, and
WINDOWS_DIGEST the digest that dev.route gives for its route ring on the machine that exported it.

Needs Windows, and a player built by scripts/native.sh. DESKTOP_PROOF names a file for the report.
DESKTOP_SHOTS names a folder for pictures of the icons and of each first start. It opens windows.
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time
import uuid
sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "plugins"))
from engine_fixture import BELL_YARD, ROOT, bell_yard, fixture
from desktop_backends import DXC, start
from desktop_player import PLAYER, author, icon_png, sha256
if os.name == "nt":
    import win32

NAME = "Nächtliche Straße 灯"
# The route that the exported game plays.
ROUTE = "ring"
# A game with an interface of its own for the time its shaders take. It opens on the scene.
LOADING = (192, 96, 16)
INTERFACE = dict(version=1, presentation=dict(startup=dict(waitForEarlyMaterials=True)),
    css="#loading { width: 100%; height: 100%; background: #c06010; color: #ffffff; font-size: 28px; padding: 40px; }",
    jsx="""function view(u){
  if(u.game.phase==="loading") return <screen id="loading"><text role="status">Preparing the road</text></screen>
  return u.game.phase==="playing"?<screen/>:<screen><button id="begin" autofocus onPress="begin">Start</button></screen>
}
function handle(e){if(e.action==="begin")command("start")}""")
SIDES = (16, 20, 24, 32, 40, 48, 64, 128, 256)
SHOTS = os.environ.get("DESKTOP_SHOTS")
# The answer to --version. A player has it in its receipt.
RECEIPT = PLAYER.with_name("psychoengine-player.json")
VERSION = json.loads(RECEIPT.read_text())["version"] if RECEIPT.is_file() else None


def environment(**changes):
    return {**{k: v for k, v in os.environ.items() if not k.startswith(("WGPU_", "PSYCHOENGINE_"))}, **changes}


def shells(exe, work):
    """--version and an error through each shell: on its console, captured and in a file."""
    work.mkdir(parents=True)
    bash, terminal = Path("C:/Program Files/Git/bin/bash.exe"), Path("C:/Program Files/Git/usr/bin/mintty.exe")
    pwsh, old, report = shutil.which("pwsh"), shutil.which("powershell"), {}
    wrong, reason = "--no-such-option", "Unknown option --no-such-option"
    before = win32.consoles()

    # Nothing redirected: the text must be on the console that started the game.
    lines = {"cmd": f'cmd /d /v:on /c "start "" /wait "{exe}" %s & exit !errorlevel!"'}
    for name, program in (("PowerShell 7", pwsh), ("Windows PowerShell", old)):
        if program:
            lines[name] = f"\"{program}\" -NoProfile -Command \"exit (Start-Process -Wait -PassThru -NoNewWindow '{exe}' '%s').ExitCode\""
            lines[name+", new window"] = f"\"{program}\" -NoProfile -Command \"exit (Start-Process -Wait -PassThru '{exe}' '%s').ExitCode\""
            # Without -Wait the shell goes on, and the text follows.
            lines[name+", not waiting"] = f"\"{program}\" -NoProfile -Command \"& '{exe}' %s\""
    if bash.is_file():
        lines["Git Bash"] = f"\"{bash}\" -c \"'{exe.as_posix()}' %s\""
    for name, line in lines.items():
        code, text = win32.on_console(line % "--version", work)
        assert text == VERSION and not code, (name, code, text)
        code, text = win32.on_console(line % wrong, work)
        assert reason in text and (code == 1 or "not waiting" in name), (name, code, text)
        report[name] = "console"

    # Captured and redirected, with the exit code.
    def run(*command):
        return subprocess.run(command, capture_output=True, text=True, encoding="utf-8", errors="replace", cwd=work, timeout=60, stdin=subprocess.DEVNULL)
    def script(name, text):
        (work/name).write_text(text, encoding="utf-8-sig" if name.endswith("ps1") else "utf-8", newline="\r\n" if name.endswith("cmd") else "\n")
        return str(work/name)
    # Plain start hands a windowed program no file to write to. With /b it does.
    # The folder's name is not ASCII, and a batch file is read in the console's code page.
    batch = script("run.cmd", """@echo off
chcp 65001 > nul
"%~1" --version > cmd.txt
echo version %errorlevel%
"%~1" --no-such-option > nul 2> cmd-error.txt
echo error %errorlevel%
for /f %%v in ('^""%~1" --version^"') do echo captured %%v
start "" /b /wait "%~1" --version > cmd-wait.txt
echo waited %errorlevel%
""")
    got = run("cmd", "/d", "/c", batch, str(exe))
    assert got.stdout.split("\n")[:4] == ["version 0", "error 1", "captured "+VERSION, "waited 0"], (got.stdout, got.stderr)
    assert (work/"cmd.txt").read_text().strip() == (work/"cmd-wait.txt").read_text().strip() == VERSION
    assert reason in (work/"cmd-error.txt").read_text()
    # PowerShell waits for a windowed program only when something reads its output through a pipe.
    powershell = script("run.ps1", """param($game)
$v = & $game --version | Out-String; "version $LASTEXITCODE $($v.Trim())"
$e = & $game --no-such-option 2>&1 | Out-String; "error $LASTEXITCODE $($e.Contains('Unknown option --no-such-option'))"
$p = Start-Process $game '--version' -Wait -PassThru -RedirectStandardOutput ps.txt; "waited $($p.ExitCode) $((Get-Content ps.txt).Trim())"
""")
    for name, program in (("PowerShell 7", pwsh), ("Windows PowerShell", old)):
        if program:
            got = run(program, "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", powershell, str(exe))
            assert got.stdout.split("\n")[:3] == ["version 0 "+VERSION, "error 1 True", "waited 0 "+VERSION], (name, got.stdout, got.stderr)
            report[name] += ", captured, file"
    report["cmd"] += ", captured, file"
    if bash.is_file():
        sh = script("run.sh", """v=$("$1" --version); echo "version $? $v"
e=$("$1" --no-such-option 2>&1); echo "error $? $(echo "$e" | head -1)"
"$1" --version > sh.txt; echo "file $? $(cat sh.txt)"
"$1" --version | cat
""")
        got = run(str(bash), sh, str(exe))
        assert got.stdout.replace("\r", "").split("\n")[:4] == ["version 0 "+VERSION, "error 1 "+reason, "file 0 "+VERSION, VERSION], (got.stdout, got.stderr)
        report["Git Bash"] += ", captured, file"
        if terminal.is_file():
            # The Git Bash window is not a Windows console.
            log = work/"mintty.txt"
            run(str(terminal), "-w", "hide", "-l", str(log), "-e", "/usr/bin/sh", "-c", '"$0" --version; echo "code $?"; "$0" --no-such-option; echo "code $?"', str(exe))
            text = log.read_text(encoding="utf-8", errors="replace")
            assert VERSION in text and reason in text and "code 0" in text and "code 1" in text, text
            report["Git Bash window"] = "terminal"
    assert win32.consoles() <= before, "a console window opened"
    return report


def failures(exe, work):
    """Without its content the game says so in a message box, but only to a person."""
    lone = work/"no content"
    lone.mkdir(parents=True)
    broken = lone/exe.name
    shutil.copy2(exe, broken)
    said = win32.apart("message", broken)
    assert said["title"] == exe.stem and said["code"] == 1 and len(said["buttons"]) == 1, said
    text = "\n".join(said["text"])
    assert text.startswith("No game content found. Looked in "+str(lone.resolve()/"content")) and "Resources" in text, text
    assert "\\\\?\\" not in text, text
    # Nobody can click in any of these.
    steps, route = work/"steps.json", work/"route.json"
    steps.write_text('[{"exit": true}]')
    route.write_text("{}")
    for arguments in (["--script", str(steps)], ["--route", str(route), "--report", str(work/"no.json")]):
        assert win32.apart("message", broken, subprocess.list2cmdline(arguments)) == dict(code=1, text=None), arguments
    assert win32.apart("hidden", 20, broken) == 1, "a message box waits where nobody can see it"
    got = subprocess.run([str(broken)], capture_output=True, text=True, encoding="utf-8", timeout=30)
    assert got.returncode == 1 and got.stderr.strip() == text, got
    return said


def sheet(exe, name):
    """The icon at each size on white and on black, as one picture."""
    width, height = sum(SIDES)+8*len(SIDES), 2*264
    out, x = bytearray((b"\xff\xff\xff\xff"*width)*264+(b"\x20\x20\x20\xff"*width)*264), 0
    for side in SIDES:
        rgba = win32.icon(exe, side)
        for top in (4, 268):
            for y in range(side):
                for k in range(side):
                    r, g, b, a = rgba[(y*side+k)*4:][:4]
                    at = ((top+y)*width+x+k)*4
                    out[at:at+3] = bytes(min(255, v+out[at+i]*(255-a)//255) for i, v in enumerate((r, g, b)))
        x += side+8
    win32.png(Path(SHOTS)/(name+".png"), width, height, bytes(out))


def identity(exe, name, game_icon):
    """The icon at every size and the details, read back by Windows."""
    count, shown = win32.shown_icons(exe)
    assert count == 1 and shown == [True, True], (count, shown)
    for side in SIDES:
        rgba = win32.icon(exe, side)
        alpha = rgba[3::4]
        assert max(alpha) == 255 and min(alpha) < 8, (side, "the icon is square with clear corners")
        r, g, b, a = rgba[(side//2*side+side//2)*4:][:4]
        # The test's icon goes from red to white across, with half of it clear above and below.
        assert not game_icon or a == 255 and r > 240 and abs(g-128) < 20 and abs(b-128) < 24, (side, r, g, b, a)
    said = win32.details(exe)
    # Task Manager shows FileDescription.
    assert said["FileDescription"] == said["ProductName"] == name and said["OriginalFilename"] == exe.name, said
    assert said["fixed"][0] == 0xfeef04bd and said["FileVersion"] == said["ProductVersion"], said
    return {k: said[k] for k in ("FileDescription", "ProductVersion", "OriginalFilename")}


def fresh(folder, exe, work):
    """A copy under a new name. NVIDIA's driver keeps its shaders by the program's name."""
    shutil.copytree(folder, work)
    program = work/f"first-{uuid.uuid4().hex[:8]}.exe"
    (work/exe.name).rename(program)
    return program


def driver_cache(work):
    """A folder of this test for what NVIDIA's Vulkan driver keeps. Its own holds 1 GiB for all programs, and a
    cold start adds up to 80 MB that nobody reads again, until the driver forgets the shaders of real games."""
    folder = work/"driver"
    folder.mkdir(parents=True, exist_ok=True)
    return dict(__GL_SHADER_DISK_CACHE="1", __GL_SHADER_DISK_CACHE_PATH=str(folder))


def first_start(program, work, backend, loads=False):
    """A first start in a window that nobody scripts, with no shader kept anywhere. Windows is asked all the while.

    `loads` is for the game whose loading screen is above. Other games show the player's own picture on black."""
    log, shots, pictures = work/"stderr.txt", [], []
    work.mkdir(parents=True)
    with log.open("wb") as errors:
        begun = time.monotonic()
        proc = subprocess.Popen([str(program), "--size", "640x360", "--audio", "null", "--data", str(work/"data")], stderr=errors, stdout=errors,
                                cwd=work, env=environment(WGPU_BACKEND=backend, PSYCHOENGINE_SHADER_CACHE=str(work/"shaders"), **driver_cache(work)))
        try:
            window, answered, silences, loading, brand, up, played = None, 0, [], [], [], None, None
            while played is None:
                now = time.monotonic()-begun
                assert proc.poll() is None and now < 170, (proc.returncode, now, log.read_text(errors="replace")[-2000:])
                if not window:
                    window, answered = next(iter(win32.windows(proc.pid)), None), now
                # Windows is asked while the window is silent. Once it answers, it is no longer hung.
                if window and not window.hung and window.ask(0, wait=100) is None:
                    continue
                if window:
                    up = up or now
                    silences.append((round(now-answered, 1), round(answered, 1)))
                    answered = now
                    assert not window.hung, f"Windows calls the window unresponsive at {now:.1f} s. Longest silences and their starts: {sorted(silences)[-4:]}"
                    width, height, rgba = window.picture()
                    # Inside the frame and the title bar.
                    inside = b"".join(rgba[(y*width+width//10)*4:(y*width+width*9//10)*4] for y in range(height//6, height*9//10, 7))
                    colours = len({inside[i:i+3] for i in range(0, len(inside), 28)})
                    corner = inside[-4:-1]
                    assert min(corner) < 250 or colours > 400, f"a white window at {now:.1f} s"
                    if not pictures or abs(colours-pictures[-1]) > 40:
                        shots.append((round(now, 1), colours, width, height, rgba))
                        pictures.append(colours)
                    if max(abs(a-b) for a, b in zip(corner, LOADING)) < 6:
                        loading.append(now)
                    elif max(corner) < 4:
                        if colours > 2:
                            brand.append(now)
                    elif colours > 400:
                        played = now
                time.sleep(.1)
            time.sleep(1)
            shots.append((round(time.monotonic()-begun, 1), 0, *window.picture()))
            assert window.icon(True) and window.icon(False), "the window has no icon"
            window.close()
            # The window is gone at once, but a pipeline that still compiles for later is finished first.
            assert proc.wait(60) == 0, log.read_text(errors="replace")
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()
    assert not loads or loading and loading[0] < played/2, ("no loading screen", loading[:1], played)
    # Windows can hold a program that it has never seen for many seconds before it starts.
    assert loads or brand and brand[0]-up < (played-up)/2, ("no picture while the shaders compile", up, brand[:1], played)
    if SHOTS:
        name = work.name
        for i, (at, _, width, height, rgba) in enumerate(shots):
            opaque = bytearray(rgba)
            opaque[3::4] = b"\xff"*(width*height)
            win32.png(Path(SHOTS)/f"{name}-{i}-{at}s.png", width, height, bytes(opaque))
    return dict(sceneSeconds=round(played, 1), loadingSeconds=[round(t, 1) for t in (loading[0], loading[-1])] if loading else None, pictureSeconds=[round(t, 1) for t in (brand[0], brand[-1])] if brand else None, longestSilences=[dict(seconds=s, start=at) for s, at in sorted(silences)[:-4:-1]], pictures=len(shots))


def route(exe, recorded, digest, work):
    """`start /wait` plays a recorded route to the digest of the machine that exported it."""
    work.mkdir(parents=True)
    report = work/"report.json"
    shutil.copy2(recorded, work/"route.json")
    code, text = win32.on_console(f'cmd /d /c "start "" /wait "{exe}" --route route.json --report report.json"', work, timeout=120)
    assert not code and not text, (code, text)
    got = json.loads(report.read_text(encoding="utf-8"))
    assert got["verdict"] == "pass" and got["digest"] == digest, (got["verdict"], got["digest"], digest)
    return dict(verdict=got["verdict"], digest=digest, ticks=got["tick"])


def far(path):
    """A path in the form that has no limit of 260 characters, for Python's own calls."""
    return Path("\\\\?\\"+str(path))


def paths(folder, exe, work, engine, project, env):
    """A folder whose files pass 260 characters, for the export and for the game."""
    report = {}
    # The program's own path stays short enough to be opened. Its content's do not.
    deep = work
    while len(str(deep/exe.name)) < 248:
        deep = deep/("Spiele "+"ö"*min(40, max(1, 248-len(str(deep/exe.name))-8)))
    shutil.copytree(far(folder), far(deep))
    longest = max(len(str(f)) for f in deep_files(deep))
    assert longest > 260, longest
    got = start(work/"run", deep/exe.name, 240, steps=SMALL, WGPU_BACKEND="vulkan")
    assert not got[0].returncode and got[2], got[0].stderr[-2000:]
    report["played"] = dict(program=len(str(deep/exe.name)), longestFile=longest)
    output = "dist/"+"/".join(["lang"*12]*5)
    proc = subprocess.run([str(engine), "export", str(project), "--target", "native", "--output", output], capture_output=True, text=True,
                          encoding="utf-8", env=env, cwd=ROOT, timeout=600)
    assert not proc.returncode, (proc.stdout, proc.stderr)
    made = json.loads(proc.stdout)
    count = sum(1 for _ in deep_files(Path(made["path"])))
    assert len(made["executable"]) > 260 and count > 5, made
    assert any("Windows starts none" in w for w in made["warnings"]), made["warnings"]
    report["exported"] = len(made["executable"])
    # The fixture removes its folder without the longer form.
    shutil.rmtree(far(work))
    shutil.rmtree(far(project/"dist"/("lang"*12)))
    return report


def deep_files(folder):
    text = str(folder)
    base = Path(text) if text.startswith("\\\\?\\") else far(folder)
    return [Path(str(f).removeprefix("\\\\?\\")) for f in base.rglob("*") if f.is_file()]


SMALL = [{"wait": {"frames": 10}}, {"inspect": "menu.json", "capture": "menu.png"}]


def busy(p, target):
    """Exports while the last one plays, and a player build's last step while the player runs."""
    out = p.call("export.native", build=p.build, path="dist/running", requestKey="running", target=target)
    exe = Path(out["executable"])
    work = p.temp/"running"
    work.mkdir()
    (work/"script.json").write_text(json.dumps([{"wait": {"phase": "menu"}}, {"inspect": "open.json"}, {"wait": {"phase": "playing"}}]))
    with (work/"stderr.txt").open("wb") as errors:
        proc = subprocess.Popen([str(exe), "--size", "320x180", "--audio", "null", "--data", str(work/"data"), "--script", str(work/"script.json")], stderr=errors, cwd=work, env=environment())
        try:
            end = time.monotonic()+170
            while not (work/"open.json").is_file():
                assert proc.poll() is None and time.monotonic() < end, (work/"stderr.txt").read_text(errors="replace")
                time.sleep(.2)
            again = p.call("export.native", build=p.build, path="dist/running", requestKey="running-2", target=target)
            assert again["playerSha256"] == out["playerSha256"] == sha256(exe.read_bytes())
            p.call("export.native", build=p.build, path="dist/running", requestKey="running-3", target=target, icon="assets/icon.png", reject="destination exists with different content")
            beside = p.call("export.native", build=p.build, path="dist/beside", requestKey="beside", target=target)
            assert Path(beside["executable"]).is_file() and proc.poll() is None
        finally:
            proc.kill()
            proc.wait()
    return "refused over the running game, exported beside it"


def session(p):
    """The default target and windows-x64 give the same program. A game of its own icon."""
    rev = author(p)
    p.export(p.call("scene.patch", base=rev, ops=[dict(op="ui.set", source=INTERFACE)], requestKey="interface")["revision"])
    (p.root/"assets/icon.png").write_bytes(icon_png(96, 64))
    export = lambda path, **a: p.call("export.native", build=p.build, path="dist/"+path, requestKey=path, **a)
    default, named = export("default"), export("named", target="windows-x64")
    assert default["target"] == named["target"] == "windows-x64" and default["playerSha256"] == named["playerSha256"], (default, named)
    exe = Path(named["executable"])
    title = json.loads((exe.parent/"content/world.json").read_text(encoding="utf-8"))["game"]["name"]
    report = dict(plain=identity(exe, title, False))
    branded = Path(export("icon", target="windows-x64", icon="assets/icon.png")["executable"])
    report["branded"] = identity(branded, title, True)
    if SHOTS:
        sheet(exe, "icon-default")
        sheet(branded, "icon-game")
    for backend in ("vulkan", "dx12"):
        report["first "+backend] = first_start(fresh(exe.parent, exe, p.temp/"first"/backend), p.temp/"first"/("loading-"+backend), backend, True)
    report["busy"] = busy(p, "windows-x64")
    return report


def example(p):
    """The checklist's game with a name that Windows reserves, in a folder few programs expect."""
    project = bell_yard(p.temp/"Spiele für 灯 & Co"/"aux game")
    config = json.loads((project/"game.json").read_text(encoding="utf-8"))
    (project/"game.json").write_text(json.dumps(dict(config, id="aux", name=NAME), ensure_ascii=False), encoding="utf-8")
    (project/"icon.png").write_bytes(icon_png(96, 64))
    def engine(*args):
        proc = subprocess.run([str(p.binary), *args], capture_output=True, text=True, encoding="utf-8", env=p.env, cwd=ROOT, timeout=600)
        assert not proc.returncode, (args, proc.stdout, proc.stderr)
        return json.loads(proc.stdout)
    out = engine("export", str(project), "--target", "windows-x64", "--output", "dist/windows", "--icon", "icon.png")
    exe = Path(out["executable"])
    assert exe.name == "aux-game.exe", out
    report = checklist(exe, p.temp/"runs", project/"routes"/(ROUTE+".json"), engine("dev.route", str(project), "--route", ROUTE)["status"]["digest"], NAME, True)
    report["paths"] = paths(exe.parent, exe, p.temp/"far", p.binary, project, p.env)
    return report


def checklist(exe, runs, recorded, digest, name, game_icon):
    """What a person would check with one exported folder."""
    runs.mkdir(parents=True, exist_ok=True)
    report = dict(identity=identity(exe, name, game_icon), shells=shells(exe, runs/"shells"), failure=failures(exe, runs/"failures"))
    report["route"] = route(exe, recorded, digest, runs/"route")
    report["firstVulkan"] = first_start(fresh(exe.parent, exe, runs/"vulkan"/"game"), runs/"vulkan"/"game-vulkan", "vulkan")
    compiler = exe.with_name(DXC[0]).is_file()
    report["compiler"] = compiler
    if compiler:
        report["firstDx12"] = first_start(fresh(exe.parent, exe, runs/"dx12"/"game"), runs/"dx12"/"game-dx12", "dx12")
        assert "Direct3D 12" not in (runs/"dx12/game-dx12/stderr.txt").read_text(errors="replace")
    bare = runs/"bare"
    shutil.copytree(exe.parent, bare, ignore=shutil.ignore_patterns(*DXC))
    proc, _, state = start(runs/"bare-run", bare/exe.name, 240, steps=SMALL, WGPU_BACKEND="dx12")
    assert not proc.returncode and state and "Trying Vulkan" in proc.stderr, proc.stderr[-2000:]
    assert "dxcompiler.dll is not beside the player" in proc.stderr
    return report


if __name__ == "__main__":
    if os.name != "nt":
        sys.exit("this checks what Windows shows of an exported game. Run it on Windows")
    if SHOTS:
        Path(SHOTS).mkdir(parents=True, exist_ok=True)
    if "WINDOWS_GAME" in os.environ:
        import tempfile
        exe = Path(os.environ["WINDOWS_GAME"]).resolve()
        VERSION = subprocess.run([str(exe), "--version"], capture_output=True, text=True, timeout=30).stdout.strip()
        assert VERSION, "no version"
        world = json.loads((exe.parent/"content/world.json").read_text(encoding="utf-8"))["game"]
        with tempfile.TemporaryDirectory(dir=ROOT/"target", prefix="desktop-windows-") as folder:
            report = checklist(exe, Path(folder), BELL_YARD/"routes"/(ROUTE+".json"), os.environ["WINDOWS_DIGEST"], world["name"], False)
    else:
        assert PLAYER.is_file(), "build the desktop player with scripts/native.sh"
        with fixture("desktop-windows") as (p, _):
            p.env["ENGINE_NATIVE_PLAYER"] = str(PLAYER)
            report = dict(session=session(p), example=example(p))
    if "DESKTOP_PROOF" in os.environ:
        Path(os.environ["DESKTOP_PROOF"]).write_text(json.dumps(report, indent=2, ensure_ascii=False)+"\n", encoding="utf-8")
    print(json.dumps(report, ensure_ascii=False))
