"""Exercise export.web with an out-of-date installed player and a repaired pair."""
from argparse import ArgumentParser
from pathlib import Path
import hashlib
import json
import os
import shutil
import sys

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
from author import Client, await_build, workplace


def check(binary, home, work):
    client = Client(binary.resolve(), work / "state")
    client.env.update(ENGINE_RESIDENT="0", ENGINE_HOME=str(home.resolve()))
    client.env.pop("PE_WEB_THREADS", None)
    project = work / "game"
    client("project.create", path=str(project), template="blank", requestKey="blank")
    opened = client("session.open", project=str(project), requestKey="open")
    client.session = opened["session"]
    try:
        # Only this test installation can be modified. Do not touch the actual
        # player or the content-addressed files in an existing export.
        local = work / "installation"
        shutil.copytree(home / "web", local / "web")
        # An installation has both fonts here, as scripts/release/product.py puts them.
        (local / "fonts").mkdir()
        for font in ("tests/fixtures/folio.ui/Hack-Regular.ttf", "assets/fonts/Ubuntu-Light.ttf"):
            shutil.copy(home / font, local / "fonts")
        player = local / "target/client"
        player.mkdir(parents=True)
        for name in ("player.js", "player_bg.wasm", "transfer.wasm"):
            shutil.copyfile(home / "target/client" / name, player / name)
        client.env["ENGINE_HOME"] = str(local)

        def export(label):
            # Both engines capture the browser player while admitting a build.
            # An already sealed build has its own immutable copy.
            job = await_build(client, client("build.create", revision=opened["revision"], requestKey="build-" + label))
            if job["state"] != "succeeded":
                raise RuntimeError(str(job))
            return client("export.web", build=job["build"], path="dist/" + label, requestKey=label)

        reader = player / "transfer.wasm"
        verified = reader.read_bytes()
        assert b"pe_decode" in verified
        for label in ["no-transfer", "short-transfer", "old-transfer"]:
            if label == "no-transfer":
                reader.unlink()
            elif label == "short-transfer":
                reader.write_bytes(verified[:-1])
            else:
                reader.write_bytes(verified.replace(b"pe_decode", b"zz_decode"))
            try:
                export(label)
            except RuntimeError as failure:
                assert "transfer.wasm" in str(failure), failure
                assert not (project / "dist" / label / "index.html").exists()
                print("Refused", label)
            else:
                raise AssertionError("missing or stale reader passed export: " + label)
            finally:
                reader.write_bytes(verified)

        for name, before in [("player.js", b"export class SoundPlayer "),
                             ("player_bg.wasm", b"pe_worker_plan"),
                             ("player_bg.wasm", b"pe_display_catalog"),
                             ("player_bg.wasm", b"pe_game_open"),
                             ("player_bg.wasm", b"pe_game_tick")]:
            source = player / name
            valid = source.read_bytes()
            assert before in valid, before
            # Preserve file size, the Wasm binary format and script version.
            source.write_bytes(valid.replace(before, b"Z" + before[1:]))
            label = "missing-" + before.decode().split()[-1]
            try:
                export(label)
            except RuntimeError as failure:
                message = str(failure)
                assert name in message and "scripts/wasm.sh web" in message, message
                assert not (project / "dist" / label / "index.html").exists()
                print("Refused", name, label)
            else:
                raise AssertionError("stale player passed export: " + label)
            finally:
                source.write_bytes(valid)

        # The display and audio code can still mention an old class in
        # migration comments. Only a real binding can satisfy the player.
        adapter = player / "player.js"
        original_js = adapter.read_bytes()
        try:
            adapter.write_bytes(original_js.replace(
                b"export class SoundPlayer ", b"/* export class SoundPlayer */ export class OldSpeaker "
            ))
            export("comment-only")
        except RuntimeError as failure:
            message = str(failure)
            assert "player.js" in message and "scripts/wasm.sh web" in message, message
            assert not (project / "dist/comment-only/index.html").exists()
            print("Refused a commented-out player binding")
        else:
            raise AssertionError("a comment passed as a browser binding")
        finally:
            adapter.write_bytes(original_js)

        # The old JS and Wasm can also match one another while missing the
        # capability required by the freshly installed resolution module.
        pair = [player / "player.js", player / "player_bg.wasm"]
        original = [path.read_bytes() for path in pair]
        try:
            for path, data in zip(pair, original):
                path.write_bytes(data.replace(b"pe_display_catalog", b"pe_display_legacyX"))
            export("old-pair")
        except RuntimeError as failure:
            message = str(failure)
            assert "player.js" in message and "scripts/wasm.sh web" in message, message
            print("Refused the matching but obsolete display pair")
        else:
            raise AssertionError("an obsolete display pair passed export")
        finally:
            for path, data in zip(pair, original):
                path.write_bytes(data)

        export("repaired")
        assert (project / "dist/repaired/index.html").is_file()
        root = project / "dist/repaired"
        files = json.loads((root / "manifest.json").read_bytes())["files"]
        for source in [local / "web/transfer.mjs", player / "transfer.wasm"]:
            pin = files[source.name]
            verified = source.read_bytes()
            assert (root / pin["path"]).read_bytes() == verified
            assert pin["bytes"] == len(verified) and pin["sha256"] == hashlib.sha256(verified).hexdigest()
            assert not any(pin.get("brotli", {}).get(flag) for flag in ("only", "direct"))
        print("Exported with the repaired player")
    finally:
        client.env["ENGINE_HOME"] = str(home.resolve())
        client("session.close", requestKey="close")


if __name__ == "__main__":
    parser = ArgumentParser()
    default = "engine.exe" if os.name == "nt" else "engine"
    parser.add_argument("--engine", type=Path, default=ROOT / "target/release" / default)
    parser.add_argument("--home", type=Path, default=ROOT)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    with workplace(args.out, "browser-bindings-") as folder:
        check(args.engine, args.home, folder)
