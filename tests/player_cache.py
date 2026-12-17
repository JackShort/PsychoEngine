"""Exercise the native transfer encoder and release helper on isolated synthetic modules."""
from pathlib import Path
import argparse
import hashlib
import json
import os
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts/release"))
from product import prepare_player, allow_common

def leb(x):
    b = bytearray()
    while x > 127:
        b.append((x & 127) | 128)
        x >>= 7
    b.append(x)
    return b

def wasm(byte):
    data = b"\4test" + bytes([byte]) * (1 << 20)
    return b"\0asm\x01\0\0\0\0" + leb(len(data)) + data

def trial(exe, base):
    state = base/"state"
    home = base/"home"
    client = home/"target/client"
    client.mkdir(parents=True)
    raw = client/"player_bg.wasm"
    seed = client/"player.transfer"
    cache = state/"transfer-cache/player.bin"
    env = dict(os.environ, ENGINE_STATE=str(state), ENGINE_HOME=str(home))
    env.pop("ENGINE_SOCKET", None)
    def command(*args):
        return json.loads(subprocess.check_output([exe, *args], env=env, cwd=home))
    def warm():
        return command("cache", "warm")

    wire = command("api")["playerCache"]
    prepare_player(home, exe, None)
    assert not seed.exists()
    raw.write_bytes(wasm(1))
    prepare_player(home, exe, wire)
    record = seed.read_bytes()
    assert allow_common("target/client/player.transfer")
    assert not allow_common("target/client/player.bin")
    installed = warm()
    assert installed["origin"] == "installation"
    assert installed["playerSha256"] == hashlib.sha256(raw.read_bytes()).hexdigest()
    assert installed["streamSha256"] == hashlib.sha256(record[-installed["streamBytes"]:]).hexdigest()
    assert not cache.exists()
    damaged = record[:-1] + bytes([record[-1] ^ 8])
    seed.write_bytes(damaged)
    assert warm() == dict(installed, origin="encoder")
    assert cache.read_bytes() == record and seed.read_bytes() == damaged
    assert warm() == dict(installed, origin="controller")

    seed.write_bytes(record)
    raw.write_bytes(wasm(2))
    other = warm()
    assert other["origin"] == "encoder"
    assert other["playerSha256"] != installed["playerSha256"]
    assert other["streamSha256"] != installed["streamSha256"]
    raw.write_bytes(wasm(1))
    assert warm() == installed
    assert seed.read_bytes() == record and cache.read_bytes() != record
    return installed

if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", type=Path, default=ROOT/"target/release/engine")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="engine transfer ") as temp:
        print(json.dumps(trial(args.engine.resolve(), Path(temp)), indent=2))
