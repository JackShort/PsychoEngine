"""Check the desktop player's build script and notices without compiling."""
import hashlib
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest import mock

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
import native_notices as notices
import native_player as player


PINNED = "d8ebb3530ecf3a8aeae00705e834a21d2dbdc4387876dd76c3ae88fb15d4fc7f"


class NativePlayer(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)

    def write(self, name, text):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(text.encode())

    def sources(self):
        for name, text in [("Cargo.lock", "lock\n"), ("crates/desktop/src/main.rs", "fn main() {}\n"),
                           ("crates/render/src/a.wgsl", "a"), ("crates/render/src-b/a", "b"),
                           ("crates/render/tests/t.rs", "no"), ("crates/render/.hidden", "no"),
                           ("plugins/cloth/src/lib.rs", "c"), ("plugins/cloth/tests/t.rs", "no")]:
            self.write(name, text)

    def test_source_digest_is_the_one_the_engine_computes(self):
        self.sources()
        # crates/engine/src/desktop/tests.rs pins the same value for the same files.
        self.assertEqual(player.source_digest(self.root), PINNED)
        self.write("crates/render/tests/t.rs", "changed")
        self.write("docs/page.md", "changed")
        self.assertEqual(player.source_digest(self.root), PINNED)
        self.write("crates/render/src/a.wgsl", "changed")
        self.assertNotEqual(player.source_digest(self.root), PINNED)

    def build(self, here, target, **changes):
        """A build whose compiler and notice steps only write files."""
        self.sources()
        self.ran = []
        self.write("Cargo.toml", '[workspace.package]\nversion = "1.2.3"\n')
        def cross(name, binary, jobs):
            changes.get("during", lambda: None)()
            binary.write_bytes(b"player for " + name.encode())
        def run(command, **_):
            self.ran.append([Path(a).name for a in command])
            if "--output" in command and command[2].endswith("native_notices.py"):
                Path(command[command.index("--output") + 1]).write_bytes(b"notices")
        with mock.patch.object(player, "ROOT", self.root), mock.patch.object(player, "host", return_value=here), \
             mock.patch.object(player, "cross", side_effect=cross), mock.patch.object(player.subprocess, "run", side_effect=run), \
             mock.patch.object(player, "source_digest", side_effect=lambda: digest(self.root)), \
             mock.patch.dict(os.environ, {"PSYCHOENGINE_BUILD_VERSION": ""}):
            return player.build(target, None)

    def test_windows_player_has_a_receipt_that_pins_it(self):
        out = self.build("macos-arm64", "windows-x64")
        folder = self.root / "target/native/windows-x64"
        record = json.loads((folder / "psychoengine-player.json").read_text())
        self.assertEqual(out.pop("player"), str(folder / "psychoengine-player.exe"))
        self.assertEqual(out, record)
        self.assertEqual((record["target"], record["triple"], record["version"]), ("windows-x64", "x86_64-pc-windows-gnu", "1.2.3"))
        self.assertEqual(record["sha256"], hashlib.sha256(b"player for windows-x64").hexdigest())
        self.assertEqual(record["noticesSha256"], hashlib.sha256(b"notices").hexdigest())
        self.assertNotIn(str(self.root), json.dumps(record))
        # The compiler's terms go in the notices before the receipt pins them.
        self.assertEqual(self.ran[-1][2:], ["shader_compiler.py", "--output", "windows-x64", "--arch", "x64", "--notices", "NATIVE-THIRD-PARTY-NOTICES.txt"])

    def test_the_authoring_player_is_built_beside_the_one_that_ships(self):
        built = []
        def native(binary, jobs, features=()):
            built.append((binary.relative_to(self.root).as_posix(), features))
            binary.write_bytes(b"player" + "".join(features).encode())
        with mock.patch.object(player, "native", side_effect=native), \
             mock.patch.object(player.subprocess, "check_output", return_value="host: here\n"):
            out = self.build("macos-arm64", "macos-arm64")
        self.assertEqual(built, [("target/native/psychoengine-player", ()), ("target/native/authoring/psychoengine-player", ("path-tracer", "fluid-studio"))])
        # The receipt, which packing needs, is for the one that ships.
        self.assertEqual(out["sha256"], hashlib.sha256(b"player").hexdigest())
        self.assertFalse((self.root / "target/native/authoring/psychoengine-player.json").exists())

    def test_a_player_with_the_path_tracer_does_not_ship(self):
        shader = (Path(player.__file__).resolve().parents[1] / "crates/render/src/shaders/path_trace.wgsl").read_bytes()
        self.assertIn(player.release_env.TRACER, shader)
        def native(binary, jobs, features=()):
            binary.write_bytes(b"player" + shader)
        with mock.patch.object(player, "native", side_effect=native), \
             mock.patch.object(player.subprocess, "check_output", return_value="host: here\n"):
            with self.assertRaisesRegex(ValueError, "holds the path tracer"):
                self.build("macos-arm64", "macos-arm64")
        self.assertFalse((self.root / "target/native/psychoengine-player.json").exists())

    def test_a_player_with_an_authoring_tool_does_not_ship(self):
        def native(binary, jobs, features=()):
            binary.write_bytes(b"player// pe-authoring-only: kiln\nfn main() {}")
        with mock.patch.object(player, "native", side_effect=native), \
             mock.patch.object(player.subprocess, "check_output", return_value="host: here\n"):
            with self.assertRaisesRegex(ValueError, "holds the authoring tool kiln"):
                self.build("macos-arm64", "macos-arm64")

    def test_a_build_that_stops_leaves_no_receipt(self):
        self.build("macos-arm64", "windows-x64")
        receipt = self.root / "target/native/windows-x64/psychoengine-player.json"
        def stop():
            raise ValueError("compiler")
        with self.assertRaisesRegex(ValueError, "compiler"):
            self.build("macos-arm64", "windows-x64", during=stop)
        self.assertFalse(receipt.exists())
        with self.assertRaisesRegex(ValueError, "changed during"):
            self.build("macos-arm64", "windows-x64", during=lambda: self.write("crates/desktop/src/main.rs", "edited"))
        self.assertFalse(receipt.exists())

    def test_a_target_this_machine_cannot_build_says_where_to(self):
        for here, target in (("macos-arm64", "linux-x64"), ("windows-x64", "macos-arm64")):
            with self.assertRaisesRegex(ValueError, "run scripts/native.sh on such a machine and copy"):
                self.build(here, target)
            self.assertFalse((self.root / "target/native" / target).exists())

    def test_missing_zig_names_the_command(self):
        with mock.patch.object(player.shutil, "which", return_value=None), \
             mock.patch.object(player.subprocess, "run") as run:
            with self.assertRaisesRegex(ValueError, "brew install zig"):
                player.cross("windows-x64", self.root / "player.exe", 2)
            run.assert_not_called()

    def test_windows_notice_keeps_every_named_holder_of_the_runtime(self):
        lib = "zig/lib/"
        self.write("zig/LICENSE", "Zig grant")
        for name in ("libcxx", "libcxxabi", "libunwind"):
            self.write(lib + name + "/LICENSE.TXT", "LLVM grant " + name)
        self.write(lib + "libc/mingw/COPYING", "ZPL")
        for i in range(8):
            self.write(lib + f"libc/mingw/math/{i}.c", f"/* Copyright (c) 200{i} Holder {i} */\nint f;\n/* plain */")
        self.write(lib + "libc/mingw/math/again.c", "/* Copyright (c) 2000 Holder 0 */")
        self.write(lib + "libc/mingw/math/free.c", "/* no copyright assigned */")
        rows = notices.zig_runtime(self.root / "zig/lib")
        text = b"\n".join(raw for _, raw in rows).decode()
        for wanted in ["Zig grant", "LLVM grant libunwind", "ZPL", *(f"Holder {i} " for i in range(8))]:
            self.assertEqual(text.count(wanted), 1, wanted)
        self.assertNotIn("plain", text)
        self.assertNotIn("no copyright", text)


digest = player.source_digest

if __name__ == "__main__":
    unittest.main()
