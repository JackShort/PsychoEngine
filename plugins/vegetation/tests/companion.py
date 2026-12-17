"""Probe the companion pin contract before preparing any landmark assets."""
from pathlib import Path
import argparse
import json
import sys
from tempfile import TemporaryDirectory
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/"examples"))
from epoch import Project, companion_pins, install, coupe_source

def exercise(cloth,vehicles,digests):
    pins=companion_pins(digests)
    errors={}
    for name,bad in [("omitted",None),("extra",dict(pins,other=pins["cloth"])),
                     ("partial",{"cloth":pins["cloth"]}),("short",dict(pins,vehicles="f"*63)),
                     ("nonHex",dict(pins,cloth="x"*64))]:
        try:
            companion_pins(bad)
        except ValueError as exc:
            errors[name]=str(exc)
        else:
            raise AssertionError(name)
    with TemporaryDirectory(prefix="paired-") as tmp:
        p=Project(Path(tmp))
        for target,digest in pins.items():
            invalid=("e" if digest[0]=="f" else "f")+digest[1:]
            try:
                install(p,cloth,vehicles,digests={**pins,target:invalid})
            except (RuntimeError,ValueError) as exc:
                if "integrity" not in str(exc) and "Wrong release" not in str(exc):
                    raise
                errors[target]="release digest refused"
            else:
                raise AssertionError("an unapproved release was installed")
            assert p.base==p.call("session.attach")["revision"]
            assert not p.call("plugin.inspect")["plugins"]
        revision,locks=install(p,cloth,vehicles,digests=pins)
        assert all(locks[k]["sha256"]==v for k,v in pins.items())
        source=coupe_source(p,vehicles)
        assert "function coupe(" in source
        try:
            coupe_source(p,cloth)
        except (RuntimeError,ValueError):
            errors["swapped"]="source from another package refused"
        else:
            raise AssertionError("accepted the wrong companion as the visual source")
        assert revision==p.call("session.attach")["revision"]
        return dict(locks={k:v["sha256"] for k,v in locks.items()},refused=errors,
                    sourceBytes=len(source.encode("utf-8")))

if __name__=="__main__":
    ap=argparse.ArgumentParser()
    for name in ("cloth","vehicles"):
        ap.add_argument("--"+name,type=Path,required=True)
        ap.add_argument("--"+name+"-sha256",required=True)
    args=ap.parse_args()
    print(json.dumps(exercise(args.cloth.resolve(),args.vehicles.resolve(),
          {"cloth":args.cloth_sha256,"vehicles":args.vehicles_sha256}),indent=2))
