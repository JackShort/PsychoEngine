"""Says what the threads of a game or of the engine do, and what one of them does alone.

`pe profile PLAYER REPORT` calls it, and so does `pe profile PID` for a program that runs already. PLAYER is an
exported desktop player and REPORT what `--report` or `record` wrote for a run of the same game: it plays the run
in a hidden window in real time up to `--from` and looks at the seconds after that. Needs macOS and a build with
names: `PE_NATIVE_SYMBOLS=1 ./pe export … --target native --app`, or `./scripts/native.sh --symbols`.
"""
import argparse
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import crash_symbols
import native_pace


def steps(first, args):
    """What the player does: take the recording, say when it is there, and play on until it is stopped."""
    yield {"command": {"kind": "platform", "name": "resolution", "data": {"scale": args.scale}}}
    yield {"wait": args.after, "import": "run.recording.json",
           "command": {"kind": "platform", "name": "importRecording", "data": {"replay": True}}}
    yield {"wait": {"tick": first}, "within": args.within, "inspect": "there.json"}
    yield {"wait": {"tick": 1 << 30}, "within": args.within}


def sample(pid, seconds, folder):
    """The calls of every thread of a running program, once a millisecond."""
    path = folder / "sample.txt"
    done = subprocess.run(["sample", str(pid), str(seconds), "-file", str(path)], capture_output=True, text=True, timeout=seconds + 300)
    if not path.is_file():
        raise ValueError(f"cannot look into process {pid}: {(done.stderr or done.stdout).strip()[-400:]}")
    return path.read_text(encoding="utf-8", errors="replace")


def play(player, report, folder, args):
    """Plays the run up to the tick, looks, and stops the player."""
    run = json.loads(Path(report).read_text(encoding="utf-8"))
    recording = run.get("recording", run)
    last = run.get("tick") or recording.get("ticks") or 0
    # Most games get busier, so the later half says more than the first.
    first = args.first or max(1, last // 2)
    (folder / "run.recording.json").write_text(json.dumps(recording), encoding="utf-8")
    (folder / "take.json").write_text(json.dumps(list(steps(first, args))), encoding="utf-8")
    with (folder / "player.log").open("w") as log:
        game = subprocess.Popen(
            [str(player), "--script", str(folder / "take.json"), "--script-hidden", "--data", str(folder / "data"),
             "--profile", args.profile, "--size", args.size, "--audio", "null"], stdout=log, stderr=log)
        try:
            until = time.monotonic() + args.within
            while not (folder / "there.json").is_file():
                if game.poll() is not None or time.monotonic() > until:
                    raise ValueError(f"{player} did not reach tick {first}:\n{(folder / 'player.log').read_text(errors='replace')[-1200:]}")
                time.sleep(0.02)
            return sample(game.pid, args.seconds, folder)
        finally:
            game.terminate()
            try:
                game.wait(20)
            except subprocess.TimeoutExpired:
                game.kill()


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("program", help="an exported player, or the number of a process")
    parser.add_argument("report", nargs="?")
    parser.add_argument("--from", dest="first", type=int, metavar="TICK", help="where to look. Without it from the middle of the run")
    parser.add_argument("--seconds", type=int, default=5)
    parser.add_argument("--rows", type=int, default=30, help="how many functions to list")
    parser.add_argument("--symbols", type=Path, help="the names of this build, if they are not in target/symbols")
    parser.add_argument("--size", default="1920x1080", help="of the window")
    parser.add_argument("--scale", type=float, default=1.0, help="how much of the window's width is drawn, from 0.5")
    parser.add_argument("--profile", default="high")
    parser.add_argument("--after", type=json.loads, default={"frames": 4}, metavar="JSON",
                        help='what to wait for before the run starts, such as {"phase":"menu"}')
    parser.add_argument("--within", type=int, default=900, help="seconds for the way to the tick")
    parser.add_argument("--out", type=Path, metavar="FILE", help="also keeps the whole profile, with every call")
    args = parser.parse_args()
    if sys.platform != "darwin":
        parser.error("only macOS has the program `sample`")
    if args.program.isdigit() == bool(args.report):
        parser.error("give a player with the report of a run, or only the number of a process")
    with tempfile.TemporaryDirectory(prefix="pe-profile-") as own:
        folder = Path(own)
        text = (sample(int(args.program), args.seconds, folder) if args.program.isdigit()
                else play(native_pace.program(args.program), args.report, folder, args))
    names = args.symbols or crash_symbols.kept_for(text)
    if names is None:
        raise ValueError("this build has no names in target/symbols. Build it with names, or name their file with --symbols")
    said = crash_symbols.profile(text, crash_symbols.Mach(names.resolve()), args.rows)
    if args.out:
        args.out.write_text(said, encoding="utf-8")
    print(said.split("\nAnalysis of sampling", 1)[0].rstrip())


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, subprocess.TimeoutExpired) as error:
        sys.exit(f"{type(error).__name__}: {error}" if isinstance(error, KeyError) else str(error))
