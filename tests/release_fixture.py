"""Assemble two local-only builds signed with the same disposable test key."""
import argparse
from pathlib import Path
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts" / "release"))
from assemble import build_assets
from signing import fixture_key
from product import write, require

def pair(out, predecessor, native, player):
    out = out.absolute()
    out.mkdir(parents=True)
    with tempfile.TemporaryDirectory() as tmp:
        private = fixture_key(Path(tmp))
        anchors = []
        for root, name, exe in [(ROOT, "0.1.0", native),
                                (predecessor, "0.1.0-rc.1", predecessor / "target/release/engine")]:
            result = build_assets(root, out / ("v" + name), name, exe, player, {"macos-arm64":exe},
                                  private, fixture=True)
            anchors.append(result["signed"]["publicKey"])
        require(len(set(anchors)) == 1, "Inconsistent test key")
    write(out / "latest", b"v0.1.0\n")
    print("Two signed offline releases verified at", out)

if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    for key in ("output", "predecessor", "native", "player"):
        cli.add_argument(key, type=Path)
    args = cli.parse_args()
    pair(args.output, args.predecessor, args.native, args.player)
