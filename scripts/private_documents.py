"""Prevent a private planning document from entering source or release packages.

Each SDK, plugin and release is assembled using an allowlist. This secondary
check covers paths, links, renamed copies and the archives we distribute.
"""
import gzip
import hashlib
import io
import os
from pathlib import Path
import posixpath
import re
import stat
import tarfile
from urllib.parse import unquote_to_bytes
import zipfile

BLOCKED = set(Path(__file__).with_name("private-content.sha256").read_text().split())
if not BLOCKED or any(not re.fullmatch(r"[a-f0-9]{64}", h) for h in BLOCKED):
    raise ValueError("invalid private content denylist")
PAGES = re.compile(
    r"(?:engine-(?:design|requirements)|webgpu-engine-notes|"
    r"(?:atmosphere|audio|character-animation|cloth|crowds|destruction|fluids|ocean|vegetation|vehicles|vfx)-plugin)"
    r"\.(?:md|html?)$",re.I)
LINK = re.compile(rb"(?<![\w.-])(?:docs[/\\]+design[/\\]+|private-design[/\\]+|outputs[/\\]+(?:[a-z-]+-plugin\.md|(?:engine-(?:design|requirements)|implementation|webgpu-engine-notes)\.))",re.I)
PROSE = (".md",".rst",".html",".htm",".txt",".mdx",".json",".jsonl",".xml",".svg",".yaml",".yml",".toml",
         ".mjs",".js",".d.ts",".jsx",".css",".psy",".sh",".ps1")
LIMIT = 384 << 20
SKILL_PAGES = {"SKILL.md","references/acceptance.md","references/diagnostics.md","references/directing.md","references/preview.md"}
WEB_PAGES = {"index.html","network/index.html","journey.html","platform.html","arcade.html"}

def validate_path(name):
    path = posixpath.normpath("/"+name.replace("\\","/").casefold())
    if ("/docs/design/" in path+"/" or "/private-design/" in path+"/"
            or path.endswith("/outputs/implementation.md") or PAGES.fullmatch(path.rsplit("/",1)[1])):
        raise ValueError("private document path in "+name)

def inspect_text(name, raw, prose=True):
    if hashlib.sha256(raw).hexdigest() in BLOCKED:
        raise ValueError("known private document content in "+name)
    if b"\0" not in raw[:4096] and len(raw)<=32<<20:
        # Common byte changes on copying text between platforms.
        normalized = raw.removeprefix(b"\xef\xbb\xbf").replace(b"\r\n",b"\n").rstrip(b"\n")
        for version in (normalized,normalized+b"\n"):
            if version!=raw and hashlib.sha256(version).hexdigest() in BLOCKED:
                raise ValueError("known private document content in "+name)
    if prose:
        text = (unquote_to_bytes(raw) if b"%" in raw else raw).lower()
        if (b"design" in text or b"outputs" in text) and LINK.search(text):
            raise ValueError("link to private document in "+name)

def inspect_distribution(name, data):
    # Apply the product's local-path and credential checks at every package
    # boundary. The helper itself is shipped in developer SDKs.
    roots = (Path(__file__).resolve().parents[1], Path.home())
    forbidden = [os.fsencode(str(p)+os.sep) for p in roots if p.parent!=p]
    forbidden += [b"-----BEGIN " + kind + b"PRIVATE KEY-----" for kind in (b"",b"RSA ",b"OPENSSH ")]
    patterns = (rb"gh[pousr]_[A-Za-z0-9]{32,}",rb"github_pat_[A-Za-z0-9_]{50,}")
    if any(v in data for v in forbidden) or any(re.search(p,data) for p in patterns):
        raise ValueError("Private material or machine path in "+name)

def payload(name,path):
    if path.is_symlink() or not path.is_file():
        raise ValueError("expected an ordinary distribution file")
    data = path.read_bytes()
    check(name,data,distribution=True)
    return data

def check(name, data, *, depth=0, allowance=None, distribution=False, top_files=None):
    """Scan nested members, optionally recording only the outer archive's file hashes."""
    validate_path(name)
    key = name.casefold()
    if distribution:
        inspect_distribution(name,data)
    inspect_text(name,data,key.endswith(PROSE))
    zipped = key.endswith(".zip") or data.startswith((b"PK\3\4",b"PK\5\6"))
    tarred = key.endswith((".tar.gz",".tgz",".tar")) or data[257:262]==b"ustar"
    if not (zipped or tarred or key.endswith(".gz") or data.startswith(b"\x1f\x8b\x08")):
        return 0
    if depth >= 4:
        raise ValueError("too many nested archives")
    if allowance is None:
        allowance = [LIMIT, 8192]

    def member(path, stream, declared=None):
        components = path.replace("\\","/").split("/")
        if "__MACOSX" in components or components[-1]==".DS_Store" or components[-1].startswith("._"):
            raise ValueError("unsupported archive metadata sidecar")
        if allowance[1] <= 0 or (declared is not None and declared > allowance[0]):
            raise ValueError("private document check exceeded the archive limit")
        payload = stream.read(allowance[0]+1)
        allowance[0] -= len(payload)
        allowance[1] -= 1
        if allowance[0] < 0 or (declared is not None and len(payload)!=declared):
            raise ValueError("archive length mismatch during private document check")
        if top_files is not None:
            if path in top_files:
                raise ValueError("duplicate archive member: "+path)
            top_files[path] = hashlib.sha256(payload).hexdigest()
        return 1+check(path,payload,depth=depth+1,allowance=allowance,distribution=distribution)

    try:
        count = 0
        if data.startswith(b"\x1f\x8b\x08") and len(data)>=10:
            # Gzip may retain an input name and comment even after a rename.
            offset = 10
            if data[3] & 4:
                offset += 2 + int.from_bytes(data[10:12],"little")
            for flag in (8,16):
                if data[3] & flag:
                    end = data.find(b"\0",offset,offset+65536)
                    if end<0:
                        raise ValueError("invalid gzip metadata")
                    if flag==8:
                        validate_path(data[offset:end].decode("latin1"))
                    inspect_text(name,data[offset:end])
                    offset = end+1
        if zipped:
            with zipfile.ZipFile(io.BytesIO(data)) as z:
                if z.comment:
                    inspect_text(name,z.comment)
                for info in z.infolist():
                    validate_path(info.filename)
                    if stat.S_ISLNK(info.external_attr>>16):
                        raise ValueError("unexpected archive link")
                    if info.comment:
                        inspect_text(name,info.comment)
                    if info.extra:
                        inspect_text(name,info.extra)
                    if not info.is_dir():
                        with z.open(info) as stream:
                            count += member(info.filename,stream,info.file_size)
        elif tarred:
            with tarfile.open(fileobj=io.BytesIO(data),mode="r|*") as archive:
                for info in archive:
                    validate_path(info.name)
                    for field,value in info.pax_headers.items():
                        if ".xattr." in field.casefold():
                            raise ValueError("unexpected extended attributes in archive")
                        inspect_text(name,value.encode("utf8","surrogateescape"))
                    if info.isfile():
                        with archive.extractfile(info) as stream:
                            count += member(info.name,stream,info.size)
                    elif not info.isdir():
                        raise ValueError("unexpected archive link or special file")
        else:
            with gzip.GzipFile(fileobj=io.BytesIO(data)) as stream:
                count += member(name[:-3] if key.endswith(".gz") else name,stream)
        return count
    except (tarfile.TarError,zipfile.BadZipFile,EOFError,OSError) as error:
        raise ValueError("unreadable archive during private document check: "+name) from error
