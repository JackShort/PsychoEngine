"""Offline release planning, signatures, immutable assets and failure handling."""
import contextlib
import io
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT/"scripts/release"))
import driver as d
import assemble
import product
import signing
import gzip
import json
import runpy
import tarfile
import zipfile
import private_documents as privacy

class SourceCatalog(unittest.TestCase):
    def test_installed_sources_match_manifest_pins_with_retained_history(self):
        registry = runpy.run_path(str(ROOT / "tests/e2e/distribution.py"))["source_registry"]
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            manifest = folder / "plugins/clip/plugin.json"
            manifest.parent.mkdir(parents=True)
            (folder / "plugins/unfinished").mkdir()
            manifest.write_text('{"id":"clip","version":"0.12.0"}')
            active = dict(id="clip", version="0.12.0", sha256="a"*64)
            previous = dict(id="clip", version="0.9.0", sha256="b"*64)
            def index(*rows):
                return (json.dumps({"schema":1, "packages":rows}, sort_keys=True, indent=2)+"\n").encode()
            path = folder / "index.json"
            raw = index(active, previous)
            path.write_bytes(raw)
            rows, digest, retained = registry(folder)
            self.assertEqual(rows, {"clip":active})
            self.assertEqual(digest, product.hashlib.sha256(index(active)).hexdigest())
            self.assertEqual(retained, {"count":2, "sha256":product.hashlib.sha256(raw).hexdigest()})
            for invalid in (index(previous), index(active, active), index(previous, active)):
                path.write_bytes(invalid)
                with self.assertRaises(AssertionError):
                    registry(folder)

class PrivacyBoundaries(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.home = Path(tmp.name).resolve()
        self.data = b"Private fixture\nOnly an example.\n"
        self.blocked = {product.hashlib.sha256(self.data).hexdigest()}
        self.sdk = runpy.run_path(str(ROOT/"scripts/plugin-sdk.py"))
        self.guard = runpy.run_path(str(ROOT/"scripts/check-privacy.py"))

    def test_newline_conversion_renames_and_metadata(self):
        transformed = b"\xef\xbb\xbf" + self.data.replace(b"\n", b"\r\n")
        body = io.BytesIO()
        with zipfile.ZipFile(body,"w") as z:
            z.writestr("public.dat", self.data)
        comment = io.BytesIO()
        with zipfile.ZipFile(comment,"w") as z:
            z.writestr("public.txt", b"Ordinary")
            z.comment = self.data
        with patch.object(privacy,"BLOCKED",self.blocked):
            for filename, data in [("release.md",transformed),("artifact.bin",body.getvalue()),
                                   ("backup",gzip.compress(self.data)),("notes.zip",comment.getvalue())]:
                with self.subTest(filename), self.assertRaisesRegex(ValueError,"known private document"):
                    privacy.check(filename,data)
        archive = io.BytesIO()
        with tarfile.open(fileobj=archive,mode="w",format=tarfile.PAX_FORMAT) as out:
            file = tarfile.TarInfo("notes")
            file.pax_headers = {"SCHILY.xattr.test":"fixture"}
            out.addfile(file,io.BytesIO())
        with self.assertRaisesRegex(ValueError,"extended attributes"):
            privacy.check("notes.tar",archive.getvalue())
        gzip_name = io.BytesIO()
        with gzip.GzipFile(filename="engine-design.md",mode="wb",fileobj=gzip_name) as out:
            out.write(b"ordinary text")
        with self.assertRaisesRegex(ValueError,"private document path"):
            privacy.check("notes.gz",gzip_name.getvalue())

    def test_private_paths_inside_compressed_entries(self):
        archive = self.home/"plugin.zip"
        with zipfile.ZipFile(archive,"w",compression=zipfile.ZIP_DEFLATED) as z:
            z.writestr("trace.log",str(ROOT/"local.txt"))
        with self.assertRaisesRegex(ValueError,"machine path"):
            privacy.payload(archive.name,archive)
        privacy.payload("scripts/private_documents.py",ROOT/"scripts/private_documents.py")

    def test_structured_references_and_unrelated_links(self):
        for suffix in [".json",".html",".txt",".d.ts"]:
            with self.assertRaisesRegex(ValueError,"link to private document"):
                privacy.check("info"+suffix,b'"docs%2Fdesign%2Findex.html"')
        privacy.check("public.md",b"[external](mydocs/design/proposal.md)")
        with self.assertRaisesRegex(ValueError,"private document path"):
            privacy.check("docs/./Design/feature-notes.md",b"example")

    def test_private_commit_message_without_a_new_blob(self):
        history = self.guard["history"]
        def fake_git(*args):
            self.assertEqual(args[0],"log")
            return b"1"*40+b"\0"+self.data+b"\0"
        with patch.object(privacy,"BLOCKED",self.blocked),patch.dict(history.__globals__,git=fake_git):
            with self.assertRaisesRegex(ValueError,"known private document"):
                list(history(["--all"]))

    def test_development_sdk_and_direct_distribution(self):
        self.assertNotIn("local-notes",self.sdk["sdk_document_names"]())
        self.assertFalse(self.sdk["sdk_input"]("tests",Path("fixtures/notes.md")))
        self.assertTrue(self.sdk["sdk_input"]("tests",Path("fixtures/folio.ui/Hack-Regular.txt")))
        (self.home/"neutral.dat").write_bytes(self.data)
        meta = dict(schema=self.sdk["SCHEMA"],engine="test",release="test",target="test",
                    files=self.sdk["inventory"](self.home))
        (self.home/"sdk.json").write_text(json.dumps(meta))
        self.sdk["verify"](self.home)
        with patch.object(privacy,"BLOCKED",self.blocked):
            with self.assertRaisesRegex(ValueError,"known private document"):
                self.sdk["verify"](self.home)
            with self.assertRaisesRegex(ValueError,"known private document"):
                product.inventory(self.home)

    def test_plugin_checks_apply_to_declared_files_and_outputs(self):
        path = self.home/"widget"
        path.mkdir()
        (path/"note.txt").write_bytes(self.data)
        (path/"plugin.json").write_text('{"files":[]}')
        with patch.object(privacy,"BLOCKED",self.blocked):
            self.guard["plugin_sources"](self.home)
            (path/"plugin.json").write_text('{"files":["note.txt"]}')
            with self.assertRaisesRegex(ValueError,"known private document"):
                self.guard["plugin_sources"](self.home)
            with self.assertRaisesRegex(ValueError,"known private document"):
                self.guard["artifacts"](self.home)

class ReleaseTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.folder = tempfile.TemporaryDirectory()
        cls.key = signing.fixture_key(Path(cls.folder.name))

    @classmethod
    def tearDownClass(cls):
        cls.folder.cleanup()

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.home = Path(tmp.name)

    def signed(self):
        folder = self.home/"v0.1.0"
        self.pub = signing.installers(folder,self.key,"0.1.0",True,ROOT)
        product.write(folder/"psychoengine-0.1.0-macos-arm64.tar.gz",b"test data")
        return folder, signing.seal(folder,self.key)

    def test_strict_options(self):
        with contextlib.redirect_stderr(io.StringIO()):
            for cmd in [["1.2.3","--target","linux-x64"],["1.0.0-a"],["--dry-run","v0.1.0"],
                        ["01.2.3"],["0.0"],["1.0.2-01","--prerelease"],["../../red"],["1.1.3\n"]]:
                with self.assertRaises(SystemExit):
                    d.options(cmd)
        self.assertEqual(d.options(["0.1.0","--dry-run"]).targets,sorted(d.TRIPLES))
        self.assertEqual(d.options(["0.1.0-rc.1","--prerelease","--dry-run"]).tag,"v0.1.0-rc.1")
        self.assertEqual(d.options(["0.1.0","--dry-run","--target","windows-x64"]).targets,["windows-x64"])

    def test_dry_publish_refused_before_any_command(self):
        args = d.options(["0.1.0","--dry-run","--prerelease"])
        with patch.object(d,"validate_source") as remote, patch.object(d,"run") as run:
            with self.assertRaisesRegex(ValueError,"Ineligible"):
                d.publish(args,None,self.home,{})
            remote.assert_not_called()
            run.assert_not_called()

    def test_publication_asset_list_and_retrieval(self):
        folder,expected = self.signed()
        fetched = self.home/"comparison"
        create,download = d.publication_commands("v0.1.0",folder,fetched,True)
        self.assertIn("--verify-tag",create)
        self.assertIn("--prerelease",create)
        self.assertIn("--latest=false",create)
        self.assertEqual(create[create.index("--repo")+1],d.REPO)
        self.assertEqual({str(p) for p in folder.iterdir()},{k for k in create if k.startswith("/")})
        self.assertEqual(download[:4],["gh","release","download","v0.1.0"])
        self.assertNotIn("--prerelease",d.publication_commands("v0.1.0",folder,fetched,False)[0])
        shutil.copytree(folder,fetched)
        self.assertEqual(signing.check(fetched,self.pub),expected)
        (fetched/"install.ps1").write_text("changed")
        with self.assertRaisesRegex(ValueError,"checksum mismatch"):
            signing.check(fetched,self.pub)
    def test_unsigned_extras_refused(self):
        folder,_ = self.signed()
        (folder/"private.zip").write_bytes(b"local-only")
        with self.assertRaisesRegex(ValueError,"Unexpected assets"):
            signing.check(folder,self.pub)

    def test_installer_fixture_never_uses_network(self):
        folder,_ = self.signed()
        r = subprocess.run(["/bin/sh",folder/"install.sh"],env={"HOME":str(self.home),"PATH":"/usr/bin:/bin"},
                           capture_output=True,text=True)
        self.assertNotEqual(r.returncode,0)
        self.assertIn("PSYCHOENGINE_RELEASE_DIR",r.stderr)
        self.assertFalse((self.home/".local").exists())
        sh_text = (folder/"install.sh").read_text()
        ps_text = (folder/"install.ps1").read_text()
        self.assertIn("--no-registry",sh_text)
        self.assertIn("registry add --official --online",sh_text)
        self.assertIn("[switch]$NoRegistry",ps_text)
        self.assertIn("registry add --official --online",ps_text)
        help_out = subprocess.run(["/bin/sh",folder/"install.sh","--help"],
                                  env={"HOME":str(self.home),"PATH":"/usr/bin:/bin"},
                                  capture_output=True,text=True,check=True)
        self.assertIn("--no-registry",help_out.stdout)

    def test_unreviewed_key_does_not_sign_a_product(self):
        with self.assertRaisesRegex(ValueError,"reviewed"):
            signing.installers(self.home/"private",self.key,"0.1.0",False,self.home)

    def test_private_pages_and_renamed_copies_stay_out_of_archives(self):
        contents = b"An internal document"
        with patch.object(privacy,"BLOCKED",{product.hashlib.sha256(contents).hexdigest()}):
            with self.assertRaisesRegex(ValueError,"private document path"):
                privacy.check("sdk/Docs/Design/unknown.md", b"Example")
            with self.assertRaisesRegex(ValueError,"link to private document"):
                privacy.check("readme.md", b"[link](docs/design/internal.md)")
            for name, data in (("ref.zip", contents), ("ref.zip", gzip.compress(contents))):
                payload = io.BytesIO()
                with zipfile.ZipFile(payload,"w",compression=zipfile.ZIP_DEFLATED) as z:
                    z.writestr("docs/note.gz" if data != contents else "demo.dat", data)
                with self.assertRaisesRegex(ValueError,"known private document"):
                    privacy.check(name,payload.getvalue())
            scratch = io.BytesIO()
            with tarfile.open(fileobj=scratch,mode="w:gz") as archive:
                info = tarfile.TarInfo("example.md")
                info.size = len(contents)
                archive.addfile(info,io.BytesIO(contents))
            with self.assertRaisesRegex(ValueError,"known private document"):
                privacy.check("build.tar.gz", scratch.getvalue())
            with self.assertRaisesRegex(ValueError,"unreadable archive"):
                privacy.check("bad.zip", b"not a zip")
        self.assertEqual(privacy.check("build.tar.gz",scratch.getvalue()),1)

    def test_nested_sources_are_scanned_and_outer_archive_matches_inventory(self):
        raw = io.BytesIO()
        with tarfile.open(fileobj=raw, mode="w:gz") as archive:
            part = tarfile.TarInfo("symphonia/src/lib.rs")
            part.size = 6
            archive.addfile(part, io.BytesIO(b"source"))
        name = "licenses/sources/symphonia/source.crate"
        digest = lambda data: product.hashlib.sha256(data).hexdigest()
        manifest = product.encode({"files": {name: {"sha256": digest(raw.getvalue())}}})
        verified = dict(entries=1, sha256=digest(manifest))
        path = self.home / "package.zip"
        def make(member, data):
            with zipfile.ZipFile(path, "w") as z:
                z.writestr("psychoengine/distribution.json", manifest)
                z.writestr("psychoengine/" + member, data)
        make(name, raw.getvalue())
        outer, total = assemble.check_package(path, manifest, verified)
        self.assertEqual(outer, 2)
        self.assertGreater(total, outer)
        with patch.object(privacy, "BLOCKED", {digest(b"source")}):
            with self.assertRaisesRegex(ValueError, "private document"):
                assemble.check_package(path, manifest, verified)
        for member, payload in ((name, b"changed"), ("other.crate", raw.getvalue())):
            make(member, payload)
            with self.assertRaisesRegex(ValueError, "Discrepancy"):
                assemble.check_package(path, manifest, verified)

    def test_distribution_excludes_private_or_unexpected_inputs(self):
        for value in ["private/data","projects/1","../project","assets/raw.bin","bin/pe.","./file","state/lock"]:
            with self.assertRaises(ValueError):
                product.path_key(value)
        self.assertFalse(product.allow_common("templates/duel/assets/data/model.glb"))
        self.assertTrue(product.allow_common("templates/blank/ui/game.jsx"))
        with self.assertRaisesRegex(ValueError,"Private material"):
            product.inspect_payload(self.key)

if __name__=="__main__":
    unittest.main()
