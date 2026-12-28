"""Exercise macOS relocation policy even on hosts without Homebrew."""
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import macos_runtime as runtime


class MacLibraryTests(unittest.TestCase):
    def test_app_libraries(self):
        with tempfile.TemporaryDirectory() as temp:
            base = Path(temp)
            with patch.object(runtime, "prefix", side_effect=lambda package: base / package):
                for major in ("3", "4"):
                    for lib in ("libssl", "libcrypto"):
                        leaf = f"{lib}.{major}.dylib"
                        p = base / ("openssl@" + major) / "lib" / leaf
                        p.parent.mkdir(parents=True, exist_ok=True)
                        p.touch()
                        for name in (str(p), "@rpath/" + leaf):
                            self.assertEqual(runtime._dependency(name, runtime.APP_LIBS), p)
                        with self.assertRaises(ValueError):
                            runtime._dependency(str(base / leaf), runtime.APP_LIBS)
                for lib in ("dec", "enc", "common"):
                    p = base / "brotli" / "lib" / f"libbrotli{lib}.1.dylib"
                    p.parent.mkdir(parents=True, exist_ok=True)
                    p.touch()
                    self.assertEqual(runtime._dependency(str(p), runtime.APP_LIBS), p)
                for leaf in ("libcrypto.9.dylib", "libssl.dylib", "libbrotli.1.dylib"):
                    with self.assertRaisesRegex(ValueError, "Unreviewed"):
                        runtime._dependency("@rpath/" + leaf, runtime.APP_LIBS)
                other = base / "elsewhere"
                other.touch()
                (base / "openssl@3/lib/libssl.3.1.dylib").symlink_to(other)
                with self.assertRaisesRegex(ValueError, "Expected"):
                    runtime._dependency("@rpath/libssl.3.1.dylib", runtime.APP_LIBS)


if __name__ == "__main__":
    unittest.main()
