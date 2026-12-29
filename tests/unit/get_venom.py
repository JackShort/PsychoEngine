"""What scripts/get-venom.sh says of a Venom that is installed already. Nothing is fetched or built."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parents[2] / "scripts/get-venom.sh"
PIN = "# a comment\nname=venom-test\nlibrary=11aa22bb33cc\ncompiler=44dd55ee66ff\n"


@unittest.skipIf(os.name == "nt", "needs a POSIX shell")
class GetVenom(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.home = Path(tmp.name)
        (self.home / "scripts").mkdir()
        shutil.copy(SCRIPT, self.home / "scripts")
        (self.home / "scripts/venom.pin").write_text(PIN)
        self.folder = self.home / ".blood/toolchains/venom-test"
        (self.folder / "std-store").mkdir(parents=True)
        (self.folder / "venom").write_text("#!/bin/sh\n")
        (self.folder / "venom").chmod(0o755)

    def run_script(self):
        # Sources that do not exist, so that a run that wants to build stops there.
        env = dict(os.environ, HOME=str(self.home), VENOM_SRC=str(self.home / "none"))
        return subprocess.run(["sh", self.home / "scripts/get-venom.sh"], env=env, text=True, capture_output=True, timeout=60)

    def test_the_pinned_compiler_is_there(self):
        (self.folder / "compiler").write_text("44dd55ee66ff\n")
        ran = self.run_script()
        self.assertEqual((ran.returncode, ran.stderr), (0, ""))
        self.assertIn("is there already", ran.stdout)

    def test_the_same_name_with_another_compiler_is_refused(self):
        for held, said in (("0123456789ab\n", "its compiler is 0123456789ab"), (None, "its compiler is not named")):
            with self.subTest(said):
                if held:
                    (self.folder / "compiler").write_text(held)
                else:
                    (self.folder / "compiler").unlink()
                ran = self.run_script()
                self.assertEqual((ran.returncode, ran.stdout), (1, ""))
                for words in (str(self.folder), said, "wants 44dd55ee66ff", "Rename or delete that folder"):
                    self.assertIn(words, ran.stderr)
                self.assertTrue((self.folder / "std-store").is_dir())


if __name__ == "__main__":
    unittest.main()
