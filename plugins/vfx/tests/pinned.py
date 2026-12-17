"""Locate the reviewed native CLI on the named SDK, including archived kits."""
from pathlib import Path

def cli(root: Path) -> Path:
    for entry in ("bin/pe", "bin/pe.exe", "bin/outer-engine"):
        path = root / entry
        if path.is_file() and not path.is_symlink():
            return path
    raise FileNotFoundError("The SDK has no native CLI")
