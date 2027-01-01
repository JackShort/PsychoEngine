"""Offline Venom third-party notice & license inventory checks. Add --matrix for all four native targets."""

import contextlib
import copy
import hashlib
import io
import json
import os
from pathlib import Path
import shutil
import struct
import sys
import tempfile
import unittest
from unittest import mock

sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT))
from scripts import browser_notices
from scripts import native_notices
from scripts import release_licenses as release

MATRIX = "--matrix" in sys.argv
if MATRIX:
    sys.argv.remove("--matrix")


def run(*args, env=None):
    out, err = io.StringIO(), io.StringIO()
    with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err), mock.patch.dict(os.environ):
        for key in (release.REVIEW, release.PIN):
            os.environ.pop(key, None)
        os.environ.update(env or {})
        rc = release.main(list(map(str, args)))
    return rc, json.loads(err.getvalue() or out.getvalue())


def build_synthetic_venom_book(target="aarch64-apple-darwin"):
    """Assemble a complete, real-catalog Venom Collection without reading mutable sibling FFI edits."""
    target = release.normalize_target(target)
    plat = release.target_platform(target)
    catalog, raw_catalog, catalog_files = release.load_catalog(ROOT)
    first_party = release.safe_read(ROOT, "LICENSE")

    book = release.Collection(target)
    ws_sha = "a" * 64
    book.data["workspaceSha256"] = ws_sha
    book.data["lockSha256"] = ws_sha
    book.put("LICENSE", first_party)
    book.put("third-party.json", raw_catalog)
    for rel, raw in sorted(catalog_files.items()):
        book.put(rel, raw)

    book.data["workspace"] = {
        "totalPackages": 52,
        "categories": {"ffi": 5, "packages": 17, "pkg": 6, "plugins": 22, "targets": 3},
        "targets": {
            "web": {
                "totalPackages": 28,
                "corePackages": 9,
                "plugins": ["pe-ocean", "pe-vfx"],
                "pluginCount": 15,
                "vendoredPackages": ["abi", "brotli", "gpu"],
                "ffiPackages": 0,
                "ffiPackageNames": [],
                "rustCrates": 0,
                "wasmBindgen": False,
            },
            "desktop": {
                "totalPackages": 36,
                "corePackages": 10,
                "plugins": ["pe-ocean", "pe-vfx"],
                "pluginCount": 15,
                "vendoredPackages": ["abi", "brotli", "gpu", "objc"],
                "ffiPackages": 5,
                "ffiPackageNames": ["pe.ffi.codecs", "pe.ffi.crash", "pe.ffi.net-tls", "pe.ffi.sdl3", "pe.ffi.wgpu"],
                "rustCrates": 0,
                "wasmBindgen": False,
            },
            "native": {
                "totalPackages": 46,
                "corePackages": 16,
                "plugins": ["pe-ocean", "pe-vfx"],
                "pluginCount": 22,
                "vendoredPackages": ["abi", "brotli", "gpu"],
                "ffiPackages": 2,
                "ffiPackageNames": ["pe.ffi.codecs", "pe.ffi.net-tls"],
                "rustCrates": 0,
                "wasmBindgen": False,
            },
        },
        "ffiBoundaries": {},
    }
    book.data["venom"] = dict(catalog["toolchain"])
    book.data["vendoredPackages"] = [
        dict(r, manifestSha256="b" * 64, activeForTarget=(plat in r.get("platforms", ["macos", "linux", "windows", "wasm"])))
        for r in catalog["vendoredPackages"]
    ]
    book.data["stdlibAttributions"] = [dict(r) for r in catalog["stdlibAttributions"]]
    book.data["ffiLibraries"] = [
        dict(r, activeForTarget=(plat in r.get("platforms", [])))
        for r in catalog["ffiLibraries"]
    ]
    book.data["systemLibraries"] = {
        "platform": plat,
        "libs": sorted(catalog["systemLibraries"].get(plat, [])),
        "frameworks": ["Metal", "Foundation"] if plat == "macos" else [],
    }
    book.data["webRuntime"] = release.inspect_web_runtime(ROOT)
    book.data["fonts"] = [
        dict(f, noticeSha256=release.digest(catalog_files[f["notice"]]))
        for f in catalog["fonts"]
    ]
    book.finish(ROOT)
    return book


class VenomWorkspaceAndCatalog(unittest.TestCase):
    def test_workspace_inspection_and_pure_venom_invariants(self):
        ws = release.inspect_workspace(ROOT)
        self.assertEqual(len(ws["workspaceSha256"]), 64)
        self.assertGreaterEqual(len(ws["packages"]), 45)
        for target in ("player-web", "player-desktop", "pe"):
            self.assertIn(target, ws["packages"])

        # player-web must stay 100% pure Venom (zero caps, zero ffi/*, zero authoring packages).
        web_closure = ws["closures"]["web"]
        self.assertEqual(ws["packages"]["player-web"]["caps"], [])
        self.assertNotIn("engine", web_closure)
        self.assertNotIn("pe-script", web_closure)
        for pkg_name in web_closure:
            pkg = ws["packages"][pkg_name]
            self.assertNotEqual(pkg["category"], "ffi", pkg_name)
            self.assertFalse(any(dep["allowFfi"] for dep in pkg["deps"]), pkg_name)

        # Every compiled plugin under plugins/* must have zero FFI.
        plugins = [p for p in ws["packages"].values() if p["category"] == "plugins"]
        self.assertGreaterEqual(len(plugins), 22)
        for p in plugins:
            self.assertFalse(p["hasFfi"], p["name"])
            self.assertFalse(any(dep["allowFfi"] for dep in p["deps"]), p["name"])

    def test_catalog_and_pinned_license_files_verify(self):
        catalog, raw, files = release.load_catalog(ROOT)
        self.assertEqual(catalog["schema"], 2)
        self.assertTrue(raw.strip())
        self.assertEqual(set(files.keys()), set(catalog["files"].keys()))
        for rel, body in files.items():
            pin = catalog["files"][rel]
            self.assertEqual(len(body), pin["bytes"], rel)
            self.assertEqual(release.digest(body), pin["sha256"], rel)
            self.assertIsNone(release.PRIVATE.search(body), rel)

    def test_portability_and_collection_guards(self):
        for rel in ["../file", "/private", "archive//file", r"C:\Windows", "NUL.txt", "file."]:
            with self.assertRaises(release.InventoryError):
                release.portable(rel)
        book = release.Collection("aarch64-apple-darwin")
        book.put("Notice", b"first")
        for name, data in [
            ("notice", b"second"),
            ("NOTICE-X", b"/Users/fake/project"),
            ("LICENSE", b"file:///private/tmp/example"),
            ("EMPTY.txt", b"   \n"),
            ("BIN.txt", b"abc\x00def"),
        ]:
            with self.assertRaises(release.InventoryError):
                book.put(name, data)

    def test_binary_pin_validates_target_headers(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "bin"
            # macOS ARM64 Mach-O
            path.write_bytes(struct.pack("<IIII", 0xfeedfacf, 0x0100000c, 0, 2) + bytes(64))
            pin = release.binary_pin(path, "macos-arm64")
            self.assertEqual(pin["sha256"], release.digest(path.read_bytes()))
            with self.assertRaises(release.InventoryError):
                release.binary_pin(path, "linux-x64")

            # Linux x64 ELF64
            elf = bytearray(128)
            elf[:6] = b"\x7fELF\x02\x01"
            elf[18:20] = b"\x3e\0"
            path.write_bytes(elf)
            self.assertEqual(release.binary_pin(path, "linux-x64")["bytes"], 128)
            for other in ("windows-x64", "linux-arm64"):
                with self.assertRaises(release.InventoryError):
                    release.binary_pin(path, other)

            # Windows PE32+
            pe = bytearray(128)
            pe[:2] = b"MZ"
            struct.pack_into("<I", pe, 60, 64)
            pe[64:70] = b"PE\0\0\x64\x86"
            pe[88:90] = b"\x0b\x02"
            path.write_bytes(pe)
            self.assertEqual(release.binary_pin(path, "windows-x64")["bytes"], 128)
            with self.assertRaises(release.InventoryError):
                release.binary_pin(path, "macos-arm64")


class Reviews(unittest.TestCase):
    """Test worklist and pinned supplement resolution with synthetic blockers."""

    def setUp(self):
        private = tempfile.TemporaryDirectory()
        self.addCleanup(private.cleanup)
        self.base = Path(private.name)
        self.folder = self.base / "review"
        self.folder.mkdir()

    def blocked_book(self):
        book = build_synthetic_venom_book("aarch64-apple-darwin")
        synthetic = release.Collection("aarch64-apple-darwin")
        synthetic.data = copy.deepcopy(book.data)
        synthetic.files = {
            k: v
            for k, v in book.files.items()
            if k not in (
                "manifest.json",
                "NOTICE.md",
                "THIRD-PARTY-NOTICES.txt",
                "web/THIRD-PARTY-NOTICES.txt",
                "native/NATIVE-THIRD-PARTY-NOTICES.txt",
            )
        }
        synthetic.paths = {k.casefold() for k in synthetic.files}
        synthetic.issue("synthetic-lib", "missingText")
        synthetic.finish(ROOT)
        return synthetic

    def proof(self, name, raw):
        if not isinstance(raw, bytes):
            raw = release.encoded(raw)
        (self.folder / name).write_bytes(raw)
        return {"file": name, "sha256": release.digest(raw)}

    def test_a_binary_for_another_target_is_refused(self):
        book = build_synthetic_venom_book("aarch64-apple-darwin")
        program = self.base / "program"
        with mock.patch.object(release, "collect", return_value=book):
            for cpu, code in ((0x0100000c, 0), (0x01000007, 1)):
                program.write_bytes(struct.pack("<IIII", 0xfeedfacf, cpu, 0, 2) + bytes(64))
                rc, report = run("--binary", program, self.base / ("notices%d" % code))
                self.assertEqual(rc, code)
                if rc == 0:
                    self.assertEqual(report["binary"]["sha256"], release.digest(program.read_bytes()))

    def test_worklist_and_pinned_supplement_resolution(self):
        book = self.blocked_book()
        work_path = self.base / "worklist.json"
        with mock.patch.object(release, "collect", return_value=book):
            rc, report = run("--worklist", work_path, "--strict")
            self.assertEqual((rc, report["blockers"], report["verified"]), (2, 1, False))
            self.assertEqual(json.loads(work_path.read_bytes()), release.worklist(book))
            # Cannot overwrite existing worklist file.
            self.assertEqual(run("--worklist", work_path)[0], 1)

        todo = release.worklist(book)
        review = {
            "schema": 2,
            "lockSha256": todo["lockSha256"],
            "reviewedBy": "fictional fixture only",
            "reviewedOn": "2026-01-01",
            "targets": {
                todo["target"]: {
                    "baseManifestSha256": todo["baseManifestSha256"],
                    "records": [
                        {
                            "subject": todo["issues"][0]["subject"],
                            "decision": "approved",
                            "evidence": {"note": "verified fixture"},
                        }
                    ],
                }
            },
        }
        pin = self.proof("supplement.json", review)["sha256"]
        with mock.patch.object(release, "collect", return_value=book):
            # Missing independent pin or wrong pin must fail.
            self.assertEqual(run(self.base / "nopin", "--strict", "--supplement", self.folder)[0], 1)
            self.assertEqual(
                run(self.base / "bad", "--strict", "--supplement", self.folder, "--supplement-sha256", "0" * 64)[0],
                1,
            )
            # Supplement constructor accepts matching pin, lockSha256, and baseManifestSha256.
            sup = release.Supplement(book, self.folder, pin)
            self.assertEqual(len(sup.records), 1)
            self.assertEqual(sup.output.data["supplement"]["sha256"], pin)
            # Mutated baseManifestSha256 or lockSha256 is rejected by Supplement.
            for bad_review in (
                dict(review, lockSha256="0" * 64),
                dict(review, reviewedBy="   "),
                dict(review, reviewedOn="not-a-date"),
                dict(review, targets={}),
            ):
                bad_pin = self.proof("supplement.json", bad_review)["sha256"]
                with self.assertRaises((release.InventoryError, ValueError)):
                    release.Supplement(book, self.folder, bad_pin)


class Distribution(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.book = build_synthetic_venom_book("aarch64-apple-darwin")
        cls.data = cls.book.data

    def test_inventory_schema_and_tracked_manifest_integrity(self):
        self.assertEqual(self.data["status"], "inventoried")
        self.assertEqual(self.data["blockers"], [])
        self.assertEqual(self.data["toolchain"], "venom")
        self.assertEqual(self.data["workspace"]["targets"]["web"]["rustCrates"], 0)
        self.assertEqual(self.data["workspace"]["targets"]["web"]["ffiPackages"], 0)
        self.assertEqual(self.data["webRuntime"]["thirdPartyBundles"], 0)
        self.assertEqual(set(self.data["separatelyProvisioned"]), {"Node.js", "Playwright Core", "Chromium"})
        self.assertFalse(any(release.PRIVATE.search(data) for data in self.book.files.values()))

        # Verify tracked licenses/manifest.json in the repository is valid schema v2 with 0 blockers.
        tracked_manifest = release.document(release.safe_read(ROOT, "licenses/manifest.json"))
        self.assertEqual(tracked_manifest["schema"], 2)
        self.assertEqual(tracked_manifest["toolchain"], "venom")
        self.assertEqual(tracked_manifest["blockers"], [])
        self.assertEqual(tracked_manifest["workspace"]["targets"]["web"]["rustCrates"], 0)

    def test_web_and_native_notices_detect_tamper(self):
        web_raw = browser_notices.render(self.book, ROOT)
        self.assertIn((ROOT / "LICENSE").read_bytes(), web_raw)
        self.assertIn(b"100% pure Venom", web_raw)

        native_raw, review = native_notices.render(self.book, ROOT)
        self.assertEqual(review, [])
        self.assertTrue(native_raw.startswith(b"PsychoEngine desktop player for aarch64-apple-darwin\n"))
        self.assertIn(b"Dawn and Tint", native_raw)
        self.assertNotIn(b"wgpu 31", native_raw)
        self.assertIn(b"pkg/brotli", native_raw)
        self.assertIn(b"pkg/brotli", web_raw)

        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            shutil.copyfile(ROOT / "LICENSE", root / "LICENSE")
            (root / "licenses/web").mkdir(parents=True)
            (root / "licenses/web/THIRD-PARTY-NOTICES.txt").write_bytes(web_raw)
            self.assertEqual(browser_notices.check(root, self.book), web_raw)
            (root / "licenses/web/THIRD-PARTY-NOTICES.txt").write_bytes(web_raw[:-2])
            with self.assertRaisesRegex(release.InventoryError, "Browser notices differ"):
                browser_notices.check(root, self.book)

            (root / "licenses/native").mkdir(parents=True)
            (root / "licenses/native/NATIVE-THIRD-PARTY-NOTICES.txt").write_bytes(native_raw)
            self.assertEqual(native_notices.check(root, self.book)[0], native_raw)
            (root / "licenses/native/NATIVE-THIRD-PARTY-NOTICES.txt").write_bytes(native_raw[:-2])
            with self.assertRaisesRegex(release.InventoryError, "Native notices differ"):
                native_notices.check(root, self.book)

    def test_cli_write_verify_and_tamper_rejection(self):
        with tempfile.TemporaryDirectory() as tmp:
            dest = Path(tmp) / "licenses"
            with mock.patch.object(release, "collect", return_value=self.book):
                status, result = run(dest, "--strict")
                self.assertEqual((status, result["status"], result["blockers"]), (0, "inventoried", 0))
                self.assertTrue(result["verified"])
                # Pre-existing destination is refused.
                self.assertEqual(run(dest)[0], 1)

                status, rebuilt = run("--verify", "--strict", dest)
                self.assertEqual((status, rebuilt), (0, result))
                manifest = json.loads((dest / "manifest.json").read_bytes())
                for rel, entry in manifest["files"].items():
                    data = (dest / rel).read_bytes()
                    self.assertEqual((len(data), hashlib.sha256(data).hexdigest()), (entry["bytes"], entry["sha256"]))

                notice = dest / "THIRD-PARTY-NOTICES.txt"
                initial = notice.read_bytes()
                notice.write_bytes(b"x" + initial[1:])
                self.assertEqual(run("--verify", dest)[0], 1)
                notice.unlink()
                self.assertEqual(run("--verify", dest)[0], 1)
                notice.write_bytes(initial)
                extra = dest / "unexpected"
                extra.mkdir()
                self.assertEqual(run("--verify", dest)[0], 1)
                extra.rmdir()
                if sys.platform != "win32":
                    extra.symlink_to(notice)
                    self.assertEqual(run("--verify", dest)[0], 1)
                    extra.unlink()

    @unittest.skipUnless(MATRIX, "Use --matrix for all four native Venom targets")
    def test_native_matrix(self):
        for target in ("macos-arm64", "linux-x64", "linux-arm64", "windows-x64"):
            book = build_synthetic_venom_book(target)
            info = book.data
            self.assertEqual(info["blockers"], [], target)
            self.assertEqual(info["workspace"]["targets"]["web"], self.data["workspace"]["targets"]["web"])
            work = release.worklist(book)
            self.assertEqual(work["unresolved"], 0)
            self.assertEqual(work["baseManifestSha256"], release.digest(book.files["manifest.json"]))


if __name__ == "__main__":
    unittest.main()
