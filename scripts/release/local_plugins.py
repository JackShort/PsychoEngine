"""Rebuild and re-stage stale local checkout plugins into target/plugins."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess as sp
import sys
import tempfile
import zipfile

ROOT = Path(__file__).resolve().parents[2]
PLUGIN_ID = re.compile(r"^[a-z][a-z0-9_-]{0,62}$")
SOURCE_EXTS = {".rs", ".c", ".h", ".wgsl", ".wat", ".py", ".psy"}
SKIP_DIRS = {"target", "__pycache__", ".git"}


def list_plugins(root=ROOT):
    plugins_dir = root / "plugins"
    if not plugins_dir.is_dir():
        return []
    found = []
    for entry in sorted(plugins_dir.iterdir()):
        if entry.is_symlink() or not entry.is_dir():
            continue
        manifest = entry / "plugin.json"
        if manifest.is_file() and not manifest.is_symlink():
            found.append(entry.name)
    return found


def compiled_artifacts(plugin_dir):
    artifacts = []
    for sub in ("lib", "bin"):
        folder = plugin_dir / sub
        if not folder.is_dir():
            continue
        for item in sorted(folder.rglob("*.wasm")):
            if item.is_file() and not item.is_symlink():
                artifacts.append(item)
    return artifacts


def newest_mtime(plugin_dir, *, include_manifest=True):
    best = None
    for path in plugin_dir.rglob("*"):
        if any(part in SKIP_DIRS for part in path.relative_to(plugin_dir).parts):
            continue
        if path.is_dir() or path.is_symlink():
            continue
        rel = path.relative_to(plugin_dir)
        parts = rel.parts
        if parts[0] == "bin":
            continue
        if parts[0] == "lib" and path.suffix in {".wasm", ".wgsl"}:
            continue
        name = path.name
        if name == "plugin.json":
            if not include_manifest:
                continue
        elif not (
            name in {"Cargo.toml", "README.md", "LICENSE", "THIRD-PARTY-NOTICES.txt"}
            or path.suffix in SOURCE_EXTS
            or (parts[0] in {"tests", "cook"} and path.suffix == ".json")
        ):
            continue
        mtime = path.stat().st_mtime
        if best is None or mtime > best:
            best = mtime
    return best


def needs_wasm_rebuild(plugin_dir):
    manifest = json.loads((plugin_dir / "plugin.json").read_text(encoding="utf-8"))
    entry = manifest.get("wasm", {}).get("entry")
    if entry and entry.endswith(".wasm") and not (plugin_dir / entry).is_file():
        return True
    artifacts = compiled_artifacts(plugin_dir)
    if not artifacts:
        return False
    oldest_artifact = min(p.stat().st_mtime for p in artifacts)
    newest_src = newest_mtime(plugin_dir, include_manifest=False)
    return newest_src is not None and newest_src > oldest_artifact


def find_stale_plugins(root=ROOT):
    staged_index = root / "target/plugins/index.json"
    root_index = root / "index.json"
    index_candidates = [p.stat().st_mtime for p in (staged_index, root_index) if p.is_file()]
    index_mtime = max(index_candidates) if index_candidates else None
    stale = []
    for pid in list_plugins(root):
        folder = root / "plugins" / pid
        if needs_wasm_rebuild(folder):
            stale.append(pid)
            continue
        src_mtime = newest_mtime(folder, include_manifest=True)
        if src_mtime is not None and (index_mtime is None or src_mtime > index_mtime):
            stale.append(pid)
    return stale


def inspect_plugin(engine, state, plugin_dir):
    env = {k: v for k, v in os.environ.items() if k != "ENGINE_SOCKET"}
    env.update(ENGINE_HOME=str(ROOT), ENGINE_STATE=str(state))
    proc = sp.run(
        [str(engine), "plugin", "inspect", "--path", str(plugin_dir)],
        cwd=ROOT,
        env=env,
        text=True,
        capture_output=True,
        timeout=120,
    )
    if proc.returncode != 0:
        raise RuntimeError(f"plugin inspect failed for {plugin_dir.name}: {proc.stdout or proc.stderr}")
    return json.loads(proc.stdout)


def pack_deterministic_zip(plugin_dir, manifest, dest):
    files = sorted(["plugin.json", *manifest["files"]])
    dest.parent.mkdir(parents=True, exist_ok=True)
    tmp = dest.with_suffix(".zip.tmp")
    with zipfile.ZipFile(tmp, "w", compression=zipfile.ZIP_STORED) as archive:
        for rel in files:
            info = zipfile.ZipInfo(rel, date_time=(1980, 1, 1, 0, 0, 0))
            info.compress_type = zipfile.ZIP_STORED
            info.external_attr = 0o644 << 16
            archive.writestr(info, (plugin_dir / rel).read_bytes())
    os.replace(tmp, dest)


def stage_plugins(root=ROOT, engine=None, output=None, only_id=None, dry_run=False):
    available = list_plugins(root)
    if only_id is not None:
        if not PLUGIN_ID.fullmatch(only_id) or only_id not in available:
            raise ValueError(f"Unknown plugin ID {only_id!r}. Available: {', '.join(available)}")
        targets = [only_id]
    else:
        targets = find_stale_plugins(root)

    engine_path = Path(engine) if engine else root / "target/release/engine"
    if not engine_path.is_file():
        raise ValueError(f"Missing engine binary at {engine_path}. Run ./scripts/build.sh first.")

    out_dir = Path(output) if output else root / "target/plugins"
    rebuilt = []
    for pid in targets:
        folder = root / "plugins" / pid
        if not needs_wasm_rebuild(folder):
            continue
        if (folder / "build.py").is_file():
            rebuilt.append(pid)
            if not dry_run:
                sp.run([sys.executable, "-B", str(folder / "build.py")], cwd=folder, check=True)
        elif pid == "capacitor" and (folder / "src/capacitor.c").is_file():
            rebuilt.append(pid)
            if not dry_run:
                sp.run(
                    [sys.executable, "-B", str(root / "tools/compile_guest.py"),
                     "--engine", str(engine_path), "--write"],
                    cwd=root,
                    check=True,
                )

    stage_ids = available if not only_id else sorted(set(available))
    if dry_run:
        return {
            "dryRun": True,
            "stale": targets,
            "wouldRebuild": rebuilt,
            "wouldStage": stage_ids if targets or not (out_dir / "index.json").is_file() else [],
            "output": str(out_dir),
        }

    if not targets and (out_dir / "index.json").is_file():
        raw = (out_dir / "index.json").read_bytes()
        return {
            "stale": [],
            "rebuilt": [],
            "staged": [],
            "output": str(out_dir),
            "indexSha256": hashlib.sha256(raw).hexdigest(),
        }

    archives_dir = out_dir / "archives"
    archives_dir.mkdir(parents=True, exist_ok=True)
    releases = []
    with tempfile.TemporaryDirectory(prefix="pe-local-stage-") as tmp:
        state = Path(tmp) / "state"
        for pid in stage_ids:
            folder = root / "plugins" / pid
            record = inspect_plugin(engine_path, state, folder)
            release = record["release"]
            manifest = json.loads((folder / "plugin.json").read_text(encoding="utf-8"))
            archive_path = out_dir / release["archive"]
            pack_deterministic_zip(folder, manifest, archive_path)
            digest = hashlib.sha256(archive_path.read_bytes()).hexdigest()
            if digest != release["sha256"] or archive_path.stat().st_size != release["bytes"]:
                raise RuntimeError(f"Staged archive digest mismatch for {pid}@{release['version']}")
            releases.append(release)

    releases.sort(key=lambda r: (r["id"], r["version"]))
    index_bytes = (json.dumps({"schema": 1, "packages": releases}, indent=2, sort_keys=True, ensure_ascii=False) + "\n").encode("utf-8")
    index_tmp = out_dir / "index.json.tmp"
    index_tmp.write_bytes(index_bytes)
    os.replace(index_tmp, out_dir / "index.json")
    return {
        "stale": targets,
        "rebuilt": rebuilt,
        "staged": [r["id"] for r in releases],
        "output": str(out_dir),
        "indexSha256": hashlib.sha256(index_bytes).hexdigest(),
    }


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--id", help="Rebuild and re-stage a specific plugin ID")
    parser.add_argument("--engine", type=Path, help="Engine binary path (default: target/release/engine)")
    parser.add_argument("--output", type=Path, help="Local staging directory (default: target/plugins)")
    parser.add_argument("--dry-run", action="store_true", help="Report stale plugins without building or staging")
    args = parser.parse_args(argv)
    result = stage_plugins(engine=args.engine, output=args.output, only_id=args.id, dry_run=args.dry_run)
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    try:
        main()
    except (ValueError, RuntimeError, OSError, sp.CalledProcessError) as error:
        raise SystemExit(f"Local plugin build stopped. {error}") from None
