"""Shared steps for the gameplay kit checks: a blank project, pinned kits, detached library calls and one game replayed on each runner."""
import json
import sys
from pathlib import Path

sys.path.insert(0,str(Path(__file__).resolve().parents[2]/"scripts"))
from author import Client, await_build, root


class Bench:
    def __init__(self,binary,folder):
        folder.mkdir(parents=True,exist_ok=True)
        self.folder=folder
        self.serial=0
        self.c=Client(binary,folder/"state")
        self.c("project.create",path=str(folder/"game"),template="blank",requestKey="new")
        self.c.session=self.c("session.open",project=str(folder/"game"),requestKey="open")["session"]

    def put(self,op,**args):
        self.serial+=1
        return self.c(op,requestKey="step%d"%self.serial,**args)

    def head(self):
        return self.c("session.attach")["revision"]

    def install(self,kit):
        """Apply the newest version of a kit after checking that its manifest embeds the scripts beside it."""
        folder=root/"kits"/kit
        newest=max(folder.glob("[0-9]*.json"),key=lambda path:tuple(map(int,path.stem.split("."))))
        manifest=json.loads(newest.read_text())
        for name,source in manifest["sdk"]["scripts"].items():
            path=folder/(name.split(".",1)[1]+".venom")
            assert source==path.read_text(),"rebuild the manifest with kits/%s/bundle.py"%kit
        self.put("kit.apply",base=self.head(),manifest=manifest)
        return manifest

    def library(self,name):
        entry=next(e for e in self.c("sdk.libraries")["libraries"] if e["id"]==name)
        def call(method,*args,budget=250000):
            r=self.c("sdk.invoke",id=name,method=method,args=list(args),budget=budget)
            assert r["digest"]==entry["digest"]
            return r["result"]
        return call

    def cost(self,call,method,*args):
        """Smallest step budget that completes one detached call."""
        low,high=64,250000
        while low<high:
            middle=(low+high)//2
            try:
                call(method,*args,budget=middle)
                high=middle
            except RuntimeError as fault:
                if "StepExceeded" not in str(fault):
                    raise
                low=middle+1
        return low

    def build(self,game,state,schema=None):
        ops=[dict(op="script.set",id="game",source=game),
             dict(op="game.set",field="play.state",value=state)]
        if schema is not None:
            ops.append(dict(op="game.set",field="play.sdk.stateSchema",value=schema))
        rev=self.put("scene.patch",base=self.head(),ops=ops)["revision"]
        done=await_build(self.c,self.put("build.create",revision=rev))
        assert done["state"]=="succeeded",done
        return done["build"]

    def replay(self,build,route,browser):
        evidence={}
        for runner in ["native","browser"] if browser else ["native"]:
            proof=self.put("route.play",build=build,route=route,runner=runner)
            assert proof["verdict"]=="pass",str(proof)[:1500]
            evidence[runner]=proof["evidence"]
        return evidence

    # One isolated run, driven the way a host shell drives a player.
    def start(self,**args):
        return self.put("run.start",seat=0,**args)["run"]

    def send(self,run,tick,*events):
        """Deliver UI events on the next tick and commit it."""
        self.put("run.input",run=run,expectedTick=tick,
                 command=dict(id="ui%d"%(tick+1),tick=tick+1,action="input",input=dict(uiEvents=list(events))))
        step=self.put("run.step",run=run,expectedTick=tick,ticks=1)
        assert step["tick"]==tick+1 and step.get("error") is None,step
        return tick+1

    def step(self,run,tick,ticks):
        step=self.put("run.step",run=run,expectedTick=tick,ticks=ticks)
        assert step["tick"]==tick+ticks and step.get("error") is None,step
        return tick+ticks

    def inspect(self,run):
        return self.c("play.inspect",run=run)

    def recording(self,run):
        return self.c("run.recording",run=run)["recording"]


def ui(event,tick,**fields):
    """A route command that carries one UI event."""
    return dict(id="ui%d"%tick,tick=tick,seat=0,action="input",input=dict(uiEvents=[dict(event,**fields)]))
