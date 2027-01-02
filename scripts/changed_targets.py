#!/usr/bin/env python3
"""Resolve git-changed files into Venom `--all-reaching` test and lint targets."""
from __future__ import annotations

import argparse
import json
from pathlib import Path
import re
import shlex
import subprocess
import sys
from typing import Iterable

sys.dont_write_bytecode = True
import player_sources

ROOT = Path(__file__).resolve().parents[1]
WORKSPACE_ROOTS = ("packages", "plugins", "ffi", "targets")
NATIVE_FFI_EXTS = (".c", ".cc", ".cpp", ".cxx", ".h", ".hpp", ".m", ".mm")


def _git(root: Path, *args: str, check: bool = True) -> subprocess.CompletedProcess[bytes]:
    return subprocess.run(
        ["git", *args],
        cwd=root,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        check=check,
    )


def _git_ref_exists(root: Path, ref: str) -> bool:
    proc = _git(root, "rev-parse", "--verify", "--quiet", f"{ref}^{{commit}}", check=False)
    return proc.returncode == 0


def resolve_base_ref(root: Path, requested: str | None = None) -> tuple[str, str]:
    """Return `(base_ref, merge_base_sha)` for git diff comparison."""
    if requested:
        if not _git_ref_exists(root, requested):
            raise SystemExit(f"error: unknown git base ref: {requested}")
        mb = _git(root, "merge-base", requested, "HEAD", check=False)
        if mb.returncode == 0:
            sha = mb.stdout.decode("utf-8", errors="replace").strip()
        else:
            sha = _git(root, "rev-parse", f"{requested}^{{commit}}").stdout.decode("utf-8", errors="replace").strip()
        return requested, sha

    for candidate in ("origin/main", "main", "HEAD"):
        if _git_ref_exists(root, candidate):
            mb = _git(root, "merge-base", candidate, "HEAD", check=False)
            if mb.returncode == 0:
                sha = mb.stdout.decode("utf-8", errors="replace").strip()
            else:
                sha = _git(root, "rev-parse", f"{candidate}^{{commit}}").stdout.decode("utf-8", errors="replace").strip()
            return candidate, sha
    return "", ""


def _split_nul_paths(raw: bytes) -> list[str]:
    if not raw:
        return []
    out: list[str] = []
    for chunk in raw.split(b"\x00"):
        if not chunk:
            continue
        p = chunk.decode("utf-8", errors="surrogateescape").replace("\\", "/").lstrip("./")
        if p:
            out.append(p)
    return out


def collect_changed_paths(root: Path, base_ref: str | None = None) -> tuple[str, str, list[str]]:
    """Collect union of committed-vs-base, staged, unstaged, and untracked files."""
    resolved_base, merge_base = resolve_base_ref(root, base_ref)
    paths: set[str] = set()
    if merge_base:
        proc = _git(root, "diff", "--name-only", "-z", f"{merge_base}...HEAD", check=False)
        if proc.returncode == 0:
            paths.update(_split_nul_paths(proc.stdout))
    for args in (
        ("diff", "--name-only", "-z"),
        ("diff", "--cached", "--name-only", "-z"),
        ("ls-files", "--others", "--exclude-standard", "-z"),
    ):
        proc = _git(root, *args, check=False)
        if proc.returncode == 0:
            paths.update(_split_nul_paths(proc.stdout))
    return resolved_base, merge_base, sorted(paths)


def _owning_package(root: Path, rel: str) -> str | None:
    parts = rel.split("/")
    if len(parts) < 2 or parts[0] not in WORKSPACE_ROOTS:
        return None
    pkg = f"{parts[0]}/{parts[1]}"
    if (root / pkg / "package.blood").is_file():
        return pkg
    return None


def _add_if_file(root: Path, target_set: set[str], rel: str) -> bool:
    if (root / rel).is_file():
        target_set.add(rel)
        return True
    return False


# Files that a script writes, and the check that compares them with their sources.
GENERATED_TEXTS = (
    (re.compile(r"packages/pe-render-shaders/src/particle_|packages/render/src/particle_shader_files\.blood$"), "particle"),
    (re.compile(r"[^:]*/src/(wgsl_|shader_files\.blood$|storm_text\.blood$|cloud_text|game_material_stdlib)"), "shaders"),
    (re.compile(r"targets/pe/src/((scene_)?recipe_files|fluid_recipe\.blood$)"), "recipes"),
    (re.compile(r"packages/pe-script/src/play_files"), "play"),
    (re.compile(r"packages/engine/src/new_project_files\.blood$"), "projects"),
)


def _embeds_of(root: Path, pkg: str, rel: str) -> list[str]:
    """The files of a package that embed a shader. Each names it in its first line."""
    found = []
    for path in sorted((root / pkg / "src").glob("wgsl_*.blood")):
        with path.open(encoding="utf-8") as file:
            if f"`{rel}`" in file.readline():
                found.append(path.relative_to(root).as_posix())
    return found


def unit_tests_of(root: Path, changed: Iterable[str]) -> set[str]:
    """The unit tests of changed scripts and page modules: those that name the file, and the one that keeps the list."""
    found: set[str] = set()
    folder = root / "tests/unit"
    wanted = []
    for rel in changed:
        path = Path(rel)
        if rel.startswith("tests/") or rel == "package.json":
            found.add("tests/unit/manifest.test.mjs")
        if rel.startswith("tests/unit/") and path.suffix in (".py", ".mjs"):
            found.add(rel)
        elif path.parts[0] in ("scripts", "web", "tests") and path.suffix in (".py", ".sh", ".mjs", ".txt"):
            # Python imports the name alone, everything else names the file.
            wanted.append(rf"\b{re.escape(path.stem)}\b" if path.suffix == ".py" else rf"\b{re.escape(path.name)}\b")
    if wanted and folder.is_dir():
        names = re.compile("|".join(wanted))
        for path in folder.iterdir():
            if path.suffix in (".py", ".mjs") and names.search(path.read_text(encoding="utf-8")):
                found.add(path.relative_to(root).as_posix())
    return {rel for rel in found if (root / rel).is_file()}


def tests_that_start_players(root: Path, changed: Iterable[str]) -> list[str]:
    """The tests that start the desktop player or the author worker, if that program has a changed file in it.

    `--all-reaching` follows the calls inside the test program. What a test starts as a program of its own is
    out of its sight, so a fault in the player alone would pass. No test starts the browser player: those that
    need it pack it."""
    table = root / "scripts/player_tests.txt"
    sources = {rel for rel in changed if rel.endswith(tuple(player_sources.KINDS))}
    if not table.is_file() or not sources:
        return []
    seen: dict = {}
    if all(sources.isdisjoint(player_sources.names(root, package, seen)) for package in (player_sources.PLAYER, "author-worker")):
        return []
    rows = (line.split("\t") for line in table.read_text(encoding="utf-8").splitlines() if not line.startswith("#"))
    return [row[1] for row in rows if row[0] == "native"]


def plan_changed_targets(
    root: Path,
    changed_paths: Iterable[str],
    *,
    base_ref: str = "",
    merge_base: str = "",
) -> dict[str, object]:
    """Map changed repo paths into Venom test targets, lint files, and fast check flags."""
    normalized = sorted({str(p).replace("\\", "/").lstrip("./") for p in changed_paths if str(p).strip()})
    test_targets: set[str] = set()
    lint_files: set[str] = set()

    check_pin = False
    toolchain_changed = False
    check_shaders = False
    check_particle_shaders = False
    check_recipes = False
    check_projects = False
    check_play = False

    for rel in normalized:
        abs_p = root / rel
        pkg = _owning_package(root, rel)

        if rel in ("scripts/venom.pin", "packages/pe-script/src/compile.blood"):
            check_pin = True
        if rel == "scripts/venom.pin":
            toolchain_changed = True
        if rel.startswith("examples/programs/"):
            check_projects = True
            _add_if_file(root, test_targets, "packages/engine/src/new_project_files.blood")
        if rel.startswith(("packages/recipe/", "packages/scene-recipe/", "plugins/modeler/", "plugins/fluid-studio/")):
            check_recipes = True
        if rel.startswith("packages/pe-play/"):
            check_play = True
            _add_if_file(root, test_targets, "packages/pe-script/src/play_files.blood")

        written_by = {check for pattern, check in GENERATED_TEXTS if pattern.match(rel)}
        check_shaders |= "shaders" in written_by
        check_particle_shaders |= "particle" in written_by
        check_recipes |= "recipes" in written_by
        check_play |= "play" in written_by
        check_projects |= "projects" in written_by

        if pkg and rel.endswith(".blood"):
            if rel == f"{pkg}/package.blood":
                test_targets.add(pkg)
            elif abs_p.is_file():
                test_targets.add(rel)
                lint_files.add(rel)
            else:
                # Deleted .blood source: test the owning package so breakages are caught.
                test_targets.add(pkg)
        elif rel.endswith(".wgsl"):
            check_shaders = True
            stem = Path(rel).stem
            if rel.startswith("packages/render/shaders/"):
                shader_dir = root / "packages/pe-render-shaders/src"
                hits = [p.relative_to(root).as_posix() for p in sorted(shader_dir.glob(f"wgsl_{stem}*.blood"))] if shader_dir.is_dir() else []
                if hits:
                    test_targets.update(hits)
                else:
                    _add_if_file(root, test_targets, "packages/render/src/shader_files.blood")
            elif rel.startswith("packages/world/shaders/illumination/"):
                if not _add_if_file(root, test_targets, f"packages/pe-render-shaders/src/wgsl_world_{stem}.blood"):
                    _add_if_file(root, test_targets, "packages/world/src/game_material_texts.blood")
            elif rel.startswith("packages/world/shaders/"):
                _add_if_file(root, test_targets, "packages/world/src/game_material_stdlib.blood")
            elif rel.startswith("plugins/vegetation/shaders/pressure/"):
                _add_if_file(root, test_targets, "plugins/vegetation/src/pressure_shaders.blood")
            elif rel.startswith("plugins/vfx/shaders/"):
                check_particle_shaders = True
                shader_dir = root / "packages/pe-render-shaders/src"
                hits = [p.relative_to(root).as_posix() for p in sorted(shader_dir.glob(f"particle_{stem}*.blood"))] if shader_dir.is_dir() else []
                if hits:
                    test_targets.update(hits)
                else:
                    _add_if_file(root, test_targets, "packages/render/src/particle_shader_files.blood")
                test_targets.update(_embeds_of(root, "plugins/vfx", rel) or ["plugins/vfx"])
            elif pkg:
                hits = _embeds_of(root, pkg, rel)
                if hits:
                    test_targets.update(hits)
                elif not _add_if_file(root, test_targets, f"{pkg}/src/shader_files.blood"):
                    test_targets.add(pkg)
        elif rel.startswith("ffi/") and pkg and rel.endswith(NATIVE_FFI_EXTS):
            test_targets.add(pkg)
            pkg_dir = root / pkg
            for blood_file in sorted(pkg_dir.glob("*.blood")):
                if blood_file.name == "package.blood" or blood_file.name.endswith("_tests.blood"):
                    continue
                test_targets.add(f"{pkg}/{blood_file.name}")

    # A name stands beside the files: what both pick runs once.
    test_targets.update(tests_that_start_players(root, normalized))

    return {
        "base": base_ref,
        "mergeBase": merge_base,
        "changedFiles": normalized,
        "testTargets": sorted(test_targets),
        "lintFiles": sorted(lint_files),
        "unitTests": sorted(unit_tests_of(root, normalized)),
        "checkPin": check_pin,
        "toolchainChanged": toolchain_changed,
        "checkShaders": check_shaders,
        "checkParticleShaders": check_particle_shaders,
        "checkRecipes": check_recipes,
        "checkProjects": check_projects,
        "checkPlay": check_play,
    }


def write_for_shell(plan: dict, folder: Path) -> None:
    """check.sh reads everything from here at once, because each start of Python costs it a tenth of a second."""
    def write(name: str, text: str) -> None:
        # `write_text` takes `newline` only since Python 3.10, and macOS brings 3.9.
        with open(folder / name, "w", encoding="utf-8", newline="\n") as out:
            out.write(text)

    write("plan.json", json.dumps(plan, indent=2) + "\n")
    print(f"resolved_base={shlex.quote(plan['base'] or '')}")
    print(f"changed_count={len(plan['changedFiles'])}")
    for short, name in (("target", "testTargets"), ("lint", "lintFiles"), ("unit", "unitTests")):
        write(short + ".txt", "".join(item + "\n" for item in plan[name]))
        print(f"{short}_count={len(plan[name])}")
    for name, value in plan.items():
        if isinstance(value, bool):
            print(re.sub("([A-Z])", r"_\1", name).lower() + "=" + str(int(value)))


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT, help="Repository root")
    parser.add_argument("--base", default=None, help="Git base ref (default: origin/main -> main -> HEAD)")
    parser.add_argument("--json", action="store_true", help="Print plan as JSON")
    parser.add_argument("--for-shell", type=Path, default=None, metavar="FOLDER", help="Write the plan and its lists into the folder and print the rest as shell variables")
    args = parser.parse_args(argv)

    root = args.root.resolve()
    base_ref, merge_base, changed = collect_changed_paths(root, args.base)
    plan = plan_changed_targets(root, changed, base_ref=base_ref, merge_base=merge_base)

    if args.for_shell is not None:
        write_for_shell(plan, args.for_shell)
        return 0

    if args.json:
        print(json.dumps(plan, indent=2))
        return 0

    print(
        f"base={plan['base']} changed={len(plan['changedFiles'])} "
        f"test_targets={len(plan['testTargets'])} lint_files={len(plan['lintFiles'])} "
        f"unit_tests={len(plan['unitTests'])}"
    )
    return 0


if __name__ == "__main__":
    # A shell reads the answers, and keeps the other half of a Windows line end in every word
    sys.stdout.reconfigure(newline="\n")
    raise SystemExit(main())
