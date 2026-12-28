#!/usr/bin/env python3
"""scripts/with-env finds the shared tools from the main checkout and from a linked worktree."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]


@unittest.skipUnless(os.name == "nt", "LLVM lies beside the checkout on Windows only")
class ToolsBesideTheCheckout(unittest.TestCase):
    def setUp(self):
        self.folder = Path(tempfile.mkdtemp(prefix="with-env-"))
        self.addCleanup(shutil.rmtree, self.folder, ignore_errors=True)
        tools = self.folder / "PsychoEngine-tools" / "llvm-0" / "bin"
        tools.mkdir(parents=True)
        for name in ("clang.exe", "wasm-ld.exe"):
            (tools / name).write_bytes(b"")
            (tools / name).chmod(0o755)
        self.main = self.folder / "engine"
        (self.main / "scripts").mkdir(parents=True)
        for name in ("with-env", "venom.pin"):
            shutil.copy(ROOT / "scripts" / name, self.main / "scripts" / name)
        self.git("init", "-q")
        self.git("add", ".")
        self.git("-c", "user.name=test", "-c", "user.email=test@example.invalid", "commit", "-qm", "start")

    def git(self, *words):
        subprocess.run(["git", "-C", str(self.main), *words], check=True, capture_output=True)

    def path_in(self, home):
        """The PATH that a program gets, on a computer without any other LLVM."""
        env = {k: v for k, v in os.environ.items() if not k.startswith(("BLOOD_", "VENOM_"))}
        env["USERPROFILE"] = env["HOME"] = str(self.folder / "nobody")
        env["PATH"] = os.pathsep.join(
            part for part in env["PATH"].split(os.pathsep)
            if not any((Path(part) / name).is_file() for name in ("clang.exe", "wasm-ld.exe"))
        )
        shell = shutil.which("sh")
        out = subprocess.run([shell, str(home / "scripts" / "with-env"), "sh", "-c", 'printf %s "$PATH"'],
                             env=env, capture_output=True, text=True, timeout=60)
        self.assertEqual(out.returncode, 0, out.stderr)
        return out.stdout

    def test_main_checkout(self):
        self.assertIn("PsychoEngine-tools/llvm-0/bin", self.path_in(self.main))

    def test_linked_worktree_elsewhere(self):
        linked = self.main / ".worktrees" / "deep" / "one"
        self.git("worktree", "add", "-q", "--detach", str(linked))
        self.assertIn("PsychoEngine-tools/llvm-0/bin", self.path_in(linked))


if __name__ == "__main__":
    unittest.main()
