"""Exercise the opt-in garment planner in an isolated public SDK branch.

Run after tests/ensemble.py. Keep the source project and private rehearsal on
this machine. The branch reuses its immutable assets and remains inspectable.
"""
import argparse
from copy import deepcopy
import json
import os
from pathlib import Path
from uuid import uuid4

from ensemble import HOME, ROOT, guestbuild, open_project, pages, trial, verify_sdk, wardrobe


def intent(prefix):
    return "garments/"+prefix+"/"+uuid4().hex


def isolate(p,rev):
    p.session=None
    opened=p.call("session.open",project=str(p.root),revision=rev,
                  capabilities=["read","execute","stage","commit","acquire"],
                  requestKey=intent("open"))
    assert opened["branch"]!="main" and opened["revision"]==rev
    p.session=opened["session"]
    return opened


def exercise(p,base,proof,out,export=False):
    """Start from 240 approved direct garments and four active standards."""
    c=p.call
    source=(ROOT/"examples/ensemble.psy").read_text()
    report=dict(package=proof["package"],base=base,samples={},refusals={})
    assert c("plugin.package.list")["lock"]["cloth"]["sha256"]==proof["package"]
    def head():
        return c("session.attach")["revision"]
    assert head()==base
    def command(label,refused=None,**args):
        before=head()
        res=c("script.run",source=source,input=args,requestKey=intent(label))["result"]
        assert res["base"]==before and res["revision"]==head(),(label,res)
        if refused:
            assert not res["ready"] and res["code"]==refused,(label,res)
            report["refusals"][label]=res["code"]
        else:
            assert res["ready"],(label,res)
        if not args.get("apply") or refused or not res.get("changed"):
            assert head()==before and not res["applied"],label
        else:
            assert res["applied"] and before!=head(),label
        return res
    def controller():
        data=c("project.inspect",revision=head())["game"]["passive"].get("bindings",{})
        return {id:records["cloth"] for id,records in data.items() if records.get("cloth")}
    def bind(records):
        return c("plugin.bind",id="cloth",base=head(),bindings=records,requestKey=intent("bind"))["revision"]
    def run(rev):
        return c("run.start",revision=rev,seat=255,requestKey=intent("run"))
    def snapshot(label,rev,ticks=(1,8,35,70,120)):
        handle=run(rev)["run"]
        previous=0
        observed={}
        for t in ticks:
            step=c("run.step",run=handle,expectedTick=previous,ticks=t-previous,requestKey=intent("observe"))
            assert step["tick"]==t and not step.get("error"),(label,step.get("error"))
            observed[t]=c("play.inspect",run=handle)["extensions"]["cloth"]["channels"]
            previous=t
        roster=c("battle.roster",run=handle)
        assert roster["identityDigest"]==proof["roster"] and roster["people"]==200
        report["samples"][label]=observed
        return observed

    initial=command("inspect",inspect=True,limit=1)
    assert initial["total"]==initial["individuals"]==240 and initial["groups"]==0
    check=run(base)["run"]
    roster=c("battle.roster",run=check,links=True)
    poses=pages(p,base,"plugin.animation.inspect",part="Cast")
    originals=wardrobe(poses,roster["links"])
    ids=sorted(originals)
    first=ids[0]
    assert initial["rows"][0]["id"]==first
    assert command("last",inspect=True,offset=239,limit=5)["rows"][0]["id"]==ids[-1]
    reference=snapshot("individual",base)
    assert reference[120]==proof["channels"]
    plain=controller()
    # Preserve unrelated records even as a set changes owners or is removed.
    marker={"ReactionBody":{"accept":False}}
    bind({first:{**plain[first],**marker},ids[2]:{**plain[ids[2]],**marker}})
    command("revision","revision",garments=originals,expectedRevision=base,apply=True)
    command("unknown","actor",garments={"missing_wearer":originals[first]},apply=True)
    command("joint","joint",garments={first:dict(jointName="missing_joint")},patch=True,apply=True)
    command("expectedMesh","stale",garments={first:dict(meshId="00"*32)},patch=True,apply=True)
    command("suppliedMesh","stale",garments={first:dict(mesh=[0]*8)},patch=True,apply=True)
    command("suppliedJoint","stale",garments={first:dict(joint=[0]*3)},patch=True,apply=True)
    assert not command("roundTrip",garments={first:{**plain[first]["Garment"],
        "jointName":originals[first]["jointName"]}},apply=True)["changed"]
    command("shape","shape",garments={first:dict(dimensions=[1])},patch=True,apply=True)
    command("orientation","orientation",garments={first:dict(orientation=[0]*4)},patch=True,apply=True)
    command("threshold","distance",garments={first:dict(distance=[9,8])},patch=True,apply=True)
    command("damaged","range",garments={first:dict(damage=256)},patch=True,apply=True)
    command("duplicates","remove",remove=[first,first],apply=True)
    command("collision","remove",remove=[first],garments={first:{}},patch=True,apply=True)
    command("inspectWrite","input",inspect=True,apply=True)
    command("tooMany","capacity",garments={**originals,"extra":originals[first]},apply=True)
    command("setLimit","sets",patch=True,group=True,apply=True,
            garments={id:dict(wind=[i,0,0]) for i,id in enumerate(ids[:17])})
    assert controller()[first]=={**plain[first],**marker}
    changed=command("mixed",patch=True,garments={id:{"group":True} for id in ids[::2]},apply=True)
    assert changed["individuals"]==120 and 1<=changed["groups"]<=2
    assert snapshot("mixed",head())==reference
    preview=command("preview",garments=originals,group=True)
    assert preview["count"]==240 and preview["groups"]==2 and not preview["individuals"]
    result=command("apply",garments=dict(reversed(list(originals.items()))),group=True,apply=True,
                   expectedRevision=preview["base"])
    assert preview["changed"]==result["changed"] and result["groups"]==2
    intact=controller()
    assert intact[first]["ReactionBody"]==marker["ReactionBody"] and intact[ids[2]]["ReactionBody"]==marker["ReactionBody"]
    groups={id:v["GarmentSet"] for id,v in intact.items() if "GarmentSet" in v}
    assert sorted(g["count"] for g in groups.values())==[40,200]
    assert command("repeat",garments=originals,group=True,apply=True)["changed"]==0
    rows=[entry for i in range(0,240,60) for entry in command("page",inspect=True,offset=i,limit=60)["rows"]]
    assert [entry["id"] for entry in rows]==ids and [entry["slot"] for entry in rows]==list(range(240))
    assert all(entry["group"] and entry["id"] in groups[entry["owner"]]["actors"] for entry in rows)
    def modify(label,who,**values):
        return command(label,apply=True,garments={who:values},patch=True)
    # An individual's cosmetic controls stay per wearer. A new local wind
    # requires a separate fit. Reversing the edits restores exact records.
    who=ids[2]
    assert modify("dye",who,tint=[1,0,0],motif=2,damage=127)["groups"]==2
    change=command("reinspect",inspect=True,offset=2,limit=1)["rows"][0]
    assert change["gear"]["tint"]==[1,0,0] and change["gear"]["damage"]==127
    sample=snapshot("control",head(),(1,))[1]
    assert sample["garments"]!=reference[1]["garments"]
    assert all(sample[k]==reference[1][k] for k in sample if k!="garments")
    assert modify("gust",who,wind=[0,1,4])["groups"]==3
    assert modify("individual",who,group=False)["individuals"]==1
    assert controller()[who]["ReactionBody"]==marker["ReactionBody"]
    command("restoreDye",garments={who:originals[who]},group=True,apply=True)
    command("handoff",remove=[first],apply=True)
    assert controller()[first]==marker
    command("patchAbsent","missing",patch=True,garments={first:{"motif":0}},apply=True)
    command("restoreOwner",garments={first:originals[first]},group=True,apply=True)
    assert controller()==intact
    # Bad records admitted by the generic schema must still fail closed.
    def corrupt(label,status,key,index,value,expected):
        record=deepcopy(intact[first])
        record["GarmentSet"][key][index]=value
        broken=bind({first:record})
        command(label,status,patch=True,garments={who:{"motif":2}},apply=True)
        if expected:
            start=run(broken)
            fail=c("run.step",run=start["run"],ticks=1,expectedTick=0,requestKey=intent("abort"))
            assert fail["tick"]==0 and fail["digest"]==start["digest"] and expected in fail["error"],fail
        bind({first:intact[first]})
    corrupt("staleStored","stale","mesh",0,groups[first]["mesh"][0]^1,"status 75")
    corrupt("duplicateStored","duplicate","actors",1,first,"status 67")
    corrupt("duplicateSlot","slot","slots",1,0,"status 67")
    corrupt("padding","set","damage",239,1,None)
    bind({ids[2]:{**intact[ids[2]],"Garment":plain[ids[2]]["Garment"]}})
    command("overlap","duplicate",inspect=True)
    bind({ids[2]:intact[ids[2]]})
    bind({first:{**intact[first],"Wardrobe":{}}})
    command("legacy","legacy",inspect=True)
    bind({first:intact[first]})
    extra="test_authored_garment"
    c("scene.patch",base=head(),ops=[dict(op="create",id=extra,at=[0,2,0],
      components={"Extensions":{"cloth":plain[first]}})],requestKey=intent("add"))
    command("authored","authored",inspect=True)
    c("scene.patch",base=head(),ops=[dict(op="remove",entity=extra)],requestKey=intent("remove"))
    target=next(a for a in poses if a["entity"]==first)
    def pin(**options):
        return c("plugin.animation.bind",base=head(),asset=target["asset"],
                 requestKey=intent("rig"),**options)["revision"]
    pin(clear=True)
    command("unbound","stale",inspect=True)
    pin(meshId=target["sourceDigest"])
    assert controller()==intact
    command("roots",garments=originals,group=True,roots=True,apply=True)
    pin(clear=True)
    assert command("inspectRoots",inspect=True,limit=1)["rows"][0]["root"]
    root=snapshot("root",head(),(1,))[1]
    assert root["garments"]!=reference[1]["garments"] and root["deformation"]==reference[1]["deformation"]
    pin(meshId=target["sourceDigest"])
    command("clear",remove=ids,apply=True)
    assert controller()=={first:marker,ids[2]:marker}
    bind({first:None,ids[2]:None})
    assert not controller()
    command("grouped",garments=originals,group=True,apply=True)
    assert len(controller())==2 and len(pages(p,head(),"plugin.subjects",type="authored",plugin="cloth"))==4
    assert snapshot("grouped",head())==reference
    assert command("inspectGrouped",inspect=True)["groups"]==2
    rev=trial(p,head(),proof,prefix=intent("replay")+"/")
    assert proof["channels"]==reference[120]
    report.update(revision=rev,batches=2,restored=proof["restored"],replayed=proof["replayed"])
    guestbuild.write(out/"native.json",proof)
    guestbuild.write(out/"grouped.json",report)
    if export:
        p.export(rev,tag="grouped-"+rev[2:14])
        receipt=dict(package=proof["package"],dist=str(p.dist),build=p.build,revision=rev)
        guestbuild.write(out/"ensemble.json",receipt)
    print("Checked 240 placements in 2 sets, 4 standards,",len(report["refusals"]),"rejected edits",flush=True)
    return report


def main():
    args=argparse.ArgumentParser()
    args.add_argument("destination",type=Path)
    args.add_argument("--export",action="store_true")
    opts=args.parse_args()
    folder=Path(os.environ["ENSEMBLE_PROOF"]).resolve()
    out=opts.destination.resolve()
    if ROOT in out.parents or folder==out or (folder/"blank") in out.parents:
        raise ValueError("Choose a fresh private path outside the project and package")
    out.mkdir(parents=True)
    receipt=json.loads((folder/"ensemble.json").read_text())
    proof=json.loads((folder/"native.json").read_text())
    assert verify_sdk(HOME,os.environ["PIN"])==receipt["sdk"]
    p=open_project(folder)
    main_head=p.call("session.attach")["revision"]
    isolate(p,receipt["revision"])
    exercise(p,receipt["revision"],proof,out,opts.export)
    assert open_project(folder).call("session.attach")["revision"]==main_head


if __name__=="__main__":
    main()
