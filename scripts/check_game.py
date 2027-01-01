"""Type-checks the packages of a game without building a player.

`pe check PROJECT` calls it. It finds the packages where a build finds them (see link_game.py) and takes
what they need of the engine from this checkout. The first check of a game takes a few seconds, the next
ones about one. Every error names the file in the project.
"""
import argparse
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys

sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
import link_game
import release_env

ENGINE_FOLDERS = ("packages", "pkg", "plugins")


def named(manifest):
    """The package that a manifest declares, and the packages it needs."""
    text = link_game._strip_manifest_comments(manifest.read_text(encoding="utf-8"))
    name = re.search(r'Package\s*\{[\s\S]*?\bname\s*:\s*"([^"]+)"', text)
    return name and name.group(1), re.findall(r'Dep\s*\{[^}]*?\bname\s*:\s*"([^"]+)"', text)


def engine_packages(wanted, taken):
    """Folder and name of each package of the engine that `wanted` leads to, without those in `taken`."""
    found, open_names = {}, list(wanted)
    every = None
    while open_names:
        name = open_names.pop()
        if name in found or name in taken:
            continue
        place = ROOT / "packages" / name
        if not (place / "package.blood").is_file():
            # A plugin's folder need not have the name of its package.
            if every is None:
                every = {named(m)[0]: m.parent for folder in ENGINE_FOLDERS
                         for m in sorted((ROOT / folder).glob("*/package.blood"))}
            if name not in every:
                raise ValueError(f"The game needs the package {name}, which neither it nor the engine has")
            place = every[name]
        found[name] = place
        open_names += named(place / "package.blood")[1]
    return found


def fill(link, stage):
    """Writes the game's packages and those of the engine below them into an empty folder."""
    wanted = set()
    for path, data in link.files.items():
        out = stage / "packages" / path
        out.parent.mkdir(parents=True, exist_ok=True)
        out.write_bytes(data)
        if path.endswith("/package.blood"):
            wanted.update(named(out)[1])
    own = {path.split("/", 1)[0] for path in link.files}
    for place in engine_packages(wanted, own).values():
        shutil.copytree(place, stage / place.relative_to(ROOT),
                        ignore=shutil.ignore_patterns("target", ".*"))
    members = ", ".join(f'"{folder}/*"' for folder in ENGINE_FOLDERS if (stage / folder).is_dir())
    link_game.write_utf8_lf(stage / "workspace.blood", f"Workspace {{ members: [{members}] }}\n")
    return own


def where(link, text):
    """The text of the compiler with the files of the project in place of their copies."""
    def file(found):
        path = link.places.get(found.group(1))
        if path is None:
            return found.group(0)
        try:
            return path.relative_to(Path.cwd()).as_posix()
        except ValueError:
            return path.as_posix()
    return re.sub(r"\bpackages/([A-Za-z0-9_-]+/[\w./-]+)", file, text)


def check(project, lint=False):
    """The exit code and the text of the compiler, and the packages that it read."""
    link = link_game.Link(project)
    env = release_env.tool_environment(os.environ)
    env.pop("VENOM_DB", None)
    env.pop("BLOOD_DB", None)
    own = set()
    with link_game.lasting_stage(ROOT, link, "check", lambda stage: own.update(fill(link, stage))) as stage:
        folders = [f"packages/{name}" for name in sorted(own)]
        texts, code = [], 0
        for words in (["check", "--all-errors"], *([["lint"]] if lint else [])):
            done = subprocess.run([env["VENOM_BIN"], *words, *folders], cwd=stage, env=env,
                                  capture_output=True, text=True, encoding="utf-8", errors="replace")
            code = code or done.returncode
            texts.append(done.stdout + done.stderr)
            if code:
                break
    return code, where(link, "".join(texts)), sorted(own)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("project", type=Path, nargs="?", default=Path("."))
    parser.add_argument("--project", type=Path, dest="named", help="the same as the first word")
    parser.add_argument("--lint", action="store_true", help="also report what the linter finds")
    parser.add_argument("--json", action="store_true", help="print one JSON value")
    args = parser.parse_args()
    code, text, packages = check(args.named or args.project, args.lint)
    if args.json:
        print(json.dumps({"ok": code == 0, "packages": packages, "text": text.strip()}))
    else:
        print(text, end="")
    return code


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError) as error:
        sys.exit(str(error))
