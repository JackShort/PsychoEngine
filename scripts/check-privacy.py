"""Reject private documents in a staged tree or in every ancestor of a tip."""
import argparse
from pathlib import Path
import re
import subprocess
import sys
import private_documents as privacy

ROOT = Path(__file__).resolve().parents[1]

def git(*args):
    return subprocess.check_output(["git","--no-replace-objects",*args],cwd=ROOT)

def staged():
    for row in git("ls-files","--stage","-z").split(b"\0"):
        if row:
            metadata,path = row.split(b"\t",1)
            mode,oid,stage = metadata.split()
            if stage!=b"0":
                raise ValueError("resolve unmerged files before committing")
            if mode!=b"160000":
                yield oid,path

def history(tips):
    # Visit each distinct tree once even when a blob also has another name.
    for tip in tips:
        if tip != "--all":
            git("rev-parse","--verify","--end-of-options",tip+"^{commit}")
    # Commit messages are visible even if no tracked file uses the name.
    rows = git("log","--no-show-signature","--format=%T%x00%B","-z",*tips,"--").split(b"\0")
    if rows.pop() or len(rows)%2:
        raise ValueError("malformed commit history")
    for body in rows[1::2]:
        privacy.check("commit.txt",body)
    for root in set(rows[::2]):
        for row in git("ls-tree","-rz",root).split(b"\0"):
            if row:
                metadata,path = row.split(b"\t",1)
                mode,kind,oid = metadata.split()
                if kind==b"blob":
                    yield oid,path

def check(items):
    refs = {}
    for oid,name in items:
        path = name.decode("utf-8","surrogateescape")
        privacy.validate_path(path)
        refs.setdefault(oid,set()).add(path)
    if not refs:
        return 0
    process = subprocess.Popen(["git","--no-replace-objects","cat-file","--batch"],cwd=ROOT,
                               stdin=subprocess.PIPE,stdout=subprocess.PIPE)
    try:
        for oid,names in refs.items():
            process.stdin.write(oid+b"\n")
            process.stdin.flush()
            header = process.stdout.readline().split()
            if len(header)!=3 or header[:2]!=[oid,b"blob"]:
                raise ValueError("missing Git object")
            data = process.stdout.read(int(header[2]))
            if process.stdout.read(1)!=b"\n":
                raise ValueError("incomplete Git object")
            for name in names:
                privacy.check(name,data)
    finally:
        process.stdin.close()
        process.stdout.close()
        process.wait()
    if process.returncode:
        raise ValueError("Git object reader failed")
    return len(refs)

def artifacts(root):
    if not root.is_dir() or root.is_symlink():
        raise ValueError("invalid artifact directory")
    for path in root.rglob("*"):
        if path.is_symlink():
            raise ValueError("linked artifact")
        if not path.is_dir():
            privacy.payload(path.relative_to(root).as_posix(),path)

def main():
    cli=argparse.ArgumentParser(description=__doc__)
    exclusive=cli.add_mutually_exclusive_group()
    exclusive.add_argument("--staged",action="store_true")
    exclusive.add_argument("--push",action="store_true",help="read Git pre-push rows on stdin")
    exclusive.add_argument("--all",action="store_true")
    exclusive.add_argument("--artifacts",type=Path,help="check all files in a generated staging directory")
    cli.add_argument("tip",nargs="?")
    args=cli.parse_args()
    if args.artifacts:
        return artifacts(args.artifacts)
    if args.push:
        tips=[line.split()[1] for line in sys.stdin if line.strip()]
        tips=[v for v in tips if v.strip("0")]
        if not tips:
            return
        if not all(re.fullmatch("[a-f0-9]{40}|[a-f0-9]{64}",v) for v in tips):
            raise ValueError("expected full object IDs")
    elif args.all:
        tips=["--all"]
    else:
        tips=[args.tip or "HEAD"]
    total=check(staged() if args.staged else history(tips))
    print("Private document check passed for",total,"distinct blobs")

if __name__=="__main__":
    try:
        main()
    except (ValueError,subprocess.CalledProcessError) as err:
        raise SystemExit(str(err))
