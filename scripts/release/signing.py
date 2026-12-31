"""Reproducible release assets and detached RSA/SHA-256 signatures."""
import base64
import gzip
import os
from pathlib import Path
import re
import shutil
import subprocess
import tarfile
import zipfile
from product import entries, require, sha, verify, write

def openssl(*args):
    return subprocess.check_output(["openssl",*args],stdin=subprocess.DEVNULL)

def fixture_key(folder):
    path=folder/"fixture-ephemeral.pem"
    # Create the test key inside the private TemporaryDirectory, never in
    # the artifact tree. Nothing generated here is a production trust pin.
    subprocess.run(["openssl","genrsa","-out",path,"3072"],check=True,stderr=subprocess.DEVNULL)
    path.chmod(0o600)
    return path

def installers(out,private,version,fixture,source):
    public=openssl("rsa","-in",private,"-pubout")
    if not fixture:
        pin=source/"scripts/release/signing-public.pem"
        require(pin.is_file() and not pin.is_symlink() and pin.read_bytes()==public,
                "Signing key must match the reviewed production public key")
    pub=out/"signing-public.pem"
    write(pub,public)
    line=openssl("rsa","-pubin","-in",pub,"-noout","-modulus").decode("ascii")
    modulus=bytes.fromhex(line.strip().split("=",1)[1])
    require(len(modulus)>=384,"Use an RSA signing key of at least 3072 bits")
    text=openssl("rsa","-pubin","-in",pub,"-text","-noout").decode("ascii")
    match=re.search(r"Exponent:\s*([0-9]+)",text,re.I)
    require(match and int(match[1])==65537,"Expected a 65537 public exponent")
    constants=dict(VERSION=version,FIXTURE="1" if fixture else "0",
        PUBLIC_KEY_PEM=public.decode("ascii").strip(),
        RSA_MODULUS=base64.b64encode(modulus).decode("ascii"),RSA_EXPONENT="AQAB")
    for f in ["install.sh","install.ps1"]:
        template=(source/"scripts/release"/(f+".in")).read_text()
        for name,value in constants.items():
            template=template.replace("@"+name+"@",value)
        require(not re.search(r"@[A-Z_]+@",template),"Installer contains unresolved placeholders")
        write(out/f,template.encode("ascii"),f.endswith(".sh"))
    # Windows has no /bin/sh path. Git Bash puts sh on PATH.
    subprocess.run(["sh" if os.name=="nt" else "/bin/sh","-n",out/"install.sh"],check=True)
    return pub

def _write_tar_entries(fileobj,home):
    # K2 uses content-addressed paths longer than the USTAR prefix field.
    with tarfile.open(fileobj=fileobj,mode="w|",format=tarfile.PAX_FORMAT) as tar:
        for key,p in entries(home):
            info=tarfile.TarInfo("psychoengine/"+key)
            info.mode=0o755 if p.stat().st_mode&0o111 else 0o644
            info.mtime=0
            info.size=p.stat().st_size
            with p.open("rb") as src:
                tar.addfile(info,src)


def archive(home,out):
    pin=verify(home)
    target=pin["target"]
    zip_file=target=="windows-x64"
    filename="psychoengine-"+pin["version"]+"-"+target+(".zip" if zip_file else ".tar.gz")
    dest=out/filename
    if zip_file:
        with zipfile.ZipFile(dest,"x",compression=zipfile.ZIP_DEFLATED,compresslevel=6) as z:
            for key,p in entries(home):
                info=zipfile.ZipInfo("psychoengine/"+key,(1980,1,1,0,0,0))
                info.create_system=3
                info.external_attr=(0o100755 if p.stat().st_mode & 0o111 else 0o100644)<<16
                z.writestr(info,p.read_bytes(),compress_type=zipfile.ZIP_DEFLATED,compresslevel=6)
    else:
        pigz=shutil.which("pigz")
        if pigz:
            with dest.open("xb") as f:
                proc=subprocess.Popen([pigz,"-n","-6"],stdin=subprocess.PIPE,stdout=f,stderr=subprocess.PIPE)
                try:
                    _write_tar_entries(proc.stdin,home)
                    proc.stdin.close()
                    stderr=proc.stderr.read()
                    proc.stderr.close()
                    rc=proc.wait()
                except BaseException:
                    if proc.stdin and not proc.stdin.closed:
                        try:
                            proc.stdin.close()
                        except OSError:
                            pass
                    if proc.stderr and not proc.stderr.closed:
                        try:
                            proc.stderr.close()
                        except OSError:
                            pass
                    proc.kill()
                    proc.wait()
                    dest.unlink(missing_ok=True)
                    raise
            if rc!=0:
                dest.unlink(missing_ok=True)
                msg=stderr.decode("utf-8",errors="replace").strip()
                raise ValueError(f"pigz failed (exit {rc}): {msg}" if msg else f"pigz failed (exit {rc})")
        else:
            with dest.open("xb") as f,gzip.GzipFile(filename="",fileobj=f,mode="wb",mtime=0,compresslevel=6) as gz:
                _write_tar_entries(gz,home)
    return dest

def seal(out,private):
    rows=[]
    for key,p in entries(out):
        require("/" not in key and key not in {"SHA256SUMS","SHA256SUMS.sig"},"Expected fresh assets")
        rows.append(sha(p)+"  "+key+"\n")
    sums=out/"SHA256SUMS"
    write(sums,"".join(rows).encode("ascii"))
    openssl("dgst","-sha256","-sign",private,"-out",out/"SHA256SUMS.sig",sums)
    return check(out,out/"signing-public.pem")

def check(out,trusted):
    sums=out/"SHA256SUMS"
    openssl("dgst","-sha256","-verify",trusted,"-signature",out/"SHA256SUMS.sig",sums)
    files={}
    for line in sums.read_text(encoding="ascii").splitlines():
        match=re.fullmatch(r"([a-f0-9]{64})  ([A-Za-z0-9][-A-Za-z0-9_.]+)",line)
        require(match is not None and match[2] not in files,"Invalid signed checksum row")
        name=match[2]
        require((out/name).is_file() and not (out/name).is_symlink() and sha(out/name)==match[1],"Asset checksum mismatch "+name)
        files[name]=match[1]
    require(set(files)|{"SHA256SUMS","SHA256SUMS.sig"}=={key for key,_ in entries(out)},"Unexpected assets")
    require({"install.sh","install.ps1","signing-public.pem"}<=files.keys(),"Incomplete signed set")
    return dict(checksums=sha(sums),signature=sha(out/"SHA256SUMS.sig"),publicKey=sha(trusted),files=files)
