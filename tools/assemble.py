"""Compose independent packages through their public, permission-checked API."""
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def package_inputs(p, name, *, root=ROOT, budget=None):
    approved=json.loads((root/"permissions.json").read_text())[name]
    folder=root/"plugins"/name
    item=p.call("plugin.package.inspect",path=str(folder))["release"]
    assert item["id"]==name
    if sorted(item["permissions"])!=sorted(approved):
        raise ValueError("Unreviewed permission change for "+name)
    args=dict(id=name,version=item["version"],path=str(folder),
              sha256=item["sha256"],allow={name:sorted(approved)})
    if budget is not None:
        args["budgets"]={name:budget}
    return args


def install(p, names, *, root=ROOT, budgets=None):
    if len(set(names))!=len(names):
        raise ValueError("Repeated package")
    budgets=budgets or {}
    if set(budgets)-set(names):
        raise ValueError("Only assign budgets to selected packages")
    head=p.call("session.attach")["revision"]
    for name in names:
        options=package_inputs(p,name,root=root,budget=budgets.get(name))
        result=p.call("plugin.package.install",base=head,requestKey="install-"+name,**options)
        head=result["revision"]
        lock=result["details"]["lock"][name]
        assert lock["sha256"]==options["sha256"] and lock["permissions"]==options["allow"][name]
    selected=sorted(m["id"] for m in p.call("plugin.inspect")["plugins"])
    assert selected==sorted(names)
    return head


def script(p, names, source, code, data=None, *, budgets=None):
    """Author a scene using known package selection at compile time.

    The source installs ctx.input.releases after game.set play. Empty installs
    produce an empty object and no call or declared dependency on a guest.
    """
    if p.call("plugin.inspect")["plugins"]:
        raise ValueError("Compose into an empty project")
    installed={name:True for name in names}
    budgets=budgets or {}
    if set(budgets)-set(names):
        raise ValueError("Only assign budgets to selected packages")
    pins=[package_inputs(p,name,budget=budgets.get(name)) for name in names]
    import guestbuild
    src=(guestbuild.sdk_root(p.binary)/"examples/programs/lib/scene.psy").read_text()
    opts=dict(gameplay="const installed="+json.dumps(installed)+"\n"+code,
              packages=installed,releases=pins,data=data or {})
    rev=p.call("script.run",source=src+"\n"+source,input=opts,
                  requestKey="compose-scene")["result"]["revision"]
    assert {m["id"] for m in p.call("plugin.inspect")["plugins"]}==set(names)
    return rev
