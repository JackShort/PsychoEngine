"""Stress method reservations on a fully occupied shallow-water channel."""
import json
from support import project,conditions
from hydro_proof import craft


def stress(p,depth=2):
    hulls=[craft("vessel"+str(i),z=i*12-18,y=depth-12) for i in range(4)]
    rocks=[dict(id="rock"+str(i),at=[24,1,i*3],components={"Rock":dict(radius=1.,top=2.)})
           for i in range(8)]

    def request(tick,method,**args):
        return dict(tick=tick,method=method,args=args)
    calls=[request(1,"configure",**conditions())]
    calls.extend(request(1,"ripple",point=[3,i],amplitude=.25,radius=.52) for i in range(8))
    calls.extend([
        request(2,"sources",enabled=511),
        request(2,"airflow",enabled=True,mean=[8,1,4],gust=[-1,.1,.5],rain=.72,
                sourceTick=1,responseTicks=4),
        request(3,"flow"),request(3,"status"),request(3,"sample",point=[2,-1,5]),
        request(3,"surface",point=[5,1,7])])
    case=dict(ticks=4,entities=hulls+rocks,seed=23,terrain=dict(form="flat",elevation=-depth,water="dry"),
              calls=calls)
    report=p.call("plugin.run",id="ocean",case=case)["report"]
    status=next(row["result"] for row in report["methods"] if row["method"]=="status")
    assert status["hulls"]==4 and status["rocks"]==8
    assert all(row["result"].get("accepted",True) for row in report["methods"])
    costs={}
    for row in report["methods"]:
        name,cost=row["method"],row["cost"]
        assert cost["fuel"]<=cost["fuelLimit"]
        costs[name]=max(costs.get(name,0),cost["fuel"])
    hooks={name:max(row[name]["fuel"] for row in report["hooks"])
           for name in ("prePhysics","postPhysics")}
    return dict(methods=costs,hooks=hooks,total=report["fuel"],status=status)


if __name__=="__main__":
    with project() as p:
        print(json.dumps([stress(p,d) for d in [.28,1.2,2.,3.5,4.9,6.,12.]]))
