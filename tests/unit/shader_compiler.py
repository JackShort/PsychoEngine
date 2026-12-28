"""scripts/shader_compiler.py on made-up DLLs and pinned archives: what it accepts, copies and records."""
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
import zipfile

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
        self.cache = self.root / "cache"
        self.cache.mkdir()

    def package(self, version, validator=True, inner="bin/x64", **options):
        folder = self.root / "package" / inner
        folder.mkdir(parents=True, exist_ok=True)
        (folder / "dxcompiler.dll").write_bytes(compiler(version, **options))
        if validator:
            (folder / "dxil.dll").write_bytes(dll((101, 6, 2112, 13)))
        return self.root / "package"

    def run_tool(self, *args, **env):
        strip = (
            "PSYCHOENGINE_DXC_DIR",
            "PSYCHOENGINE_DXC_CACHE",
            "PSYCHOENGINE_LIBRARIES",
            "WindowsSdkDir",
            "ProgramFiles",
            "ProgramFiles(x86)",
            "PROGRAMFILES",
            "PROGRAMFILES(X86)",
        )
        clean = {k: v for k, v in os.environ.items() if k not in strip}
        clean["PE_OFFLINE"] = "1"
        clean["PSYCHOENGINE_DXC_CACHE"] = str(self.cache)
        return subprocess.run(
            [sys.executable, "-B", str(ROOT / "scripts/shader_compiler.py"), "--output", str(self.out), *map(str, args)],
            capture_output=True,
            text=True,
            env=dict(clean, **env),
        )

    def names(self):
        return sorted(p.name for p in self.out.iterdir())

    def test_self_signing_compiler_stages_only_dxcompiler_and_clears_stale_dxil(self):
        (self.out / "dxil.dll").write_bytes(b"stale-validator")
        staged = self.run_tool(PSYCHOENGINE_DXC_DIR=str(self.package((1, 8, 2505, 0))))
        self.assertEqual(staged.returncode, 0, staged.stderr)
        self.assertEqual(self.names(), ["dxcompiler.dll"])
        payload = json.loads(staged.stdout)
        self.assertEqual(payload["files"][0]["version"], "1.8.2505.0")
        self.assertEqual(payload["notForDistribution"], ["dxcompiler.dll"])

        newer = self.run_tool("--from", self.package((1, 10, 2611, 19)))
        self.assertEqual(newer.returncode, 0, newer.stderr)
        self.assertEqual(self.names(), ["dxcompiler.dll"])
        self.assertEqual(json.loads(newer.stdout)["files"][0]["version"], "1.10.2611.19")

    def test_it_refuses_what_would_not_work_in_an_export(self):
        for message, options in [("too old for Dawn Direct3D 12", dict(version=(1, 6, 2112, 16), validator=True)),
                                 ("too old for Dawn Direct3D 12", dict(version=(1, 8, 2504, 99), validator=True)),
                                 ("too old for Dawn Direct3D 12", dict(version=(10, 0, 19041, 5609), old=True)),
                                 ("not a DLL for x64", dict(version=(1, 10, 2611, 19), machine=0x14C)),
                                 ("carries no Microsoft signature", dict(version=(1, 10, 2611, 19), signed=False))]:
            for old in self.root.glob("package/bin/x64/*"):
                old.unlink()
            result = self.run_tool("--from", self.package(**options))
            self.assertEqual(result.returncode, 1, message)
            self.assertIn(message, result.stderr)
            self.assertEqual(self.names(), [])
        self.assertIn("no dxcompiler.dll", self.run_tool("--from", self.root).stderr)

    def test_without_a_compiler_only_a_release_fails_and_stale_files_go(self):
        (self.out / "dxcompiler.dll").write_bytes(b"old")
        (self.out / "dxil.dll").write_bytes(b"old-validator")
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
        for folder, version, old in [
            ("Redist/D3D/x64", (1, 6, 2112, 16), False),
            ("bin/10.0.9.0/x64", (1, 9, 2607, 13), False),
            ("bin/10.0.22621.0/x64", (1, 9, 2607, 13), False),
        ]:
            path = self.root / "kit" / folder
            path.mkdir(parents=True)
            (path / "dxcompiler.dll").write_bytes(compiler(version, old))
        with unittest.mock.patch.dict(os.environ, {"WindowsSdkDir": str(self.root / "kit"), "PE_OFFLINE": "1"}):
            self.assertEqual(dxc.locate(None, "x64", offline=True, cache_root=self.cache).parts[-2:], ("10.0.22621.0", "x64"))
            (self.root / "kit/Redist/D3D/x64/dxcompiler.dll").write_bytes(compiler((1, 9, 2607, 13)))
            self.assertEqual(dxc.locate(None, "x64", offline=True, cache_root=self.cache).parts[-3:], ("Redist", "D3D", "x64"))

    def test_the_notice_names_files_and_all_license_spellings_once(self):
        package = self.package((1, 10, 2611, 19))
        (package / "LICENSE-LLVM.txt").write_text("LLVM terms\n", encoding="utf-8")
        (package / "LICENSE-MS.txt").write_text("Microsoft terms\n", encoding="utf-8")
        (package / "LICENCE-MIT.txt").write_text("MIT terms\n", encoding="utf-8")
        notices = self.out / "NOTICES.txt"
        notices.write_text("PsychoEngine desktop player\n", encoding="utf-8")
        record = self.root / "record.json"
        known = dxc.inspect(package / "bin/x64/dxcompiler.dll", "x64")
        record.write_text(json.dumps(dict(files=[dict(known, source="a release", terms="its terms", distribute=True)])), encoding="utf-8")
        for _ in range(2):
            result = dxc.stage(package / "bin/x64", self.out, "x64", notices, record)
        text = notices.read_text(encoding="utf-8")
        self.assertEqual(result["notForDistribution"], [])
        self.assertTrue(text.startswith("PsychoEngine desktop player\n"))
        for part in [dxc.HEADING, "dxcompiler.dll 1.10.2611.19", "Terms: its terms", "LLVM terms", "Microsoft terms", "MIT terms"]:
            self.assertEqual(text.count(part), 1, part)
        self.assertNotIn("Not cleared for distribution", text)

    def test_a_receipt_beside_the_notices_follows_them(self):
        notices, receipt = self.out / "NOTICES.txt", self.out / "psychoengine-player.json"
        notices.write_text("PsychoEngine desktop player\n", encoding="utf-8")
        receipt.write_text(json.dumps(dict(target="windows-x64", noticesSha256="old")), encoding="utf-8")
        result = self.run_tool("--from", self.package((1, 9, 2607, 13)), "--notices", notices)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(receipt.read_text(encoding="utf-8")), dict(target="windows-x64", noticesSha256=hashlib.sha256(notices.read_bytes()).hexdigest()))

    def test_zip_release_archive_unpacks_and_verifies_licenses(self):
        archive = self.root / "dxc_custom.zip"
        dll_bytes = compiler((1, 10, 2611, 19))
        with zipfile.ZipFile(archive, "w") as box:
            box.writestr("bin/x64/dxcompiler.dll", dll_bytes)
            box.writestr("LICENCE-MIT.txt", "MIT license text\r\n")
            box.writestr("LICENSE-LLVM.txt", "LLVM license text\r\n")
            box.writestr("LICENSE-MS.txt", "Microsoft license text\r\n")
        notices = self.out / "NOTICES.txt"
        notices.write_text("PsychoEngine desktop player\n", encoding="utf-8")
        result = self.run_tool("--from", archive, "--notices", notices)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.names(), ["NOTICES.txt", "dxcompiler.dll"])
        self.assertEqual((self.out / "dxcompiler.dll").read_bytes(), dll_bytes)
        text = notices.read_text(encoding="utf-8")
        for part in ("LICENCE-MIT.txt", "LICENSE-LLVM.txt", "LICENSE-MS.txt", "MIT license text", "Microsoft license text"):
            self.assertIn(part, text)

    def test_the_record_is_complete_and_clears_pinned_release(self):
        files = json.loads(dxc.RECORD.read_text(encoding="utf-8"))["files"]
        self.assertTrue({"dxcompiler.dll"} <= {f["name"] for f in files})
        cleared = {(f["arch"], f["name"]): f for f in files if f["distribute"]}
        for arch in ("x64", "arm64"):
            self.assertIn((arch, "dxcompiler.dll"), cleared)
            entry = cleared[(arch, "dxcompiler.dll")]
            self.assertEqual(entry["sha256"], dxc.ARCHIVE["files"][arch][1])
            ver = tuple(int(p) for p in entry["version"].split("."))
            self.assertTrue(dxc.supports_dawn(ver), entry["version"])
        for f in files:
            self.assertRegex(f["sha256"], "^[0-9a-f]{64}$")
            self.assertIsInstance(f["distribute"], bool)
            self.assertTrue(f["source"] and f["terms"] and f["bytes"] and f["version"])


if __name__ == "__main__":
    unittest.main()
