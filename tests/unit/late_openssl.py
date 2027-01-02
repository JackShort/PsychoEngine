"""A Windows program without libssl-3.dll and libcrypto-3.dll says that it has no encryption, and goes on.

With them beside it, it has all of it, and trusts the authorities that Windows trusts.
"""
import os
from pathlib import Path
import shutil
import ssl
import subprocess
import sys
import tempfile
import unittest

sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import native_libraries

OPENSSL = ROOT / "ffi/net-tls/vendor/windows-x64"
READY = sys.platform == "win32" and (OPENSSL / "include/openssl/ssl.h").is_file()


@unittest.skipUnless(READY, "needs Windows and the OpenSSL of scripts/native_libraries.py")
class LateOpenSSL(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        temp = tempfile.TemporaryDirectory()
        cls.addClassCleanup(temp.cleanup)
        cls.folder = Path(temp.name)
        built = subprocess.run(
            [native_libraries.c_compiler()[0], "-std=c23", "-O2", "-DWIN32_LEAN_AND_MEAN", "-D_CRT_SECURE_NO_WARNINGS",
             f"-I{OPENSSL / 'include'}", ROOT / "tests/unit/late_openssl.c", "-o", "game.exe", OPENSSL / "lib/libssl.lib",
             OPENSSL / "lib/libcrypto.lib", "-lws2_32", "-ldelayimp", "-Wl,/DELAYLOAD:libssl-3.dll",
             "-Wl,/DELAYLOAD:libcrypto-3.dll"],
            cwd=cls.folder, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, errors="replace", timeout=120)
        if built.returncode:
            raise AssertionError(built.stdout)
        web = ssl.Purpose.SERVER_AUTH.oid
        authority = next(der for der, kind, uses in ssl.enum_certificates("ROOT") if kind == "x509_asn" and (uses is True or web in uses))
        (cls.folder / "authority.der").write_bytes(authority)

    def says(self, *libraries):
        """What the program says in a folder with these libraries, where no other OpenSSL can be found."""
        folder = self.folder / "-".join(("with", *libraries))
        folder.mkdir()
        shutil.copy(self.folder / "game.exe", folder)
        for name in libraries:
            shutil.copy(OPENSSL / "lib" / name, folder)
        windows = Path(os.environ["SystemRoot"])
        ran = subprocess.run([folder / "game.exe", self.folder / "authority.der"], cwd=folder, env={**os.environ, "PATH": f"{windows / 'System32'};{windows}"},
                             stdout=subprocess.PIPE, text=True, timeout=30)
        self.assertEqual(ran.returncode, 0)
        return ran.stdout.splitlines()

    def test_without_the_libraries_it_says_so_and_goes_on(self):
        nothing = ["backend 0 dtls 0 version 0 flags 0 udp 1", "random 1", "certificate -10 hash -10",
                   "tls 0 trusts 0 dtls 0 peer 0"]
        self.assertEqual(self.says(), nothing)
        self.assertEqual(self.says("libcrypto-3.dll"), nothing)

    def test_with_the_libraries_it_has_everything(self):
        self.assertEqual(self.says("libcrypto-3.dll", "libssl-3.dll"), [
            "backend 1 dtls 1 version 1 flags 15 udp 1", "random 1", "certificate 0 hash 0", "tls 1 trusts 1 dtls 1 peer 1"])


if __name__ == "__main__":
    unittest.main()
