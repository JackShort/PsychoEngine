"""A two-part gate with one pin, one contact and one release."""
from game import *

GAME="""
function step(f) {
 const actors={},s=f.state,x=f.extension("destruction"),d=x.methods
 const {target,revision}=collection
 const status=destructionStep(f,collection,actors,x)
 const info=d.inspect({target})
 if(f.tick===2)d.detach("cut",{target,revision,request:1,group:2,cause:42})
 if(f.tick===5)d.detach("repeat",{target,revision,request:1,group:2,cause:42})
 for(const id of ["cut","repeat"])if(f.results[id])s[id]=f.results[id]
 s.status=info
 s.changed=status.changing
 s.events=s.events||[]
 while(s.events.length<info.sequence&&s.events.length<24){
   s.events.push(d.event({target,sequence:s.events.length+1}))
 }
 return {actors}
}
return {step}
"""

def main():
    with gb.sandbox() as p:
        b=panel()
        revision=world(p,b,GAME,terrain=dict(form="flat",water="dry"))
        run=start(p,revision)
        t=0
        for target in [1,2,3,4,6,50,260]:
            row=step(p,run,t,target,details=target==3)
            t=target
            print(target,row["state"]["status"],[(e["tick"],e["kind"]) for e in row["state"]["events"]],flush=True)
            if target==3:
                print("actors",row["actors"].keys())
        s=row["state"]
        assert s["cut"]==s["repeat"] and s["cut"]["accepted"]
        assert s["status"]["active"]==1 and s["status"]["supported"]==1
        assert [e["kind"] for e in s["events"]].count(2)==1
        stop(p,run,t)

if __name__=="__main__":
    main()
