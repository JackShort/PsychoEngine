"""Compare adaptive, rigid and oversize policies in identical authored geometry."""
from showcase import *
import contextlib,io

def verify(setting):
    with gb.sandbox() as p:
        recipe=scene("procession")
        group=recipe["groups"][0]
        if setting=="split":
            recipe.update(denied=1)
            group["members"]=[dict(radius=.86)]
        elif setting=="fixed":
            group["formation"]["adaptive"]=False
        else:assert setting=="open"
        revision=author(p,recipe,False)
        with contextlib.redirect_stdout(io.StringIO()):state=record(p,revision,1500)
        r=state["g"]
        assert sum(r["states"])==50 and state["wall"]==0
        if setting=="fixed":
            assert r["crossings"]==0 and r["waiting"]>0 and not r["done"]
        else:
            expected=49 if setting=="split" else 50
            assert r["done"] and r["columns"]==5 and r["restored"]==r["crossings"]==r["arrived"]==expected,r
            assert 0<state["first"]<=1500
            if setting=="split":
                assert state["t"]["status"]==16 and state["t"]["id"]==1 and r["unreachable"]==1
        return dict(case=setting,summary=r,first=state["first"],wall=state["wall"],member=state["t"],
                    digest=json.loads((p.temp/"recording.json").read_text())["digest"])

if __name__=="__main__":
    for name in sys.argv[1:] or ["open","split","fixed"]:
        print(json.dumps(verify(name)),flush=True)
