#!/usr/bin/env python3
"""Check plugin sources, test impacted dependents and stage independent archives."""
from pathlib import Path
from tempfile import TemporaryDirectory
import argparse
import hashlib
import html
import json
import os
import shutil
import subprocess

from schema import validate

ROOT = Path(__file__).resolve().parents[1]


def sha(path):
    with open(path, "rb") as src:
        digest = hashlib.sha256()
        for chunk in iter(lambda: src.read(1 << 20), b""):
            digest.update(chunk)
        return digest.hexdigest()


def call(engine, state, *op, **args):
    proc = subprocess.run([engine, *op, "--args", "-"], input=json.dumps(args), text=True, cwd=ROOT,
                          env={**{k:v for k,v in os.environ.items() if k != "ENGINE_SOCKET"}, "ENGINE_STATE": str(state)},
                          stdout=subprocess.PIPE, timeout=300)
    result = json.loads(proc.stdout)
    if proc.returncode:
        raise RuntimeError(f"{op} {result.get('message', result.get('code'))}")
    return result


def impacted(changes, entries):
    if changes is None:
        return sorted(entries)
    direct = set()
    for path in changes:
        if not path:
            continue
        parts = path.split("/")
        if parts[0] == "plugins" and len(parts) > 1:
            direct.add(parts[1])
        elif path not in ("index.json", "CATALOG.md"):
            return sorted(entries)
    while True:
        count = len(direct)
        for plugin, metadata in entries.items():
            if direct.intersection(metadata["dependencies"]):
                direct.add(plugin)
        if len(direct) == count:
            return sorted(direct.intersection(entries))


def closure(plugin, entries):
    pending = [plugin]
    seen = set()
    while pending:
        current = pending.pop()
        if current not in seen:
            if current not in entries:
                raise ValueError(f"{plugin} requires absent package {current}")
            seen.add(current)
            pending.extend(entries[current]["dependencies"])
    return sorted(seen)


def catalog(entries, info):
    lines = ["# Package catalog", "",
             "Generated from the source manifests. Release hashes are SHA-256 checksums of individual ZIPs.",
             "", "| Package | Version | Engine | Permissions | Release tag |",
             "| --- | --- | --- | --- | --- |"]
    def escape(text):
        return html.escape(text).replace("|", "&#124;").replace(chr(96), "&#96;")
    for plugin, row in sorted(entries.items()):
        grants = ", ".join(escape(p) for p in row["permissions"]) or "None"
        docs = info[plugin]["docs"]
        lines.append(f"| [{plugin}](plugins/{plugin}/{docs}) | {row['version']} | {escape(row['engine'])} | {grants} | {row['tag']} |")
    for plugin, row in sorted(entries.items()):
        details = info[plugin]
        links = " · ".join(f"[{item}](plugins/{plugin}/{item})" for item in details["examples"] + details["tests"])
        lines.extend(["", "## " + escape(row["title"]), "", escape(row["description"]), "",
                      "SHA-256 " + row["sha256"], "", links])
    return "\n".join(lines) + "\n"


def combinations(entries, selected):
    """A touched transitive dependency qualifies every composition that consumes it."""
    plan = json.loads((ROOT / "compositions.json").read_text())
    validate("compositions", plan)
    affected = {}
    for label, spec in plan.items():
        members = {item for root in spec["roots"] for item in closure(root, entries)}
        if len(members) > 16 or not set(spec.get("budgets", {})) <= members:
            raise ValueError(f"{label} has too many packages or extraneous budgets")
        if members.intersection(selected):
            affected[label] = spec
    return affected


def check_targets(engine, state, label, spec, entries, grants, player_digest):
    """Start a fresh game and consume only pinned archives from the staged index."""
    with TemporaryDirectory(prefix="pe-target-") as folder:
        project = Path(folder) / "game"
        call(engine, state, "project.create", path=str(project), template="blank", requestKey="new-" + label)
        opened = call(engine, state, "session.open", project=str(project), branch="main", requestKey="open-" + label)
        session, rev = opened["session"], opened["revision"]
        expected, limits = {}, spec.get("budgets", {})
        for index, plugin in enumerate(spec["roots"]):
            row = entries[plugin]
            group = closure(plugin, entries)
            allow = {name: grants[name] for name in group}
            budgets = {name: limits[name] for name in group if name in limits}
            expected.update({name: entries[name]["sha256"] for name in group})
            installed = call(engine, state, "plugin", "install", session=session, id=plugin, version=row["version"],
                             registry="staged", sha256=row["sha256"], allow=allow, base=rev,
                             requestKey=f"install-{index}-{label}", **({"budgets":budgets} if budgets else {}))
            rev = installed["revision"]
            details = installed["details"]
            actual = {name: pin["sha256"] for name, pin in details["lock"].items()}
            if expected != actual:
                raise ValueError(f"{label} resolved unexpected releases")
        if details.get("budgets", {}) != limits:
            raise ValueError(f"{label} changed project fuel limits")
        ticks = spec["ticks"]
        started = call(engine, state, "run.start", session=session, revision=rev, requestKey="run-" + label)
        headless = call(engine, state, "run.step", session=session, run=started["run"], expectedTick=0, ticks=ticks,
                        requestKey="advance-" + label)
        if headless["tick"] != ticks or headless.get("failure"):
            raise ValueError(f"{label} stopped at tick {headless['tick']}: {headless.get('failure')}")
        result = verify_export(engine, state, project, session, rev, label, expected, headless["digest"],
                               player_digest, ticks)
        if "reservations" in details:
            result["reservations"] = {k:v for k,v in details["reservations"].items() if k != "guests"}
        return result


def verify_export(engine,state,project,session,rev,plugin,allow,digest,player_digest=None,ticks=4):
    call(engine, state, "workspace.sync", session=session, base=rev, requestKey="sync-" + plugin)
    call(engine, state, "export", project=str(project), output="dist/browser")
    dist = project / "dist/browser"
    call(engine, state, "verify", path=str(dist))
    worlds = list(dist.rglob("world.json"))
    if len(worlds) != 1:
        raise ValueError("expected a single portable world")
    command = ["node", ROOT / "tools/verify_player.mjs", worlds[0].parent, digest,
               str(ticks), ",".join(sorted(allow)), player_digest or ""]
    return json.loads(subprocess.check_output(command, text=True, timeout=90, cwd=ROOT))


def build(args, tmp):
    engine = args.engine.resolve()
    digest = sha(engine)
    if args.engine_sha256 and args.engine_sha256 != digest:
        raise ValueError("wrong engine executable")
    state = tmp / "state"
    public = call(engine, state, "describe", name="plugin.package.publish")
    supports_examples = "examples" in public["inputSchema"]["properties"]
    if args.require_examples and not supports_examples:
        raise ValueError("CI requires plugin.package.publish with isolated examples support")
    # A monorepo may also hold source-only packages. Older SDKs require every
    # directory in a local source registry to be an installable package.
    package_root = ROOT / "plugins"
    if package_root.is_symlink():
        raise ValueError("the plugins directory must not be a symbolic link")
    manifests = []
    for folder in sorted(package_root.iterdir()):
        if folder.is_symlink():
            raise ValueError(f"symbolic link in the package root: {folder}")
        path = folder / "plugin.json"
        if folder.is_dir() and (path.is_symlink() or path.exists()):
            manifests.append(path)
    if not manifests:
        raise ValueError("no package manifests found")
    source = tmp / "sources"
    (source / "plugins").mkdir(parents=True)
    grants = json.loads((ROOT / "permissions.json").read_text())
    entries, info = {}, {}
    for path in manifests:
        if path.is_symlink() or not path.is_file():
            raise ValueError(f"expected an ordinary package manifest at {path}")
        plugin = path.parent.name
        record = call(engine, state, "plugin", "inspect", path=str(path.parent))
        release = record["release"]
        manifest = json.loads(path.read_text())
        validate("plugin", manifest)
        for file in manifest["tests"]:
            validate("tests", json.loads((path.parent / file).read_text()))
        if release["id"] != plugin or sorted(grants.get(plugin, [])) != release["permissions"]:
            raise ValueError(f"{plugin} requires independent permission review")
        # Copy the validated manifest and its allowlist only. Leave build
        # output, unused inputs and private scratch files out of the snapshot.
        for relative in ["plugin.json", *manifest["files"]]:
            original = path.parent / relative
            if (Path(relative).is_absolute() or path.parent not in original.parents
                    or original.resolve() != original or not original.is_file()):
                raise ValueError(f"invalid package path {relative}")
            target = source / "plugins" / plugin / relative
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(original, target)
        entries[plugin], info[plugin] = release, record
    if set(grants) != set(entries):
        raise ValueError("permissions.json must cover exactly the package manifests")
    call(engine, state, "registry", "add", id="source", source=str(source),
         layout="sources", requestKey="source")
    index_path = ROOT / "index.json"
    previous = json.loads(index_path.read_text()) if index_path.exists() else {"schema":1, "packages":[]}
    if previous["packages"]:
        validate("index", previous)
    # Existing versions remain addressable through their own immutable GitHub releases.
    all_releases = {(p["id"],p["version"]):p for p in previous["packages"]}
    if len(all_releases) != len(previous["packages"]):
        raise ValueError("duplicate plugin release")
    prior_keys = set(all_releases)
    if args.plugin:
        if args.plugin not in entries:
            raise ValueError(f"unknown plugin ID {args.plugin!r}. Available: {', '.join(sorted(entries))}")
        merge_ids = [args.plugin]
    else:
        merge_ids = sorted(entries)
    for plugin in merge_ids:
        row = entries[plugin]
        key = (plugin, row["version"])
        if key in all_releases and row != all_releases[key]:
            raise ValueError(f"published contents changed for {key}. Increment the version")
        all_releases[key] = row
        closure(plugin, entries)
    index = {"schema":1,"packages":[all_releases[k] for k in sorted(all_releases)]}
    validate("index", index)
    indexed = json.dumps(index, indent=2, sort_keys=True, ensure_ascii=False) + "\n"
    if args.plugin:
        catalog_entries = {}
        for plugin in sorted(entries):
            if plugin == args.plugin:
                catalog_entries[plugin] = entries[plugin]
            else:
                prior_rows = [r for (pid, _), r in all_releases.items() if pid == plugin]
                if prior_rows:
                    catalog_entries[plugin] = max(prior_rows, key=lambda r: tuple(int(x) for x in r["version"].split(".")))
                else:
                    catalog_entries[plugin] = entries[plugin]
    else:
        catalog_entries = entries
    generated = {"index.json": indexed, "CATALOG.md": catalog(catalog_entries, info)}
    changes = args.changed
    if args.changed_file:
        changes = args.changed_file.read_bytes().decode().split("\0")
    elif args.plugin:
        changes = [f"plugins/{args.plugin}/plugin.json"]
    selected = impacted(changes, entries)
    groups = combinations(entries, selected)
    output = args.output.resolve() if args.output else tmp / "releases"
    output.mkdir(parents=True, exist_ok=True)
    reports, examples, targets, combined = {}, {}, {}, {}
    # Make the local artifact installable on its own. Reverse dependents need
    # testing, forward dependencies also need to exist beside the selected ZIP.
    roots = set(selected)
    if args.targets or args.player_sha256:
        roots.update(root for spec in groups.values() for root in spec["roots"])
    artifacts = sorted({name for plugin in roots for name in closure(plugin, entries)})
    for plugin in artifacts:
        allow = {name: grants[name] for name in closure(plugin, entries)}
        staged = call(engine, state, "plugin", "publish", path=str(ROOT / "plugins" / plugin),
                      registry="source", allow=allow, output=str(output), requestKey="release-" + plugin,
                      **({"examples":True} if supports_examples else {}))
        if staged["uploaded"] or staged["release"] != entries[plugin] or sha(staged["archive"]) != entries[plugin]["sha256"]:
            raise ValueError(f"release staging changed {plugin}")
        if plugin not in selected:
            continue
        reports[plugin] = {r["id"]:r["passed"] for r in staged["verification"]["tests"]}
        if supports_examples:
            proof = staged["verification"]["examples"]
            if proof["passed"] != sum(len(info[item]["examples"]) for item in allow):
                raise ValueError("incomplete Psychoscript example coverage")
            examples[plugin] = proof
        else:
            examples[plugin] = {"profile":"metadata-only","executed":False,
                                "reason":"engine lacks isolated example support"}
    if selected:
        # Use a new actor store, so target builds have no access to the source registry.
        target_state = tmp / "staged"
        call(engine, target_state, "registry", "add", id="staged", source=str(output),
             layout="index", requestKey="consume-staged")
        if args.targets or args.player_sha256:
            for plugin in selected:
                spec = {"roots":[plugin], "ticks":4}
                targets[plugin] = check_targets(engine, target_state, "single-" + plugin, spec, entries, grants, args.player_sha256)
            for label, spec in groups.items():
                combined[label] = check_targets(engine, target_state, "group-" + label, spec, entries, grants, args.player_sha256)
    if args.base_index:
        base = json.loads(args.base_index.read_text())
        validate("index", base)
        known = {(item["id"],item["version"]) for item in base["packages"]}
        for prior in base["packages"]:
            if all_releases.get((prior["id"], prior["version"])) != prior:
                raise ValueError("historical release removed or mutated")
        for plugin, version in all_releases.keys() - known:
            if entries.get(plugin, {}).get("version") != version:
                raise ValueError(f"unverified new release {plugin}@{version}")
    index_changed = not index_path.is_file() or index_path.read_text(encoding="utf-8") != indexed
    preview_paths = {}
    for filename, text in generated.items():
        path = ROOT / filename
        if args.write:
            path.write_text(text, encoding="utf-8", newline="\n")
        elif args.preview:
            preview = output / ("preview-" + filename)
            preview.write_text(text, encoding="utf-8", newline="\n")
            preview_paths[filename] = str(preview)
        elif not path.is_file() or path.read_text(encoding="utf-8") != text:
            raise ValueError(filename + " is out of date. Regenerate using --write")
    if sha(engine) != digest:
        raise ValueError("engine executable changed during checks")
    new_releases = [
        {"id": row["id"], "version": row["version"], "tag": row["tag"],
         "archive": row["archive"], "sha256": row["sha256"]}
        for k in sorted(all_releases.keys() - prior_keys)
        for row in (all_releases[k],)
    ]
    report = {"engineSha256":digest,"indexSha256":hashlib.sha256(indexed.encode()).hexdigest(),
              "indexChanged":index_changed,"newReleases":new_releases,
              "current":sorted(entries),"releases":len(all_releases),"tested":reports,
              "examples":examples,"targets":targets,"compositions":combined,"staged":artifacts,"uploaded":False}
    if preview_paths:
        report["preview"] = preview_paths
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", type=Path, required=True, help="pinned engine binary")
    parser.add_argument("--engine-sha256", help="enforce exact executable hash")
    parser.add_argument("--targets", action="store_true", help="compare headless and web exports via Node")
    parser.add_argument("--require-examples", action="store_true", help="require isolated Psychoscript execution")
    parser.add_argument("--player-sha256", help="enable target checks and pin the portable player digest")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--write", action="store_true", help="regenerate index and documentation")
    mode.add_argument("--check", action="store_true", help="require fresh generated files (default)")
    mode.add_argument("--preview", action="store_true", help="stage and write preview index/catalog into --output without touching tracked files")
    parser.add_argument("--output", type=Path, help="retain verified plugin ZIPs and a local index")
    parser.add_argument("--base-index", type=Path, help="immutable index at the base commit")
    selection = parser.add_mutually_exclusive_group()
    selection.add_argument("--changed", action="append", help="changed repository-relative path")
    selection.add_argument("--changed-file", type=Path, help="NUL-separated paths from Git diff")
    selection.add_argument("--plugin", help="scope catalog update and tests to a single plugin ID plus impacted dependents")
    args = parser.parse_args()
    with TemporaryDirectory(prefix="pe-packages-") as directory:
        print(json.dumps(build(args, Path(directory)), indent=2))


if __name__ == "__main__":
    main()
