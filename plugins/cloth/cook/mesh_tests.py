"""Fault-injection tests for versioned mesh pages and split render vertices."""
from pathlib import Path
import sys
sys.path.insert(0,str(Path(__file__).resolve().parents[3]/"tools"))
from cooked import SnapshotError
from mesh import read, surface, rig, prepare_snapshot
from topology import FabricError


class TestMesh:
    def __init__(self, fault=None):
        self.fault=fault
        self.count=0
        # Two triangles in the same plane occupy separate UV islands.
        self.tables=dict(pieces=[dict(index=0,vertices=40)],vertices=[],triangles=[
            dict(indices=[0,1,2]),dict(indices=[3,4,5])],nodes=[
                dict(node=3,poseKey=703,name="Hip"),
                dict(node=4,poseKey=701,name="Root"),
                dict(node=5,poseKey=705,name="Hip")],joints=[dict(node=3,poseKey=703)])
        for i,(x,y) in enumerate([(0,0),(0,1),(1,0),(1,0),(0,1),(1,1)]):
            self.tables["vertices"].append(dict(index=i,streamIndex=27+i,
                restPosition=[x,-y,0],position=[x*10,y*10,0],uv=[x*.5+(i//3)*.5,y]))
        self.tables["vertices"].reverse()

    def __call__(self, op, **opts):
        assert op=="models.mesh" and opts["id"]=="sheet"
        if self.count:
            assert opts["revision"]=="r1" and opts["pin"]=="lock"
        self.count+=1
        table=opts["table"]
        start=int(opts.get("cursor","0"))
        data=self.tables[table]
        rows=data[start:start+opts["limit"]]
        end=start+len(rows)
        result=dict(version=1,asset="sheet",assetKey=301,digest="content",revision="r1",
            meshId=32,rigId=29,pin="lock",stream={"count":40},summary=dict(streamVertices=40,hasDetail=True),rows=rows,
            start=start,total=len(data),truncated=end<len(data),
            cursor=str(end) if end<len(data) else None)
        if self.fault and table=="vertices" and start==2:
            result.update(self.fault)
        return result


def main():
    for fault in [dict(revision="r2"),dict(pin="other"),dict(assetKey=1),
                  dict(meshId=999),dict(total=7),dict(start=1),dict(cursor="2"),
                  dict(truncated=False),dict(rows=[]),dict(version=2),dict(asset="stale"),
                  dict(stream="coarse"),dict(summary=dict(streamVertices=20))]:
        try:
            read(TestMesh(fault),"sheet",limit=2)
        except SnapshotError:
            pass
        else:
            raise AssertionError(fault)
    snapshot=read(TestMesh(),"sheet",limit=2,rig=True)
    assert rig(snapshot)["ambiguous"]==["Hip"]
    assert rig(snapshot)["bone"]["@4"]["poseKey"]==701
    try:
        surface(snapshot)
    except FabricError as exc:
        assert exc.diagnostic["code"]=="vertex.weld"
    else:
        raise AssertionError("Required explicit weld mode")
    asset=prepare_snapshot(snapshot,selection=dict(weld=True,groups={"rail":[27,29,30]}),
        attachments=[dict(id="top",group="rail")],material={"preset":"canvas"})
    assert asset["records"]["Surface"]["vertices"]==4
    assert asset["records"]["Render"]["vertices"]==6
    assert asset["records"]["Anchors"]["slots"][:4]==[1,0,1,0]
    assert [s["streamIndex"] for s in asset["stream"]["lanes"]]==list(range(27,33))
    assert abs(asset["report"]["massKg"]-asset["report"]["material"]["density"])<1e-6
    from mesh import scatter
    deployed=scatter(asset,slot=2,count=40)
    assert deployed["deformation"]["fine"]==dict(first=1024,count=40)
    remap=deployed["records"]["Scatter"]["map"]
    assert remap[26]==remap[33]==0xffffffff
    assert sorted(remap[27:33])==list(range(6))
    print("Immutable cooked snapshots, 13 corrupt page refusals, split UV mapping passed")
    return asset


if __name__=="__main__":
    main()
