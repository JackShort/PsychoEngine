#!/usr/bin/env python3
"""The Windows side of the web build: scripts/windows_build.py, its launcher and scripts/wasm_threads.py."""
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import unittest

SCRIPTS = Path(__file__).resolve().parents[2] / "scripts"
sys.path.insert(0, str(SCRIPTS))
if os.name == "nt":
    import windows_build


@unittest.skipUnless(os.name == "nt", "Unix has flock, exec and process groups")
class WindowsBuild(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory(prefix="windows build ")
        self.addCleanup(folder.cleanup)
        self.base = Path(folder.name)

    def python(self, code, *args, **options):
        """Run `code` in a process of its own, which can end or join a job without this one."""
        return subprocess.run([sys.executable, "-B", "-c", code, *map(str, args)], text=True, timeout=60,
                              capture_output=True, env={**os.environ, "PYTHONPATH": str(SCRIPTS)}, **options)

    def files(self):
        """Three new files with their old ones installed."""
        out, new = self.base / "out", self.base / "new"
        out.mkdir()
        new.mkdir()
        for name in ("a", "b", "c"):
            (out / name).write_text("old " + name)
            (new / name).write_text("new " + name)
        return out, [new / name for name in ("a", "b", "c")]

    def test_a_file_in_use_keeps_every_old_file(self):
        out, files = self.files()
        with (out / "b").open("rb"), self.assertRaises(PermissionError):
            windows_build.publish(files, out, patience=.2)
        self.assertEqual({p.name: p.read_text() for p in out.iterdir()}, {n: "old " + n for n in "abc"})

    def test_a_first_publish_that_fails_leaves_nothing(self):
        out, files = self.files()
        (out / "a").unlink()
        with (out / "b").open("rb"), self.assertRaises(PermissionError):
            windows_build.publish(files, out, patience=.2)
        self.assertEqual({p.name: p.read_text() for p in out.iterdir()}, {n: "old " + n for n in "bc"})

    def test_publish_waits_for_a_reader(self):
        out, files = self.files()
        reader = (out / "b").open("rb")
        timer = threading.Timer(.5, reader.close)
        timer.start()
        self.addCleanup(timer.join)
        windows_build.publish(files, out)
        self.assertEqual({p.name: p.read_text() for p in out.iterdir()}, {n: "new " + n for n in "abc"})

    def test_a_folder_with_long_paths_and_kept_files_is_deleted(self):
        with windows_build.temporary_directory(dir=self.base) as folder:
            deep = Path("\\\\?\\" + folder, "a" * 100, "b" * 100)
            deep.mkdir(parents=True)
            kept = deep / ("c" * 100)
            kept.write_text("cache")
            kept.chmod(0o444)
        self.assertEqual(list(self.base.iterdir()), [])

    def test_a_program_takes_over_with_input_open_file_and_exit_code(self):
        program = "import os, sys; print(sys.argv[1:-1], sys.stdin.read(), os.read(int(sys.argv[-1]), 99)); sys.exit(37)"
        script = self.base / "a program.py"
        script.write_text(program)
        held = self.base / "held"
        held.write_text("held bytes")
        done = self.python("""
import sys, windows_build
windows_build.become(sys.executable, sys.argv[1], 'a "b" c', "", windows_build.private_copy(sys.argv[2]))
""", script, held, input="the input")
        self.assertEqual((done.returncode, done.stdout, done.stderr),
                         (37, """['a "b" c', ''] the input b'held bytes'\n""", ""))

    def test_an_interrupted_run_ends_what_its_program_started(self):
        # The program starts another one, which would write a file after a second.
        marker = self.base / "marker"
        started = self.base / "started"
        done = self.python("""
import subprocess, sys, threading, _thread, time, windows_build
from pathlib import Path
marker, started = sys.argv[1:]
inner = f"import time; open({started!r}, 'w').close(); time.sleep(1); open({marker!r}, 'w').close()"
outer = f"import subprocess, sys; subprocess.run([sys.executable, '-c', {inner!r}])"
def interrupt():
    while not Path(started).exists():
        time.sleep(.01)
    _thread.interrupt_main()
threading.Thread(target=interrupt).start()
try:
    windows_build.run([sys.executable, "-c", outer], ".")
except KeyboardInterrupt:
    print("left", len(windows_build.members()))
""", marker, started)
        self.assertEqual((done.stdout, done.stderr), ("left 1\n", ""))
        time.sleep(1.2)
        self.assertFalse(marker.exists())

    def test_the_launcher_hands_over_everything(self):
        clang = shutil.which("clang")
        if not clang:
            self.skipTest("needs clang")
        (self.base / "tool.py").write_text("import sys; print(sys.argv[1:], sys.stdin.read()); sys.exit(37)")
        tool = windows_build.adapter(self.base, "tool", clang)
        words = ["a b", '"q"', "c\\", "", "\u00e9\u20ac", "%PATH%"]
        done = subprocess.run([str(tool), *words], input="the input", text=True, capture_output=True,
                              encoding="utf-8", env={**os.environ, "PYTHONUTF8": "1"})
        self.assertEqual((done.returncode, done.stdout, done.stderr), (37, f"{words} the input\n", ""))

    def test_launcher_is_reproducible_between_checkouts(self):
        clang = shutil.which("clang")
        if not clang:
            self.skipTest("needs clang")
        other = self.base / "next"
        other.mkdir()
        launcher = windows_build.adapter(self.base, "clang", clang).read_bytes()
        pe = int.from_bytes(launcher[60:64], "little")
        self.assertEqual(launcher[pe:pe + 4], b"PE\0\0")
        self.assertEqual(launcher[pe + 8:pe + 12], bytes(4))
        self.assertEqual(launcher, windows_build.adapter(other, "clang", clang).read_bytes())

    def test_atomic_cache_distinguishes_underlying_compilers(self):
        from unittest.mock import patch
        import wasm_stage

        compiler = self.base / "tool.exe"
        def key(contents):
            compiler.write_bytes(contents)
            with patch.dict(os.environ, BLOOD_CC=str(compiler), BLOOD_WASM_LD="wasm-ld"), \
                    patch.object(windows_build, "adapter", lambda stage, name, cc: stage / (name + ".exe")):
                wasm_stage.configure_threads(SCRIPTS.parent, self.base, self.base / "cache")
                return os.environ["BLOOD_CACHE_DIR"]

        first = key(b"compiler A")
        self.assertEqual(first, key(b"compiler A"))
        self.assertNotEqual(first, key(b"compiler B"))


class ThreadedCompiler(unittest.TestCase):
    def test_linked_game_keeps_only_reusable_llvm_objects_outside_checkout(self):
        from unittest.mock import patch
        import wasm_threads

        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            cache = root / "atomic"
            backend = "1234567890abcdef"
            original = "--thinlto-cache-dir=" + str(root / "workspace" / "thinlto" / backend)
            policy = "--thinlto-cache-policy=cache_size_bytes=200M"
            env = dict(PE_THREAD_LD="wasm-ld", BLOOD_CACHE_DIR=str(cache))
            def options(game, flag):
                with patch.dict(os.environ, **env, PE_LINK_GAME=game), patch.object(wasm_threads, "become") as run:
                    wasm_threads.link(["--no-entry", flag, policy, "--thinlto-jobs=2"])
                    return run.call_args.args[1][:4]
            self.assertEqual(options("", original)[1], original)
            unknown = "--thinlto-cache-dir=private"
            self.assertEqual(options("game", unknown)[1], unknown)
            self.assertFalse(cache.exists())
            expected = cache / "linked-thinlto" / backend
            self.assertEqual(options("game", original),
                             ["--no-entry", "--thinlto-cache-dir=" + str(expected), policy, "--thinlto-jobs=2"])
            self.assertTrue(expected.is_dir())

    @unittest.skipUnless(os.name == "nt", "Windows extended-length file names")
    def test_deep_compiler_shard_and_rewritten_sibling(self):
        from unittest.mock import patch
        import wasm_threads

        with windows_build.temporary_directory() as folder:
            parent = Path(folder) / ("a" * 110) / ("b" * 110)
            source = parent / ("c" * 64 + ".ll")
            extended = Path("\\\\?\\" + str(source))
            extended.parent.mkdir(parents=True)
            original = 'attributes #0 = { "target-features"="+simd128" }\n'
            extended.write_text(original, encoding="utf-8")

            def compile(command):
                rewritten = Path(command[-1])
                self.assertEqual(rewritten.parent, extended.parent)
                self.assertIn("+atomics,+simd128", rewritten.read_text(encoding="utf-8"))
                return 37

            with patch.dict(os.environ, PE_THREAD_CC="clang"), patch.object(subprocess, "call", compile):
                self.assertEqual(wasm_threads.compile_clang(["-c", "--", str(source)]), 37)
            self.assertEqual(list(extended.parent.iterdir()), [extended])
            self.assertEqual(extended.read_text(encoding="utf-8"), original)

    def test_clang_reads_the_changed_module_and_its_exit_code_comes_back(self):
        with tempfile.TemporaryDirectory() as folder:
            base = Path(folder)
            source = base / "module.ll"
            source.write_text('attributes #0 = { "target-features"="+simd128" } ; \u00e9\n', encoding="utf-8")
            (base / "clang.py").write_text(
                "import sys; sys.stdout.buffer.write(open(sys.argv[-1], 'rb').read()); sys.exit(37)")
            # The real compiler is one program. Two words here need a program that runs the script.
            code = """
import subprocess, sys, wasm_threads
real, script = subprocess.call, sys.argv[1]
subprocess.call = lambda command: real([sys.executable, script, *command[1:]])
sys.exit(wasm_threads.compile_clang(["-c", "--", sys.argv[2]]))
"""
            done = subprocess.run([sys.executable, "-B", "-c", code, str(base / "clang.py"), str(source)],
                                  capture_output=True, timeout=60,
                                  env={**os.environ, "PYTHONPATH": str(SCRIPTS), "PE_THREAD_CC": "clang"})
            self.assertEqual((done.returncode, done.stdout.decode(), done.stderr.decode()),
                             (37, 'attributes #0 = { "target-features"="+atomics,+simd128" } ; \u00e9\n', ""))
            self.assertEqual(sorted(p.name for p in base.iterdir()), ["clang.py", "module.ll"])


if __name__ == "__main__":
    unittest.main()
