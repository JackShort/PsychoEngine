"""Check a dense 200 m landscape and the VM budget without retaining a project."""
import argparse
import json
from pathlib import Path
from tempfile import TemporaryDirectory
from habitat import Population, assets, digest, init, save

DENSE = {'biome': 'woodland',
 'bounds': [-100, -100, 100, 100],
 'cellM': 12.5,
 'density': 0.38,
 'exclusions': [{'center': [-10, -19], 'radiusM': 7.5}],
 'id': 'north-wood',
 'masks': [{'bounds': [-68, -63, -49, -43], 'grid': [[0.71, 0.18], [0.01, 0.76]], 'kind': 'soil'}],
 'propagation': {'chance': 0.44, 'radiusM': 6, 'steps': 1},
 'region': {'holes': [[[62, 67], [62, 83], [85, 83], [85, 67]]]},
 'roads': [{'points': [[-100, -10], [-35, -2], [-10, 0], [14, -2], [49, -3], [100, 5]], 'width': 3.8}],
 'rules': {'maxSlopeDeg': 35, 'roadClearanceM': 4},
 'seed': 815,
 'streams': [{'points': [[31, -100], [31, 100]], 'width': 5}]}

EDITS = [('trail',
  {'roads': [{'points': [[-100, -10], [-35, -2], [-10, 0], [0, 13], [14, -2], [49, -3], [100, 5]],
              'width': 3.8}]}),
 ('gap', {'exclusions': [{'center': [18, -20], 'radiusM': 12}]}),
 ('soil', {'masks': [{'bounds': [20, -61, 36, -29], 'kind': 'soil', 'value': 0}]})]


def recovery_checks():
    """Force transport edge cases without an engine edit or a synthetic engine error code."""
    class Preview:
        def __init__(self, move_after=0, kind="StepExceeded", bad_worker=False):
            self.move_after, self.kind = move_after, kind
            self.bad_worker = bad_worker
            self.jobs = self.calls = 0
        def call(self, method):
            assert method=="session.attach"
            self.calls+=1
            return dict(revision="changed" if self.calls==self.move_after else "first")
        def run(self, code, inputs, tag, lib, background=False):
            if background:
                self.jobs+=1
                if self.bad_worker:
                    raise RuntimeError("second attempt refused")
                return dict(base="first",work={})
            raise RuntimeError(("script.run",json.dumps(dict(kind=self.kind)), ""))
    for mode,expected in [(1,0),(2,1)]:
        adapter=Population.__new__(Population)
        host=Preview(mode)
        adapter.ws=adapter.p=host
        try:
            adapter._sites("read",dict(base="first"),"population")
        except ValueError as err:
            assert "stale_preview" in str(err)
        else:
            raise AssertionError("Stale job accepted")
        assert host.jobs==expected and host.calls==mode
    for reason,retries in [("ScriptException",0),("StepExceeded",1)]:
        host=Preview(kind=reason,bad_worker=True)
        adapter.ws=adapter.p=host
        try:
            adapter._sites("read",dict(base="first"),"population")
        except RuntimeError as err:
            assert ("second attempt refused" if retries else reason) in str(err)
        else:
            raise AssertionError("Unexpected success")
        assert host.jobs==retries


def dense(folder):
    recovery_checks()
    with TemporaryDirectory(prefix="forest-") as tmp:
        ws=init(Path(tmp)/"study","edit",DENSE["roads"][0])
        population=assets(ws,DENSE,moving=False)
        initial=ws.base
        report=dict(recipe=DENSE,cases={},recoveryChecks=4,revision=initial)
        plan=population.preview(DENSE)
        assert initial==ws.client.call("session.attach")["revision"]
        assert 3500<=len(plan["rows"])<=4200
        assert len(set(r[0] for r in plan["rows"]))==len(plan["rows"])
        assert len(plan["assetsVerified"])>=12
        assert plan["work"]["execution"] in ("background","interactive")
        reverse=population.propose(dict(DENSE,reverseCells=True))
        assert reverse["rows"]==plan["rows"] and reverse["reasons"]==plan["reasons"]
        receipt=population.commit(plan,"dense")
        assert receipt==population.commit(plan,"dense")
        report.update(cells=256,rows=len(plan["rows"]),accepted=plan["accepted"],groups=len(plan["groups"]),
                      sources=len(plan["assetsVerified"]),work=plan["work"],stats=plan["stats"],
                      rowsSha=digest(plan["rows"]),receipt=receipt,reverse=True)
        print("256 cells",report["rows"],report["accepted"],report["groups"],plan["work"]["execution"],flush=True)
        for name,edit in EDITS:
            inputs=dict(DENSE,**edit)
            local=population.propose(inputs,plan)
            fresh=population.propose(inputs)
            assert local["work"]["terrainSamples"]==0
            assert 0<local["work"]["examined"]<len(fresh["rows"])//2
            for key in ("rows","reasons","counts","layers","cache","binM","unmatched","conflicts"):
                assert local[key]==fresh[key],(name,key)
            report["cases"][name]=dict(edit=edit,work=local["work"],full=fresh["work"]["execution"],
                                         accepted=local["accepted"],rowsSha=digest(local["rows"]))
            print(name,local["work"]["examined"],"rechecked",local["work"]["execution"],flush=True)
        assert ws.base==ws.client.call("session.attach")["revision"]==receipt["revision"]
        save(folder/"dense.json",report)


if __name__=="__main__":
    ap=argparse.ArgumentParser()
    ap.add_argument("out",type=Path)
    dense(ap.parse_args().out.resolve())
