"""Atomic, project-local derived asset bindings, immutable inputs and receipts."""
from collections import defaultdict,deque
from contextlib import contextmanager
from copy import deepcopy
import hashlib
import json
import os
from pathlib import Path
import tempfile
import re

from recipe import verified,prepare,name
from solid import Problem,check,digest

FORMAT="outer.destruction.library/1"


def read(path):
    return json.loads(Path(path).read_text())


def write(path,item):
    """A completed file or its previous value survives an interrupted command."""
    path=Path(path)
    path.parent.mkdir(parents=True,exist_ok=True)
    data=json.dumps(item,allow_nan=False,separators=(",",":"),sort_keys=True).encode()+b"\n"
    with tempfile.TemporaryDirectory(dir=path.parent) as tmp:
        draft=Path(tmp)/"new"
        with draft.open("wb") as f:
            f.write(data)
            f.flush()
            os.fsync(f.fileno())
        os.replace(draft,path)


def load_recipe(source):
    path=Path(source).resolve()
    entries={}
    def open_input(file):
        raw=file.read_bytes()
        entries[file.relative_to(path.parent).as_posix()]=hashlib.sha256(raw).hexdigest()
        return json.loads(raw)
    recipe=open_input(path)
    check(isinstance(recipe,dict) and "id" in recipe,"recipe.format",path.name,
          "Expected a recipe object with a stable id")
    for spec in recipe.get("regions",[recipe]):
        mesh=spec.get("source")
        check(isinstance(mesh,dict),"recipe.source",spec.get("id"),
              "Declare inline geometry or a source.file relative to the recipe")
        if "file" in mesh:
            check(set(mesh)=={"file"},"recipe.file",spec["id"],
                  "Place mesh attributes and provenance in the referenced file")
            model=(path.parent/mesh["file"]).resolve()
            check(path.parent in model.parents and model!=path,"recipe.path",mesh["file"],
                  "Choose a distinct source in the recipe directory")
            spec["source"]=open_input(model)
            check(isinstance(spec["source"],dict),"recipe.mesh",model.name,
                  "Provide an object with a triangle mesh or generated box")
    return recipe,entries


def paths(asset,*,failed=(),pins=None):
    """Resolve support paths using only actual interfaces and declared joins."""
    verified(asset)
    nodes={k:v for k,v in asset["parts"].items() if v["mode"]!="cosmetic"}
    joins={e["id"]:e for e in asset["bonds"]}
    failed=set(failed)
    check(not failed-set(joins),"inspect.bond",sorted(failed-set(joins)),"Unknown bond")
    active={p for a in asset["anchors"].values() for p in a["leaves"]} if pins is None else set(pins)
    check(not active-set(nodes),"inspect.anchor",sorted(active-set(nodes)),"Unknown physical anchor")
    graph=defaultdict(list)
    for id,e in sorted(joins.items()):
        if id in failed:
            continue
        graph[e["first"]].append((e["second"],id))
        graph[e["second"]].append((e["first"],id))
    frontier=deque(sorted(active))
    links={key:dict(anchor=key,via=[],path=[key]) for key in active}
    while frontier:
        at=frontier.popleft()
        link=links[at]
        for target,bond in sorted(graph[at]):
            if target not in links:
                links[target]=dict(anchor=link["anchor"],via=[bond]+link["via"],path=[target]+link["path"])
                frontier.append(target)
    pending=set(nodes)
    components=[]
    while pending:
        start=min(pending)
        visited={start}
        queue=[start]
        while queue:
            at=queue.pop()
            for target,_ in graph[at]:
                if target not in visited:
                    visited.add(target)
                    queue.append(target)
        pending-=visited
        components.append(dict(parts=sorted(visited),anchors=sorted(active&visited),
                        supported=bool(visited&active),massKg=sum(nodes[k]["physics"]["mass"]
                        for k in sorted(visited))))
    return dict(paths=links,unsupported=sorted(set(nodes)-set(links)),components=components,
        joined=len(joins)-len(failed),failed=sorted(failed))
def inspect(asset,*,part=None,failed=()):
    verified(asset)
    graph=paths(asset,failed=failed)
    if part is not None:
        check(part in asset["parts"],"inspect.part",part,"No such fragment")
        row=asset["parts"][part]
        region=asset["regions"][row["region"]]
        return dict(part=row,source=region["sourceHash"],provenance=region["provenance"],
            support=graph["paths"].get(part),attachments=region["attachments"],
            bonds=[b for b in asset["bonds"] if part in (b["first"],b["second"])])
    return dict(collection=asset["id"],hash=asset["hash"],solver=asset["solver"],
        parts=[dict(id=k,key=v["key"],mode=v["mode"],region=v["region"],ancestry=v["ancestry"],
            triangles=len(v["mesh"]["triangles"]),preset=v["profile"]["preset"],
            massKg=v["physics"]["mass"] if v["mode"]!="cosmetic" else 0)
               for k,v in sorted(asset["parts"].items())],
        source={k:dict(digest=v["sourceHash"],provenance=v["provenance"])
                for k,v in asset["regions"].items()},budgets=asset["budgets"],geometry=asset["volume"],
        support=graph,anchors=asset["anchors"],warnings=asset["warnings"],
        overlaps=asset["proxyOverlaps"],staleOverrides=asset["orphaned"])


def validate(asset):
    verified(asset)
    regenerated,_=prepare(asset["recipe"])
    check(asset["hash"]==regenerated["hash"],"validate.stale",asset["id"],
          "Prepared geometry or dependencies changed","Recreate the plan")
    graph=paths(asset)
    physical=sum(p["mode"]!="cosmetic" for p in asset["parts"].values())
    incidents=defaultdict(list)
    for bond in asset["bonds"]:
        pair=tuple(sorted((bond["first"],bond["second"])))
        incidents[pair].append(bond["id"])
    repeated=[dict(pair=list(pair),ids=ids) for pair,ids in incidents.items() if len(ids)>1]
    unsupported=[g for g in graph["components"] if not g["supported"]]
    return dict(hash=asset["hash"],valid=True,physical=physical,parallelBonds=repeated,
                floating=unsupported,proxyOverlaps=asset["proxyOverlaps"],warnings=asset["warnings"],
                containsUnresolvedOverrides=bool(asset["orphaned"]))
class Library:
    """A project owns one atomic index. Referenced assets remain immutable."""
    def __init__(self,path):
        self.root=Path(path).resolve()
        self.file=self.root/"index.json"

    @contextmanager
    def locked(self):
        self.root.mkdir(parents=True,exist_ok=True)
        with (self.root/"lock").open("a+b") as handle:
            if os.name=="nt":
                import msvcrt
                if handle.tell()==0:
                    handle.write(b"0")
                    handle.flush()
                handle.seek(0)
                msvcrt.locking(handle.fileno(),msvcrt.LK_LOCK,1)
            else:
                import fcntl
                fcntl.flock(handle,fcntl.LOCK_EX)
            yield

    def index(self):
        if not self.file.is_file():
            return dict(format=FORMAT,serial=0,bindings={},transactions={})
        data=read(self.file)
        check(data.get("format")==FORMAT,"library.version",self.file,"Unsupported library format")
        return data

    def path(self,kind,key):
        check(re.fullmatch("[0-9a-f]{64}",key) is not None,
              "library.key",key,"Use a 64-character object identifier")
        return self.root/kind/(key+".json")

    def asset(self,key):
        path=self.path("assets",key)
        check(path.is_file(),"library.missing",key,"Missing immutable collection")
        item=verified(read(path))
        check(item["hash"]==key,"library.changed",key,"Asset and address disagree")
        return item

    def draft(self,source):
        recipe,inputs=load_recipe(source)
        label=name(recipe["id"])
        index=self.index()
        previous=index["bindings"].get(label)
        asset,plan=prepare(recipe,self.asset(previous) if previous else None)
        key=asset["hash"]
        address=self.path("assets",key)
        if address.exists():
            self.asset(key)
        else:
            write(address,asset)
        body=dict(asset=key,collection=label,base=index["serial"],before=previous,
                  inputs=inputs,report=plan)
        plan_key=digest(body)
        write(self.path("plans",plan_key),body)
        return dict(id=plan_key,**body)

    def plan(self,key):
        path=self.path("plans",key)
        check(path.is_file(),"plan.missing",key,"Unknown preparation")
        item=read(path)
        check(digest(item)==key,"plan.changed",key,"Preparation changed after preview")
        return item
    def _prior(self,index,request,operation,subject):
        check(isinstance(request,str) and 0<len(request)<=160,
              "transaction.key","request","Supply a unique request key")
        receipt=index["transactions"].get(request)
        if receipt:
            check(receipt["operation"]==operation and receipt["subject"]==subject,
                  "transaction.reused",request,"Request key already identifies a different operation")
        return receipt

    def _record(self,index,operation,request,subject,label,after):
        before=index["bindings"].get(label)
        if after:
            self.asset(after)
            index["bindings"][label]=after
        else:
            index["bindings"].pop(label,None)
        index["serial"]+=1
        result=dict(operation=operation,request=request,subject=subject,revision=index["serial"],
                    collection=label,before=before,after=after)
        index["transactions"][request]=result
        write(self.file,index)
        return result

    def commit(self,key,source,request):
        with self.locked():
            index=self.index()
            prior=self._prior(index,request,"commit",key)
            if prior:
                return prior
            plan=self.plan(key)
            label=plan["collection"]
            check(index["serial"]==plan["base"] and index["bindings"].get(label)==plan["before"],
                  "plan.conflict",key,"Library base revision changed","Preview a fresh plan",
                  current=index["serial"],expected=plan["base"])
            recipe,inputs=load_recipe(source)
            changed=sorted(k for k in set(inputs)|set(plan["inputs"])
                           if inputs.get(k)!=plan["inputs"].get(k))
            check(not changed and digest(recipe)==plan["report"]["recipeHash"],
                  "plan.stale",key,"Source changed after preview","Regenerate the plan",files=changed)
            asset=self.asset(plan["asset"])
            check(asset["id"]==label and digest(asset["recipe"])==digest(recipe),
                  "plan.mismatch",key,"Collection does not match the prepared source")
            validate(asset)
            return self._record(index,"commit",request,key,label,asset["hash"])

    def revert(self,transaction,request,base):
        with self.locked():
            index=self.index()
            subject=digest([transaction,base])
            prior=self._prior(index,request,"revert",subject)
            if prior:
                return prior
            item=index["transactions"].get(transaction)
            check(item is not None,"transaction.missing",transaction,"Unknown transaction")
            label=item["collection"]
            last=max(t["revision"] for t in index["transactions"].values() if t["collection"]==label)
            check(last==item["revision"] and base==index["serial"] and
                  index["bindings"].get(label)==item["after"],"transaction.conflict",transaction,
                  "Revert must target the last edit of this binding at the current library revision")
            return self._record(index,"revert",request,subject,label,item["before"])
