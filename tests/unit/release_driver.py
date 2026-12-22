"""Offline release planning, signatures, immutable assets and failure handling."""
import contextlib
import io
import os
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
        self.assertEqual({str(p) for p in folder.iterdir()},{k for k in create if Path(k).is_absolute()})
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
        sh, env = "/bin/sh", {"HOME":str(self.home),"PATH":"/usr/bin:/bin"}
        if os.name == "nt":
            # Git Bash runs install.sh here, which refuses before it reads any setting.
            sh, env = "sh", {**os.environ,"HOME":str(self.home)}
            ps = {k:v for k,v in os.environ.items() if not k.startswith("PSYCHOENGINE_")}
            r = subprocess.run(["powershell.exe","-NoProfile","-NonInteractive","-ExecutionPolicy","Bypass",
                                "-File",folder/"install.ps1"],env={**ps,"PSYCHOENGINE_HOME":str(self.home/".local")},
                               capture_output=True,text=True)
        else:
            r = subprocess.run([sh,folder/"install.sh"],env=env,capture_output=True,text=True)
        self.assertNotEqual(r.returncode,0)
        self.assertIn("PSYCHOENGINE_RELEASE_DIR",r.stderr)
        self.assertFalse((self.home/".local").exists())
        sh_text = (folder/"install.sh").read_text()
        ps_text = (folder/"install.ps1").read_text()
        self.assertIn("--no-registry",sh_text)
        self.assertIn("registry add --official --online",sh_text)
        self.assertIn("[switch]$NoRegistry",ps_text)
        self.assertIn("registry add --official --online",ps_text)
        help_out = subprocess.run([sh,folder/"install.sh","--help"],
                                  env=env,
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
        self.assertFalse(product.allow_common("templates/blank/assets/data/model.glb"))
        self.assertTrue(product.allow_common("templates/blank/ui/game.jsx"))
        with self.assertRaisesRegex(ValueError,"Private material"):
            product.inspect_payload(self.key)


class UnifiedReleaseAndVersioningTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.home = Path(tmp.name).resolve()

    def test_subcommand_and_flag_parsing(self):
        # Default (no subcommand) routes to engine for backward compatibility.
        self.assertEqual(d.options(["0.2.2", "--dry-run"]).command, "engine")
        self.assertEqual(d.options(["--bump", "patch", "--dry-run"]).command, "engine")
        self.assertEqual(d.options(["--bump", "patch", "--dry-run"]).bump, "patch")
        self.assertIsNone(d.options(["--bump", "patch", "--dry-run"]).version)
        self.assertEqual(d.options([]).command, "engine")

        # Explicit subcommands.
        eng = d.options(["engine", "--bump", "minor", "--dry-run", "--repo", "Acme/Engine"])
        self.assertEqual((eng.command, eng.bump, eng.repo, eng.dry_run), ("engine", "minor", "Acme/Engine", True))

        all_cmd = d.options(["all", "--bump", "major", "--dry-run", "--target", "macos-arm64"])
        self.assertEqual((all_cmd.command, all_cmd.bump, all_cmd.targets), ("all", "major", ["macos-arm64"]))

        plugs = d.options(["plugins", "--dry-run", "--output", str(self.home / "out"), "--repo", "Acme/Engine"])
        self.assertEqual((plugs.command, plugs.dry_run, plugs.repo), ("plugins", True, "Acme/Engine"))

        single = d.options(["plugin", "--id", "ocean", "--dry-run", "--repo", "Acme/Engine"])
        self.assertEqual((single.command, single.id, single.dry_run, single.repo), ("plugin", "ocean", True, "Acme/Engine"))

        # Strict validation errors.
        with contextlib.redirect_stderr(io.StringIO()):
            for bad in [
                ["engine", "0.3.0", "--bump", "minor", "--dry-run"],
                ["engine", "--bump", "minor", "--prerelease", "--dry-run"],
                ["all", "--target", "macos-arm64"],
                ["plugin", "--dry-run"],
                ["plugin", "--id", "../escape", "--dry-run"],
                ["plugin", "--id", "BadCaps", "--dry-run"],
                ["plugins", "--dry-run", "--repo", "not a repo"],
                ["engine", "0.3.0", "--dry-run", "--repo", "onlyowner"],
            ]:
                with self.subTest(bad=bad), self.assertRaises(SystemExit):
                    d.options(bad)

    def test_tag_driven_version_resolution_and_prompt(self):
        self.assertEqual(
            d.latest_stable_tag(["v0.1.0", "v0.2.2", "v0.3.0-rc.1", "ocean-v0.5.3", "v0.2.1"]),
            "0.2.2",
        )
        self.assertIsNone(d.latest_stable_tag(["ocean-v0.5.3", "v0.1.0-rc.1"]))
        self.assertEqual(d.bump_version("0.2.2", "patch"), "0.2.3")
        self.assertEqual(d.bump_version("0.2.2", "minor"), "0.3.0")
        self.assertEqual(d.bump_version("0.2.2", "major"), "1.0.0")

        # --bump uses origin's latest vX.Y.Z tag when present.
        for kind, expected in [("patch", "0.2.3"), ("minor", "0.3.0"), ("major", "1.0.0")]:
            args = d.options(["engine", "--bump", kind, "--dry-run"])
            info = d.resolve_engine_version(
                args,
                current_workspace="0.2.2",
                tag_source=lambda: ({"v0.2.2", "ocean-v0.5.3"}, "origin"),
            )
            self.assertEqual(info["version"], expected)
            self.assertEqual(info["tag"], "v" + expected)
            self.assertTrue(info["needsBump"])
            self.assertEqual(info["latestTag"], "v0.2.2")

        # Falls back to Cargo.toml when no vX.Y.Z tag exists yet.
        args = d.options(["engine", "--bump", "patch", "--dry-run"])
        info = d.resolve_engine_version(
            args,
            current_workspace="0.1.0",
            tag_source=lambda: ({"phase-v1.0.0"}, "origin"),
        )
        self.assertEqual(info["version"], "0.1.1")
        self.assertIsNone(info["latestTag"])
        self.assertIn("Cargo.toml", info["source"])

        # Omitted version requires TTY or errors cleanly.
        no_ver = d.options(["engine", "--dry-run"])
        with self.assertRaisesRegex(ValueError, "interactive TTY"):
            d.resolve_engine_version(
                no_ver,
                current_workspace="0.2.2",
                tag_source=lambda: ({"v0.2.2"}, "origin"),
                is_tty=False,
            )

        # Interactive TTY choices: empty -> patch, "2" -> minor, "3" -> major, "c" -> current, explicit.
        for reply, expected, bump_needed in [
            ("", "0.2.3", True),
            ("2", "0.3.0", True),
            ("major", "1.0.0", True),
            ("c", "0.2.2", False),
            ("0.4.5", "0.4.5", True),
        ]:
            info = d.resolve_engine_version(
                no_ver,
                current_workspace="0.2.2",
                tag_source=lambda: ({"v0.2.2"}, "origin"),
                is_tty=True,
                prompt_fn=lambda _p, r=reply: r,
            )
            self.assertEqual((info["version"], info["needsBump"]), (expected, bump_needed))

        # Downgrade below Cargo.toml is refused on real release, allowed on --dry-run.
        real_old = d.options(["engine", "0.1.0"])
        with self.assertRaisesRegex(ValueError, "older than Cargo.toml"):
            d.resolve_engine_version(real_old, current_workspace="0.2.2")
        dry_old = d.options(["engine", "0.1.0", "--dry-run"])
        self.assertEqual(d.resolve_engine_version(dry_old, current_workspace="0.2.2")["version"], "0.1.0")

    def test_workspace_version_and_official_pin_updaters(self):
        cargo_src = (ROOT / "Cargo.toml").read_text(encoding="utf-8")
        bumped = d.update_workspace_version_text(cargo_src, "0.3.0")
        self.assertIn('version = "0.3.0"', bumped)
        # Other crate dependency versions must stay untouched.
        self.assertIn('serde = { version = "1"', bumped)

        catalog_src = (ROOT / "crates/engine/src/packages/catalog.rs").read_text(encoding="utf-8")
        current = d.read_official_pin(catalog_src)
        self.assertEqual(current["id"], "official")
        self.assertEqual(current["source"], "github:JackShort/PsychoEngine")
        self.assertEqual(len(current["commit"]), 40)
        self.assertEqual(len(current["sha256"]), 64)

        new_commit = "1" * 40
        new_sha = "2" * 64
        updated, changed = d.update_official_pin_text(catalog_src, new_commit, new_sha)
        self.assertTrue(changed)
        reparsed = d.read_official_pin(updated)
        self.assertEqual(reparsed["commit"], new_commit)
        self.assertEqual(reparsed["sha256"], new_sha)
        again, changed_again = d.update_official_pin_text(updated, new_commit, new_sha)
        self.assertFalse(changed_again)
        self.assertEqual(again, updated)

        for bad_commit, bad_sha in [("short", new_sha), ("A" * 40, new_sha), (new_commit, "bad"), (new_commit, "F" * 64)]:
            with self.assertRaises(ValueError):
                d.update_official_pin_text(catalog_src, bad_commit, bad_sha)

    def test_plugin_id_validation_and_release_detection(self):
        self.assertTrue(d.validate_plugin_id("atmosphere").is_file())
        with self.assertRaisesRegex(ValueError, "Unknown plugin ID"):
            d.validate_plugin_id("definitely-missing-plugin")

        row_same = {"id": "phase", "version": "1.2.2", "tag": "phase-v1.2.2",
                    "archive": "archives/phase-1.2.2.zip", "sha256": "a" * 64, "engine": ">=0.1.0, <1.0.0"}
        row_new = {"id": "ocean", "version": "0.5.4", "tag": "ocean-v0.5.4",
                   "archive": "archives/ocean-0.5.4.zip", "sha256": "b" * 64, "engine": ">=0.1.0, <1.0.0"}
        row_untagged = {"id": "rhythm", "version": "1.0.2", "tag": "rhythm-v1.0.2",
                        "archive": "archives/rhythm-1.0.2.zip", "sha256": "c" * 64, "engine": ">=0.1.0, <1.0.0"}
        row_changed = {"id": "vfx", "version": "0.12.3", "tag": "vfx-v0.12.3",
                       "archive": "archives/vfx-0.12.3.zip", "sha256": "d" * 64, "engine": ">=0.1.0, <1.0.0"}
        index_data = {"schema": 1, "packages": [
            row_same,
            row_untagged,
            {**row_changed, "sha256": "e" * 64, "engine": ">=0.1.0, <0.3.0"},
        ]}
        detected = d.detect_plugin_releases(
            {"phase": row_same, "ocean": row_new, "rhythm": row_untagged, "vfx": row_changed},
            index_data,
            existing_tags={"phase-v1.2.2", "vfx-v0.12.3"},
        )
        self.assertEqual([r["id"] for r in detected["upToDate"]], ["phase"])
        self.assertEqual([r["id"] for r in detected["newInIndex"]], ["ocean"])
        self.assertEqual([r["id"] for r in detected["missingReleaseTag"]], ["rhythm"])
        self.assertEqual([r["id"] for r in detected["changedSameVersion"]], ["vfx"])
        self.assertEqual(detected["changedSameVersion"][0]["suggestedVersion"], "0.12.4")

    def test_clean_and_dirty_repo_checks(self):
        repo = self.home / "repo"
        repo.mkdir()
        subprocess.run(["git", "init", "-b", "main"], cwd=repo, check=True, stdout=subprocess.DEVNULL)
        subprocess.run(["git", "config", "user.email", "test@example.com"], cwd=repo, check=True)
        subprocess.run(["git", "config", "user.name", "Test"], cwd=repo, check=True)
        (repo / "README.md").write_text("clean\n")
        subprocess.run(["git", "add", "README.md"], cwd=repo, check=True)
        subprocess.run(["git", "commit", "-m", "init"], cwd=repo, check=True, stdout=subprocess.DEVNULL)
        subprocess.run(["git", "remote", "add", "origin", "https://github.com/Acme/Test.git"], cwd=repo, check=True)
        head = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=repo, text=True).strip()

        status = d.repo_status(root=repo)
        self.assertTrue(status["clean"])
        self.assertEqual(status["head"], head)

        real_read = d.read
        def fake_read(*cmd, root=d.ROOT):
            if cmd[:3] == ("git", "ls-remote", "--exit-code"):
                return f"{head}\trefs/heads/main"
            return real_read(*cmd, root=root)

        with patch.object(d, "read", side_effect=fake_read):
            self.assertEqual(d.validate_source(repo="Acme/Test", root=repo), head)
            with self.assertRaisesRegex(ValueError, "release remote must be"):
                d.validate_source(repo="Other/Repo", root=repo)

        # Dirty working tree must fail validate_source and be flagged by repo_status.
        (repo / "README.md").write_text("modified\n")
        self.assertFalse(d.repo_status(root=repo)["clean"])
        with patch.object(d, "read", side_effect=fake_read):
            with self.assertRaisesRegex(ValueError, "Commit the exact release source"):
                d.validate_source(repo="Acme/Test", root=repo)

    def test_plugins_and_single_plugin_dry_run_plans_never_mutate_or_upload(self):
        repo = self.home / "checkout"
        (repo / "plugins/demo").mkdir(parents=True)
        (repo / "plugins/other").mkdir(parents=True)
        (repo / "target/release").mkdir(parents=True)
        (repo / "target/client").mkdir(parents=True)
        (repo / "crates/engine/src/packages").mkdir(parents=True)
        (repo / "scripts").mkdir(parents=True)
        fake_engine = repo / "target/release/engine"
        fake_engine.write_bytes(b"#!/bin/sh\nexit 0\n")
        fake_engine.chmod(0o755)
        (repo / "target/client/player_bg.wasm").write_bytes(b"\0asm\x01\0\0\0")
        shutil.copy2(ROOT / "crates/engine/src/packages/catalog.rs", repo / "crates/engine/src/packages/catalog.rs")
        (repo / "plugins/demo/plugin.json").write_text(json.dumps({"id": "demo", "version": "1.1.0"}) + "\n")
        (repo / "plugins/other/plugin.json").write_text(json.dumps({"id": "other", "version": "1.0.0"}) + "\n")
        initial_index = json.dumps({"schema": 1, "packages": [
            {"id": "other", "version": "1.0.0", "tag": "other-v1.0.0",
             "archive": "archives/other-1.0.0.zip", "sha256": "a" * 64}
        ]}, indent=2, sort_keys=True) + "\n"
        (repo / "index.json").write_text(initial_index)
        subprocess.run(["git", "init", "-b", "main"], cwd=repo, check=True, stdout=subprocess.DEVNULL)
        subprocess.run(["git", "config", "user.email", "test@example.com"], cwd=repo, check=True)
        subprocess.run(["git", "config", "user.name", "Test"], cwd=repo, check=True)
        subprocess.run(["git", "add", "."], cwd=repo, check=True)
        subprocess.run(["git", "commit", "-m", "init"], cwd=repo, check=True, stdout=subprocess.DEVNULL)

        catalog_before = (repo / "crates/engine/src/packages/catalog.rs").read_bytes()
        index_before = (repo / "index.json").read_bytes()
        demo_release = {"id": "demo", "version": "1.1.0", "tag": "demo-v1.1.0",
                        "archive": "archives/demo-1.1.0.zip", "sha256": "b" * 64}
        other_release = {"id": "other", "version": "1.0.0", "tag": "other-v1.0.0",
                         "archive": "archives/other-1.0.0.zip", "sha256": "a" * 64}
        seen_cmds = []
        real_check_output = d.sp.check_output

        def fake_inspect(_bin, _state, pdir, root=None):
            return demo_release if pdir.name == "demo" else other_release

        def fake_check_output(cmd, cwd=None, env=None, text=None):
            seen_cmds.append(cmd)
            if cmd and cmd[0] == "git":
                return real_check_output(cmd, cwd=cwd, env=env, text=text)
            if "tools/catalog.py" in cmd:
                staged = Path(cmd[cmd.index("--output") + 1])
                staged.mkdir(parents=True, exist_ok=True)
                preview_idx = staged / "preview-index.json"
                preview_cat = staged / "preview-CATALOG.md"
                preview_idx.write_text('{"packages":[],"schema":1}\n')
                preview_cat.write_text("# Catalog\n")
                return json.dumps({
                    "indexSha256": "c" * 64,
                    "indexChanged": True,
                    "tested": {"demo": {"demo": 1}},
                    "staged": ["demo"],
                    "uploaded": False,
                    "preview": {"index.json": str(preview_idx), "CATALOG.md": str(preview_cat)},
                })
            if "tools/release.py" in cmd:
                self.assertNotIn("--upload", cmd)
                return json.dumps({
                    "repository": "Acme/Engine",
                    "commit": cmd[cmd.index("--commit") + 1],
                    "tag": "demo-v1.1.0",
                    "archive": "archives/demo-1.1.0.zip",
                    "sha256": "b" * 64,
                    "indexSha256": "c" * 64,
                    "uploaded": False,
                })
            raise AssertionError(f"Unexpected command {cmd}")

        with patch.object(d, "run") as mock_run, \
             patch.object(d, "origin_tags", return_value=({"other-v1.0.0"}, "local-fallback")), \
             patch.object(d, "inspect_plugin_release", side_effect=fake_inspect), \
             patch.object(d.sp, "check_output", side_effect=fake_check_output), \
             contextlib.redirect_stdout(io.StringIO()):
            # 1. `plugins --dry-run`
            out_all = self.home / "dry-plugins"
            res_all = d.execute_plugins(
                d.options(["plugins", "--dry-run", "--output", str(out_all), "--repo", "Acme/Engine"]),
                root=repo,
            )
            self.assertTrue(res_all["dryRun"])
            self.assertEqual(res_all["uploaded"], [])
            self.assertEqual([u["id"] for u in res_all["uploadPlans"]], ["demo"])
            self.assertEqual(res_all["officialPin"]["nextSha256"], "c" * 64)
            self.assertTrue(res_all["officialPin"]["wouldUpdate"])
            self.assertTrue((out_all / "result.json").is_file())

            # 2. `plugin --id demo --dry-run` passes --plugin demo
            seen_cmds.clear()
            out_one = self.home / "dry-demo"
            res_one = d.execute_plugins(
                d.options(["plugin", "--id", "demo", "--dry-run", "--output", str(out_one), "--repo", "Acme/Engine"]),
                root=repo,
            )
            self.assertEqual(res_one["scope"], "demo")
            self.assertTrue(any("--plugin" in cmd and "demo" in cmd for cmd in seen_cmds))
            self.assertEqual(res_one["uploaded"], [])

            # 3. Invalid --id fails fast.
            with self.assertRaisesRegex(ValueError, "Unknown plugin ID"):
                d.execute_plugins(
                    d.options(["plugin", "--id", "missing", "--dry-run", "--repo", "Acme/Engine"]),
                    root=repo,
                )

            # Verify zero git commits/pushes and zero tracked file mutations.
            for call in mock_run.call_args_list:
                self.assertNotEqual(call.args[0], "git")
            self.assertEqual((repo / "index.json").read_bytes(), index_before)
            self.assertEqual((repo / "crates/engine/src/packages/catalog.rs").read_bytes(), catalog_before)

    def test_all_and_engine_dry_run_orchestration_and_build_version_stamp(self):
        order = []
        captured_envs = []

        def fake_plugins(pargs, *, confirmed=False, out_override=None, root=d.ROOT):
            order.append(("plugins", pargs.dry_run, confirmed))
            return {"command": "plugins", "dryRun": pargs.dry_run, "catalogUpdate": {"indexChanged": False}, "uploaded": []}

        def fake_tests(out, build_env=None):
            captured_envs.append(("tests", dict(build_env or {})))
            order.append(("tests", None, None))

        def fake_compile(out, args, host, build_env=None):
            captured_envs.append(("compile", dict(build_env or {})))
            order.append(("compile", args.version, None))
            fake_bin = out / "fake-pe"
            fake_bin.write_bytes(b"bin")
            return fake_bin, {host: fake_bin}, {host: {"ran": True}}

        def fake_test_plugins(out, native, *, preview_only=False):
            order.append(("test_plugins", preview_only, None))
            return {"ocean": {"ocean": 1}}

        def fake_build_assets(*a, **kw):
            return {"signed": {"checksums": {"a": "b"}}, "packages": {"macos-arm64": {"notices": {"issues": []}}}}

        out_all = self.home / "dry-all"
        args = d.options(["all", "--bump", "minor", "--dry-run", "--target", "macos-arm64", "--output", str(out_all)])
        with patch.object(d.platform, "system", return_value="Darwin"), \
             patch.object(d.platform, "machine", return_value="arm64"), \
             patch.object(d, "workspace_version", return_value="0.2.2"), \
             patch.object(d, "origin_tags", return_value=({"v0.2.2"}, "origin")), \
             patch.object(d, "execute_plugins", side_effect=fake_plugins), \
             patch.object(d, "tests", side_effect=fake_tests), \
             patch.object(d, "compile_targets", side_effect=fake_compile), \
             patch.object(d, "test_plugins", side_effect=fake_test_plugins), \
             patch.object(d, "build_assets", side_effect=fake_build_assets), \
             patch.object(d, "check", return_value={"checksums": {"a": "b"}}), \
             patch.object(d, "install_local", return_value={"verified": True}), \
             patch.object(d, "bump_workspace_version") as mock_bump, \
             patch.object(d, "publish") as mock_publish, \
             contextlib.redirect_stdout(io.StringIO()):
            result = d.execute(args)

        self.assertEqual(result["command"], "all")
        self.assertTrue(result["dryRun"])
        self.assertEqual(result["version"], "0.3.0")
        self.assertEqual(order[0][0], "plugins")
        self.assertEqual(order[1][0], "tests")
        self.assertEqual(order[2], ("compile", "0.3.0", None))
        # Both tests and compile received PSYCHOENGINE_BUILD_VERSION=0.3.0 without touching Cargo.toml!
        for label, env in captured_envs:
            self.assertEqual(env.get("PSYCHOENGINE_BUILD_VERSION"), "0.3.0", label)
        mock_bump.assert_not_called()
        mock_publish.assert_not_called()
        self.assertTrue((out_all / "result.json").is_file())

    def test_local_plugins_staleness_helper(self):
        import local_plugins as lp
        repo = self.home / "local-checkout"
        (repo / "plugins/demo/src").mkdir(parents=True)
        (repo / "plugins/demo/lib").mkdir(parents=True)
        (repo / "target/release").mkdir(parents=True)
        (repo / "target/release/engine").write_bytes(b"bin")
        src = repo / "plugins/demo/src/lib.rs"
        wasm = repo / "plugins/demo/lib/demo.wasm"
        manifest = repo / "plugins/demo/plugin.json"
        index = repo / "index.json"
        src.write_text("// v1")
        manifest.write_text(json.dumps({"id": "demo", "version": "0.1.0", "wasm": {"entry": "lib/demo.wasm"}}))
        import time
        time.sleep(0.03)
        wasm.write_bytes(b"\0asm")
        index.write_text('{"packages":[],"schema":1}\n')
        self.assertEqual(lp.find_stale_plugins(repo), [])
        time.sleep(0.03)
        src.write_text("// v2")
        self.assertEqual(lp.find_stale_plugins(repo), ["demo"])
        plan = lp.stage_plugins(root=repo, dry_run=True)
        self.assertEqual(plan["stale"], ["demo"])
        self.assertEqual(plan["wouldStage"], ["demo"])

    def test_default_target_dir_guard_accepts_checkout_target(self):
        with patch.dict(d.os.environ, {"CARGO_TARGET_DIR": str(d.ROOT / "target")}):
            d.require_default_target_dir()
        with patch.dict(d.os.environ, {"CARGO_TARGET_DIR": str(self.home / "other-target")}):
            with self.assertRaises(ValueError):
                d.require_default_target_dir()

if __name__=="__main__":
    unittest.main()
