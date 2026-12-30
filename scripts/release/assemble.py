"""Build and independently check each Pure-Venom platform package before signing."""
from pathlib import Path
import hashlib
import json
import subprocess
import sys

from product import (
    TRIPLES,
    common,
    encode,
    package as package_product,
    require,
    verify as verify_product,
    write,
)
from signing import installers, archive, seal
import private_documents as privacy


def as_json(root, script, *args):
    cmd = [sys.executable, "-B", root / "scripts" / script, *args]
    return json.loads(subprocess.check_output(cmd, cwd=root))


def check_package(artifact, manifest, verified):
    """Bind the archive to the verified file list while scanning nested entries."""
    require(hashlib.sha256(manifest).hexdigest() == verified["sha256"], "Inventory changed after verification")
    expected = {
        "psychoengine/" + path: item["sha256"]
        for path, item in json.loads(manifest)["files"].items()
    }
    expected["psychoengine/distribution.json"] = verified["sha256"]
    actual = {}
    # Keep the normal payload and nested-archive limits. Only the already
    # verified SDK members contribute additional uncompressed space.
    sdk_bytes = sum(item["bytes"] for path, item in json.loads(manifest)["files"].items()
                    if path.startswith("toolchain/"))
    require(sdk_bytes <= (512 << 20), "SDK exceeds the release size limit")
    scanned = privacy.check(artifact.name, artifact.read_bytes(), top_files=actual, distribution=True,
                            allowance=[privacy.LIMIT + sdk_bytes, 8192])
    require(len(actual) == verified["entries"] + 1 and actual == expected,
            "Discrepancy between archive members and inventory")
    return len(actual), scanned


def build_assets(root, folder, version, native, player, binaries, private, *, fixture, desktop_players=None,
                 include_runtime=False, triples=None):
    root = root.resolve()
    folder = folder.absolute()
    require(binaries and binaries.keys() <= TRIPLES.keys(), "Unknown or missing release target")
    if desktop_players is not None:
        require(desktop_players.keys() <= TRIPLES.keys(), "Unknown desktop player target")
    if triples is not None:
        require(triples.keys() <= TRIPLES.keys(), "Unknown target triple override")
    require(folder.name == "v" + version and not folder.exists() and not folder.is_symlink(),
            "Expected a new vVERSION folder")
    folder.mkdir(parents=True)
    pub = installers(folder, private, version, fixture, root)
    shared = folder.parent / ("resources-" + version)
    api = common(shared, root, native, player, folder, pub, version, fixture)
    packages = {}
    for target, binary in sorted(binaries.items()):
        print("Packaging", version, target, flush=True)
        effective_triple = (triples or {}).get(target, TRIPLES[target])
        staging = folder.parent / ("staging-" + version) / target
        staging.mkdir(parents=True)
        licenses = staging / "notices"
        out = staging / "psychoengine"
        notices = as_json(
            root, "release_licenses.py", licenses,
            "--target", effective_triple,
            "--binary", binary.resolve(),
            *([] if fixture else ["--strict"]),
        )
        desktop_bin = desktop_players.get(target) if desktop_players else None
        built = package_product(
            out, root, binary.resolve(), shared, licenses, target, version,
            desktop_player=desktop_bin.resolve() if desktop_bin else None,
            include_runtime=include_runtime,
            triple=effective_triple,
        )
        verified = verify_product(out, built["sha256"])
        require(verified == built, "Package changed between generation and verification")
        artifact = archive(out, folder)
        entries, members = check_package(artifact, (out / "distribution.json").read_bytes(), verified)
        packages[target] = dict(
            archive=artifact.name,
            archiveBytes=artifact.stat().st_size,
            archiveFiles=entries,
            checkedMembers=members,
            desktopPlayerIncluded=desktop_bin is not None,
            inventory=built,
            notices=notices,
        )
    receipt = dict(
        toolchain="venom",
        api=api,
        packages=packages,
        fixture=fixture,
        version=version,
        signed=seal(folder, private),
    )
    write(folder.parent / ("local-evidence-" + version + ".json"), encode(receipt))
    return receipt
