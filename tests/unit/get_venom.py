"""What scripts/get-venom.sh and scripts/with-env say of a Venom that is installed already. Nothing is
fetched or built."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

SCRIPTS = Path(__file__).resolve().parents[2] / "scripts"
PIN = "# a comment\nname=venom-test\nlibrary=11aa22bb33cc\ncompiler=44dd55ee66ff\n"


@unittest.skipIf(os.name == "nt", "needs a POSIX shell")
class InstalledVenom(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.home = Path(tmp.name)
        (self.home / "scripts").mkdir()
        for name in ("get-venom.sh", "with-env"):
            shutil.copy(SCRIPTS / name, self.home / "scripts")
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

    def start(self, **chosen):
        """Starts a command through with-env that names the compiler it got."""
        env = {k: v for k, v in os.environ.items() if k not in ("VENOM_BIN", "BLOOD_STD_STORE")}
        env.update(HOME=str(self.home), **chosen)
        command = ["sh", self.home / "scripts/with-env", "sh", "-c", 'echo "$VENOM_BIN"']
        return subprocess.run(command, env=env, text=True, capture_output=True, timeout=60)

    def test_a_command_starts_in_silence_with_the_pinned_compiler(self):
        pin = self.home / "scripts/venom.pin"
        for text in (PIN, PIN.rstrip("\n"), PIN.replace("\n", "\r\n")):
            with self.subTest(text):
                pin.write_bytes(text.encode())
                (self.folder / "compiler").write_text("44dd55ee66ff\n")
                ran = self.start()
                self.assertEqual((ran.returncode, ran.stdout, ran.stderr), (0, f"{self.folder}/venom\n", ""))

    def test_a_command_names_another_compiler_and_still_starts(self):
        for held, said in (("0123456789ab\n", "its compiler is 0123456789ab"), (None, "its compiler is not named")):
            with self.subTest(said):
                if held:
                    (self.folder / "compiler").write_text(held)
                else:
                    (self.folder / "compiler").unlink()
                ran = self.start()
                self.assertEqual((ran.returncode, ran.stdout), (0, f"{self.folder}/venom\n"))
                for words in (str(self.folder), said, "wants 44dd55ee66ff", "Rename or delete that folder"):
                    self.assertIn(words, ran.stderr)

    def test_a_compiler_that_the_caller_chose_is_not_compared(self):
        (self.folder / "compiler").write_text("0123456789ab\n")
        ran = self.start(VENOM_BIN="/elsewhere/venom")
        self.assertEqual((ran.returncode, ran.stdout, ran.stderr), (0, "/elsewhere/venom\n", ""))

    def test_a_command_says_when_no_compiler_is_there(self):
        shutil.rmtree(self.folder)
        ran = self.start()
        self.assertEqual(ran.returncode, 0)
        self.assertIn("venom-test is not installed", ran.stderr)
        self.assertNotIn("another Venom", ran.stderr)


if __name__ == "__main__":
    unittest.main()
