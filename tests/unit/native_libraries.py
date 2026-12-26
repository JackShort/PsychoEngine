"""scripts/native_libraries.py on made-up archives: what it takes, what it refuses and what it repairs."""
import contextlib
import hashlib
import io
from pathlib import Path
import sys
import tempfile
import unittest
import unittest.mock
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
        for name, value in dict(ROOT=self.root, ARCHIVES={"here": [self.entry]}, tools_beside_checkout=lambda: Path(temp.name) / "none", meshoptimizer=built).items():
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
            with unittest.mock.patch.object(libs.urllib.request, "urlopen", lambda *_, **__: io.BytesIO(raw)):
                self.assertEqual(self.run_tool()[0], code)
            self.assertEqual([p.name for p in kept.iterdir()], [] if code else ["thing.zip"])
        with unittest.mock.patch.object(libs.urllib.request, "urlopen", side_effect=AssertionError("it is here already")):
            (self.vendor / "lib/f.lib").unlink()
            self.assertEqual(self.run_tool()[0], 0)

    def test_every_archive_is_fixed(self):
        archives = self.real_archives()
        self.assertEqual([e["package"] for e in archives["windows-x64"]], ["sdl3"])
        for entry in sum(archives.values(), []):
            self.assertRegex(entry["sha256"], "^[0-9a-f]{64}$")
            self.assertTrue(entry["url"].startswith("https://github.com/"))

    @staticmethod
    def real_archives():
        space = {"__file__": str(ROOT / "scripts/native_libraries.py"), "__name__": "again"}
        exec(compile((ROOT / "scripts/native_libraries.py").read_text(encoding="utf-8"), "native_libraries.py", "exec"), space)
        return space["ARCHIVES"]


if __name__ == "__main__":
    unittest.main()
