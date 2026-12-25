"""Offline release checks. Add --matrix to resolve all four desktop targets."""

import contextlib
import copy
import hashlib
import io
import json
import os
import shutil
from pathlib import Path
import sys
import tarfile
import tempfile
import tomllib
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT))
from scripts import release_licenses as release
from scripts import browser_notices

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
    def test_every_workspace_package_is_known(self):
        # A package missing here stops every desktop player build at its notices.
        found = {}
        for member in tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["members"]:
            manifest = f"{member}/Cargo.toml"
            found[tomllib.loads((ROOT / manifest).read_text())["package"]["name"]] = manifest
        self.assertEqual(release.WORKSPACE_MANIFESTS, found)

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


class Reviews(unittest.TestCase):
    """All decisions use fabricated test fixtures. Real inventories remain unresolved."""

    def setUp(self):
        private = tempfile.TemporaryDirectory()
        self.addCleanup(private.cleanup)
        self.base = Path(private.name)
        self.folder = self.base / "review"
        self.folder.mkdir()
        self.binary = self.base / "test-app"

    def collection(self, target="aarch64-apple-darwin", terms="MPL-2.0"):
        book = release.Collection(target)
        book.data.update(lockSha256=release.digest(b"fixture lock"),
                         rust={"commit": "e"*40, "version": "1.2.3", "notices": []})
        if target in release.PLATFORMS:
            book.issue(target, "nativeRuntime")
        else:
            payload = {"src/lib.rs": b"// source fixture\n",
                       ".cargo_vcs_info.json": release.encoded({"git": {"sha1": "c"*40}})}
            if terms != "MPL-2.0":
                payload["LICENSE-TEST"] = b"Apache License Version 2.0\n" + b"test fixture\n"*22
            pkg, pin = crate(self.base, payload)
            book.package(dict(pkg, license=terms), pin, ["native"])
        # Minimal inert graph satisfies the two original packaging invariants.
        book.data["packages"].append({"name": "wasm-bindgen", "version": "0.0.0-test", "uses": ["web"],
                                      "source": "test", "notices": [], "embedded": [], "license": None})
        for i in range(len(release.FONTS)):
            book.data["fonts"].append({"face": f"test-{i}", "copyright": [],
                                       "notice": book.put(f"test-{i}.txt", b"test only")})
        book.finish()
        return book

    def proof(self, name, raw):
        if not isinstance(raw, bytes):
            raw = release.encoded(raw)
        (self.folder / name).write_bytes(raw)
        return {"file": name, "sha256": release.digest(raw)}

    def candidate(self, book, evidence):
        todo = release.worklist(book)
        rows = [dict(subject=s, decision="approved", evidence=evidence[s["code"]])
                for item in todo["issues"] for s in [item["subject"]] if s["code"] in evidence]
        return {"schema": 1, "lockSha256": todo["lockSha256"], "reviewedBy": "fictional fixture only",
                "reviewedOn": "2000-01-01", "targets": {todo["target"]: {
                    "baseManifestSha256": todo["baseManifestSha256"], "records": rows}}}

    def submit(self, book, review, name="out", *flags):
        pin = self.proof("supplement.json", review)["sha256"]
        with mock.patch.object(release, "collect", return_value=book):
            return run(self.base/name, "--strict", "--supplement", self.folder, "--supplement-sha256", pin, *flags)

    def source(self, book):
        pkg = book.data["packages"][0]
        body = self.proof("test.txt", b"test only\n"*26)
        notice = self.proof("source.txt", ("test only "+pkg["source"]+"\n").encode())
        return {"missingText": {"notices": [dict(body, sourcePath="LICENSE")]},
                "sourceReview": {"url": pkg["source"], "sha256": pkg["sourceSha256"],
                                 "available": True, "modified": False, "notice": notice}}

    def test_private_worklist_partial_and_pinned_complete_synthetic_review(self):
        book = self.collection()
        prior = book.files["manifest.json"]
        path = self.base/"worklist.json"
        with mock.patch.object(release, "collect", return_value=book):
            status, report = run("--worklist", path, "--strict")
            self.assertEqual((status, report["blockers"], report["verified"]), (2, 2, False))
            self.assertEqual(json.loads(path.read_bytes()), release.worklist(book))
            self.assertEqual(run("--worklist", path)[0], 1)
            self.assertEqual(run(self.base/"unexpected", "--supplement", self.folder)[0], 1)
        evidence = self.source(book)
        partial = self.candidate(book, {"missingText": evidence["missingText"]})
        result, report = self.submit(book, partial, "partial")
        self.assertEqual((result, report["issues"], report["reviewed"]), (2, {"sourceReview": 1}, 1))
        review = self.candidate(book, evidence)
        result, summary = self.submit(book, review)
        self.assertEqual((result, summary["blockers"], summary["reviewed"]), (0, 0, 2))
        self.assertEqual(prior, book.files["manifest.json"])
        dest = self.base/"out"
        self.assertEqual(len(list((dest/"supplement").glob("*.txt"))), 2)
        self.assertNotIn(b"fictional fixture only", (dest/"manifest.json").read_bytes())
        env = {release.REVIEW: str(self.folder), release.PIN: summary["supplementSha256"]}
        with mock.patch.object(release, "collect", return_value=book):
            self.assertEqual(run(dest, "--verify", "--strict", env=env), (0, summary))
            self.assertEqual(run(dest, "--verify")[0], 1)
            self.assertEqual(run(dest, "--verify", env={**env, release.PIN: "a"*64})[0], 1)
            path = self.folder / "test.txt"
            raw = path.read_bytes()
            path.write_bytes(raw + b"x")
            self.assertEqual(run(dest, "--verify", env=env)[0], 1)
            path.write_bytes(raw)
            next((dest/"supplement").glob("*.txt")).write_bytes(b"changed")
            self.assertEqual(run(dest, "--verify", env=env)[0], 1)

    def test_review_refuses_incomplete_changed_and_ambiguous_identity(self):
        book = self.collection()
        target = book.data["target"]
        review = self.candidate(book, self.source(book))
        for field, value in [("lockSha256", "0"*64), ("targets", {}), ("reviewedOn", "not a date"),
                             ("reviewedBy", " "), ("allow", True)]:
            self.assertEqual(self.submit(book, dict(review, **{field:value}))[0], 1)
        for change in (
                lambda body, rows: body.update(baseManifestSha256="0"*64),
                lambda body, rows: rows[0].update(decision="pending"),
                lambda body, rows: rows[0]["subject"].update(commit="a"*40),
                lambda body, rows: rows[0]["subject"].update(archiveSha256="d"*64),
                lambda body, rows: rows.__setitem__(1, rows[0]),
                lambda body, rows: rows[0]["evidence"]["notices"][0].update(file="../test.txt"),
                lambda body, rows: rows[0]["evidence"]["notices"][0].update(sourcePath="README.md"),
                lambda body, rows: rows[0]["evidence"]["notices"].extend(rows[0]["evidence"]["notices"][:]),
                lambda body, rows: rows[1]["evidence"].update(modified=True),
                lambda body, rows: rows[1]["evidence"].update(available=False),
                lambda body, rows: rows[1]["evidence"].update(url="https://example.invalid/wrong"),
                lambda body, rows: rows[1]["evidence"].update(notice=self.proof("wrong.txt", b"other source"))):
            candidate = copy.deepcopy(review)
            body = candidate["targets"][target]
            change(body, body["records"])
            self.assertEqual(self.submit(book, candidate)[0], 1)
        duplicate = release.encoded(review).replace(b'"schema": 1', b'"schema": 1, "schema": 1')
        self.assertEqual(self.submit(book, duplicate)[0], 1)
        (self.folder/"test.txt").unlink()
        self.assertEqual(self.submit(book, review)[0], 1)
        self.proof("test.txt", b"test only\n"*26)
        self.assertFalse((self.base/"out").exists())
        if sys.platform != "win32":
            path = self.folder/"source.txt"
            path.rename(self.base/"source.txt")
            path.symlink_to(self.base/"source.txt")
            self.assertEqual(self.submit(book, review)[0], 1)

    def test_corresponding_source_checks_non_notice_bytes_and_additions(self):
        book = self.collection()
        review = self.candidate(book, self.source(book))
        path = Path(book.inputs["test-1.0"]["manifest_path"]).parent/"src/lib.rs"
        raw = path.read_bytes()
        path.write_bytes(b"changed")
        self.assertEqual(self.submit(book, review)[0], 1)
        path.write_bytes(raw)
        path.with_name("added.rs").write_bytes(b"new")
        self.assertEqual(self.submit(book, review)[0], 1)

    def test_grant_selection_requires_review_and_exact_existing_notice(self):
        book = self.collection(terms="Apache-2.0 OR LicenseRef-Test")
        path = book.data["packages"][0]["notices"][0]
        evidence = {"selectedLicense": "Apache-2.0", "notice": path, "noticeSha256": release.digest(book.files[path])}
        for change in [{"selectedLicense": "MIT"}, {"selectedLicense": "LicenseRef-Test"},
                       {"notice": "test-1.txt"}, {"noticeSha256": "1"*64}]:
            bad = self.candidate(book, {"reviewTerms": dict(evidence, **change)})
            self.assertEqual(self.submit(book, bad)[0], 1)
        self.assertEqual(self.submit(book, self.candidate(book, {"reviewTerms": evidence}))[0], 0)

    def test_platform_review_binds_actual_binary_archives_and_notices(self):
        for target, (label, fmt, extension) in release.PLATFORMS.items():
            book = self.collection(target)
            header = bytearray(128)
            if fmt == "ELF64-static":
                header[:6], header[18:20] = b"\x7fELF\x02\x01", b"\x3e\x00"
            else:
                header[:2], header[60] = b"MZ", 64
                header[64:70], header[88:90] = b"PE\0\0\x64\x86", b"\x0b\x02"
            self.binary.write_bytes(header)
            app = release.binary_pin(self.binary, target)
            sha = release.digest(b"test runtime archive")
            raw = b"fixture runtime notice\n"
            notice = self.proof("runtime.txt", raw)
            extra = b"private source before\n" + raw + b"private source after\n"
            member = self.proof("source.c", extra)
            offset = extra.index(raw)
            local = dict(member, sourcePath="local.c",
                         excerpt={"offset":offset, "bytes": len(raw), "sha256": notice["sha256"]})
            inv = self.proof("inventory.json", {
                "lockSha256": book.data["lockSha256"], "rust": {"revision": "rustc 1.2.3 (eeeeeeeee test)", "notices": []},
                "zig": {"version": "0.0.1", "runtimeArchives": [{"path": "test"+extension, "sha256": sha}],
                        "notices": [{"path": "COPYRIGHT", "sha256": notice["sha256"], "bytes": len(raw)}],
                        "mingwSourceCheck": {"noticeCandidates": [
                            {"path":"local.c", "sha256":member["sha256"], "bytes":len(extra)}]}}})
            inspection = self.proof("inspect.json", dict(app, target=label, format=fmt, libraries=[], interpreter=False))
            assessment = dict(target=target, binarySha256=app["sha256"], sourceNoticesReviewed=True, libraries=[],
                              inspectionSha256=inspection["sha256"], inventorySha256=inv["sha256"],
                              archives={sha: dict(linked=True, basis="fixture", notices=[notice["sha256"]])})
            def sample(**updates):
                row = {"inventory": inv, "inspection": inspection,
                       "assessment": self.proof("finding.json", dict(assessment, **updates)),
                       "notices": [local if fmt == "PE32+" else dict(notice, sourcePath="COPYRIGHT")]}
                return self.candidate(book, {"nativeRuntime": row})
            for changes in [dict(target="other"), dict(inventorySha256="0"*64), dict(sourceNoticesReviewed=False),
                            dict(libraries=["other.dll"]), dict(archives={}),
                            dict(archives={sha: dict(linked=True, basis="fixture", notices=["a"*64])})]:
                self.assertEqual(self.submit(book, sample(**changes), target, "--binary", self.binary)[0], 1)
            candidate = sample()
            self.assertEqual(self.submit(book, candidate, target)[0], 1)
            self.binary.write_bytes(b"changed exe")
            self.assertEqual(self.submit(book, candidate, target, "--binary", self.binary)[0], 1)
            self.binary.write_bytes(header+b"changed")
            self.assertEqual(self.submit(book, candidate, target, "--binary", self.binary)[0], 1)
            self.binary.write_bytes(header)
            if fmt == "PE32+":
                local["excerpt"]["offset"] += 1
                self.assertEqual(self.submit(book, candidate, target, "--binary", self.binary)[0], 1)
                local["excerpt"]["offset"] -= 1
            self.assertEqual(self.submit(book, candidate, target, "--binary", self.binary)[0], 0)
            self.assertNotIn(b"fixture", (self.base/target/"manifest.json").read_bytes())
            self.assertEqual(next((self.base/target/"supplement").glob("*.txt")).read_bytes(), raw)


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

    def test_vendored_credits_and_exact_corresponding_source(self):
        data = self.data
        # The engine and the browser player are complete. A desktop player
        # dependency without a text in its archive stays an open review item.
        open_items = {b["component"] for b in data["blockers"] if b["code"] == "missingText"}
        for p in data["packages"]:
            if not (p["notices"] or p.get("upstream")):
                self.assertTrue(set(p["uses"]) <= {"desktop", "desktop-build"}, p["name"])
                self.assertIn(p["name"] + "-" + p["version"], open_items)
        self.assertEqual(self.package("self_cell")["selectedLicense"], "Apache-2.0")
        sources = [p for p in data["packages"] if "sourceArchive" in p]
        self.assertEqual(len(sources), 10)
        for p in sources:
            contents = self.book.files[p["sourceArchive"]]
            self.assertEqual(release.digest(contents), p["sourceSha256"])
            self.assertIn(p["source"].encode(), self.book.files[p["sourceNotice"]])
            self.assertIn(p["sourceArchive"].encode(), self.book.files[p["sourceNotice"]])
            self.assertIn(p["sourceArchive"].encode(), self.book.files["NOTICE.md"])
        self.assertIn(b"Sun Microsystems", self.book.files["sources/symphonia/NOTICE.txt"])
        self.assertTrue(self.package("oxc_parser")["attributions"])
        # Public evidence alone must never become an approval.
        self.assertNotIn("supplement", data)
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            shutil.copytree(ROOT/"licenses", root/"licenses")
            victim = root/"licenses"/self.package("taffy")["upstream"][0]
            victim.write_bytes(victim.read_bytes() + b" ")
            book = release.Collection(data["target"])
            book.data["packages"] = copy.deepcopy(data["packages"])
            book.inputs = self.book.inputs
            book.files = {k:v for k,v in self.book.files.items() if k.startswith("cargo/")}
            with self.assertRaisesRegex(release.InventoryError,"bundled notice changed"):
                release.bundled_notices(book, root)

    def test_full_web_player_notice_and_tamper(self):
        raw = browser_notices.check(ROOT, self.book)
        self.assertIn((ROOT / "LICENSE").read_bytes(), raw)
        for p in self.data["packages"]:
            if any(r.startswith("web") for r in p["uses"]):
                self.assertIn(p["sourceSha256"].encode(), raw)
                paths = p["notices"] + p.get("upstream", []) + p.get("attributions", [])
                for path in paths + [v["notice"] for v in p["embedded"]]:
                    self.assertIn(self.book.files[path], raw)
        for face in self.data["fonts"]:
            self.assertIn(self.book.files[face["notice"]], raw)
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            shutil.copyfile(ROOT/"LICENSE",root/"LICENSE")
            (root/"web").mkdir()
            (root/"web/THIRD-PARTY-NOTICES.txt").write_bytes(raw[:-2])
            with self.assertRaisesRegex(release.InventoryError,"Web notices differ"):
                browser_notices.check(root, self.book)

    def test_graph_and_actual_notices(self):
        packages = self.data["packages"]
        ids = {(p["name"], p["version"]) for p in packages}
        self.assertEqual(len(ids), len(packages))
        self.assertFalse(release.WORKSPACE.intersection(name for name, _ in ids))
        self.assertTrue(any("native-build" in p["uses"] for p in packages))
        self.assertTrue(any("web-build" in p["uses"] for p in packages))
        for p in packages:
            locked = self.lock[p["name"], p["version"]]
            if p["name"] in release.PINNED:
                self.assertEqual(release.pinned_commit(p["name"], locked["source"]), p["commit"])
                self.assertIn(p["commit"], p["source"])
            else:
                self.assertEqual(locked["checksum"], p["sourceSha256"])
            for rel in p["notices"]:
                self.assertIn(rel, self.data["files"])
        psy = self.package("psychoscript")
        self.assertEqual(psy["uses"], ["desktop", "native", "web"])
        self.assertTrue(any("desktop" in p["uses"] for p in packages if p["name"] == "winit"))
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
            book = self.book if target == self.data["target"] else release.collect(target)
            info = book.data
            work = release.worklist(book)
            self.assertEqual(work["baseManifestSha256"], release.digest(book.files["manifest.json"]))
            self.assertEqual(len(info["blockers"]), work["unresolved"])
            self.assertEqual([(b["component"], b["code"]) for b in info["blockers"]],
                             [(b["subject"]["component"], b["subject"]["code"]) for b in work["issues"]])
            self.assertNotIn(b'"decision"', release.encoded(work))
            self.assertFalse(release.PRIVATE.search(release.encoded(work)))
            self.assertEqual(info["target"], target)
            self.assertEqual(uses(info, "web"), uses(self.data, "web"))
            if any(k[0] == "ureq" for k in self.lock):
                native = {name for name, _ in uses(info, "native")}
                self.assertTrue({"tar", "ureq", "rustls"}.issubset(native))
                self.assertEqual("windows-sys" in native, "windows" in target)


if __name__ == "__main__":
    unittest.main()
