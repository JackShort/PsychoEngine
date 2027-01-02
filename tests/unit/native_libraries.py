"""scripts/native_libraries.py on made-up archives: what it takes, what it refuses and what it repairs."""
from concurrent.futures import ThreadPoolExecutor
import contextlib
import hashlib
import io
from pathlib import Path
import sys
import tarfile
import tempfile
import threading
import unittest
import unittest.mock
import urllib.request
import zipfile

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import native_libraries as libs

sha = lambda raw: hashlib.sha256(raw).hexdigest()
HEADER, LIBRARY = b"int f(void);\n", b"library \r\n bytes"


class Libraries(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name) / "checkout"
        self.given = Path(temp.name) / "given"
        self.given.mkdir()
        source = self.root / "ffi/codecs/vendor/meshoptimizer/src"
        source.mkdir(parents=True)
        (source / "a.cpp").write_bytes(b"int a;\n")
        self.vendor = self.root / "ffi/thing/vendor/here"
        self.raw = self.box({"include/f.h": HEADER.replace(b"\n", b"\r\n"), "lib/f.lib": LIBRARY, "more/x/y.h": b"y\n"})
        (self.given / "deeper").mkdir()
        (self.given / "deeper/thing.zip").write_bytes(self.raw)
        self.entry = dict(package="thing", url="https://example.invalid/v1/thing.zip", sha256=sha(self.raw),
                          files={"include/f.h": ("include/f.h", sha(HEADER)), "lib/f.lib": ("lib/f.lib", sha(LIBRARY))}, trees={"include/more": "more"})
        built = lambda name, check: True
        self.real_codecs_vendor = libs.codecs_vendor
        for name, value in dict(
            ROOT=self.root,
            ARCHIVES={"here": [self.entry]},
            main_checkout=lambda: Path(temp.name) / "none",
            meshoptimizer=built,
            codecs_vendor=built,
        ).items():
            patch = unittest.mock.patch.object(libs, name, value)
            patch.start()
            self.addCleanup(patch.stop)

    @staticmethod
    def box(files):
        out = io.BytesIO()
        with zipfile.ZipFile(out, "w") as box:
            for name, raw in files.items():
                box.writestr(name, raw)
        return out.getvalue()

    def run_tool(self, *args):
        said = io.StringIO()
        with unittest.mock.patch.object(sys, "argv", ["native_libraries.py", "--platform", "here", "--from", str(self.given), *args]), \
                contextlib.redirect_stdout(said), contextlib.redirect_stderr(said):
            return libs.main(), said.getvalue()

    def test_files_and_folders_arrive_and_headers_get_the_same_line_ends_everywhere(self):
        self.assertEqual(self.run_tool("--check")[0], 1)
        self.assertFalse(self.vendor.exists())
        self.assertEqual(self.run_tool("--offline")[0], 0)
        self.assertEqual((self.vendor / "include/f.h").read_bytes(), HEADER)
        self.assertEqual((self.vendor / "lib/f.lib").read_bytes(), LIBRARY)
        self.assertEqual((self.vendor / "include/more/x/y.h").read_bytes(), b"y\n")
        self.assertEqual(self.run_tool("--check")[0], 0)

    def test_a_changed_or_missing_file_is_found_and_put_back(self):
        self.run_tool("--offline")
        for harm in (lambda p: p.write_bytes(b"other"), Path.unlink):
            harm(self.vendor / "lib/f.lib")
            self.assertEqual(self.run_tool("--check")[0], 1)
            self.assertEqual(self.run_tool("--offline")[0], 0)
            self.assertEqual((self.vendor / "lib/f.lib").read_bytes(), LIBRARY)

    def test_another_version_replaces_what_is_there(self):
        self.run_tool("--offline")
        raw = self.box({"include/f.h": HEADER, "lib/f.lib": b"new", "more/x/y.h": b"y\n"})
        (self.given / "deeper/thing.zip").write_bytes(raw)
        self.entry.update(sha256=sha(raw))
        self.entry["files"]["lib/f.lib"] = ("lib/f.lib", sha(b"new"))
        self.assertEqual(self.run_tool("--check")[0], 1)
        self.assertEqual(self.run_tool("--offline")[0], 0)
        self.assertEqual((self.vendor / "lib/f.lib").read_bytes(), b"new")

    def test_an_archive_with_another_checksum_is_not_used(self):
        (self.given / "deeper/thing.zip").write_bytes(self.raw + b"x")
        code, said = self.run_tool("--offline")
        self.assertEqual(code, 1)
        self.assertIn("another SHA-256", said)
        self.assertFalse(self.vendor.exists())

    def test_a_download_is_checked_before_it_counts(self):
        (self.given / "deeper/thing.zip").unlink()
        kept = self.root / "ffi/.archives"
        for raw, code in ((b"a page that says no", 1), (self.raw, 0)):
            with unittest.mock.patch.object(urllib.request, "urlopen", lambda *_, **__: io.BytesIO(raw)):
                self.assertEqual(self.run_tool()[0], code)
            self.assertEqual([p.name for p in kept.iterdir()], [] if code else ["thing.zip"])
        with unittest.mock.patch.object(urllib.request, "urlopen", side_effect=AssertionError("it is here already")):
            (self.vendor / "lib/f.lib").unlink()
            self.assertEqual(self.run_tool()[0], 0)

    def test_two_builds_can_load_the_same_archive_side_by_side(self):
        kept = self.root / "ffi/.archives"
        both = threading.Barrier(2)

        def answer(*_, **__):
            both.wait(10)
            return io.BytesIO(self.raw)

        with unittest.mock.patch.object(urllib.request, "urlopen", answer), ThreadPoolExecutor(2) as pool, \
                contextlib.redirect_stderr(io.StringIO()):
            paths = list(pool.map(lambda _: libs.download(self.entry, kept, "thing.zip"), range(2)))
        self.assertEqual([p.read_bytes() for p in paths], [self.raw] * 2)
        self.assertEqual([p.name for p in kept.iterdir()], ["thing.zip"])

    def test_a_worktree_takes_what_the_main_checkout_has(self):
        (self.given / "deeper/thing.zip").unlink()
        main = self.root.parent / "main"
        (main / "ffi/.archives").mkdir(parents=True)
        (main / "ffi/.archives/thing.zip").write_bytes(self.raw)
        with unittest.mock.patch.object(libs, "main_checkout", lambda: main):
            self.assertEqual(self.run_tool("--offline")[0], 0)

    def test_every_archive_is_fixed(self):
        space = self.real_module()
        archives = space["ARCHIVES"]
        self.assertEqual([e["package"] for e in archives["windows-x64"]], ["sdl3", "net-tls"])
        for entry in sum(archives.values(), []) + [space["BROTLI"]]:
            self.assertRegex(entry["sha256"], "^[0-9a-f]{64}$")
            self.assertTrue(entry["url"].startswith("https://github.com/"))

    @staticmethod
    def tgz(files):
        out = io.BytesIO()
        with tarfile.open(fileobj=out, mode="w:gz") as box:
            for name, raw in files.items():
                info = tarfile.TarInfo(name)
                info.size = len(raw)
                box.addfile(info, io.BytesIO(raw))
        return out.getvalue()

    def test_the_compilers_are_looked_for_beside_the_main_checkout(self):
        with tempfile.TemporaryDirectory() as folder:
            home = Path(folder)
            bundled = home / "PsychoEngine-tools/llvm-23/bin/clang++.exe"
            bundled.parent.mkdir(parents=True)
            bundled.write_bytes(b"")
            with unittest.mock.patch.object(libs, "main_checkout", lambda: home / "checkout"), \
                    unittest.mock.patch.dict(libs.os.environ, {"ProgramFiles": folder}), \
                    unittest.mock.patch.object(libs.shutil, "which", lambda name: None):
                libs.os.environ.pop("CXX", None)
                self.assertEqual(libs.compiler()[0], str(bundled))

    def test_windows_brotli_builds_checks_repairs_and_keeps_meshoptimizer_receipt(self):
        prefix = "brotli-1.1.0"
        hdr = b"#pragma once\nint BrotliEncoderCompress(void);\n"
        lic = b"MIT License\n"
        raw = self.tgz({
            f"{prefix}/LICENSE": lic.replace(b"\n", b"\r\n"),
            f"{prefix}/c/include/brotli/encode.h": hdr.replace(b"\n", b"\r\n"),
            f"{prefix}/c/common/a.c": b"int brotli_a(void) { return 1; }\n",
            f"{prefix}/c/dec/b.c": b"int brotli_b(void) { return 2; }\n",
            f"{prefix}/c/enc/c.c": b"int brotli_c(void) { return 3; }\n",
        })
        (self.given / "deeper/brotli-v1.1.0.tar.gz").write_bytes(raw)
        entry = dict(package="codecs", filename="brotli-v1.1.0.tar.gz",
                     url="https://example.invalid/v1.1.0.tar.gz", sha256=sha(raw), prefix=prefix)
        vendor = self.root / "ffi/codecs/vendor/windows-x64"
        vendor.mkdir(parents=True)
        mesh_receipt = b'{"from": "mesh", "files": {}}\n'
        (vendor / "libraries.json").write_bytes(mesh_receipt)

        def fake_run(cmd, cwd=None, check=False, stdout=None):
            if cmd[0] == "fake-cc":
                out = Path(cmd[cmd.index("-o") + 1])
                out.write_bytes(b"obj:" + cmd[-3].encode())
            elif cmd[0] == "fake-lib":
                out = Path(next(a.removeprefix("/out:") for a in cmd if a.startswith("/out:")))
                out.write_bytes(b"BROTLI-LIB")
            else:
                raise AssertionError(cmd)

        def run_win(*args):
            said = io.StringIO()
            with unittest.mock.patch.object(sys, "argv", ["native_libraries.py", "--platform", "windows-x64", "--from", str(self.given), *args]), \
                    contextlib.redirect_stdout(said), contextlib.redirect_stderr(said):
                return libs.main(), said.getvalue()

        with unittest.mock.patch.object(libs, "ARCHIVES", {"windows-x64": [], "macos-arm64": []}), \
                unittest.mock.patch.object(libs, "BROTLI", entry), \
                unittest.mock.patch.object(libs, "here", lambda: "windows-x64"), \
                unittest.mock.patch.object(libs, "c_compiler", lambda: ("fake-cc", "fake-lib")), \
                unittest.mock.patch.object(libs.subprocess, "run", side_effect=fake_run):
            self.assertEqual(run_win("--check")[0], 1)
            self.assertEqual(run_win("--offline")[0], 0)
            self.assertEqual((vendor / "lib/brotli.lib").read_bytes(), b"BROTLI-LIB")
            self.assertEqual((vendor / "include/brotli/encode.h").read_bytes(), hdr)
            self.assertEqual((vendor / "LICENSE").read_bytes(), lic)
            self.assertEqual((vendor / "libraries.json").read_bytes(), mesh_receipt)
            self.assertEqual(run_win("--check")[0], 0)

            (vendor / "lib/brotli.lib").write_bytes(b"tampered")
            self.assertEqual(run_win("--check")[0], 1)
            self.assertEqual(run_win("--offline")[0], 0)
            self.assertEqual((vendor / "lib/brotli.lib").read_bytes(), b"BROTLI-LIB")

            said = io.StringIO()
            with unittest.mock.patch.object(sys, "argv", ["native_libraries.py", "--platform", "macos-arm64", "--check"]), \
                    contextlib.redirect_stdout(said), contextlib.redirect_stderr(said):
                self.assertEqual(libs.main(), 0)
            self.assertNotIn("brotli:", said.getvalue())

    def test_codecs_vendor_builds_checks_repairs_on_posix_and_windows(self):
        codecs = self.root / "ffi/codecs"
        (codecs / "vendor/ufbx").mkdir(parents=True, exist_ok=True)
        (codecs / "vendor/miniaudio").mkdir(parents=True, exist_ok=True)
        (codecs / "c").mkdir(parents=True, exist_ok=True)
        (codecs / "vendor/ufbx/ufbx.c").write_bytes(b"int ufbx_ok(void) { return 1; }\n")
        (codecs / "vendor/ufbx/ufbx.h").write_bytes(b"int ufbx_ok(void);\n")
        (codecs / "c/miniaudio_impl.c").write_bytes(b"int ma_ok(void) { return 2; }\n")
        (codecs / "vendor/miniaudio/miniaudio.h").write_bytes(b"int ma_ok(void);\n")

        for plat, cc_name, ar_name, ufbx_lib, ma_lib in (
            ("macos-arm64", "fake-clang", "fake-ar", "lib/libufbx.a", "lib/libminiaudio.a"),
            ("windows-x64", "cl", "lib", "lib/ufbx.lib", "lib/miniaudio.lib"),
        ):
            vendor = codecs / "vendor" / plat
            vendor.mkdir(parents=True, exist_ok=True)
            mesh_receipt = b'{"from": "mesh", "files": {}}\n'
            (vendor / "libraries.json").write_bytes(mesh_receipt)

            def fake_run(cmd, cwd=None, check=False, stdout=None):
                if cmd[0] == "fake-clang":
                    out = Path(cmd[cmd.index("-o") + 1])
                    out.write_bytes(b"obj:" + Path(cmd[-3]).name.encode())
                elif cmd[0] == "fake-ar":
                    Path(cmd[2]).write_bytes(b"AR:" + Path(cmd[3]).read_bytes())
                elif cmd[0] == "cl":
                    out = Path(next(a.removeprefix("/Fo") for a in cmd if a.startswith("/Fo")))
                    out.write_bytes(b"winobj:" + Path(cmd[-2]).name.encode())
                elif cmd[0] == "lib":
                    out = Path(next(a.removeprefix("/out:") for a in cmd if a.startswith("/out:")))
                    out.write_bytes(b"LIB:" + Path(cmd[-1]).read_bytes())
                else:
                    raise AssertionError(cmd)

            with unittest.mock.patch.object(libs, "codecs_vendor", self.real_codecs_vendor), \
                    unittest.mock.patch.object(libs, "here", lambda p=plat: p), \
                    unittest.mock.patch.object(libs, "c_compiler", lambda c=cc_name, a=ar_name: (c, a)), \
                    unittest.mock.patch.object(libs.subprocess, "run", side_effect=fake_run):
                self.assertFalse(libs.codecs_vendor(plat, check=True))
                self.assertTrue(libs.codecs_vendor(plat, check=False))
                self.assertTrue((vendor / ufbx_lib).is_file())
                self.assertTrue((vendor / ma_lib).is_file())
                self.assertEqual((vendor / "libraries.json").read_bytes(), mesh_receipt)
                self.assertTrue(libs.codecs_vendor(plat, check=True))

                (vendor / ufbx_lib).write_bytes(b"tampered")
                self.assertFalse(libs.codecs_vendor(plat, check=True))
                self.assertTrue(libs.codecs_vendor(plat, check=False))
                self.assertNotEqual((vendor / ufbx_lib).read_bytes(), b"tampered")
                self.assertTrue(libs.codecs_vendor(plat, check=True))

    @staticmethod
    def real_module():
        space = {"__file__": str(ROOT / "scripts/native_libraries.py"), "__name__": "again"}
        exec(compile((ROOT / "scripts/native_libraries.py").read_text(encoding="utf-8"), "native_libraries.py", "exec"), space)
        return space


if __name__ == "__main__":
    unittest.main()
