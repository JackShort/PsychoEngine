"""Offline plugin notice tests. Pass --registry STAGED and --licenses LICENSES."""

import argparse
from html import unescape
import io
import json
from pathlib import Path
import re
import sys
import tempfile
import unittest
from unittest import mock
import zipfile

parser = argparse.ArgumentParser(add_help=False)
parser.add_argument("--registry", type=Path)
parser.add_argument("--licenses", type=Path)
parser.add_argument("--source", type=Path, default=Path(__file__).resolve().parents[2])
args, tail = parser.parse_known_args()
sys.path.insert(0, str(args.source / "scripts"))
import plugin_notices as pn


class Boundary(unittest.TestCase):
    def test_unreviewed_and_extra_modules(self):
        plugin = json.loads(pn.read(args.source, "plugins/phase/plugin.json"))
        for changed in (dict(plugin, id="unknown"), dict(plugin, files=plugin["files"] + ["extra.wasm"]),
                        dict(plugin, wasm={"entry": "different.wat"})):
            with self.assertRaises(pn.InventoryError):
                pn.profile(changed)

    def test_unsafe_paths(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for name in ("../outside", "a//inside", "/absolute", "CON", "file."):
                with self.assertRaises(pn.InventoryError):
                    pn.read(root, name)
            if sys.platform != "win32":
                (root / "loop").symlink_to(root, target_is_directory=True)
                with self.assertRaisesRegex(pn.InventoryError, "symlink"):
                    pn.read(root, "loop/anything")


@unittest.skipUnless(args.registry and args.licenses, "Supply the verified local registry and licenses")
class Release(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.files = pn.build(args.source, args.licenses, args.registry)
        cls.report = json.loads(cls.files["plugin-notices.json"])
        cls.rows = pn.staged(args.registry, args.source)
        cls.license = pn.read(args.source, "LICENSE")

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)

    def test_pins_and_notice_coverage(self):
        inventory = json.loads(pn.read(args.licenses, "manifest.json"))
        crates = {(x["name"], x["version"]): x for x in inventory["packages"]}
        self.assertIs(self.report["staged"], True)
        self.assertEqual(len(self.report["packages"]), 14)
        wasm, wat, cooks = 0, 0, set()
        for row in self.report["packages"]:
            raw = pn.read(args.registry, row["archive"])
            self.assertEqual(pn.digest(raw), row["archiveSha256"])
            data = self.files[row["notice"]]
            self.assertEqual((len(data), pn.digest(data)), (row["noticeBytes"], row["noticeSha256"]))
            self.assertNotIn(row["archiveSha256"].encode(), data)
            with zipfile.ZipFile(io.BytesIO(raw)) as z:
                for path, pin in row["modules"].items():
                    self.assertEqual(pn.digest(z.read(path)), pin)
                    wasm += int(path.endswith(".wasm"))
                    wat += int(path.endswith(".wat"))
            if row["id"] not in pn.RUST:
                self.assertNotIn(b"Rust standard library", data)
                self.assertNotIn("cookLock", row)
                continue
            self.assertLess(len(data), 512 * 1024)
            for name in pn.LIBRARY_FILES.keys() - {pn.LIBRARY}:
                self.assertIn(pn.read(args.licenses, name), data)
            lock = pn.locked(pn.read(args.source, row["cookLock"]))
            for key, pkg in lock.items():
                if pkg.get("source"):
                    cooks.add(key)
                    self.assertIn(pkg["checksum"].encode(), data)
                    for name in crates[key]["notices"]:
                        self.assertIn(pn.read(args.licenses, name), data)
        self.assertEqual((wasm, wat, len(cooks)), (22, 2, 33))

    def test_rust_source_projection(self):
        raw = pn.read(args.licenses, pn.LIBRARY)
        text = pn.render_library(raw)
        blocks = re.findall(r"<pre>(.*?)</pre>", raw.decode(), re.S)
        refs = re.findall(r"See \[(R\d+)\] below\.", text)
        self.assertEqual((len(blocks), len(set(blocks))), (264, 66))
        self.assertEqual(len(refs), len(blocks))
        for ref, block in set(zip(refs, blocks)):
            title = "[" + ref + "] Rust library dependency"
            self.assertIn(title + "\n" + "-" * len(title) + "\n" + unescape(block), text)
        self.assertIn("    File/Directory: library/core/src/unicode", text)
        with self.assertRaises(pn.InventoryError):
            pn.render_library(raw + b" ")

    def test_registry_rejects_tampering(self):
        row = self.rows["phase"]
        archive = self.root / row["archive"]
        archive.parent.mkdir()
        raw = pn.read(args.registry, row["archive"])
        changed = raw[:-1] + bytes([raw[-1] ^ 1])
        archive.write_bytes(changed)
        with self.assertRaisesRegex(pn.InventoryError, "archive mismatch"):
            pn.archive_files(self.root, row)
        altered = dict(self.rows, phase=dict(row, sha256=pn.digest(changed)))
        index = self.root / "index.json"
        index.write_bytes(pn.encoded({"packages": list(altered.values())}))
        with self.assertRaisesRegex(pn.InventoryError, "source index"):
            pn.staged(self.root, args.source)
        index.write_bytes(pn.encoded({"packages": list(altered.values())[1:]}))
        with self.assertRaisesRegex(pn.InventoryError, "one staged release"):
            pn.staged(self.root, args.source)

    def test_cooker_and_legal_text_integrity(self):
        lock_path = pn.COOK["audio"][0]
        temp = self.root / lock_path
        temp.parent.mkdir(parents=True)
        temp.write_bytes(pn.read(args.source, lock_path) + b"\n")
        with self.assertRaisesRegex(pn.InventoryError, "cooker lock"):
            pn.rust_text(self.root, args.licenses, "audio")
        inventory = json.loads(pn.read(args.licenses, "manifest.json"))
        lock = pn.locked(pn.read(args.source, lock_path))
        notices = set(pn.LIBRARY_FILES)
        for pkg in inventory["packages"]:
            if (pkg["name"], pkg["version"]) in lock:
                notices.update(pkg["notices"])
        local = self.root / "licenses"
        pn.write(local, {n: pn.read(args.licenses, n) for n in notices | {"manifest.json"}})
        name = sorted(notices - pn.LIBRARY_FILES.keys())[0]
        (local / name).write_bytes(b"altered")
        with self.assertRaisesRegex(pn.InventoryError, "integrity mismatch"):
            pn.rust_text(args.source, local, "audio")
        inventory["files"][name] = {"sha256": pn.digest(b"altered"), "bytes": 7}
        (local / "manifest.json").write_bytes(pn.encoded(inventory))
        with self.assertRaisesRegex(pn.InventoryError, "cooker notice set"):
            pn.rust_text(args.source, local, "audio")

    def test_sidecars_and_first_party(self):
        combined = pn.build(args.source, args.licenses, args.registry, self.license)
        for row in json.loads(combined["plugin-notices.json"])["packages"]:
            self.assertIn(self.license, combined[row["notice"]])
            self.assertEqual(row["firstPartyLicenseSha256"], pn.digest(self.license))
        with self.assertRaisesRegex(pn.InventoryError, "first-party license"):
            pn.build(args.source, args.licenses, args.registry, self.license + b"changed")
        output = self.root / "out"
        pn.write(output, self.files)
        pn.verify(output, self.files)
        extra = output / "unlisted"
        extra.write_bytes(b"")
        with self.assertRaisesRegex(pn.InventoryError, "unexpected"):
            pn.verify(output, self.files)
        extra.unlink()
        (output / self.report["packages"][0]["notice"]).write_bytes(b"altered")
        with self.assertRaisesRegex(pn.InventoryError, "differs"):
            pn.verify(output, self.files)

    def test_revised_mit_archive_requires_both_files(self):
        # Private, in-memory fixture. No real release inputs are changed.
        current = self.rows["phase"]
        p, files = pn.archive_files(args.registry, current)
        expected = pn.notice(args.source, args.licenses, p)
        p.update(version="9.8.7", license="MIT")
        self.assertEqual(expected, pn.notice(args.source, args.licenses, p))
        entry = p["wasm"]["entry"]
        pn.write(self.root / "plugins", {"phase/" + entry: files[entry]})
        (self.root / "LICENSE").write_bytes(self.license)
        (self.root / "archives").mkdir()

        def build(values, first_party=None):
            p["files"] = sorted(set(values) - {"plugin.json"})
            buf = io.BytesIO()
            with zipfile.ZipFile(buf, "w") as z:
                for name, raw in dict(values, **{"plugin.json": pn.encoded(p)}).items():
                    z.writestr(name, raw)
            raw = buf.getvalue()
            row = dict(current, version=p["version"], license=p["license"], sha256=pn.digest(raw),
                       archive="archives/phase-9.8.7.zip", bytes=len(raw))
            (self.root / row["archive"]).write_bytes(raw)
            (self.root / "index.json").write_bytes(pn.encoded({"packages": [row]}))
            with mock.patch.object(pn, "PLUGINS", {"phase"}):
                return pn.build(self.root, args.licenses, self.root, first_party)

        values = {**files, "LICENSE": self.license, pn.NAME: expected}
        self.assertEqual(build(values)["phase-9.8.7-" + pn.NAME], expected)
        self.assertIn(self.license, build(values, self.license)["phase-9.8.7-" + pn.NAME])
        for changed in (dict(values, LICENSE=b"wrong"), {**values, pn.NAME: b"wrong"},
                        {**values, entry: b"wrong"}, {k: v for k, v in values.items() if k != pn.NAME}):
            with self.assertRaises(pn.InventoryError):
                build(changed)


if __name__ == "__main__":
    unittest.main(argv=[sys.argv[0], *tail])
