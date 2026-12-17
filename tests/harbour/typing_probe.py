"""Compile real installed interfaces together and exercise every exposed overload."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess

Q=json.dumps


def wire(field):
    value={"vec2":"[number,number]", "vec3":"Vec3", "vec4":"Quat", "quat":"Quat",
           "entity":"string|null", "u32":"number", "i32":"number", "f32":"number",
           "bool":"boolean"}[field["type"]]
    n=field.get("count")
    if not n:
        return value
    if n>8:
        return "Array<"+value+">"
    return "["+",".join([value]*n)+"]"


def signature(fields):
    return "{"+",".join(Q(k)+":"+wire(v) for k,v in sorted(fields.items()))+"}"


def probe(name,index,source):
    api="p"+str(index)
    lines=["const "+api+"=game.extension("+Q(name)+")"]
    for i,(k,v) in enumerate(sorted(source.get("components",{}).items())):
        rec=api+"c"+str(i)
        lines.extend([
            "const "+rec+"="+api+".read('probe',"+Q(k)+")",
            "const "+rec+"_checked:"+signature(v["fields"])+"|null="+rec,
            "const "+rec+"_members:string[]="+api+".members("+Q(k)+")",
            "if("+rec+") "+api+".write('probe',"+Q(k)+","+rec+")"
        ])
    for i,(method,m) in enumerate(sorted(source["methods"].items())):
        fn=api+"m"+str(i)
        args=fn+"_args"
        lines.append("declare const "+args+":"+signature(m.get("params",{})))
        typed=api+".methods["+Q(method)+"]"
        if m["mode"]=="command":
            lines.append(typed+"('apply',"+args+")")
        else:
            returns=signature(m.get("results",{}))
            lines.append("const "+fn+"_result:"+returns+"="+typed+"("+args+")")
            lines.append("const "+fn+"_query:"+returns+"="+api+".query("+Q(method)+","+args+")")
        lines.append(api+".request('receipt',"+Q(method)+","+args+")")
    lines.extend(["// @ts-expect-error every package exposes only its own methods",
                  api+".methods.notAnInstalledMethod({})"])
    return "\n".join(lines)+"\n"


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def run():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("receipts",type=Path,help="Output from tools/coinstall.py --types")
    parser.add_argument("out",type=Path,help="Fresh directory outside the SDK and registry")
    parser.add_argument("--tsc",default="tsc")
    parser.add_argument("--harbour",action="store_true",help="Require every project.json package exactly once")
    parser.add_argument("--root",type=Path,default=Path(__file__).resolve().parents[2])
    args=parser.parse_args()
    if not __debug__:parser.error("Run without python -O")
    out=args.out.resolve()
    for parent in (args.root.resolve(),Path(os.environ["ENGINE_HOME"]).resolve()):
        if parent in out.parents or parent==out:
            parser.error("Use an external job directory")
    packs=json.loads(args.receipts.read_text())
    if not isinstance(packs,list) or not packs:
        parser.error("Expected a completed co-installation receipt")
    names=[row.get("name") for row in packs]
    if any(not isinstance(n,str) or not n or not n[0].isalpha() or not n.isascii() or
           not all(c.isalnum() or c in ".-_" for c in n) for n in names) or len(set(names))!=len(names):
        parser.error("Invalid or duplicated package name")
    if args.harbour:
        expected=set(json.loads((args.root/"tests/harbour/project.json").read_text())["packages"])
        if expected!=set(names):
            parser.error("Incomplete Harbour receipt. Missing "+Q(sorted(expected-set(names)))+
                         ", unexpected "+Q(sorted(set(names)-expected)))
    out.mkdir(parents=True)
    documents={}
    game=json.loads(subprocess.check_output([os.environ["ENGINE"],"sdk.types"]))
    (out/"gameplay.d.ts").write_text(game["declarations"])
    source=["declare const game:GameplayCalls\n"]
    for i,row in enumerate(packs):
        name=row["name"]
        root=args.root/"plugins"/name
        report=row["declarations"]
        t=report["matched"][0]
        package=json.loads((root/"plugin.json").read_text())
        assert name not in documents and name==package["id"] and t in package["files"]
        assert package["version"]==row["version"] and root.resolve() in (root/t).resolve().parents
        assert digest(root/t)==report["generated"]
        path=out/(name+".d.ts")
        path.write_bytes((root/t).read_bytes())
        sim=package["wasm"]["manifest"]["simulation"]
        source.append(probe(name,i,sim))
        documents[name]=dict(release=row["sha256"],file=t,sha256=digest(path),
                methods=len(sim["methods"]),components=len(sim.get("components",{})))
    (out/"calls.ts").write_text("\n".join(source))
    version=subprocess.check_output([args.tsc,"--version"],text=True).strip()
    flags=["--noEmit","--strict","--lib","ES2022","--target","ES2022"]
    inputs=["gameplay.d.ts",*[n+".d.ts" for n in sorted(documents)],"calls.ts"]
    ret=subprocess.run([args.tsc,*flags,*inputs],cwd=out,capture_output=True,text=True)
    (out/"compiler.log").write_text(ret.stdout+ret.stderr)
    result=dict(success=ret.returncode==0,packages=documents,compiler=version,flags=flags,
        scope="harbour" if args.harbour else "selected",receiptHash=hashlib.sha256(Q(packs,sort_keys=True,separators=(",",":")).encode()).hexdigest(),
        signatures=digest(out/"calls.ts"),gameplay=digest(out/"gameplay.d.ts"),
        packagesChecked=len(documents),methods=sum(d["methods"] for d in documents.values()),
        components=sum(d["components"] for d in documents.values()))
    (out/"types.json").write_text(json.dumps(result,indent=2,sort_keys=True)+"\n")
    for key in ("success","compiler","packagesChecked","methods","components"):
        print(key,result[key])
    if ret.returncode:
        print((ret.stdout+ret.stderr)[:1200])
        raise SystemExit(ret.returncode)

if __name__=="__main__":
    run()
