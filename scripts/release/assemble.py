"""Build and independently check each platform package before signing."""
from pathlib import Path
import hashlib
import json
import subprocess
import sys

from product import TRIPLES, common, encode, require, write
from signing import installers, archive, seal
import private_documents as privacy

def as_json(root, script, *args):
    cmd = [sys.executable, "-B", root / "scripts" / script, *args]
    return json.loads(subprocess.check_output(cmd, cwd=root))

def check_package(artifact, manifest, verified):
    """Bind the archive to the verified file list while scanning inside source crates."""
    require(hashlib.sha256(manifest).hexdigest() == verified["sha256"], "Inventory changed after verification")
    expected = {"psychoengine/" + path: item["sha256"]
                for path, item in json.loads(manifest)["files"].items()}
    expected["psychoengine/distribution.json"] = verified["sha256"]
    actual = {}
    scanned = privacy.check(artifact.name, artifact.read_bytes(), top_files=actual, distribution=True)
    require(len(actual) == verified["entries"] + 1 and actual == expected,
            "Discrepancy between archive members and inventory")
    return len(actual), scanned

def build_assets(root, folder, version, native, player, binaries, private, *, fixture):
    root = root.resolve()
    folder = folder.absolute()
    require(binaries and binaries.keys() <= TRIPLES.keys(), "Unknown or missing release target")
    require(folder.name == "v" + version and not folder.exists() and not folder.is_symlink(),
            "Expected a new vVERSION folder")
    folder.mkdir(parents=True)
    pub = installers(folder, private, version, fixture, root)
    shared = folder.parent / ("resources-" + version)
    api = common(shared, root, native, player, folder, pub, version, fixture)
    packages = {}
    for target, binary in sorted(binaries.items()):
        print("Packaging", version, target, flush=True)
        staging = folder.parent / ("staging-" + version) / target
        staging.mkdir(parents=True)
        licenses = staging / "notices"
        out = staging / "psychoengine"
        notices = as_json(root, "release_licenses.py", licenses, "--target", TRIPLES[target], "--binary", binary.resolve(),
                          *([] if fixture else ["--strict"]))
        args = [out, "--distribution", "--source", root]
        built = as_json(root, "plugin-sdk.py", *args, "--version", version, "--target", target,
                        "--binary", binary.resolve(), "--resources", shared, "--licenses", licenses)
        verified = as_json(root, "plugin-sdk.py", *args, "--verify", "--expect", built["sha256"])
        require(verified == built, "Package changed between generation and verification")
        artifact = archive(out, folder)
        entries, members = check_package(artifact, (out / "distribution.json").read_bytes(), verified)
        packages[target] = dict(archive=artifact.name, archiveBytes=artifact.stat().st_size,
                                archiveFiles=entries, checkedMembers=members,
                                inventory=built, notices=notices)
    receipt = dict(api=api, packages=packages, fixture=fixture, version=version,
                   signed=seal(folder, private))
    write(folder.parent / ("local-evidence-" + version + ".json"), encode(receipt))
    return receipt
