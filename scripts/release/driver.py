"""Test, compile and sign PsychoEngine locally on the release Mac."""
import argparse
import json
import os
from pathlib import Path
import platform
import re
import shutil
import stat
import subprocess as sp
import sys
import tempfile

from assemble import build_assets
from product import ROOT, TRIPLES, encode, require, sha, write
from signing import check, fixture_key, openssl
import private_documents as privacy

REPO = "JackShort/PsychoEngine"
TRUST = ROOT / "scripts/release/signing-public.pem"
PY = [sys.executable, "-B"]
SEMVER = r"(?:0|[1-9][0-9]*)"
IDENT = r"(?:0|[1-9][0-9]*|[0-9]*[a-zA-Z-][a-zA-Z0-9-]*)"
VERSION = re.compile(rf"{SEMVER}\.{SEMVER}\.{SEMVER}(?:-{IDENT}(?:\.{IDENT})*)?")
HOSTS = {"arm64":"macos-arm64","x86_64":"macos-x64"}

def options(argv):
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("version",help="Workspace version, e.g. 0.1.0")
    cli.add_argument("--dry-run",action="store_true",help="Test with a disposable key and no uploads")
    cli.add_argument("--prerelease",action="store_true",help="Mark a prerelease and keep latest unchanged")
    cli.add_argument("--target",choices=tuple(TRIPLES),action="append",help="Limit a rehearsal to specified target(s)")
    cli.add_argument("--output",type=Path,help="New folder for artifacts and local evidence")
    cli.add_argument("--jobs",type=int,choices=(1,2),default=2)
    cli.add_argument("--bootstrap",action="store_true",help="Fetch missing rustup-pinned standard libraries for cross-compilation")
    args = cli.parse_args(argv)
    if not VERSION.fullmatch(args.version) or len(args.version)>80:
        cli.error("Pass a version such as 0.1.0 without a v prefix")
    if "-" in args.version and not args.prerelease:
        cli.error("Use --prerelease for a pre-release version")
    if args.target and not args.dry_run:
        cli.error("Single-platform packaging is for --dry-run only")
    args.targets = sorted(set(args.target or TRIPLES))
    args.tag = "v"+args.version
    return args

def read(*cmd):
    return sp.check_output(cmd,cwd=ROOT,text=True).strip()

def run(*cmd, env=None):
    sp.run(cmd,cwd=ROOT,check=True,env=env)

def workspace_version():
    workspace = (ROOT/"Cargo.toml").read_text()
    section = workspace.split("[workspace.package]",1)[1].split("\n[",1)[0]
    return re.search(r'^version\s*=\s*"([^"]+)"',section,re.M)[1]
def validate_source():
    require(Path(read("git","rev-parse","--show-toplevel")).resolve()==ROOT,
            "Run from the PsychoEngine Git checkout")
    remote = read("git","remote","get-url","--push","--all","origin")
    require(remote in {f"https://github.com/{REPO}.git",f"https://github.com/{REPO}",f"git@github.com:{REPO}.git"},
            "The release remote must be "+REPO)
    require(not read("git","status","--porcelain","--untracked-files=normal"),"Commit the exact release source first")
    revision = read("git","rev-parse","HEAD")
    upstream = read("git","ls-remote","--exit-code","origin","refs/heads/main")
    require(upstream.split()==[revision,"refs/heads/main"],"HEAD must match the remote main branch")
    return revision

def signing_key():
    value = os.environ.get("PSYCHOENGINE_SIGNING_KEY","")
    require(value, "Set PSYCHOENGINE_SIGNING_KEY to the approved external key or use --dry-run")
    raw = Path(value)
    require(raw.is_absolute() and raw.is_file() and not raw.is_symlink(),"Expected an absolute signing key file")
    path = raw.resolve()
    require(ROOT not in path.parents and not stat.S_IMODE(path.stat().st_mode)&0o077,
            "The private key must live outside the repository and be readable by its owner only")
    require(TRUST.is_file() and not TRUST.is_symlink() and openssl("rsa","-in",path,"-pubout")==TRUST.read_bytes(),
            "No matching reviewed signing-public.pem")
    return path

def publication_commands(tag, assets, destination, prerelease):
    create = ["gh","release","create",tag,"--repo",REPO,"--verify-tag","--title","PsychoEngine "+tag,"--generate-notes"]
    if prerelease:
        create += ["--prerelease","--latest=false"]
    return create + [str(p) for p in sorted(assets.iterdir())], [
        "gh","release","download",tag,"--repo",REPO,"--dir",str(destination)]

def publish(args, revision, assets, expected):
    """The only mutating remote path. Dry runs never enter this function."""
    require(not args.dry_run and set(args.targets)==set(TRIPLES),"Ineligible for release")
    require(validate_source()==revision,"Source changed during build")
    require(check(assets,TRUST)==expected,"Signed asset set changed")
    tag = args.tag
    ref = "refs/tags/"+tag
    require(not read("git","ls-remote","--tags","origin",ref),"The remote tag already exists")
    run("git","tag","-a",tag,revision,"-m","PsychoEngine "+tag)
    run("git","-c","push.followTags=false","push","origin",ref+":"+ref)
    destination = assets.parent / "downloaded"
    destination.mkdir()
    create, download = publication_commands(tag, assets, destination, args.prerelease)
    gh_env = {**os.environ, "GODEBUG": "http2client=0"}
    run(*create, env=gh_env)
    run(*download, env=gh_env)
    require(check(destination,TRUST)==expected,"GitHub release contents differ from the local signed files")
    return read("gh","release","view",tag,"--repo",REPO,"--json","url","--jq",".url")
def tests(out):
    print("Testing Rust, browser logic, packaging and toolchains", flush=True)
    import release_env
    run(*PY,"scripts/check-privacy.py","--all")
    run("cargo","test","--locked","--workspace","--","--test-threads=2",env=release_env.tool_environment(os.environ))
    suite = json.loads((ROOT/"package.json").read_bytes())["scripts"]["test"].split()
    require(suite[:2]==["node","--test"],"Review the web test command")
    run(*suite)
    for test in ["cross_build","release_licenses","release_driver"]:
        run(*PY,"tests/unit/"+test+".py")
    write(out/"checked.json",encode({"workspace":True,"web":suite[2:],"tests":["cross_build","release_licenses","release_driver"]}))

def compile_targets(out, args, host):
    run("scripts/build.sh")
    binaries = {}
    inspections = {}
    native = ROOT / "target/release/engine"
    require(json.loads(read(native,"version"))["version"]==args.version,"Unexpected host version")
    for target in args.targets:
        binary = out/"bin"/target/("pe.exe" if target=="windows-x64" else "pe")
        binary.parent.mkdir(parents=True)
        if target == host:
            shutil.copy2(native,binary)
        else:
            cmd = [*PY,"scripts/cross_build.py","--target",target,"--output",binary,"--jobs",str(args.jobs)]
            if args.bootstrap:
                cmd.append("--bootstrap")
            result = json.loads(read(*cmd))
            require(result["sha256"]==sha(binary) and result["triple"]==TRIPLES[target],
                    "Cross-build receipt and native file disagree")
        info = json.loads(read(*PY,"tests/unit/cross_build.py","--inspect",target,binary))
        info["ran"] = target == host
        if info["ran"]:
            require(json.loads(read(binary,"version"))["version"]==args.version,"Wrong native version")
        inspections[target] = info
        binaries[target] = binary
    write(out/"binaries.json", encode(inspections))
    return native, binaries, inspections

def test_plugins(out, binary):
    env = dict(os.environ, ENGINE_HOME=str(ROOT), ENGINE_BINARY=str(binary))
    for k in ["BASE_INDEX","CHANGED_FILES","PLAYER_DIGEST","ENGINE_DIGEST","ENGINE_SOCKET"]:
        env.pop(k, None)
    with (out/"plugin-tests.log").open("w") as stream:
        sp.run(["scripts/verify-plugins.sh",out/"registry"],cwd=ROOT,env=env,stdout=stream,check=True)
    report = json.loads((out/"registry/package-report.json").read_bytes())
    require(report["tested"] and report["uploaded"] is False,"Incomplete independent plugin verification")
    files = sorted((out/"registry/staged/archives").glob("*.zip"))
    ordered = {p.name:privacy.check(p.name,p.read_bytes()) for p in files}
    require(len(ordered) >= len(report["tested"]) and all(ordered.values()),
            "Incomplete plugin archive inspection")
    write(out/"registry/checked-members.json",encode(ordered))
    # Check the bytes inside the staged ZIPs before signing any distribution.
    # The companion directory is a private verification output. Recipients
    # already have the two files embedded in each package.
    licenses = out/"registry/host-licenses"
    run(*PY,"scripts/release_licenses.py",licenses,"--check-browser","--binary",binary.resolve())
    notices = out/"registry/package-notices"
    argv = [*PY,"scripts/plugin_notices.py","--licenses",licenses,"--registry",out/"registry/staged",
            "--first-party",ROOT/"LICENSE","--output",notices]
    run(*argv)
    run(*argv,"--verify")
    receipts = json.loads((notices/"plugin-notices.json").read_bytes())["packages"]
    require({row["id"] for row in receipts} == set(report["tested"])
            and all(row["license"] == "MIT" and row["embedded"] for row in receipts),
            "Incomplete first-party license coverage")
    return report["tested"]

def install_local(assets, version, out):
    home = out/"verification home"
    home.mkdir()
    env = dict(HOME=str(home),PATH="/usr/bin:/bin:/usr/sbin:/sbin",PSYCHOENGINE_NO_PATH="1",
               PSYCHOENGINE_BROWSER_OFFLINE="1",PSYCHOENGINE_RELEASE_DIR=str(out))
    sp.run(["/bin/sh",assets/"install.sh",version],check=True,cwd=home,env=env)
    exe = home/".local/share/psychoengine/bin/pe"
    env["PATH"]=str(exe.parent)
    def installed(*args):
        return json.loads(sp.check_output([exe,*args],env=env,cwd=home))
    doctor = installed("doctor")
    require(doctor["ready"] and doctor["inventory"]["verified"] and doctor["version"]==version,"Local installation failed")
    require(installed("api")["schema"]==doctor["schema"],"Installed schema mismatch")
    return doctor["inventory"]
def execute(args):
    require(platform.system()=="Darwin" and platform.machine() in HOSTS,"Run on the release Mac")
    require(workspace_version()==args.version,"Version does not match the Cargo workspace")
    require(not os.environ.get("CARGO_TARGET_DIR"),"The build scripts use the checkout's target directory")
    host = HOSTS[platform.machine()]
    revision = None
    if not args.dry_run:
        production = signing_key()
        revision = validate_source()
        require(sys.stdin.isatty() and input(f"Type {args.tag} to publish this release to {REPO}: ")==args.tag,
                "Publication not confirmed. For a rehearsal use --dry-run")
    if args.output:
        out = args.output.absolute()
        out.mkdir(parents=True)
    else:
        folder = ROOT/"releases"
        folder.mkdir(exist_ok=True)
        out = Path(tempfile.mkdtemp(dir=folder,prefix=("dry-" if args.dry_run else "release-")+args.tag+"-"))
    print("Local output",out,flush=True)
    assets = out/args.tag
    os.environ.update(CARGO_BUILD_JOBS=str(args.jobs),ENGINE_HOME=str(ROOT),
                      ENGINE_STATE=str(out/"test-state"),PYTHONDONTWRITEBYTECODE="1")
    for name in ["ENGINE_SOCKET","PSYCHOENGINE_VERSION","PSYCHOENGINE_HOME","PSYCHOENGINE_SIGNING_KEY"]:
        os.environ.pop(name,None)
    tests(out)
    native,binaries,inspected = compile_targets(out,args,host)
    verified = test_plugins(out,native)
    with tempfile.TemporaryDirectory() as tmp:
        key = fixture_key(Path(tmp)) if args.dry_run else production
        receipt = build_assets(ROOT,assets,args.version,native,ROOT/"target/client",binaries,key,fixture=args.dry_run)
        signed = receipt["signed"]
        trusted = assets/"signing-public.pem" if args.dry_run else TRUST
        require(check(assets,trusted)==signed,"Asset verification failed")
    local = install_local(assets,args.version,out) if host in binaries else None
    if not args.prerelease:
        write(out/"latest",(args.tag+"\n").encode())
    result = dict(version=args.version,prerelease=args.prerelease,dryRun=args.dry_run,
                  binaries=inspected,localInstallation=local,plugins=verified,checksums=signed["checksums"],
                  revision=revision,publication=None,licenseReview={
                      name:value["notices"]["issues"] for name,value in receipt["packages"].items()})
    if not args.dry_run:
        result["publication"] = publish(args,revision,assets,signed)
    write(out/"result.json",encode(result))
    print(json.dumps(result,indent=2))
    return result

if __name__=="__main__":
    try:
        execute(options(sys.argv[1:]))
    except (ValueError, OSError, sp.CalledProcessError) as error:
        raise SystemExit(f"Release stopped. {error}") from None
