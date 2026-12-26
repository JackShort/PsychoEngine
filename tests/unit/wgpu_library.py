"""scripts/wgpu.sh with a small library in place of wgpu: no path of this computer gets into it."""
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import release_env

SH, CARGO = shutil.which("sh"), shutil.which("cargo")
# As wgpu is: a crate below the home folder, with a function that says where it broke.
CRATE = """#[cfg(not(all(first, second = "two words")))]
compile_error!("the flags of the caller are missing");
#[inline(never)]
pub fn place() -> &'static str { file!() }
"""
NAME = "Jörg Doe".encode()
LIBRARY = "#[unsafe(no_mangle)] pub extern \"C\" fn place() -> *const u8 { distant::place().as_ptr() }\n"


@unittest.skipUnless(SH and CARGO, "needs sh and cargo")
class Library(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        # Not resolved: on macOS the path of a temporary folder leads through a link.
        self.home = Path(temp.name) / os.fsdecode(NAME)
        self.root = self.home / "my games" / "engine"
        self.crate = self.home / "crates" / "distant"
        library = self.root / "ffi/wgpu/native"
        for folder, name, more, code in (
            (self.crate, "distant", "", CRATE),
            (library, "pe_wgpu", f"[workspace]\n[lib]\ncrate-type=['staticlib']\n[dependencies]\ndistant={{path='{self.crate.as_posix()}'}}\n", LIBRARY),
        ):
            (folder / "src").mkdir(parents=True)
            (folder / "src/lib.rs").write_text(code)
            (folder / "Cargo.toml").write_text(f"[package]\nname='{name}'\nversion='0.0.0'\nedition='2024'\n{more}", encoding="utf-8")
        (self.root / "scripts").mkdir()
        shutil.copy(ROOT / "scripts/wgpu.sh", self.root / "scripts")
        real = Path.home()
        # The build turns to the made-up home, cargo stays where it is installed.
        self.env = {k: v for k, v in os.environ.items() if k not in ("RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "CARGO_TARGET_DIR", "CARGO_BUILD_TARGET")}
        self.env |= dict(HOME=str(self.home), CARGO_NET_OFFLINE="true",
                         CARGO_HOME=os.environ.get("CARGO_HOME", str(real / ".cargo")), RUSTUP_HOME=os.environ.get("RUSTUP_HOME", str(real / ".rustup")))
        if os.name == "nt":
            self.env["USERPROFILE"] = str(self.home)
        subprocess.run([CARGO, "generate-lockfile", "--manifest-path", str(library / "Cargo.toml")], env=self.env, check=True, capture_output=True)

    def build(self, **env):
        done = subprocess.run([SH, "scripts/wgpu.sh"], cwd=self.root, env=self.env | env, capture_output=True, encoding="utf-8", errors="replace", stdin=subprocess.DEVNULL)
        made = [p for name in ("libpe_wgpu.a", "pe_wgpu.lib") if (p := self.root / "ffi/wgpu/lib" / name).exists()]
        return done.returncode, done.stderr, made[0].read_bytes() if made else None

    def test_the_library_says_user_and_not_who(self):
        both = "\x1f".join(("--cfg=first", '--cfg=second="two words"'))
        code, said, made = self.build(CARGO_ENCODED_RUSTFLAGS=both)
        self.assertEqual(code, 0, said)
        self.assertNotIn(NAME, made)
        self.assertRegex(made, rb"/user[/\\]crates[/\\]distant[/\\]src[/\\]lib\.rs")

    def test_flags_that_somebody_has_set_still_count(self):
        self.assertIn("the flags of the caller are missing", self.build()[1])
        (self.crate / "src/lib.rs").write_text(CRATE.replace('all(first, second = "two words")', "all(first, second)"))
        code, said, made = self.build(RUSTFLAGS=" --cfg first  --cfg second ")
        self.assertEqual(code, 0, said)
        self.assertNotIn(NAME, made)

    def test_a_library_with_the_home_folder_is_refused(self):
        for home in {str(self.home), self.home.as_posix()}:
            (self.crate / "src/lib.rs").write_text(f"pub fn place() -> &'static str {{ r\"{home}/crates\" }}\n", encoding="utf-8")
            code, said, made = self.build()
            self.assertEqual((code, made), (1, None), said)
            self.assertIn("holds a path of this computer", said)


class Player(unittest.TestCase):
    def test_a_player_with_the_home_folder_is_refused_with_either_slash(self):
        with tempfile.TemporaryDirectory() as folder:
            file = Path(folder) / "player"
            file.write_bytes(b"/user/crates")
            release_env.verify(file)
            home = str(Path(os.environ.get("HOME") or Path.home()).absolute())
            for text in {home + os.sep, Path(home).as_posix() + "/"}:
                file.write_bytes(b"\0" + os.fsencode(text) + b"crates\0")
                with self.assertRaisesRegex(ValueError, "absolute local path"):
                    release_env.verify(file)


if __name__ == "__main__":
    unittest.main()
