"""Offline release checks. Add --matrix to resolve all four desktop targets."""

import contextlib
import hashlib
import io
import json
from pathlib import Path
import sys
import tarfile
import tempfile
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))
from scripts import release_licenses as release

MATRIX = "--matrix" in sys.argv
if MATRIX:
    sys.argv.remove("--matrix")


def run(*args):
    out, err = io.StringIO(), io.StringIO()
    with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
        rc = release.main(list(map(str, args)))
    return rc, json.loads(err.getvalue() or out.getvalue())


def crate(base, payload):
    src = base / "registry/src/example/test-1.0"
    cache = base / "registry/cache/example"
    cache.mkdir(parents=True)
    src.mkdir(parents=True)
    stream = io.BytesIO()
    with tarfile.open(fileobj=stream, mode="w:gz") as archive:
        for rel, data in dict({"Cargo.toml": b'[package]\nname = "test"\n'}, **payload).items():
            info = tarfile.TarInfo("test-1.0/" + rel)
            info.size = len(data)
            archive.addfile(info, io.BytesIO(data))
            local = src / rel
            local.parent.mkdir(parents=True, exist_ok=True)
            local.write_bytes(data)
    contents = stream.getvalue()
    (cache / "test-1.0.crate").write_bytes(contents)
    return {"name": "test", "version": "1.0", "manifest_path": str(src / "Cargo.toml"),
            "license": "MIT", "repository": "https://github.com/example/test"}, hashlib.sha256(contents).hexdigest()


class Fixtures(unittest.TestCase):
    def test_checked_archive_and_unpacked_source(self):
        with tempfile.TemporaryDirectory() as tmp:
            pkg, pin = crate(Path(tmp), {"LICENSE-MIT": b"Original\n", "NOTICE": b"Author\n",
                                         "vendor/COPYING": b"Bundled\n", "source.rs": b"unused"})
            files, notices = release.sources(pkg, pin)
            self.assertEqual(notices, ["LICENSE-MIT", "NOTICE", "vendor/COPYING"])
            self.assertNotIn("source.rs", files)
            with self.assertRaisesRegex(release.InventoryError, "checksum"):
                release.sources(pkg, "0" * 64)
            Path(pkg["manifest_path"]).with_name("LICENSE-MIT").write_bytes(b"Changed\n")
            with self.assertRaisesRegex(release.InventoryError, "unpacked source"):
                release.sources(pkg, pin)

    def test_missing_and_unfamiliar_grants_remain_visible(self):
        with tempfile.TemporaryDirectory() as tmp:
            pkg, pin = crate(Path(tmp), {"vendor/LICENSE": b"Only licensed for another component.\n" * 8,
                                         ".cargo_vcs_info.json": json.dumps({
                                             "git": {"sha1": "1" * 40, "dirty": True}}).encode()})
            for terms, issue in [(None, "missingTerms"), ("LicenseRef-Custom", "reviewTerms"),
                                 ("MPL-2.0", "sourceReview")]:
                book = release.Collection("test")
                book.package(dict(pkg, license=terms), pin, ["native"])
                row = book.data["packages"][0]
                self.assertNotIn("sourceTree", row)
                self.assertEqual(row["notices"], ["cargo/test-1.0/vendor/LICENSE"])
                self.assertEqual({b["code"] for b in book.data["blockers"]}, {"missingText", issue})

    def test_portability_and_ambiguous_sources(self):
        for rel in ["../file", "/private", "archive//file", r"C:\Windows", "NUL.txt", "file."]:
            with self.assertRaises(release.InventoryError):
                release.portable(rel)
        book = release.Collection("test")
        book.put("Notice", b"first")
        for name, data in [("notice", b"second"), ("NOTICE-X", b"/Users/fake/project"),
                           ("LICENSE", b"file:///private/tmp/example")]:
            with self.assertRaises(release.InventoryError):
                book.put(name, data)
        section = b'[[package]]\nname = "dup"\nversion = "1.0"\n'
        with self.assertRaises(release.InventoryError):
            release.locked(section * 2)


class Distribution(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.book = release.collect()
        cls.data = cls.book.data
        cls.lock = release.locked((ROOT / "Cargo.lock").read_bytes())

    def package(self, name):
        records = [p for p in self.data["packages"] if p["name"] == name]
        self.assertEqual(len(records), 1, name)
        return records[0]

    def test_graph_and_actual_notices(self):
        packages = self.data["packages"]
        ids = {(p["name"], p["version"]) for p in packages}
        self.assertEqual(len(ids), len(packages))
        self.assertFalse(release.WORKSPACE.intersection(name for name, _ in ids))
        self.assertTrue(any("native-build" in p["uses"] for p in packages))
        self.assertTrue(any("web-build" in p["uses"] for p in packages))
        for p in packages:
            self.assertEqual(self.lock[p["name"], p["version"]]["checksum"], p["sourceSha256"])
            for rel in p["notices"]:
                self.assertIn(rel, self.data["files"])
        psy = self.package("psychoscript")
        self.assertEqual(psy["uses"], ["native", "web"])
        self.assertEqual(psy["license"], "MIT")
        self.assertIn(b"Permission is hereby granted", self.book.files[psy["notices"][0]])
        self.assertIn("web", self.package("wasm-bindgen")["uses"])
        for package, fragment in [("meshopt", b"Arseny Kapoulkine"),
                                  ("libsqlite3-sys", b"disclaims copyright"),
                                  ("symphonia-core", b"Mozilla Public")]:
            rec = self.package(package)["embedded"][0]
            self.assertIn(fragment, self.book.files[rec["notice"]])
        self.assertIn("sourceReview", {b["code"] for b in self.data["blockers"]})
        self.assertEqual({f["face"] for f in self.data["fonts"]}, set(release.FONTS))
        for f in self.data["fonts"]:
            self.assertEqual(self.book.files[f["notice"]], (ROOT / "licenses" / Path(f["notice"]).name).read_bytes())
            self.assertTrue(f["copyright"])
        self.assertEqual(set(self.data["separatelyProvisioned"]), {"Node.js", "Playwright Core", "Chromium"})
        self.assertFalse(any(release.PRIVATE.search(data) for data in self.book.files.values()))

    def test_cli_rebuild_rejects_tamper_and_preexisting_destinations(self):
        with tempfile.TemporaryDirectory() as tmp:
            dest = Path(tmp) / "licenses"
            with mock.patch.object(release, "collect", return_value=self.book):
                status, result = run(dest)
                self.assertEqual((status, result["status"]), (0, "review_required"))
                self.assertTrue(result["verified"])
                self.assertEqual(run(dest)[0], 1)
            status, rebuilt = run("--verify", "--strict", dest)
            self.assertEqual(status, 2)
            self.assertEqual(rebuilt, result)
            manifest = json.loads((dest / "manifest.json").read_bytes())
            for rel, entry in manifest["files"].items():
                data = (dest / rel).read_bytes()
                self.assertEqual((len(data), hashlib.sha256(data).hexdigest()), (entry["bytes"], entry["sha256"]))
            with mock.patch.object(release, "collect", return_value=self.book):
                notice = dest / self.package("psychoscript")["notices"][0]
                initial = notice.read_bytes()
                notice.write_bytes(b"x" + initial[1:])
                self.assertEqual(run("--verify", dest)[0], 1)
                notice.unlink()
                self.assertEqual(run("--verify", dest)[0], 1)
                notice.write_bytes(initial)
                extra = dest / "other"
                extra.mkdir()
                self.assertEqual(run("--verify", dest)[0], 1)
                extra.rmdir()
                if sys.platform != "win32":
                    extra.symlink_to(notice)
                    self.assertEqual(run("--verify", dest)[0], 1)
                    extra.unlink()
                (dest / "manifest.json").write_bytes(release.encoded(dict(manifest, blockers=[])))
                self.assertEqual(run("--verify", dest)[0], 1)

    @unittest.skipUnless(MATRIX, "Use --matrix for the other native targets")
    def test_native_matrix(self):
        def uses(info, role):
            return {(p["name"], p["version"]) for p in info["packages"] if role in p["uses"]}
        for target in ("aarch64-apple-darwin", "x86_64-apple-darwin",
                       "x86_64-unknown-linux-musl", "x86_64-pc-windows-gnu"):
            info = self.data if target == self.data["target"] else release.collect(target).data
            self.assertEqual(info["target"], target)
            self.assertEqual(uses(info, "web"), uses(self.data, "web"))
            if any(k[0] == "ureq" for k in self.lock):
                native = {name for name, _ in uses(info, "native")}
                self.assertTrue({"tar", "ureq", "rustls"}.issubset(native))
                self.assertEqual("windows-sys" in native, "windows" in target)


if __name__ == "__main__":
    unittest.main()
