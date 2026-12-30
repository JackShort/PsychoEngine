"""Construct a predecessor Pure-Venom CLI in an isolated source tree for offline upgrade tests."""
from pathlib import Path
import argparse
import json
import os
import re
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
sys.path.insert(0, str(ROOT / "scripts/release"))
import player_sources
import release_env
from product import require

VERSION_FILE = Path("packages/engine/src/lib.blood")
ENGINE_VERSION_RE = re.compile(r'^(pub\s+const\s+ENGINE_VERSION\s*:\s*str\s*=\s*")([^"]+)(")', re.M)


def stamp_engine_version_text(lib_blood_text, version):
    updated, count = ENGINE_VERSION_RE.subn(rf'\g<1>{version}\g<3>', lib_blood_text, count=2)
    require(count == 1, f"Expected exactly one ENGINE_VERSION constant in {VERSION_FILE}")
    return updated


def prepare(folder, version="0.1.0-rc.1", root=ROOT):
    root = Path(root).resolve()
    folder = Path(folder)
    require(not folder.exists(), "Use a new folder")
    folder.mkdir(parents=True)
    # Stage the Pure-Venom workspace cleanly from workspace.blood members.
    for rel in (
        "workspace.blood",
        "LICENSE",
        "pe",
        "pkg",
        "packages",
        "ffi",
        "plugins",
        "targets",
        "web",
        "tools/live",
        "tools/transfer",
        "tools/preview.mjs",
        "assets/fonts",
        "scripts",
        "licenses",
        "kits",
        "examples/programs",
        "package.json",
    ):
        src, dest = root / rel, folder / rel
        if not src.exists():
            continue
        dest.parent.mkdir(parents=True, exist_ok=True)
        if src.is_dir():
            shutil.copytree(
                src,
                dest,
                ignore=shutil.ignore_patterns(".engine", "__pycache__", "node_modules", "target", "*.pyc"),
            )
        else:
            shutil.copy2(src, dest)
    for rel in ("docs", "tests/runtime"):
        src_dir = root / rel
        if not src_dir.is_dir():
            continue
        (folder / rel).mkdir(parents=True, exist_ok=True)
        for f in src_dir.iterdir():
            if f.is_file() and f.suffix in {".md", ".mjs"}:
                shutil.copy2(f, folder / rel / f.name)
    skills_src = root / ".agents/skills/psychoengine"
    if skills_src.is_dir():
        shutil.copytree(skills_src, folder / ".agents/skills/psychoengine")

    manifest = folder / VERSION_FILE
    require(manifest.is_file(), f"Missing {VERSION_FILE} in staged Pure-Venom workspace")
    manifest.write_text(
        stamp_engine_version_text(manifest.read_text(encoding="utf-8"), version),
        encoding="utf-8",
    )
    return folder


def run(out, version="0.1.0-rc.1", db_dir=None):
    out = Path(out).absolute()
    prepare(out, version=version)
    env = release_env.tool_environment(os.environ)
    venom = env["VENOM_BIN"]
    require(Path(venom).is_file(), f"Venom compiler not found at VENOM_BIN={venom}")
    require(Path(env["BLOOD_STD_STORE"]).is_dir(),
            f"Venom std-store not found at BLOOD_STD_STORE={env['BLOOD_STD_STORE']}")
    db = Path(db_dir).absolute() if db_dir else (out / "target/venom-db")
    db.mkdir(parents=True, exist_ok=True)
    out_bin = out / "target/release" / ("engine.exe" if os.name == "nt" else "engine")
    out_bin.parent.mkdir(parents=True, exist_ok=True)
    sources = player_sources.digests(out)
    subprocess.run(
        [venom, "build", "pe.main", "--release", "--fp-strict", "--db", str(db), "-o", str(out_bin)],
        check=True,
        env=env,
        cwd=out,
    )
    player_sources.mark(out_bin, sources, out)
    subprocess.run(
        [sys.executable, "-B", str(out / "scripts/release_env.py"), "host", str(out_bin)],
        check=True,
        env=env,
        cwd=out,
    )
    info = json.loads(
        subprocess.check_output(
            [str(out_bin), "version"],
            cwd=out,
            env=dict(env, ENGINE_HOME=str(out)),
            text=True,
        )
    )
    require(info.get("version") == version, f"Expected trial binary version {version}, got {info.get('version')}")
    return out_bin


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("folder", type=Path)
    cli.add_argument("--version", default="0.1.0-rc.1", help="Predecessor SemVer version to compile")
    cli.add_argument("--db", type=Path, help="Optional isolated Venom incremental DB directory")
    parsed = cli.parse_args()
    run(parsed.folder, version=parsed.version, db_dir=parsed.db)
