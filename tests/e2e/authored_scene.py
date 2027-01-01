"""A game made from tests/fixtures for one test, and gone after it."""
from contextlib import contextmanager
from pathlib import Path
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[2]


@contextmanager
def authored(name):
    """The folder in which scripts/author.py made `tests/fixtures/<name>.venom`, with its author.json."""
    scenes = ROOT / "target/scenes"
    scenes.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=scenes, prefix=name + "-") as made:
        folder = Path(made) / name
        run = subprocess.run([sys.executable, "-B", "scripts/author.py", f"tests/fixtures/{name}.venom", "--out", str(folder)],
                             cwd=ROOT, capture_output=True, text=True, timeout=600)
        if run.returncode:
            raise RuntimeError(f"{name} was not made: {(run.stdout + run.stderr)[-3000:]}")
        yield folder
