"""scripts/shader_compiler.py on made-up DLLs: what it accepts, what it copies and what it records."""
import hashlib
import json
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import unittest
import unittest.mock

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import shader_compiler as dxc


def dll(version, machine=0x8664, signed=True, extra=b""):
    raw = bytearray(0x400)
    raw[:2] = b"MZ"
    struct.pack_into("<I", raw, 0x3C, 0x80)
    raw[0x80:0x84] = b"PE\0\0"
    struct.pack_into("<H", raw, 0x84, machine)
    struct.pack_into("<HH", raw, 0x96, 0x2022, 0x20B)
    if signed:
        struct.pack_into("<II", raw, 0x80 + 24 + 112 + 32, 0x3F0, 0x10)
    fixed = struct.pack("<IIII", 0xFEEF04BD, 0x10000, version[0] << 16 | version[1], version[2] << 16 | version[3])
    raw[0x200:0x200 + len(fixed)] = fixed
    return bytes(raw) + b"DxcCreateInstance\0" + extra


def compiler(version, old=False, **options):
    return dll(version, extra=b"" if old else dxc.INTERFACE, **options)


class Compiler(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.out = self.root / "player"
        self.out.mkdir()

    def package(self, version, validator=True, inner="bin/x64", **options):
        folder = self.root / "package" / inner
        folder.mkdir(parents=True, exist_ok=True)
        (folder / "dxcompiler.dll").write_bytes(compiler(version, **options))
        if validator:
            (folder / "dxil.dll").write_bytes(dll((101, 6, 2112, 13)))
        return self.root / "package"

    def run_tool(self, *args, **env):
        clean = {k: v for k, v in os.environ.items() if k not in ("PSYCHOENGINE_DXC_DIR", "WindowsSdkDir", "ProgramFiles", "ProgramFiles(x86)", "PROGRAMFILES", "PROGRAMFILES(X86)")}
        return subprocess.run([sys.executable, "-B", str(ROOT / "scripts/shader_compiler.py"), "--output", str(self.out), *map(str, args)],
                              capture_output=True, text=True, env=dict(clean, **env))

    def names(self):
        return sorted(p.name for p in self.out.iterdir())

    def test_an_older_compiler_brings_its_validator_and_a_newer_one_does_not(self):
        old = self.run_tool("--from", self.package((1, 6, 2112, 16)))
        self.assertEqual(old.returncode, 0, old.stderr)
        self.assertEqual(self.names(), ["dxcompiler.dll", "dxil.dll"])
        self.assertEqual(json.loads(old.stdout)["notForDistribution"], ["dxcompiler.dll", "dxil.dll"])
        # The validator of the last run must not stay beside a compiler that has its own.
        new = self.run_tool(PSYCHOENGINE_DXC_DIR=str(self.package((1, 9, 2607, 13))))
        self.assertEqual(new.returncode, 0, new.stderr)
        self.assertEqual(self.names(), ["dxcompiler.dll"])
        self.assertEqual(json.loads(new.stdout)["files"][0]["version"], "1.9.2607.13")

    def test_it_refuses_what_would_not_work_in_an_export(self):
        for message, options in [("needs dxil.dll", dict(version=(1, 6, 2112, 16), validator=False)),
                                 ("too old", dict(version=(10, 0, 19041, 5609), old=True)),
                                 ("not a DLL for x64", dict(version=(1, 9, 2607, 13), machine=0x14C)),
                                 ("carries no Microsoft signature", dict(version=(1, 9, 2607, 13), signed=False))]:
            for old in self.root.glob("package/bin/x64/*"):
                old.unlink()
            result = self.run_tool("--from", self.package(**options))
            self.assertEqual(result.returncode, 1, message)
            self.assertIn(message, result.stderr)
            self.assertEqual(self.names(), [])
        self.assertIn("no dxcompiler.dll", self.run_tool("--from", self.root).stderr)

    def test_without_a_compiler_only_a_release_fails_and_stale_files_go(self):
        (self.out / "dxcompiler.dll").write_bytes(b"old")
        self.assertEqual(self.run_tool().returncode, 0)
        self.assertEqual(self.names(), [])
        self.assertEqual(self.run_tool("--strict").returncode, 2)
        self.assertEqual(self.run_tool("--strict", "--from", self.package((1, 9, 2607, 13))).returncode, 2)

    def test_a_file_in_use_gives_up_its_name(self):
        path = self.out / "dxcompiler.dll"
        path.write_bytes(b"first")
        inside = path.with_name(path.name + ".old-1")
        inside.write_bytes(b"left by the last build")
        # Windows refuses to delete a program or library that runs, and renames it.
        real = Path.unlink
        def unlink(at, **options):
            if at == path:
                raise PermissionError("in use")
            real(at, **options)
        with unittest.mock.patch.object(Path, "unlink", unlink):
            dxc.make_way(path)
        kept = list(self.out.iterdir())
        self.assertEqual([f.read_bytes() for f in kept], [b"first"])
        self.assertTrue(kept[0].name.startswith("dxcompiler.dll.old-"))
        dxc.make_way(path)
        self.assertEqual(list(self.out.iterdir()), [])

    def test_the_sdk_gives_its_redistributable_copy_unless_that_is_too_old(self):
        for folder, old in [("Redist/D3D/x64", True), ("bin/10.0.9.0/x64", False), ("bin/10.0.22621.0/x64", False)]:
            path = self.root / "kit" / folder
            path.mkdir(parents=True)
            (path / "dxcompiler.dll").write_bytes(compiler((1, 9, 2607, 13), old))
        with unittest.mock.patch.dict(os.environ, {"WindowsSdkDir": str(self.root / "kit")}):
            self.assertEqual(dxc.locate(None, "x64").parts[-2:], ("10.0.22621.0", "x64"))
            (self.root / "kit/Redist/D3D/x64/dxcompiler.dll").write_bytes(compiler((1, 9, 2607, 13)))
            self.assertEqual(dxc.locate(None, "x64").parts[-3:], ("Redist", "D3D", "x64"))

    def test_the_notice_names_files_and_terms_once(self):
        package = self.package((1, 6, 2112, 16))
        (package / "LICENSE-LLVM.txt").write_text("LLVM terms\n")
        notices = self.out / "NOTICES.txt"
        notices.write_text("PsychoEngine desktop player\n")
        record = self.root / "record.json"
        known = dxc.inspect(package / "bin/x64/dxcompiler.dll", "x64")
        record.write_text(json.dumps(dict(files=[dict(known, source="a release", terms="its terms", distribute=True)])))
        for _ in range(2):
            result = dxc.stage(package / "bin/x64", self.out, "x64", notices, record)
        text = notices.read_text()
        self.assertEqual(result["notForDistribution"], ["dxil.dll"])
        self.assertTrue(text.startswith("PsychoEngine desktop player\n"))
        for part in [dxc.HEADING, "dxcompiler.dll 1.6.2112.16", "Terms: its terms", "Not cleared for distribution", "LLVM terms"]:
            self.assertEqual(text.count(part), 1, part)

    def test_a_receipt_beside_the_notices_follows_them(self):
        notices, receipt = self.out / "NOTICES.txt", self.out / "psychoengine-player.json"
        notices.write_text("PsychoEngine desktop player\n")
        receipt.write_text(json.dumps(dict(target="windows-x64", noticesSha256="old")))
        result = self.run_tool("--from", self.package((1, 9, 2607, 13)), "--notices", notices)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(receipt.read_text()), dict(target="windows-x64", noticesSha256=hashlib.sha256(notices.read_bytes()).hexdigest()))

    def test_the_record_is_complete(self):
        files = json.loads(dxc.RECORD.read_text())["files"]
        self.assertTrue({"dxcompiler.dll"} <= {f["name"] for f in files})
        for f in files:
            self.assertRegex(f["sha256"], "^[0-9a-f]{64}$")
            self.assertIsInstance(f["distribute"], bool)
            self.assertTrue(f["source"] and f["terms"] and f["bytes"] and f["version"])


if __name__ == "__main__":
    unittest.main()
