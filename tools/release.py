#!/usr/bin/env python3
"""Plan one immutable release. Upload requires an explicit maintainer action."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile

from catalog import ROOT, sha
from schema import validate


def plan(folder, package, version, repository, commit, index_path=None):
    if not re.fullmatch(r"[a-zA-Z0-9-]{1,39}/[a-zA-Z0-9_][a-zA-Z0-9_.-]{0,99}", repository):
        raise ValueError("supply owner/repository")
    if not re.fullmatch(r"[0-9a-f]{40}", commit):
        raise ValueError("pin the exact release commit")
    catalog = (Path(index_path) if index_path is not None else ROOT / "index.json").read_bytes()
    index = json.loads(catalog)
    validate("index", index)
    rows = [p for p in index["packages"] if p["id"] == package and p["version"] == version]
    if len(rows) != 1:
        raise ValueError("no unique catalog release")
    row = rows[0]
    name = f"{package}-{version}.zip"
    tag = f"{package}-v{version}"
    if row["archive"] != "archives/" + name or row["tag"] != tag:
        raise ValueError("invalid release coordinates")
    archive = folder / row["archive"]
    if not archive.is_file() or archive.is_symlink() or archive.stat().st_size != row["bytes"] or sha(archive) != row["sha256"]:
        raise ValueError("stage the exact verified archive first")
    return {"repository":repository, "commit":commit, "tag":tag, "archive":str(archive),
            "sha256":row["sha256"], "indexSha256":hashlib.sha256(catalog).hexdigest(), "uploaded":False}


def publish(release):
    repo = release["repository"]
    revision = release["commit"]
    env = {**os.environ, "GH_HOST":"github.com", "GH_PROMPT_DISABLED":"1", "GH_NO_UPDATE_NOTIFIER":"1",
           "GODEBUG":"http2client=0"}
    # Release only an asset named in the exact index already committed to this repository.
    index = subprocess.check_output(["gh", "api", "--hostname", "github.com", "--method", "GET",
                                     f"repos/{repo}/contents/index.json?ref={revision}",
                                     "-H", "Accept: application/vnd.github.raw+json"], env=env, timeout=60)
    if hashlib.sha256(index).hexdigest() != release["indexSha256"]:
        raise ValueError("committed registry index differs from the release plan")
    with tempfile.TemporaryDirectory(prefix="verified-release-") as tmp:
        original = Path(release["archive"])
        archive = Path(tmp) / original.name
        archive.write_bytes(original.read_bytes())
        if sha(archive) != release["sha256"]:
            raise ValueError("release payload changed")
        checksum = archive.with_suffix(".zip.sha256")
        checksum.write_text(f"{release['sha256']}  {archive.name}\n", encoding="ascii")
        # Creation only. No force, replacement, push or tag deletion path.
        # Keep --latest=false so per-plugin tags never displace engine releases.
        subprocess.run(["gh","release","create",release["tag"],str(archive),str(checksum),
                        "--repo",repo,"--target",revision,"--title",release["tag"],
                        "--latest=false",
                        "--notes","Package SHA-256 " + release["sha256"]], check=True,
                       stdout=subprocess.PIPE, env=env, timeout=240)
    release["uploaded"] = True


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--folder", required=True, type=Path)
    parser.add_argument("--id", required=True)
    parser.add_argument("--version", required=True)
    parser.add_argument("--repository", required=True)
    parser.add_argument("--commit", required=True)
    parser.add_argument("--index", type=Path, help="alternate index.json for offline dry-run planning only")
    parser.add_argument("--upload", action="store_true", help="explicitly create a release through gh")
    args = parser.parse_args()
    if args.upload and args.index is not None and args.index.resolve() != (ROOT / "index.json").resolve():
        raise ValueError("--index is for offline planning only; --upload requires committed index.json")
    release = plan(args.folder, args.id, args.version, args.repository, args.commit, index_path=args.index)
    if args.upload:
        publish(release)
    print(json.dumps(release, indent=2))


if __name__ == "__main__":
    main()
