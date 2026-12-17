"""Check independent package locks and optional project limits in a blank project.

Use a complete reviewed registry with its permissions.json. The --project file
selects packages and ceilings only. It cannot grant permissions or change paths.
"""
from pathlib import Path
import argparse
import json
import hashlib
import guestbuild as gb
import assemble


def options(names, project=None):
    approved = json.loads((assemble.ROOT/"permissions.json").read_text())
    if project:
        if names:
            raise ValueError("Choose a project file or individual package names")
        doc = json.loads(project.read_text())
        if not isinstance(doc, dict) or set(doc) - {"packages","budgets"}:
            raise ValueError("Expected packages and optional budgets only")
        names = doc.get("packages")
        budgets = doc.get("budgets", {})
    else:
        names, budgets = names or sorted(approved), {}
    if not isinstance(names,list) or not names or any(
            not isinstance(name,str) or name not in approved for name in names):
        raise ValueError("Choose at least one package from the reviewed set")
    if len(set(names))!=len(names):
        raise ValueError("Repeated package")
    if not isinstance(budgets,dict) or set(budgets)-set(names):
        raise ValueError("Only selected plugins can have a project budget")
    if any(not isinstance(x,dict) for x in budgets.values()):
        raise ValueError("Each project budget must be a record")
    return names,budgets


def declarations(project, name):
    """Compare generated extension types with the files actually in the package."""
    container=project.call("plugin.inspect",id=name,sdk="typescript")
    sdk=container["host"]["simulation"]["files"]["extensions.d.ts"].encode()
    digest=lambda data:hashlib.sha256(data).hexdigest()
    root=assemble.ROOT/"plugins"/name
    package=json.loads((root/"plugin.json").read_bytes())
    candidates={f:digest((root/f).read_bytes()) for f in package["files"] if f.endswith(".d.ts")}
    matches=[f for f,value in candidates.items() if value==digest(sdk)]
    return dict(generated=digest(sdk),files=candidates,matched=matches,
                bytes=len(sdk),overloads=sdk.count(b"extension(id:"))


def measure(out,names,budgets=None,*,tests=False,types=False):
    results=[]
    budgets=budgets or {}
    with gb.sandbox() as p:
        rev=p.base
        for name in names:
            try:
                x=assemble.package_inputs(p,name,budget=budgets.get(name))
                resp=p.call("plugin.package.install",base=rev,requestKey="install-"+name,**x)
                rev=resp["revision"]
                lock=resp["details"]["lock"][name]
                if lock["sha256"]!=x["sha256"] or lock["permissions"]!=x["allow"][name]:
                    raise ValueError("Release identity or granted permissions changed")
                row=dict(name=name,revision=rev,sha256=x["sha256"],version=lock["version"])
                if name in budgets:
                    row["budget"]=budgets[name]
                limits=p.call("plugin.inspect").get("reservations",{})
                if limits:
                    row["reservations"]={k:v for k,v in limits.items() if k!="guests"}
                    if name in budgets:
                        guest=limits["guests"][name]["effective"]
                        for group,selected in budgets[name].items():
                            if any(guest[group][k]!=v for k,v in selected.items()):
                                raise ValueError("Host applied different limits")
                if types:
                    row["declarations"]=declarations(p,name)
                if tests:
                    receipt=p.call("plugin.package.test",id=name,examples=True)
                    row["tests"]=sum(t["passed"] for t in receipt["tests"])
                    row["examples"]=receipt["examples"]["passed"]
            except Exception as e:
                row=dict(name=name,error=str(e))
            print(name,row.get("error",row.get("sha256")),flush=True)
            results.append(row)
            gb.write(out,results)
    return results


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output",type=Path)
    parser.add_argument("names",nargs="*")
    parser.add_argument("--project",type=Path,help="JSON file with packages and optional budgets")
    parser.add_argument("--tests",action="store_true",help="Run publisher cases under project limits")
    parser.add_argument("--types",action="store_true",
                        help="Require each package to ship its generated TypeScript interface")
    args=parser.parse_args()
    try:
        names,budgets=options(args.names,args.project)
    except (ValueError,OSError) as e:
        parser.error(str(e))
    if args.output.exists():
        parser.error("Choose a new report path")
    report=measure(args.output,names,budgets,tests=args.tests,types=args.types)
    if args.types:
        for row in report:
            if not row.get("declarations",{}).get("matched"):
                print(row["name"],"missing matching TypeScript declarations")
    if any("error" in row or (args.types and not row["declarations"]["matched"]) for row in report):
        raise SystemExit(1)
