"""Offline release planning, signatures, immutable assets and failure handling."""
import contextlib
import gzip
import io
import json
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest
from unittest.mock import patch
import zipfile

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT/"scripts/release"))
import driver as d
import assemble
import product
import signing
import private_documents as privacy


class PrivacyBoundaries(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.home = Path(tmp.name).resolve()
        self.data = b"Private fixture\nOnly an example.\n"
        self.blocked = {product.hashlib.sha256(self.data).hexdigest()}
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
        archive = self.home/"bundle.zip"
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

    def test_direct_distribution_privacy_boundary(self):
        (self.home/"neutral.dat").write_bytes(self.data)
        self.assertIn("neutral.dat", product.inventory(self.home))
        with patch.object(privacy,"BLOCKED",self.blocked):
            with self.assertRaisesRegex(ValueError,"known private document"):
                product.inventory(self.home)

    def test_artifact_directory_privacy_check(self):
        path = self.home/"staging"
        path.mkdir()
        (path/"note.txt").write_bytes(self.data)
        with patch.object(privacy,"BLOCKED",self.blocked):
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
                privacy.check("pkg/Docs/Design/unknown.md", b"Example")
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

        # Explicit subcommand.
        eng = d.options(["engine", "--bump", "minor", "--dry-run", "--repo", "Acme/Engine"])
        self.assertEqual((eng.command, eng.bump, eng.repo, eng.dry_run), ("engine", "minor", "Acme/Engine", True))

        # Strict validation errors.
        with contextlib.redirect_stderr(io.StringIO()):
            for bad in [
                ["engine", "0.3.0", "--bump", "minor", "--dry-run"],
                ["engine", "--bump", "minor", "--prerelease", "--dry-run"],
                ["engine", "--target", "macos-arm64"],
                ["engine", "0.3.0", "--dry-run", "--repo", "onlyowner"],
                ["engine", "0.3.0", "--dry-run", "--repo", "not a repo"],
            ]:
                with self.subTest(bad=bad), self.assertRaises(SystemExit):
                    d.options(bad)

    def test_tag_driven_version_resolution_and_prompt(self):
        self.assertEqual(
            d.latest_stable_tag(["v0.1.0", "v0.2.2", "v0.3.0-rc.1", "v0.2.1"]),
            "0.2.2",
        )
        self.assertIsNone(d.latest_stable_tag(["v0.1.0-rc.1"]))
        self.assertEqual(d.bump_version("0.2.2", "patch"), "0.2.3")
        self.assertEqual(d.bump_version("0.2.2", "minor"), "0.3.0")
        self.assertEqual(d.bump_version("0.2.2", "major"), "1.0.0")

        # --bump uses origin's latest vX.Y.Z tag when present.
        for kind, expected in [("patch", "0.2.3"), ("minor", "0.3.0"), ("major", "1.0.0")]:
            args = d.options(["engine", "--bump", kind, "--dry-run"])
            info = d.resolve_engine_version(
                args,
                current_workspace="0.2.2",
                tag_source=lambda: ({"v0.2.2"}, "origin"),
            )
            self.assertEqual(info["version"], expected)
            self.assertEqual(info["tag"], "v" + expected)
            self.assertTrue(info["needsBump"])
            self.assertEqual(info["latestTag"], "v0.2.2")

        # Falls back to packages/engine/src/lib.blood when no vX.Y.Z tag exists yet.
        args = d.options(["engine", "--bump", "patch", "--dry-run"])
        info = d.resolve_engine_version(
            args,
            current_workspace="0.1.0",
            tag_source=lambda: (set(), "origin"),
        )
        self.assertEqual(info["version"], "0.1.1")
        self.assertIsNone(info["latestTag"])
        self.assertIn("packages/engine/src/lib.blood", info["source"].replace("\\", "/"))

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

        # Downgrade below packages/engine/src/lib.blood is refused on real release, allowed on --dry-run.
        real_old = d.options(["engine", "0.1.0"])
        with self.assertRaisesRegex(ValueError, "older than packages/engine/src/lib.blood"):
            d.resolve_engine_version(real_old, current_workspace="0.2.2")
        dry_old = d.options(["engine", "0.1.0", "--dry-run"])
        self.assertEqual(d.resolve_engine_version(dry_old, current_workspace="0.2.2")["version"], "0.1.0")

    def test_workspace_version_updater(self):
        sample_blood = (
            'namespace engine\n\n'
            'pub const ENGINE_VERSION: str = "0.2.0-venom"\n'
            'pub const ENGINE_API: u32 = 1u32\n'
        )
        bumped = d.update_workspace_version_text(sample_blood, "0.3.0")
        self.assertIn('pub const ENGINE_VERSION: str = "0.3.0"', bumped)
        self.assertIn('pub const ENGINE_API: u32 = 1u32', bumped)

    def test_venom_workspace_and_release_correlator_module(self):
        ws = (ROOT / "workspace.blood").read_text(encoding="utf-8")
        self.assertIn('members: ["pkg/*", "packages/*", "ffi/*", "plugins/*", "targets/*"]', ws)
        sys.path.insert(0, str(ROOT / "scripts"))
        import release as release_correlator
        with self.assertRaisesRegex(ValueError, "No replay evidence"):
            release_correlator.routes(None, {"routes": []})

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

    def test_engine_dry_run_orchestration_and_build_version_stamp(self):
        order = []
        captured_envs = []

        def fake_tests(out, build_env=None):
            captured_envs.append(("tests", dict(build_env or {})))
            order.append(("tests", None))

        def fake_compile(out, args, host, build_env=None):
            captured_envs.append(("compile", dict(build_env or {})))
            order.append(("compile", args.version))
            fake_bin = out / "fake-pe"
            fake_bin.write_bytes(b"bin")
            return fake_bin, {host: fake_bin}, {host: {"ran": True}}

        def fake_build_assets(*a, **kw):
            return {"signed": {"checksums": {"a": "b"}}, "packages": {"macos-arm64": {"notices": {"issues": []}}}}

        out_dir = self.home / "dry-engine"
        args = d.options(["engine", "--bump", "minor", "--dry-run", "--target", "macos-arm64", "--output", str(out_dir)])
        with patch.object(d.platform, "system", return_value="Darwin"), \
             patch.object(d.platform, "machine", return_value="arm64"), \
             patch.object(d, "workspace_version", return_value="0.2.2"), \
             patch.object(d, "origin_tags", return_value=({"v0.2.2"}, "origin")), \
             patch.object(d, "tests", side_effect=fake_tests), \
             patch.object(d, "compile_targets", side_effect=fake_compile), \
             patch.object(d, "build_assets", side_effect=fake_build_assets), \
             patch.object(d, "check", return_value={"checksums": {"a": "b"}}), \
             patch.object(d, "install_local", return_value={"verified": True}), \
             patch.object(d, "bump_workspace_version") as mock_bump, \
             patch.object(d, "publish") as mock_publish, \
             contextlib.redirect_stdout(io.StringIO()):
            result = d.execute(args)

        self.assertEqual(result["command"], "engine")
        self.assertTrue(result["dryRun"])
        self.assertEqual(result["version"], "0.3.0")
        self.assertEqual(order[0][0], "tests")
        self.assertEqual(order[1], ("compile", "0.3.0"))
        # Both tests and compile received PSYCHOENGINE_BUILD_VERSION=0.3.0 without touching lib.blood.
        for label, env in captured_envs:
            self.assertEqual(env.get("PSYCHOENGINE_BUILD_VERSION"), "0.3.0", label)
        mock_bump.assert_not_called()
        mock_publish.assert_not_called()
        self.assertTrue((out_dir / "result.json").is_file())

    def test_default_target_dir_guard_accepts_checkout_target(self):
        with patch.dict(d.os.environ, {"PE_TARGET_DIR": str(d.ROOT / "target")}):
            d.require_default_target_dir()
        with patch.dict(d.os.environ, {"PE_TARGET_DIR": str(self.home / "other-target")}):
            with self.assertRaises(ValueError):
                d.require_default_target_dir()


import hashlib
import stat
import threading
import time
import stage_host


class ReleasePipelineSpeedupAndSafetyTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.key_dir = tempfile.TemporaryDirectory()
        cls.key = signing.fixture_key(Path(cls.key_dir.name))

    @classmethod
    def tearDownClass(cls):
        cls.key_dir.cleanup()

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.home = Path(tmp.name).resolve()

    def _make_distribution_dir(self, target="macos-arm64", version="0.5.1"):
        dist = self.home / f"dist-{target}"
        pub = self.home / f"pub-{target}.pem"
        pub.write_bytes(signing.openssl("rsa", "-in", self.key, "-pubout"))
        binary_name = "pe.exe" if target == "windows-x64" else "pe"
        product.write(dist / "PLATFORM", (target + "\n").encode())
        product.write(dist / "VERSION", (version + "\n").encode())
        product.write(dist / "signing-public.pem", pub.read_bytes())
        product.write(dist / "bin" / binary_name, b"#!/bin/sh\necho ok\n", True)
        product.write(dist / "DISPATCHER", product.dispatcher(version, dist / "bin" / binary_name))
        product.write(dist / "target/client/player_bg.wasm", b"\x00asm\x01\x00\x00\x00")
        # Include a nested long path (>100 bytes) to exercise PAX_FORMAT extended headers.
        long_rel = "toolchain/std-store/k2-std/" + ("a" * 76) + "/proofs/" + ("b" * 72) + "/memo.pack"
        product.write(dist / long_rel, b"pax-content-" * 1024)
        manifest = {
            "schema": product.SCHEMA,
            "toolchain": "venom",
            "version": version,
            "target": target,
            "api": "test-schema",
            "signingKey": product.sha(pub),
            "licenseStatus": "clear",
            "fixture": True,
            "files": product.inventory(dist),
        }
        product.write(dist / "distribution.json", product.encode(manifest))
        return dist, product.verify(dist)

    def test_archive_pigz_and_gzip_fallback_are_reproducible_pax_and_pass_check_package(self):
        dist, verified = self._make_distribution_dir(target="macos-arm64", version="0.5.1")
        manifest_bytes = (dist / "distribution.json").read_bytes()

        out_gzip = self.home / "out-gzip"
        out_gzip.mkdir()
        with patch.object(signing.shutil, "which", return_value=None):
            art_gzip = signing.archive(dist, out_gzip)

        archives = [("gzip", art_gzip)]
        art_pigz = None
        if os.name != "nt":
            # Create a fake pigz wrapper that validates exact flags (-n -6) and compresses deterministically.
            fake_pigz = self.home / "fake-pigz.py"
            argv_log = self.home / "pigz-argv.txt"
            fake_pigz.write_text(
                f"#!{sys.executable}\n"
                "import gzip, sys\n"
                f"open({str(argv_log)!r}, 'w').write(' '.join(sys.argv[1:]))\n"
                "assert sys.argv[1:] == ['-n', '-6'], sys.argv[1:]\n"
                "data = sys.stdin.buffer.read()\n"
                "with gzip.GzipFile(filename='', fileobj=sys.stdout.buffer, mode='wb', mtime=0, compresslevel=6) as gz:\n"
                "    gz.write(data)\n",
                encoding="utf-8",
            )
            fake_pigz.chmod(0o755)

            out_pigz = self.home / "out-pigz"
            out_pigz.mkdir()
            with patch.object(signing.shutil, "which", return_value=str(fake_pigz)):
                art_pigz = signing.archive(dist, out_pigz)
            self.assertEqual(argv_log.read_text(encoding="utf-8"), "-n -6")
            archives.insert(0, ("pigz", art_pigz))

        # Both archives must be byte-readable by tarfile, have zero gzip FNAME/MTIME header,
        # carry PAX extended headers cleanly, and pass assemble.check_package().
        for label, art in archives:
            raw = art.read_bytes()
            self.assertEqual(raw[:3], b"\x1f\x8b\x08", label)
            self.assertEqual(raw[3] & 0x08, 0, f"{label} set FNAME header")
            self.assertEqual(int.from_bytes(raw[4:8], "little"), 0, f"{label} set non-zero MTIME")
            with tarfile.open(art, "r:gz") as tf:
                names = tf.getnames()
                self.assertIn("psychoengine/bin/pe", names)
                self.assertIn("psychoengine/distribution.json", names)
            entries, _ = assemble.check_package(art, manifest_bytes, verified)
            self.assertEqual(entries, verified["entries"] + 1)

        if art_pigz is not None:
            # Deterministic: fake-pigz and gzip fallback produce identical bytes with identical tar stream.
            self.assertEqual(art_pigz.read_bytes(), art_gzip.read_bytes())

            # Failing pigz cleans up partial archive and raises ValueError.
            bad_pigz = self.home / "bad-pigz.py"
            bad_pigz.write_text(f"#!{sys.executable}\nimport sys\nsys.stderr.write('boom\\n')\nsys.exit(2)\n")
            bad_pigz.chmod(0o755)
            out_bad = self.home / "out-bad"
            out_bad.mkdir()
            with patch.object(signing.shutil, "which", return_value=str(bad_pigz)):
                with self.assertRaisesRegex(ValueError, "pigz failed"):
                    signing.archive(dist, out_bad)
            self.assertEqual(list(out_bad.iterdir()), [])

    def test_parallel_assemble_build_assets_preserves_sorted_keys_and_concurrency(self):
        folder = self.home / "v0.5.1"
        native = self.home / "pe-host"
        native.write_bytes(b"host")
        player = self.home / "client"
        player.mkdir()
        binaries = {}
        for tgt in ("windows-x64", "macos-arm64", "linux-x64"):
            p = self.home / f"bin-{tgt}"
            p.write_bytes(b"bin")
            binaries[tgt] = p

        active = 0
        peak_active = 0
        lock = threading.Lock()

        def fake_as_json(_root, _script, notices_dir, *_args):
            nonlocal active, peak_active
            with lock:
                active += 1
                peak_active = max(peak_active, active)
            time.sleep(0.05)
            Path(notices_dir).mkdir(parents=True, exist_ok=True)
            with lock:
                active -= 1
            return {"status": "clear", "issues": []}

        def fake_package(out, _root, _bin, _shared, _lic, target, version, **_kw):
            out.mkdir(parents=True, exist_ok=True)
            manifest = product.encode({"files": {"bin/pe": {"sha256": "a" * 64, "bytes": 4}}})
            (out / "distribution.json").write_bytes(manifest)
            return {
                "target": target,
                "version": version,
                "entries": 1,
                "sha256": hashlib.sha256(manifest).hexdigest(),
            }

        def fake_archive(out, dst_folder):
            target = out.parent.name
            art = dst_folder / f"psychoengine-0.5.1-{target}.tar.gz"
            art.write_bytes(b"archive-" + target.encode())
            return art

        def fake_verify(out, sha_pin):
            target = out.parent.name
            return {"target": target, "version": "0.5.1", "entries": 1, "sha256": sha_pin}

        with patch.object(assemble, "installers", return_value=self.home / "pub.pem"), \
             patch.object(assemble, "common", return_value={"schema": "s", "operations": 1}), \
             patch.object(assemble, "as_json", side_effect=fake_as_json), \
             patch.object(assemble, "package_product", side_effect=fake_package), \
             patch.object(assemble, "verify_product", side_effect=fake_verify), \
             patch.object(assemble, "archive", side_effect=fake_archive), \
             patch.object(assemble, "check_package", return_value=(2, 2)), \
             patch.object(assemble, "seal", return_value={"checksums": "c", "signature": "s", "publicKey": "p", "files": {}}), \
             contextlib.redirect_stdout(io.StringIO()):
            receipt = assemble.build_assets(ROOT, folder, "0.5.1", native, player, binaries, self.key, fixture=True)

        self.assertEqual(list(receipt["packages"].keys()), ["linux-x64", "macos-arm64", "windows-x64"])
        self.assertGreater(peak_active, 1, "Expected concurrent target packaging across ThreadPoolExecutor")

    def test_publish_verifies_github_api_digests_without_download_and_falls_back_on_missing_or_mismatch(self):
        folder = self.home / "v0.5.1"
        pub = signing.installers(folder, self.key, "0.5.1", True, ROOT)
        product.write(folder / "psychoengine-0.5.1-macos-arm64.tar.gz", b"payload-mac")
        expected = signing.seal(folder, self.key)
        args = d.options(["engine", "0.5.1", "--target", "macos-arm64", "--allow-partial-targets"])
        rev = "a" * 40

        all_expected = {
            **expected["files"],
            "SHA256SUMS": expected["checksums"],
            "SHA256SUMS.sig": expected["signature"],
        }
        api_ok = {
            "html_url": "https://github.com/JackShort/PsychoEngine/releases/tag/v0.5.1",
            "assets": [
                {"name": name, "digest": "sha256:" + digest}
                for name, digest in sorted(all_expected.items())
            ],
        }

        # 1. Instant API-digest path: drops GODEBUG=http2client=0 and skips `gh release download`.
        run_calls = []

        def fake_run(*cmd, env=None, root=d.ROOT):
            run_calls.append((cmd, env))

        def fake_read(*cmd, root=d.ROOT, env=None):
            if cmd[:3] == ("git", "ls-remote", "--tags"):
                return ""
            if cmd[:2] == ("gh", "api"):
                return json.dumps(api_ok)
            raise AssertionError(f"Unexpected read call: {cmd}")

        with patch.object(d, "TRUST", pub), \
             patch.object(d, "validate_source", return_value=rev), \
             patch.object(d, "read", side_effect=fake_read), \
             patch.object(d, "run", side_effect=fake_run), \
             patch.dict(os.environ, {}, clear=False):
            os.environ.pop("GODEBUG", None)
            os.environ.pop("PE_RELEASE_GODEBUG", None)
            url = d.publish(args, rev, folder, expected)

        self.assertEqual(url, api_ok["html_url"])
        gh_creates = [(cmd, env) for cmd, env in run_calls if cmd[:3] == ("gh", "release", "create")]
        gh_downloads = [cmd for cmd, _ in run_calls if cmd[:3] == ("gh", "release", "download")]
        self.assertEqual(len(gh_creates), 1)
        self.assertEqual(len(gh_downloads), 0)
        self.assertNotIn("GODEBUG", gh_creates[0][1])
        self.assertFalse((self.home / "downloaded").exists())

        # Optional PE_RELEASE_GODEBUG override still works when explicitly requested.
        with patch.dict(os.environ, {"PE_RELEASE_GODEBUG": "http2debug=1"}):
            self.assertEqual(d._gh_env()["GODEBUG"], "http2debug=1")

        # 2. Fallback path when an asset lacks `digest`: downloads & runs signing.check().
        api_no_digest = {
            "html_url": api_ok["html_url"],
            "assets": [{"name": name} for name in sorted(all_expected)],
        }
        fallback_calls = []

        def fake_run_fallback(*cmd, env=None, root=d.ROOT):
            fallback_calls.append(cmd)
            if cmd[:3] == ("gh", "release", "download"):
                dst = Path(cmd[cmd.index("--dir") + 1])
                for item in folder.iterdir():
                    shutil.copy2(item, dst / item.name)

        def fake_read_fallback(*cmd, root=d.ROOT, env=None):
            if cmd[:3] == ("git", "ls-remote", "--tags"):
                return ""
            if cmd[:2] == ("gh", "api"):
                return json.dumps(api_no_digest)
            if cmd[:3] == ("gh", "release", "view"):
                return api_ok["html_url"]
            raise AssertionError(f"Unexpected read call: {cmd}")

        with patch.object(d, "TRUST", pub), \
             patch.object(d, "validate_source", return_value=rev), \
             patch.object(d, "read", side_effect=fake_read_fallback), \
             patch.object(d, "run", side_effect=fake_run_fallback):
            url2 = d.publish(args, rev, folder, expected)

        self.assertEqual(url2, api_ok["html_url"])
        self.assertTrue(any(cmd[:3] == ("gh", "release", "download") for cmd in fallback_calls))

        # 3. Digest mismatch triggers fallback download and fails loudly if remote file is tampered.
        api_mismatch = {
            "html_url": api_ok["html_url"],
            "assets": [
                {"name": name, "digest": "sha256:" + ("0" * 64 if name == "SHA256SUMS" else digest)}
                for name, digest in sorted(all_expected.items())
            ],
        }
        self.assertFalse(d._verify_remote_release_digests(api_mismatch, expected))
        shutil.rmtree(self.home / "downloaded", ignore_errors=True)

        def fake_run_tampered(*cmd, env=None, root=d.ROOT):
            if cmd[:3] == ("gh", "release", "download"):
                dst = Path(cmd[cmd.index("--dir") + 1])
                for item in folder.iterdir():
                    shutil.copy2(item, dst / item.name)
                (dst / "psychoengine-0.5.1-macos-arm64.tar.gz").write_bytes(b"tampered")

        with patch.object(d, "TRUST", pub), \
             patch.object(d, "validate_source", return_value=rev), \
             patch.object(d, "read", side_effect=lambda *cmd, **kw: "" if cmd[:2] == ("git", "ls-remote") else json.dumps(api_mismatch)), \
             patch.object(d, "run", side_effect=fake_run_tampered):
            with self.assertRaisesRegex(ValueError, "checksum mismatch"):
                d.publish(args, rev, folder, expected)

    def test_blood_cpu_defaults_and_persistent_external_cache(self):
        # Distributed x86_64 targets default BLOOD_CPU=x86-64-v2; caller override respected; wasm32 stripped.
        base = {"PATH": "/usr/bin"}
        self.assertEqual(stage_host.apply_target_cpu(base, "linux-x64")["BLOOD_CPU"], "x86-64-v2")
        self.assertEqual(stage_host.apply_target_cpu(base, "windows-x64")["BLOOD_CPU"], "x86-64-v2")
        self.assertNotIn("BLOOD_CPU", stage_host.apply_target_cpu(base, "macos-arm64"))
        self.assertEqual(
            stage_host.apply_target_cpu({"BLOOD_CPU": "x86-64-v3"}, "linux-x64")["BLOOD_CPU"],
            "x86-64-v3",
        )
        self.assertNotIn("BLOOD_CPU", stage_host.apply_target_cpu({"BLOOD_CPU": "x86-64-v2"}, "wasm32"))

        # Persistent outside-checkout 0700 BLOOD_CACHE_DIR leaves VENOM_DB/PE_WASM_DB unset
        # by default so each entrypoint uses its own isolated `--slot` (no cross-entry check thrash),
        # while honoring any explicit caller overrides verbatim.
        fake_home = self.home / "fake-home"
        fake_home.mkdir()
        env = stage_host.configure_release_cache({"HOME": str(fake_home)}, root=self.home / "checkout-a")
        cache = Path(env["BLOOD_CACHE_DIR"])
        self.assertTrue(cache.is_dir())
        if os.name != "nt":
            self.assertEqual(cache, fake_home / ".cache/psychoengine-blood")
            self.assertEqual(stat.S_IMODE(cache.stat().st_mode), 0o700)
        self.assertNotIn("VENOM_DB", env)
        self.assertNotIn("PE_WASM_DB", env)
        # Per-checkout explicit DB helper still isolates distinct checkouts under BLOOD_CACHE_DIR.
        db_a = stage_host.release_db_dir(self.home / "checkout-a", env, kind="release")
        db_b = stage_host.release_db_dir(self.home / "checkout-b", env, kind="release")
        self.assertTrue(db_a.is_relative_to(cache))
        self.assertNotEqual(db_a, db_b)
        # Caller overrides are preserved verbatim.
        custom_cache = self.home / "custom-cache"
        custom_db = self.home / "custom-db"
        custom_wasm_db = self.home / "custom-wasm-db"
        env_custom = stage_host.configure_release_cache(
            {
                "HOME": str(fake_home),
                "BLOOD_CACHE_DIR": str(custom_cache),
                "VENOM_DB": str(custom_db),
                "PE_WASM_DB": str(custom_wasm_db),
            },
            root=self.home / "checkout-a",
        )
        self.assertEqual(Path(env_custom["BLOOD_CACHE_DIR"]), custom_cache)
        self.assertEqual(Path(env_custom["VENOM_DB"]), custom_db)
        self.assertEqual(Path(env_custom["PE_WASM_DB"]), custom_wasm_db)

    def test_stage_host_fast_zip_and_verify(self):
        stage_dir = self.home / "stage-src"
        (stage_dir / "bin").mkdir(parents=True)
        (stage_dir / "native").mkdir(parents=True)
        (stage_dir / "bin/pe").write_bytes(b"#!/bin/sh\necho pe\n")
        (stage_dir / "bin/pe").chmod(0o755)
        (stage_dir / "native/psychoengine-player").write_bytes(b"player-binary" * 2048)
        (stage_dir / "native/psychoengine-player").chmod(0o755)
        files = {}
        for p in sorted(stage_dir.rglob("*")):
            if p.is_file():
                rel = p.relative_to(stage_dir).as_posix()
                files[rel] = {"bytes": p.stat().st_size, "sha256": stage_host.sha256_file(p)}
        meta = {
            "schema": stage_host.SCHEMA,
            "toolchain": "venom",
            "target": "macos-arm64",
            "triple": "aarch64-apple-darwin",
            "version": "0.5.1",
            "revision": "c" * 40,
            "dirty": False,
            "workspaceSha256": product.workspace_digest(ROOT),
            "files": files,
        }
        (stage_dir / "host-stage.json").write_text(json.dumps(meta, indent=2, sort_keys=True) + "\n")

        seen_levels = []
        seen_writestr_levels = []
        real_zipfile = stage_host.zipfile.ZipFile
        real_writestr = real_zipfile.writestr

        def spy_writestr(zf_self, *wargs, **wkwargs):
            seen_writestr_levels.append(wkwargs.get("compresslevel"))
            return real_writestr(zf_self, *wargs, **wkwargs)

        def spy_zipfile(*args, **kwargs):
            seen_levels.append(kwargs.get("compresslevel"))
            return real_zipfile(*args, **kwargs)

        stage_zip = self.home / "fast-stage.zip"
        with patch.object(stage_host.zipfile, "ZipFile", side_effect=spy_zipfile), \
             patch.object(real_zipfile, "writestr", spy_writestr):
            stage_host._write_stage_zip(stage_dir, stage_zip)
        self.assertEqual(seen_levels, [1])
        self.assertTrue(seen_writestr_levels and all(lv == 1 for lv in seen_writestr_levels))
        self.assertTrue(stage_zip.is_file())
        with zipfile.ZipFile(stage_zip, "r") as zf:
            player_info = zf.getinfo("native/psychoengine-player")
            self.assertEqual(player_info.compress_type, zipfile.ZIP_DEFLATED)
            self.assertLess(player_info.compress_size, player_info.file_size)
        with contextlib.redirect_stdout(io.StringIO()) as buf:
            rc = stage_host.main(["--verify", str(stage_zip)])
        self.assertEqual(rc, 0)
        out = json.loads(buf.getvalue())
        self.assertTrue(out["verified"])
        self.assertEqual(out["target"], "macos-arm64")

    def test_compile_targets_reuses_verified_wasm_from_tests_and_strips_blood_cpu(self):
        out = self.home / "out-reuse"
        out.mkdir()
        args = d.options(["engine", "0.5.0", "--dry-run", "--target", "linux-x64"])
        calls = []

        def fake_run(*cmd, env=None, root=d.ROOT):
            calls.append((cmd, dict(env or {})))

        def fake_read(*cmd, root=d.ROOT, env=None):
            if len(cmd) >= 2 and cmd[1] == "version":
                return json.dumps({"version": "0.5.0"})
            if "--inspect" in cmd:
                return json.dumps({"target": "linux-x64", "abi": "glibc", "maxGlibc": "2.38"})
            raise AssertionError(f"Unexpected read: {cmd}")

        fake_engine = self.home / "engine"
        fake_engine.write_bytes(b"elf")
        fake_home = self.home / "h"
        fake_home.mkdir()
        fake_venom = self.home / "venom"
        fake_venom.write_bytes(b"v")
        fake_store = self.home / "std"
        fake_store.mkdir()

        with patch.object(d, "workspace_version", return_value="0.5.0"), \
             patch.object(d, "_can_reuse_prepared_wasm", return_value=True), \
             patch.object(d, "run", side_effect=fake_run), \
             patch.object(d, "read", side_effect=fake_read), \
             patch.object(d.shutil, "copy2"), \
             patch("release_env.tool_environment", return_value={
                 "HOME": str(fake_home),
                 "VENOM_BIN": str(fake_venom),
                 "BLOOD_STD_STORE": str(fake_store),
                 "PATH": "/usr/bin",
             }), \
             contextlib.redirect_stdout(io.StringIO()):
            d.compile_targets(out, args, "linux-x64", build_env={"HOME": str(fake_home)})

        # build.sh ran with --no-wasm, PE_FORCE_WASM=0, BLOOD_CPU=x86-64-v2, and wasm.sh was NOT called a second time!
        build_calls = [(cmd, env) for cmd, env in calls if "scripts/build.sh" in cmd]
        wasm_calls = [(cmd, env) for cmd, env in calls if "scripts/wasm.sh" in cmd]
        self.assertEqual(len(build_calls), 1)
        self.assertIn("--no-wasm", build_calls[0][0])
        self.assertEqual(build_calls[0][1]["PE_FORCE_WASM"], "0")
        self.assertEqual(build_calls[0][1]["BLOOD_CPU"], "x86-64-v2")
        self.assertEqual(len(wasm_calls), 0)

        # When wasm was NOT pre-prepared in tests(), wasm.sh IS invoked and BLOOD_CPU is stripped!
        calls.clear()
        out2 = self.home / "out-rebuild"
        out2.mkdir()
        with patch.object(d, "workspace_version", return_value="0.5.0"), \
             patch.object(d, "_can_reuse_prepared_wasm", return_value=False), \
             patch.object(d, "run", side_effect=fake_run), \
             patch.object(d, "read", side_effect=fake_read), \
             patch.object(d.shutil, "copy2"), \
             patch("release_env.tool_environment", return_value={
                 "HOME": str(fake_home),
                 "VENOM_BIN": str(fake_venom),
                 "BLOOD_STD_STORE": str(fake_store),
                 "BLOOD_CPU": "x86-64-v2",
                 "PATH": "/usr/bin",
             }), \
             contextlib.redirect_stdout(io.StringIO()):
            d.compile_targets(out2, args, "linux-x64", build_env={"HOME": str(fake_home), "BLOOD_CPU": "x86-64-v2"})

        wasm_calls2 = [(cmd, env) for cmd, env in calls if "scripts/wasm.sh" in cmd]
        self.assertEqual(len(wasm_calls2), 1)
        self.assertNotIn("BLOOD_CPU", wasm_calls2[0][1])

    def test_tests_uses_read_only_store_and_overlaps_privacy_and_unit_tests(self):
        out = self.home / "out-tests"
        out.mkdir()
        fake_home = self.home / "h2"
        fake_home.mkdir()
        fake_venom = self.home / "venom"
        fake_venom.write_bytes(b"v")
        fake_store = self.home / "std"
        fake_store.mkdir()

        calls = []

        def fake_run(*cmd, env=None, root=d.ROOT):
            calls.append((cmd, dict(env or {})))

        with patch.object(d, "run", side_effect=fake_run), \
             patch.object(d, "_prepared_wasm_player_state", return_value={"sha256": "1" * 64, "bytes": 8, "sourceDigest": "2" * 64}), \
             patch("release_env.tool_environment", return_value={
                 "HOME": str(fake_home),
                 "VENOM_BIN": str(fake_venom),
                 "BLOOD_STD_STORE": str(fake_store),
                 "BLOOD_CPU": "x86-64-v2",
                 "PATH": "/usr/bin",
             }), \
             contextlib.redirect_stdout(io.StringIO()):
            d.tests(out, build_env={"HOME": str(fake_home)})

        venom_tests = [(cmd, env) for cmd, env in calls if len(cmd) >= 2 and cmd[1] == "test"]
        self.assertEqual(len(venom_tests), 2)
        for cmd, env in venom_tests:
            self.assertIn("--read-only-store", cmd)
            self.assertNotEqual(env.get("BLOOD_JOBS"), "1")
        prep_calls = [(cmd, env) for cmd, env in calls if "scripts/run-tests.py" in cmd]
        self.assertEqual(len(prep_calls), 1)
        self.assertNotIn("BLOOD_CPU", prep_calls[0][1])
        checked = json.loads((out / "checked.json").read_bytes())
        self.assertEqual(checked["wasmPlayer"]["sha256"], "1" * 64)

    def test_confirm_tag_allows_non_interactive_ci_and_rejects_mismatch(self):
        parsed = d.options(["engine", "0.5.1", "--confirm-tag", "v0.5.1"])
        self.assertEqual(parsed.confirm_tag, "v0.5.1")
        bad = d.options(["engine", "0.5.1", "--confirm-tag", "v0.5.2"])
        with patch.object(d, "resolve_host_target", return_value="macos-arm64"), \
             patch.object(d, "require_default_target_dir"), \
             patch.object(d, "workspace_version", return_value="0.5.1"), \
             patch.object(d, "signing_key", return_value=self.key), \
             patch.object(d, "validate_source", return_value="a" * 40), \
             patch.object(d, "read", return_value=""):
            with self.assertRaisesRegex(ValueError, "--confirm-tag"):
                d.execute_engine(bad)


if __name__ == "__main__":
    unittest.main()
