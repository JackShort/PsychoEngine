"""Reject private documents in a staged tree or in every ancestor of a tip."""
import argparse
import hashlib
from pathlib import Path
import re
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
BLOCKED = set((ROOT/"scripts/private-content.sha256").read_text().split())
LINK = re.compile(rb"(?:docs[/\\]design/|outputs/(?:[a-z-]+-plugin\.md|engine-(?:design|requirements)\.))",re.I)

def git(*args):
    return subprocess.check_output(["git","--no-replace-objects",*args],cwd=ROOT)

def validate_path(path):
    path = "/"+path.replace("\\","/").casefold()
    if ("/docs/design/" in path or "/private-design/" in path or
            re.search(r"/engine-(?:design|requirements)\.(?:md|html?)$",path)):
        raise ValueError("private document path in Git tree")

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
    for root in set(git("log","--format=%T",*tips,"--").splitlines()):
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
        validate_path(path)
        refs[oid] = refs.get(oid,False) or path.lower().endswith((".md",".rst",".html",".txt"))
    if not refs:
        return 0
    process = subprocess.Popen(["git","--no-replace-objects","cat-file","--batch"],cwd=ROOT,
                               stdin=subprocess.PIPE,stdout=subprocess.PIPE)
    try:
        for oid,prose in refs.items():
            process.stdin.write(oid+b"\n")
            process.stdin.flush()
            header = process.stdout.readline().split()
            if len(header)!=3 or header[:2]!=[oid,b"blob"]:
                raise ValueError("missing Git object")
            data = process.stdout.read(int(header[2]))
            if process.stdout.read(1)!=b"\n":
                raise ValueError("incomplete Git object")
            if hashlib.sha256(data).hexdigest() in BLOCKED:
                raise ValueError("known private document content in Git tree")
            if prose and LINK.search(data):
                raise ValueError("link to private document in Git tree")
    finally:
        process.stdin.close()
        process.stdout.close()
        process.wait()
    if process.returncode:
        raise ValueError("Git object reader failed")
    return len(refs)

def main():
    cli=argparse.ArgumentParser(description=__doc__)
    exclusive=cli.add_mutually_exclusive_group()
    exclusive.add_argument("--staged",action="store_true")
    exclusive.add_argument("--push",action="store_true",help="read Git pre-push rows on stdin")
    exclusive.add_argument("--all",action="store_true")
    cli.add_argument("tip",nargs="?")
    args=cli.parse_args()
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
